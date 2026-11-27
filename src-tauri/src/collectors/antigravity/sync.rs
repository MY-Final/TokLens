//! Each conversation database is an independent source-file snapshot.
//!
//! The scan is always complete: databases are small and WAL changes do not
//! reliably move the main-file mtime, so a stale "unchanged" skip could miss
//! usage. A failed database keeps its previous session through `merge`.

use super::{PARSER_VERSION, discovery, parser};
use crate::{
    collectors::{SyncError, SyncOptions, SyncReport, sqlite_snapshot},
    usage::{
        client::Client,
        store::{SourceFile, SourceFileKind, UsageStore},
        time::now_ms,
    },
};
use std::path::PathBuf;

pub struct AntigravityCollector {
    root: PathBuf,
}

impl AntigravityCollector {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub fn default_root() -> Option<PathBuf> {
        discovery::default_root()
    }
    /// Readable scan locations for the data-source page (IDE and CLI roots).
    pub fn source_paths(root: &std::path::Path) -> Vec<PathBuf> {
        discovery::conversation_roots(root)
    }

    fn databases(&self, report: &mut SyncReport) -> Result<Vec<PathBuf>, SyncError> {
        let mut databases = Vec::new();
        let mut found_root = false;
        for directory in discovery::conversation_roots(&self.root) {
            if !directory.try_exists()? {
                continue;
            }
            found_root = true;
            let entries = match std::fs::read_dir(&directory) {
                Ok(entries) => entries,
                Err(_) => {
                    report.directories_failed += 1;
                    continue;
                }
            };
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) => {
                        report.directories_failed += 1;
                        continue;
                    }
                };
                let kind = entry.file_type()?;
                // Never follow links out of the client's own directory.
                if kind.is_symlink() || !kind.is_file() {
                    continue;
                }
                if discovery::is_database(&entry.path()) {
                    databases.push(entry.path());
                }
            }
        }
        report.root_missing = !found_root;
        databases.sort();
        report.files_seen = databases.len();
        Ok(databases)
    }

    pub fn sync(
        &self,
        store: &UsageStore,
        _options: &SyncOptions,
    ) -> Result<SyncReport, SyncError> {
        let mut report = SyncReport::default();
        let databases = self.databases(&mut report)?;
        let mut files = Vec::new();
        let mut sessions = Vec::new();
        for database in databases {
            let observed = match sqlite_snapshot::signature(&database) {
                Ok(signature) => signature,
                Err(_) => {
                    report.files_failed += 1;
                    continue;
                }
            };
            let name = database
                .file_stem()
                .map(|name| name.to_string_lossy().to_string())
                .filter(|name| !name.is_empty());
            let Some(name) = name else {
                report.files_without_identity += 1;
                continue;
            };
            let path = database.to_string_lossy().to_string();
            let parsed = (|| -> Result<_, SyncError> {
                let conn = sqlite_snapshot::open(&database)?;
                let snapshot = parser::snapshot(&conn, &name, &path)?;
                if sqlite_snapshot::signature(&database)? != observed {
                    return Err(SyncError::ChangedDuringScan);
                }
                Ok(snapshot)
            })();
            let snapshot = match parsed {
                Ok(snapshot) => snapshot,
                Err(SyncError::ChangedDuringScan) => return Err(SyncError::ChangedDuringScan),
                Err(_) => {
                    report.files_failed += 1;
                    continue;
                }
            };
            report.files_parsed += 1;
            report.unparsed_lines += snapshot.unparsed;
            sessions.push(snapshot.session);
            files.push(SourceFile {
                client: Client::Antigravity,
                path,
                kind: SourceFileKind::Sqlite,
                size_bytes: Some(observed.0.0),
                mtime_ms: Some(observed.0.1),
                content_offset: 0,
                parser_version: PARSER_VERSION,
                last_scan_ms: Some(now_ms()),
                unparsed_records: snapshot.unparsed as i64,
            });
        }
        report.sessions_imported = sessions.len();
        if report.files_seen == 0 {
            // An existing but empty conversation root means all sessions were
            // deleted; clear their history. A missing root keeps history.
            if !report.root_missing && report.directories_failed == 0 {
                let imported = store.replace_client_snapshot(Client::Antigravity, &[], &[])?;
                report.messages_pruned = imported.messages_pruned;
            }
            return Ok(report);
        }
        if sessions.is_empty() {
            // Every discovered database failed; keep the previous snapshot.
            return Ok(report);
        }
        let imported = if report.files_failed == 0 {
            store.replace_client_snapshot(Client::Antigravity, &files, &sessions)?
        } else {
            // Unreadable databases are not part of `files`; keep their history.
            store.merge_client_snapshot(Client::Antigravity, &files, &sessions)?
        };
        report.messages_inserted = imported.messages_inserted;
        report.messages_pruned = imported.messages_pruned;
        Ok(report)
    }
}
