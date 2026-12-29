//! The trust of a workspace, as the bots need it.

use std::path::Path;

use super::WorkspaceTrust;
use crate::code_trust;
use crate::db::Database;

/// Whether the owner lets the code of `workspace_id` run. Trusted only when
/// the database and the marker at the worktree both say so. A missing row, a
/// missing worktree and a failed read are [`WorkspaceTrust::Unknown`].
///
/// Never kept: read it each time something depends on it.
pub fn of_workspace(db: &Database, workspace_id: &str) -> WorkspaceTrust {
    let worktree = match db.workspace_code_trust(workspace_id) {
        Ok(Some((_, Some(worktree)))) => worktree,
        _ => return WorkspaceTrust::Unknown,
    };
    let worktree = Path::new(&worktree);
    if code_trust::for_workspace(db, workspace_id).is_untrusted() {
        return WorkspaceTrust::Untrusted;
    }
    // `trust_at` finds no marker where there is no git directory to hold one.
    if !matches!(worktree.join(".git").try_exists(), Ok(true)) {
        return WorkspaceTrust::Unknown;
    }
    if code_trust::trust_at(worktree).is_untrusted() {
        return WorkspaceTrust::Untrusted;
    }
    WorkspaceTrust::Trusted
}
