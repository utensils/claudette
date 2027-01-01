//! When auto-archive may take a workspace whose pull request was merged: once
//! nothing works in it any more. Which merge counts is decided by
//! `claudette::scm::auto_archive`, and the archive itself is in `scm.rs`.

use std::time::Instant;

use claudette::db::Database;
use claudette::model::WorkspaceStatus;
use claudette::scm::auto_archive::Waiting;
use claudette::workflow::workspace_turn::{Closing, InUse, unfinished_run};

use super::workflow::turn;
use crate::agents::{session_is_busy, waits_for_owner};
use crate::state::AppState;

/// What became of a merged workspace.
pub(crate) enum Outcome {
    /// It stays for as long as this is so. A later poll tries again.
    Waits(InUse),
    /// Archived, or it never will be.
    Settled,
}

/// Archive the workspace with `remove`, unless something works in it. No turn
/// starts there before `remove` is done, so it stops none.
pub(crate) async fn archive_when_idle<F>(
    state: &AppState,
    workspace_id: &str,
    remove: impl FnOnce() -> F,
) -> Outcome
where
    F: Future<Output = ()>,
{
    let _closing = match claim(state, workspace_id).await {
        Ok(closing) => closing,
        Err(in_use) => return Outcome::Waits(in_use),
    };
    remove().await;
    Outcome::Settled
}

/// Hold back new turns in the workspace, if nothing works in it.
async fn claim(state: &AppState, workspace_id: &str) -> Result<Closing, InUse> {
    turn::close_if_idle(state, workspace_id, working(state, workspace_id)).await
}

/// Whether an agent of the workspace does something, or its owner still has to
/// do something for one. What can't be read counts as work.
async fn working(state: &AppState, workspace_id: &str) -> Result<(), InUse> {
    let found = |what: &str| Err(InUse::Working(what.to_string()));
    {
        let agents = state.agents.read().await;
        for (id, session) in agents.iter() {
            if session.workspace_id != workspace_id {
                continue;
            }
            if session_is_busy(id, session) {
                return found("an agent is at work");
            }
            if waits_for_owner(session) {
                return found("a question or an approval is open");
            }
        }
    }
    if state
        .window_work
        .has_queued_message(workspace_id, Instant::now())
    {
        return found("a message is queued");
    }
    let child_works = Database::open(&state.db_path)
        .and_then(|db| {
            claudette::child_run::works_in_workspace(
                &db,
                state.child_auth.instance_id(),
                workspace_id,
                claudette::child_run::liveness::pid_is_alive,
                claudette::process_tree::start_time_ms,
            )
        })
        .map_err(|e| InUse::Unknown(e.to_string()))?;
    if child_works {
        return found("an agent that another one started is at work");
    }
    Ok(())
}

/// The waiting workspaces that are idle now, to be polled at once: their own
/// turn may be an hour away. The others keep their pace.
pub(crate) async fn ready(state: &AppState, waiting: &mut Waiting) -> Vec<String> {
    let mut ready = Vec::new();
    let ids: Vec<String> = waiting.workspaces().map(String::from).collect();
    if ids.is_empty() {
        return ready;
    }
    let Ok(workspaces) = Database::open(&state.db_path).and_then(|db| db.list_workspaces()) else {
        return ready;
    };
    for id in ids {
        // Archived or deleted by hand meanwhile.
        if !workspaces
            .iter()
            .any(|w| w.id == id && w.status == WorkspaceStatus::Active)
        {
            waiting.forget(&id);
        } else if working(state, &id).await.is_ok() && unfinished_run(&state.db_path, &id).is_ok() {
            ready.push(id);
        }
    }
    ready
}

#[cfg(test)]
#[path = "auto_archive_tests.rs"]
mod tests;
