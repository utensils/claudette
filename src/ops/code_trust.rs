//! Mark a workspace's code untrusted, or allow it (see [`crate::code_trust`]).

use std::future::Future;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use tokio::sync::Mutex;

use super::{OpsError, OpsHooks, WorkspaceChangeKind};
use crate::code_trust::in_use::{InUse, Replacing, in_use, replacing};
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
/// git settings they got, so they are stopped first. What this process can't
/// stop, such as another window's agent, keeps the files as they are
/// ([`crate::code_trust::in_use`]). When any step fails the workspace stays
/// untrusted, and `replace` runs only after the others.
pub async fn replace_with_untrusted<T>(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    sessions: &dyn StopSessions,
    workspace_id: &str,
    replace: impl Future<Output = Result<T, OpsError>> + Send,
) -> Result<T, OpsError> {
    let (done, _) = replace_and_hold(db, hooks, sessions, workspace_id, replace).await?;
    Ok(done)
}

/// [`replace_with_untrusted`], and nothing uses or replaces the files until the
/// second value is dropped.
pub(super) async fn replace_and_hold<T>(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    sessions: &dyn StopSessions,
    workspace_id: &str,
    replace: impl Future<Output = Result<T, OpsError>> + Send,
) -> Result<(T, Option<Replacing>), OpsError> {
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
    let alone = match db.path().zip(worktree_of(db, workspace_id)?) {
        Some((path, worktree)) => Some(
            replacing(&path, Path::new(&worktree))
                .await
                .map_err(OpsError::Other)?,
        ),
        None => None,
    };
    // Another process may have allowed the old code in the meantime. None can
    // from here on.
    mark_untrusted(db, hooks, workspace_id)?;
    Ok((replace.await?, alone))
}

/// Keep the worktree's files from being replaced by another process.
pub(super) async fn hold(
    // `&mut` keeps the future `Send`.
    db: &mut Database,
    workspace_id: &str,
) -> Result<Option<InUse>, OpsError> {
    let place = db.path().zip(worktree_of(db, workspace_id)?);
    hold_at(place).await
}

async fn hold_at(place: Option<(PathBuf, String)>) -> Result<Option<InUse>, OpsError> {
    let Some((path, worktree)) = place else {
        return Ok(None);
    };
    let held = in_use(&path, Path::new(&worktree)).await;
    held.map(Some).map_err(OpsError::Other)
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

fn allowed_at_key(workspace_id: &str) -> String {
    format!("code_allowed_at:{workspace_id}")
}

/// Record that a new review workspace holds the repository's own code, for
/// which no permission is needed.
pub(super) fn needs_no_permission(db: &Database, workspace_id: &str) -> Result<(), OpsError> {
    Ok(db.set_app_setting(&allowed_at_key(workspace_id), "")?)
}

/// Whether files saved at `saved_at` (a checkpoint's `created_at`) are older
/// than the user's permission for this workspace's code, which then says
/// nothing about them.
pub(crate) fn predates_permission(
    db: &Database,
    workspace_id: &str,
    saved_at: &str,
) -> rusqlite::Result<bool> {
    match db.get_app_setting(&allowed_at_key(workspace_id))? {
        // Whole seconds, so the same one counts as older.
        Some(allowed_at) => Ok(saved_at <= allowed_at.as_str()),
        // Made by a version that kept no record. Only a review workspace can
        // hold a fork's code.
        None => Ok(db.review_link_row(workspace_id)?.is_some()),
    }
}

/// For a copy of a workspace with its checkpoints: they are from before the
/// permission as far as anyone can tell, since their copies are new.
pub(crate) fn copy_permission(db: &Database, from: &str, to: &str) -> rusqlite::Result<()> {
    match db.get_app_setting(&allowed_at_key(from))? {
        Some(allowed_at) if !allowed_at.is_empty() => {
            db.set_app_setting(&allowed_at_key(to), &db.now()?)
        }
        _ => Ok(()),
    }
}

/// Bring back files saved at `saved_at`. A fork's files from before the user
/// allowed its code are not what they allowed, so with them the workspace is
/// untrusted again.
pub async fn restore_saved<T>(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    sessions: &dyn StopSessions,
    workspace_id: &str,
    saved_at: &str,
    restore: impl Future<Output = Result<T, OpsError>> + Send,
) -> Result<T, OpsError> {
    if predates_permission(db, workspace_id, saved_at)? {
        return replace_with_untrusted(db, hooks, sessions, workspace_id, restore).await;
    }
    let restored = restore.await?;
    // Allowed in the meantime, for the code that was there before.
    if predates_permission(db, workspace_id, saved_at)? {
        mark_untrusted(db, hooks, workspace_id)?;
    }
    Ok(restored)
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
    let worktree = worktree_of(db, workspace_id)?;
    // Not while another process replaces the files.
    let _in_use = hold_at(db.path().zip(worktree.clone())).await?;
    let head = head(db, workspace_id).await?;
    if head != seen_head {
        return Err(OpsError::Validation(format!(
            "The code changed since you were shown it: the workspace is now at {}. Read the new \
             changes, then allow again.",
            head.get(..7).unwrap_or(&head)
        )));
    }
    db.set_app_setting(&allowed_at_key(workspace_id), &db.now()?)?;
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
