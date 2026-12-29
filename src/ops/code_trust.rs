//! Mark a workspace's code untrusted, or allow it (see [`crate::code_trust`]).

use std::future::Future;
use std::path::Path;

use async_trait::async_trait;
use tokio::sync::Mutex;

use super::{OpsError, OpsHooks, WorkspaceChangeKind};
use crate::code_trust::{clear_marker, write_marker};
use crate::db::Database;
use crate::git;
use crate::model::CodeTrust;

fn worktree_of(db: &Database, workspace_id: &str) -> Result<Option<String>, OpsError> {
    db.workspace_code_trust(workspace_id)?
        .map(|(_, worktree)| worktree)
        .ok_or_else(|| OpsError::NotFound("Workspace not found".into()))
}

/// One change at a time: [`allow`] must not read the old head, let
/// [`replace_with_untrusted`] move the worktree, and then open the gate.
static CHANGING: Mutex<()> = Mutex::const_new(());

/// Stops what runs in a workspace. The caller owns the processes.
// `async_trait` puts a bare `#[must_use]` on the generated method.
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait StopSessions: Send + Sync {
    /// Stop every agent and terminal of the workspace. `Err` when one may
    /// still be running.
    async fn stop_sessions(&self, workspace_id: &str) -> Result<(), String>;
}

/// Replace a workspace's files with code from someone else, for example a new
/// head of a fork's pull request. `replace` checks the new files out.
///
/// Agents and terminals that already run keep the config they loaded and the
/// git settings they got, so they are stopped first. When any step fails the
/// workspace stays untrusted, and `replace` runs only after the others.
pub async fn replace_with_untrusted<T>(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    sessions: &dyn StopSessions,
    workspace_id: &str,
    replace: impl Future<Output = Result<T, OpsError>> + Send,
) -> Result<T, OpsError> {
    let _changing = CHANGING.lock().await;
    let stop = || async {
        sessions
            .stop_sessions(workspace_id)
            .await
            .map_err(|e| OpsError::Other(format!("Could not stop this workspace's sessions: {e}")))
    };
    let stopped = stop().await;
    mark_untrusted(db, hooks, workspace_id)?;
    stopped?;
    // Whatever started between the stop and the mark.
    stop().await?;
    replace.await
}

/// Close the gate. Returns whether the flag changed.
fn mark_untrusted(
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

/// The commit a workspace is on, for the user to compare with what they read.
/// Pass it back to [`allow`].
pub async fn head(db: &mut Database, workspace_id: &str) -> Result<String, OpsError> {
    let worktree = worktree_of(db, workspace_id)?
        .ok_or_else(|| OpsError::Validation("This workspace has no worktree".into()))?;
    Ok(git::head_commit(&worktree).await?)
}

/// "Allow for this workspace": open the gate for the code at `seen_head`, the
/// commit the user was shown. Refused when the workspace is on another commit
/// by now. Only call this for an explicit user action. Returns whether the
/// flag changed.
pub async fn allow(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    workspace_id: &str,
    seen_head: &str,
) -> Result<bool, OpsError> {
    let _changing = CHANGING.lock().await;
    let head = head(db, workspace_id).await?;
    if head != seen_head {
        return Err(OpsError::Validation(format!(
            "The code changed since you were shown it: the workspace is now at {}. Read the new \
             changes, then allow again.",
            head.get(..7).unwrap_or(&head)
        )));
    }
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
