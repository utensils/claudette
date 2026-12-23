use std::path::{Path, PathBuf};

use crate::db::Database;
use crate::model::{CodeTrust, Workspace};

/// The worktree a process that starts in `dir` runs in, and its stored trust,
/// whichever workspace the caller named. `dir` itself when it is in none.
pub fn entered(db: &Database, dir: &Path) -> (PathBuf, CodeTrust) {
    match entered_workspace(db, dir) {
        Ok(Some(ws)) => (real(worktree_of(&ws).unwrap_or(dir)), ws.code_trust),
        Ok(None) => (dir.to_path_buf(), CodeTrust::Trusted),
        Err(_) => (dir.to_path_buf(), CodeTrust::Untrusted),
    }
}

/// The workspace whose worktree `dir` is in.
pub fn entered_workspace(db: &Database, dir: &Path) -> rusqlite::Result<Option<Workspace>> {
    let inside = real(dir);
    Ok(db
        .list_workspaces()?
        .into_iter()
        .filter_map(|ws| Some((real(worktree_of(&ws)?), ws)))
        .filter(|(worktree, _)| inside.starts_with(worktree))
        .max_by_key(|(worktree, _)| worktree.components().count())
        .map(|(_, ws)| ws))
}

fn worktree_of(ws: &Workspace) -> Option<&Path> {
    ws.worktree_path.as_deref().map(Path::new)
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}
