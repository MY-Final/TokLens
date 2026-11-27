//! Metadata-only projection of one Antigravity conversation database.
//!
//! `gen_metadata` supplies the model name and token buckets; `steps` supplies
//! timestamps for the generation step it references. The two tables are never
//! summed: they carry the same usage twice.

use super::protobuf::{self, DecodeError};
use crate::usage::{
    model::MessageRecord,
    normalize::{
        antigravity,
        request_ledger::{RequestMeta, SessionMeta},
    },
    store::SessionImport,
    tokens::RawTokenCounts,
};
use rusqlite::{Connection, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Snapshot {
    pub session: SessionImport,
    pub unparsed: usize,
}

#[derive(Default)]
pub(super) struct Generator {
    pub usage: Usage,
    pub model: Option<String>,
    pub step_indices: Vec<u64>,
}

#[derive(Default)]
pub(super) struct Usage {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Step {
    pub created_ms: Option<i64>,
    pub completed_ms: Option<i64>,
}

#[derive(Default)]
pub(super) struct Trajectory {
    pub created_ms: Option<i64>,
    pub parent: Option<String>,
    pub workspace: Option<String>,
}

fn timestamp_field(fields: &[protobuf::Field<'_>], number: u32) -> Option<i64> {
    protobuf::bytes_field(fields, number).and_then(protobuf::timestamp)
}

/// `CortexStepGeneratorMetadata` → `ChatModelMetadata` → `ModelUsageStats`.
pub(super) fn generator(bytes: &[u8]) -> Result<Option<Generator>, DecodeError> {
    let top = protobuf::fields(bytes)?;
    let Some(chat_model) = protobuf::bytes_field(&top, 1) else {
        return Ok(None);
    };
    let chat_model = protobuf::fields(chat_model)?;
    let Some(usage) = protobuf::bytes_field(&chat_model, 4) else {
        // A generation row without usage is not a completed request.
        return Ok(None);
    };
    let usage_fields = protobuf::fields(usage)?;
    let counter =
        |number| protobuf::counter(protobuf::varint_field(&usage_fields, number).unwrap_or(0));
    let thinking = protobuf::counter(protobuf::varint_field(&usage_fields, 9).unwrap_or(0))?;
    let response = protobuf::counter(protobuf::varint_field(&usage_fields, 10).unwrap_or(0))?;
    let output = match protobuf::varint_field(&usage_fields, 3) {
        Some(value) => protobuf::counter(value)?,
        // Older rows may omit the aggregate but keep its two components.
        None => thinking.checked_add(response).ok_or(DecodeError)?,
    };
    let step_indices = protobuf::repeated_varints(&top, 2)?;
    Ok(Some(Generator {
        usage: Usage {
            input: counter(2)?,
            output,
            reasoning: thinking,
            cache_read: counter(5)?,
            cache_write: counter(4)?,
        },
        model: protobuf::string_field(&chat_model, 19)
            .or_else(|| protobuf::string_field(&chat_model, 21))
            .map(str::to_string),
        step_indices,
    }))
}

/// `CortexStepMetadata` timestamps for a generation step.
pub(super) fn step(bytes: &[u8]) -> Result<Step, DecodeError> {
    let fields = protobuf::fields(bytes)?;
    let created_ms = timestamp_field(&fields, 1).or_else(|| timestamp_field(&fields, 32));
    let completed_ms = timestamp_field(&fields, 7)
        .or_else(|| timestamp_field(&fields, 8))
        .or_else(|| timestamp_field(&fields, 6));
    Ok(Step {
        created_ms,
        completed_ms,
    })
}

/// `CortexTrajectoryMetadata`.
pub(super) fn trajectory(bytes: &[u8]) -> Result<Trajectory, DecodeError> {
    let fields = protobuf::fields(bytes)?;
    Ok(Trajectory {
        created_ms: timestamp_field(&fields, 2),
        parent: protobuf::string_field(&fields, 5).map(str::to_string),
        workspace: protobuf::string_field(&fields, 7).and_then(workspace_path),
    })
}

/// `file:///d%3A/workspace/project` → `d:/workspace/project`.
fn workspace_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let mut bytes = Vec::with_capacity(rest.len());
    let mut index = 0usize;
    while index < rest.len() {
        let current = rest.as_bytes()[index];
        if current == b'%' {
            let decoded = rest
                .get(index + 1..index + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            if let Some(value) = decoded {
                bytes.push(value);
                index += 3;
                continue;
            }
        }
        bytes.push(current);
        index += 1;
    }
    let decoded = String::from_utf8(bytes).ok()?;
    let trimmed = decoded
        .strip_prefix('/')
        .filter(|path| path.as_bytes().get(1) == Some(&b':'))
        .unwrap_or(&decoded);
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn table_exists(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )
}

fn has_column(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut statement = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(1)? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn steps(conn: &Connection) -> rusqlite::Result<BTreeMap<i64, Step>> {
    if !table_exists(conn, "steps")? || !has_column(conn, "steps", "metadata")? {
        return Ok(BTreeMap::new());
    }
    let mut statement = conn.prepare("SELECT idx, metadata FROM steps ORDER BY idx")?;
    let mut rows = statement.query([])?;
    let mut map = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let index: i64 = row.get(0)?;
        let metadata: Option<Vec<u8>> = row.get(1)?;
        if let Some(decoded) = metadata.and_then(|metadata| step(&metadata).ok()) {
            map.insert(index, decoded);
        }
    }
    Ok(map)
}

fn trajectory_meta(conn: &Connection) -> rusqlite::Result<Option<Trajectory>> {
    if !table_exists(conn, "trajectory_metadata_blob")?
        || !has_column(conn, "trajectory_metadata_blob", "data")?
    {
        return Ok(None);
    }
    let data: Option<Vec<u8>> = conn
        .query_row(
            "SELECT data FROM trajectory_metadata_blob ORDER BY id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(data.and_then(|data| trajectory(&data).ok()))
}

pub(super) fn snapshot(
    conn: &Connection,
    session_id: &str,
    path: &str,
) -> rusqlite::Result<Snapshot> {
    let trajectory = trajectory_meta(conn)?.unwrap_or_default();
    let step_meta = steps(conn)?;
    let mut messages: Vec<MessageRecord> = Vec::new();
    let mut counts: Vec<RawTokenCounts> = Vec::new();
    let mut seen_steps = BTreeSet::new();
    let mut unparsed = 0usize;

    let has_generations = table_exists(conn, "gen_metadata")?;
    if has_generations && !has_column(conn, "gen_metadata", "data")? {
        // The table exists but its payload cannot be read; do not report the
        // conversation as a complete zero.
        unparsed += usize::try_from(conn.query_row(
            "SELECT COUNT(*) FROM gen_metadata",
            [],
            |row| row.get::<_, i64>(0),
        )?)
        .unwrap_or(0);
    } else if has_generations {
        let mut statement = conn.prepare("SELECT idx, data FROM gen_metadata ORDER BY idx")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let index: i64 = row.get(0)?;
            let data: Option<Vec<u8>> = row.get(1)?;
            let Some(data) = data else {
                unparsed += 1;
                continue;
            };
            let (generator, step_index) = match generator(&data) {
                Ok(Some(generator)) => {
                    match generator
                        .step_indices
                        .first()
                        .copied()
                        .and_then(|value| i64::try_from(value).ok())
                    {
                        Some(index) => (generator, index),
                        None => {
                            unparsed += 1;
                            continue;
                        }
                    }
                }
                _ => {
                    unparsed += 1;
                    continue;
                }
            };
            if !seen_steps.insert(step_index) {
                // The same generation step must never be counted twice.
                unparsed += 1;
                continue;
            }
            let step = step_meta.get(&step_index).copied().unwrap_or_default();
            let raw = RawTokenCounts {
                input: Some(generator.usage.input),
                output: Some(generator.usage.output),
                reasoning: Some(generator.usage.reasoning),
                cache_read: Some(generator.usage.cache_read),
                cache_write: Some(generator.usage.cache_write),
                client_total: None,
            };
            let record = antigravity::request(
                session_id,
                RequestMeta {
                    key: format!("gen:{step_index}"),
                    model: generator.model,
                    agent: None,
                    created_ms: step.created_ms,
                    completed_ms: step.completed_ms,
                    sidechain: false,
                    source_ref: format!("step_index={step_index};gen_index={index}"),
                },
                &raw,
            );
            messages.push(record);
            counts.push(raw);
        }
    }

    let partial = unparsed > 0;
    let start_ms = trajectory.created_ms.or_else(|| {
        messages
            .iter()
            .filter_map(|message| message.created_at_ms)
            .min()
    });
    let session = antigravity::session(
        SessionMeta {
            id: session_id.to_string(),
            parent: trajectory.parent,
            project: trajectory.workspace,
            start_ms,
            end_ms: None,
        },
        &messages,
        &counts,
        partial,
    );
    Ok(Snapshot {
        session: SessionImport {
            session,
            messages,
            source_path: path.to_string(),
            message_source_paths: BTreeMap::new(),
        },
        unparsed,
    })
}
