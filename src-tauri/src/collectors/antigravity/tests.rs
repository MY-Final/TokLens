use super::*;
use crate::{
    collectors::{
        SyncOptions,
        test_support::{TempDir, assert_private},
    },
    usage::{
        client::Client,
        store::{TotalsFilter, UsageStore},
    },
};
use rusqlite::{Connection, params};
use std::path::{Path, PathBuf};

fn varint(mut value: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            bytes.push(byte);
            return bytes;
        }
        bytes.push(byte | 0x80);
    }
}

fn key(number: u32, wire: u8) -> Vec<u8> {
    varint(u64::from(number) << 3 | u64::from(wire))
}

fn int(number: u32, value: u64) -> Vec<u8> {
    let mut bytes = key(number, 0);
    bytes.extend(varint(value));
    bytes
}

fn message(number: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = key(number, 2);
    bytes.extend(varint(payload.len() as u64));
    bytes.extend_from_slice(payload);
    bytes
}

fn text(number: u32, value: &str) -> Vec<u8> {
    message(number, value.as_bytes())
}

fn packed(number: u32, values: &[u64]) -> Vec<u8> {
    let payload: Vec<u8> = values.iter().flat_map(|value| varint(*value)).collect();
    message(number, &payload)
}

fn joined(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.iter().flatten().copied().collect()
}

fn timestamp(seconds: i64) -> Vec<u8> {
    int(1, seconds as u64)
}

#[derive(Default, Clone, Copy)]
struct Tokens {
    input: u64,
    output: u64,
    thinking: u64,
    response: u64,
    cache_read: u64,
    cache_write: u64,
}

fn usage(tokens: Tokens) -> Vec<u8> {
    joined(&[
        int(2, tokens.input),
        int(3, tokens.output),
        int(5, tokens.cache_read),
        int(9, tokens.thinking),
        int(10, tokens.response),
        // Proto3 omits zeros; the encoder mirrors that so absent becomes known 0.
        if tokens.cache_write == 0 {
            Vec::new()
        } else {
            int(4, tokens.cache_write)
        },
    ])
}

fn generation(tokens: Tokens, model: &str, steps: &[u64]) -> Vec<u8> {
    let chat = joined(&[
        text(1, "PRIVATE_SENTINEL"),
        message(4, &usage(tokens)),
        text(19, model),
    ]);
    joined(&[message(1, &chat), packed(2, steps)])
}

fn step(created: i64, finished: i64) -> Vec<u8> {
    joined(&[
        message(1, &timestamp(created)),
        message(7, &timestamp(finished)),
    ])
}

fn trajectory(created: i64, workspace: &str) -> Vec<u8> {
    joined(&[message(2, &timestamp(created)), text(7, workspace)])
}

fn fixture(dir: &TempDir) -> (PathBuf, Connection) {
    let path = dir.0.join("antigravity/conversations/conversation-a.db");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("synthetic root");
    let conn = Connection::open(&path).expect("synthetic SQLite");
    conn.execute_batch("PRAGMA journal_mode=WAL;")
        .expect("WAL mode");
    conn.execute_batch(include_str!(
        "../../../tests/fixtures/antigravity/schema.sql"
    ))
    .expect("synthetic schema");
    conn.execute(
        "INSERT INTO trajectory_metadata_blob(id,data) VALUES('main',?1)",
        [trajectory(1_791_840_000, "file:///d%3A/workspace/demo")],
    )
    .expect("trajectory");
    (path, conn)
}

fn add_step(conn: &Connection, index: i64, created: i64, finished: i64) {
    conn.execute(
        "INSERT INTO steps(idx,step_type,status,metadata,step_payload) VALUES(?1,15,3,?2,?3)",
        params![index, step(created, finished), b"PRIVATE_SENTINEL"],
    )
    .expect("synthetic step");
}

fn add_generation(conn: &Connection, index: i64, data: Vec<u8>) {
    let size = data.len() as i64;
    conn.execute(
        "INSERT INTO gen_metadata(idx,data,size) VALUES(?1,?2,?3)",
        params![index, data, size],
    )
    .expect("synthetic generation");
}

fn total(store: &UsageStore) -> i64 {
    store
        .totals(&TotalsFilter::default())
        .expect("totals")
        .total_tokens
}

fn session_row(store: &UsageStore) -> (Option<i64>, Option<String>, Option<String>, Option<i64>) {
    store
        .connection_for_tests()
        .query_row(
            "SELECT total_tokens, model, project_path, started_at_ms FROM sessions WHERE client='antigravity'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("session row")
}

#[test]
fn reads_both_roots_once_and_keeps_gen_metadata_as_the_single_usage_copy() {
    let dir = TempDir::new();
    let (_path, writer) = fixture(&dir);
    add_step(&writer, 2, 1_791_849_600, 1_791_849_602);
    add_step(&writer, 5, 1_791_849_700, 1_791_849_701);
    add_generation(
        &writer,
        0,
        generation(
            Tokens {
                input: 15_343,
                output: 294,
                thinking: 201,
                response: 93,
                cache_read: 35_157,
                cache_write: 0,
            },
            "gemini-4-hydrogen",
            &[2, 3],
        ),
    );
    add_generation(
        &writer,
        1,
        generation(
            Tokens {
                input: 1_000,
                output: 50,
                thinking: 0,
                response: 50,
                cache_read: 4_000,
                cache_write: 0,
            },
            "gemini-4-neon",
            &[5, 6],
        ),
    );

    let store = UsageStore::open_in_memory().expect("store");
    let collector = AntigravityCollector::new(&dir.0);
    let report = collector
        .sync(&store, &SyncOptions::default())
        .expect("sync");
    assert_eq!(report.files_seen, 1);
    assert_eq!(report.files_parsed, 1);
    assert_eq!(report.sessions_imported, 1);
    assert_eq!(report.unparsed_lines, 0);
    assert_eq!(report.files_failed, 0);
    assert_eq!(store.message_count().expect("messages"), 2);
    // input + (output - thinking) + thinking + cache_read, never gen + steps twice.
    assert_eq!(total(&store), 55_844);
    let (session_total, model, project, started) = session_row(&store);
    assert_eq!(session_total, Some(55_844));
    assert_eq!(model.as_deref(), Some("gemini-4-neon"));
    assert_eq!(project.as_deref(), Some("d:/workspace/demo"));
    assert_eq!(started, Some(1_791_840_000_000));

    let db = store.connection_for_tests();
    let (output, reasoning, cache_read, unknown, created, completed): (
        i64,
        i64,
        i64,
        Option<String>,
        i64,
        i64,
    ) = db
        .query_row(
            "SELECT output_tokens,reasoning_tokens,cache_read_tokens,unknown_relations,created_at_ms,completed_at_ms FROM messages WHERE dedup_key='gen:2'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
        )
        .expect("first request");
    assert_eq!((output, reasoning, cache_read), (93, 201, 35_157));
    assert_eq!(
        unknown, None,
        "known zero cache write has no unknown relation"
    );
    assert_eq!(created, 1_791_849_600_000);
    assert_eq!(completed, 1_791_849_602_000);
    assert_private(&store);

    collector
        .sync(&store, &SyncOptions::default())
        .expect("idempotent");
    assert_eq!(store.message_count().expect("repeat"), 2);
    assert_eq!(total(&store), 55_844);

    writer
        .execute("DELETE FROM gen_metadata WHERE idx=1", [])
        .expect("synthetic delete");
    collector
        .sync(&store, &SyncOptions::default())
        .expect("snapshot prune");
    assert_eq!(store.message_count().expect("prune"), 1);
    assert_eq!(total(&store), 50_794);
}

#[test]
fn committed_wal_rows_are_read_without_touching_the_source() {
    let dir = TempDir::new();
    let (path, writer) = fixture(&dir);
    add_step(&writer, 2, 1_791_849_600, 1_791_849_602);
    add_generation(
        &writer,
        0,
        generation(
            Tokens {
                input: 10,
                output: 5,
                thinking: 1,
                response: 4,
                cache_read: 0,
                cache_write: 0,
            },
            "gemini-4-hydrogen",
            &[2],
        ),
    );
    let store = UsageStore::open_in_memory().expect("store");
    let collector = AntigravityCollector::new(&dir.0);
    collector
        .sync(&store, &SyncOptions::default())
        .expect("first sync");
    let before = std::fs::read(&path).expect("source");
    add_step(&writer, 5, 1_791_849_700, 1_791_849_701);
    add_generation(
        &writer,
        1,
        generation(
            Tokens {
                input: 20,
                output: 10,
                thinking: 2,
                response: 8,
                cache_read: 100,
                cache_write: 0,
            },
            "gemini-4-hydrogen",
            &[5],
        ),
    );
    collector
        .sync(&store, &SyncOptions::default())
        .expect("WAL sync");
    assert_eq!(std::fs::read(&path).expect("source unchanged"), before);
    assert_eq!(store.message_count().expect("messages"), 2);
    assert_eq!(total(&store), 15 + 130);
}

#[test]
fn malformed_or_unkeyed_generations_make_the_session_total_unknown() {
    let dir = TempDir::new();
    let (_path, writer) = fixture(&dir);
    add_step(&writer, 2, 1_791_849_600, 1_791_849_602);
    add_generation(
        &writer,
        0,
        generation(
            Tokens {
                input: 10,
                output: 5,
                thinking: 0,
                response: 5,
                cache_read: 0,
                cache_write: 0,
            },
            "gemini-4-hydrogen",
            &[2],
        ),
    );
    // Valid usage but no step index: its timestamp and request key are unknown.
    add_generation(
        &writer,
        1,
        generation(
            Tokens {
                input: 7,
                output: 3,
                thinking: 0,
                response: 3,
                cache_read: 0,
                cache_write: 0,
            },
            "gemini-4-neon",
            &[],
        ),
    );
    add_generation(&writer, 2, vec![0xff, 0xff, 0xff]);

    let store = UsageStore::open_in_memory().expect("store");
    let report = AntigravityCollector::new(&dir.0)
        .sync(&store, &SyncOptions::default())
        .expect("sync");
    assert_eq!(report.unparsed_lines, 2);
    assert_eq!(report.sessions_imported, 1);
    assert_eq!(store.message_count().expect("known request only"), 1);
    let (session_total, _, _, _) = session_row(&store);
    assert_eq!(session_total, None);
    let coverage: String = store
        .connection_for_tests()
        .query_row(
            "SELECT message_coverage FROM sessions WHERE client='antigravity'",
            [],
            |row| row.get(0),
        )
        .expect("coverage");
    assert_eq!(coverage, "partial");
    let unparsed: i64 = store
        .connection_for_tests()
        .query_row(
            "SELECT unparsed_records FROM source_files WHERE client='antigravity'",
            [],
            |row| row.get(0),
        )
        .expect("source unparsed");
    assert_eq!(unparsed, 2);
}

#[test]
fn positive_cache_write_is_flagged_and_excluded_from_total() {
    let dir = TempDir::new();
    let (_path, writer) = fixture(&dir);
    add_step(&writer, 2, 1_791_849_600, 1_791_849_602);
    add_generation(
        &writer,
        0,
        generation(
            Tokens {
                input: 100,
                output: 20,
                thinking: 5,
                response: 15,
                cache_read: 900,
                cache_write: 7,
            },
            "gemini-4-hydrogen",
            &[2],
        ),
    );
    let store = UsageStore::open_in_memory().expect("store");
    AntigravityCollector::new(&dir.0)
        .sync(&store, &SyncOptions::default())
        .expect("sync");
    let (total, cache_write, unknown): (i64, i64, String) = store
        .connection_for_tests()
        .query_row(
            "SELECT total_tokens,cache_write_tokens,unknown_relations FROM messages WHERE client='antigravity'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("message");
    assert_eq!(cache_write, 7);
    assert_eq!(total, 1_020, "input + output + cache_read");
    assert!(unknown.contains("cache_write.relation_to_input"));
}

#[test]
fn missing_roots_keep_history_while_empty_conversation_roots_prune_it() {
    let dir = TempDir::new();
    let store = UsageStore::open_in_memory().expect("store");
    let report = AntigravityCollector::new(&dir.0)
        .sync(&store, &SyncOptions::default())
        .expect("missing");
    assert!(report.root_missing);
    assert_eq!(report.files_seen, 0);

    let path = dir.0.join("antigravity/conversations/empty.db");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("root");
    Connection::open(&path)
        .expect("empty database")
        .execute_batch("CREATE TABLE steps(idx integer PRIMARY KEY);")
        .expect("minimal schema");
    let report = AntigravityCollector::new(&dir.0)
        .sync(&store, &SyncOptions::default())
        .expect("empty session");
    assert!(!report.root_missing);
    assert_eq!(report.files_seen, 1);
    assert_eq!(report.sessions_imported, 1, "{report:?}");
    assert_eq!(store.message_count().expect("no invented requests"), 0);
    let (session_total, model, project, started) = session_row(&store);
    assert_eq!(
        (session_total, model, project, started),
        (None, None, None, None)
    );

    std::fs::remove_file(&path).expect("synthetic deletion");
    let report = AntigravityCollector::new(&dir.0)
        .sync(&store, &SyncOptions::default())
        .expect("empty root");
    assert!(!report.root_missing, "the conversation root still exists");
    assert_eq!(report.files_seen, 0);
    assert_eq!(report.messages_pruned, 0);
    let sessions: i64 = store
        .connection_for_tests()
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE client='antigravity'",
            [],
            |row| row.get(0),
        )
        .expect("session count");
    assert_eq!(sessions, 0, "deleted conversations must not linger");
}

#[test]
fn database_paths_are_scoped_to_the_session_conversation_id() {
    let dir = TempDir::new();
    let (path, writer) = fixture(&dir);
    add_step(&writer, 2, 1_791_849_600, 1_791_849_602);
    add_generation(
        &writer,
        0,
        generation(
            Tokens {
                input: 1,
                output: 1,
                thinking: 0,
                response: 1,
                cache_read: 0,
                cache_write: 0,
            },
            "gemini-4-hydrogen",
            &[2],
        ),
    );
    let store = UsageStore::open_in_memory().expect("store");
    AntigravityCollector::new(&dir.0)
        .sync(&store, &SyncOptions::default())
        .expect("sync");
    let stored: String = store
        .connection_for_tests()
        .query_row(
            "SELECT path FROM source_files WHERE client='antigravity'",
            [],
            |row| row.get(0),
        )
        .expect("source path");
    assert_eq!(Path::new(&stored), path);
    let session: String = store
        .connection_for_tests()
        .query_row(
            "SELECT client_session_id FROM sessions WHERE client='antigravity'",
            [],
            |row| row.get(0),
        )
        .expect("session id");
    assert_eq!(session, "conversation-a");
    assert!(Path::new(&stored).ends_with("conversation-a.db"));
    assert_eq!(Client::parse("antigravity"), Some(Client::Antigravity));
}
