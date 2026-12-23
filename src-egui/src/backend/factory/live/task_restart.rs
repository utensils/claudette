//! Starting a task over, as the app runs it (D45): the lead's
//! `task_restart` tool and `claudette factory task restart`.
//!
//! The decision and every write are `claudette::factory::task_restart`
//! (one transaction). This module adds what needs the app:
//! - the old workspace's restore lock, held from the look at the task's
//!   workspace until the old workspace is archived, so a run that is
//!   restoring or planning on that workspace finishes first (and the
//!   restart is then refused for its unsettled run) or starts after and
//!   finds the task without a workspace;
//! - archiving an old workspace that is still active, the way the owner
//!   archives one (agents stopped, branch and row kept). The restart is
//!   committed by then: an archive that fails is recorded on the task and
//!   reported, and the restart stands.
//!
//! No git command runs here and nothing is deleted.

use serde::Serialize;

use claudette::db::Database;
use claudette::factory::FactoryError;
use claudette::factory::task_restart::{self as core, RestartBy, TaskRestart};

use super::host::Host;
use super::manage::{CmdResult, FactoryHost as ManageHost};

/// What became of the workspace the task was detached from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OldWorkspace {
    /// The task had none (its row was deleted earlier).
    None,
    /// It was archived already and was left exactly as it was.
    KeptArchived,
    /// It was active and is archived now; its branch is kept.
    Archived,
    /// It was active and could not be archived; it stays active.
    ArchiveFailed,
    /// It was active and something else took it up meanwhile (a task or an
    /// unsettled run); it was left alone.
    InUse,
}

/// A restart and what happened to the old workspace.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct RestartedTask {
    #[serde(flatten)]
    pub restart: TaskRestart,
    pub old_workspace: OldWorkspace,
    /// Why the archive failed, with [`OldWorkspace::ArchiveFailed`].
    pub archive_error: Option<String>,
}

fn open<M: ManageHost>(mh: &M) -> CmdResult<Database> {
    Database::open(mh.db_path()).map_err(|e| FactoryError::from(e).into())
}

/// Start `task_id` of `factory_id` over. See the module docs.
pub(crate) async fn restart_task_with<M: ManageHost>(
    mh: &M,
    oh: &Host,
    factory_id: &str,
    task_id: &str,
    reason: &str,
    by: RestartBy,
) -> CmdResult<RestartedTask> {
    core::clean_reason(reason)?;
    let attached = core::attached_workspace(&open(mh)?, factory_id, task_id)?;
    // Held to the end: see the module docs.
    let _restoring = match attached.as_deref() {
        Some(id) => Some(oh.runtime().restore_lock(id).lock_owned().await),
        None => None,
    };
    let restart = core::restart_task(
        &open(mh)?,
        factory_id,
        task_id,
        reason,
        by,
        attached.as_deref(),
    )?;
    // Committed. Nothing below undoes it.
    let (old_workspace, archive_error) = match &restart.workspace {
        None => (OldWorkspace::None, None),
        Some(ws) if ws.archived => (OldWorkspace::KeptArchived, None),
        Some(ws) => archive_old(mh, &restart, &ws.id).await,
    };
    mh.factory_updated(factory_id);
    Ok(RestartedTask {
        restart,
        old_workspace,
        archive_error,
    })
}

/// Archive the old, still active workspace. Never an error: the restart
/// stands whatever happens here.
async fn archive_old<M: ManageHost>(
    mh: &M,
    restart: &TaskRestart,
    workspace_id: &str,
) -> (OldWorkspace, Option<String>) {
    let released = open(mh)
        .map_err(|e| e.message)
        .and_then(|db| core::workspace_released(&db, workspace_id).map_err(|e| e.to_string()));
    let failed = match released {
        Ok(false) => {
            tracing::warn!(
                target: "claudette::factory",
                task_id = %restart.task.id,
                workspace_id,
                "task started over; its old workspace is in use again and was not archived"
            );
            return (OldWorkspace::InUse, None);
        }
        Ok(true) => match mh.archive_workspace(workspace_id).await {
            Ok(()) => return (OldWorkspace::Archived, None),
            Err(e) => e,
        },
        Err(e) => e,
    };
    tracing::warn!(
        target: "claudette::factory",
        task_id = %restart.task.id,
        workspace_id,
        error = %failed,
        "task started over, but its old workspace could not be archived"
    );
    match open(mh)
        .map_err(|e| e.message)
        .and_then(|db| core::note_archive_failed(&db, restart, &failed).map_err(|e| e.to_string()))
    {
        Ok(_) => {
            mh.notify_owner_action(
                &restart.task.factory_id,
                &format!("Old workspace could not be archived: {failed}"),
                false,
            );
        }
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                task_id = %restart.task.id,
                error = %e,
                "could not record the failed archive on the task"
            );
        }
    }
    (OldWorkspace::ArchiveFailed, Some(failed))
}

#[cfg(test)]
#[path = "task_restart_tests.rs"]
mod tests;
