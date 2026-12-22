//! Mark a workspace's code untrusted, or allow it (see [`crate::code_trust`]).

use std::path::Path;

use super::{OpsError, OpsHooks, WorkspaceChangeKind};
use crate::code_trust::{clear_marker, write_marker};
use crate::db::Database;
use crate::model::CodeTrust;

fn worktree_of(db: &Database, workspace_id: &str) -> Result<Option<String>, OpsError> {
    db.workspace_code_trust(workspace_id)?
        .map(|(_, worktree)| worktree)
        .ok_or_else(|| OpsError::NotFound("Workspace not found".into()))
}

/// Close the gate on an existing workspace, for example before a review
/// workspace moves to a new head commit. Returns whether the flag changed.
///
/// Call it before the new files are checked out, and stop the workspace's
/// running agents yourself: a process that already started keeps the config
/// it loaded.
pub fn mark_untrusted(
    db: &Database,
    hooks: &dyn OpsHooks,
    workspace_id: &str,
) -> Result<bool, OpsError> {
    let worktree = worktree_of(db, workspace_id)?;
    // The row first: if the marker then fails, the gate is still closed for
    // everything that reads the database, and the caller sees the error.
    let changed = db.set_workspace_code_trust(workspace_id, CodeTrust::Untrusted)?;
    if changed {
        hooks.workspace_changed(workspace_id, WorkspaceChangeKind::CodeTrustChanged);
    }
    if let Some(worktree) = worktree.as_deref().map(Path::new).filter(|p| p.exists()) {
        write_marker(worktree).map_err(|e| OpsError::Other(e.to_string()))?;
    }
    Ok(changed)
}

/// "Allow for this workspace": open the gate. Only call this for an explicit
/// user action. Returns whether the flag changed.
pub fn allow(db: &Database, hooks: &dyn OpsHooks, workspace_id: &str) -> Result<bool, OpsError> {
    let worktree = worktree_of(db, workspace_id)?;
    let changed = db.set_workspace_code_trust(workspace_id, CodeTrust::Trusted)?;
    if let Some(worktree) = worktree.as_deref()
        && let Err(e) = clear_marker(Path::new(worktree))
    {
        // Half open would leave the UI saying "allowed" with the gates shut.
        db.set_workspace_code_trust(workspace_id, CodeTrust::Untrusted)?;
        return Err(OpsError::Other(format!("Could not allow this code: {e}")));
    }
    if changed {
        hooks.workspace_changed(workspace_id, WorkspaceChangeKind::CodeTrustChanged);
    }
    Ok(changed)
}
