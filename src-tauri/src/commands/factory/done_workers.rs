//! Archive the worker workspaces of finished tasks, on its own periodic loop
//! started alongside the supervisor so slow worktree cleanup never blocks the
//! 30 s supervisor tick. `claudette::factory::done_workers` decides which
//! qualify; this archives each the way the owner archives one (agents stopped,
//! branch and row kept, restorable from the archive) and tells the board.
//!
//! A workspace that fails to archive is logged once and not retried until
//! the app restarts, so a stuck one does not fail every 30 s.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use claudette::db::Database;
use claudette::factory::done_workers::done_worker_workspaces;

use super::host::Host;
use super::manage::FactoryHost as ManageHost;

/// Workspaces whose archive failed in this app run.
static FAILED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// One sweep. `orch` supplies the live sessions: a workspace with a
/// session that is not idle (busy, waiting on a person, or running
/// background work) is left alone.
pub(crate) async fn sweep<M: ManageHost>(mh: &M, orch: &Host) {
    let live: HashSet<String> = orch
        .live_sessions()
        .await
        .into_iter()
        .filter(|(_, l)| !l.idle())
        .map(|(s, _)| s)
        .collect();
    let workers = match Database::open(mh.db_path())
        .map_err(|e| e.to_string())
        .and_then(|db| done_worker_workspaces(&db, &live).map_err(|e| e.to_string()))
    {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!(target: "claudette::factory", error = %e, "done-worker sweep failed");
            return;
        }
    };
    let mut changed = HashSet::new();
    for w in workers {
        if FAILED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&w.workspace_id)
        {
            continue;
        }
        match mh.archive_workspace(&w.workspace_id).await {
            Ok(()) => {
                tracing::info!(
                    target: "claudette::factory",
                    factory_id = %w.factory_id,
                    task_id = %w.task_id,
                    workspace_id = %w.workspace_id,
                    "archived the workspace of a finished task"
                );
                changed.insert(w.factory_id);
            }
            Err(e) => {
                tracing::warn!(
                    target: "claudette::factory",
                    factory_id = %w.factory_id,
                    workspace_id = %w.workspace_id,
                    error = %e,
                    "could not archive the workspace of a finished task; not retrying"
                );
                FAILED
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(w.workspace_id);
            }
        }
    }
    for factory_id in changed {
        mh.factory_updated(&factory_id);
    }
}
