//! Installed Antigravity layout: one SQLite database per conversation.
//!
//! The IDE and CLI share the same schema under distinct roots. `implicit/` and
//! `conversation_summaries.db` are deliberately outside the scan.

use crate::collectors::files::home_dir;
use std::path::{Path, PathBuf};

pub(super) fn default_root() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".gemini"))
}

pub(super) fn conversation_roots(root: &Path) -> Vec<PathBuf> {
    ["antigravity", "antigravity-cli"]
        .into_iter()
        .map(|name| root.join(name).join("conversations"))
        .collect()
}

/// Conversation databases only; `-wal` / `-shm` companions are handled as part
/// of the in-memory snapshot and never registered as separate sources.
pub(super) fn is_database(path: &Path) -> bool {
    path.is_file() && path.extension().is_some_and(|extension| extension == "db")
}
