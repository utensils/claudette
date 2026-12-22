//! Worker workspaces whose work is finished. Once a task is `done` (the
//! owner approved it and the lead closed it), its worker workspace has
//! nothing left to do; the supervisor archives it the way the owner
//! archives one (agents stopped, branch and row kept, restorable). This
//! module only decides which workspaces qualify; the app archives them.

use std::collections::{HashMap, HashSet};

use crate::db::Database;
use crate::model::{FactoryStatus, RunStatus, TaskStage, WorkspaceStatus};

use super::{Result, runs, state};

/// A finished task's workspace that may be archived now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoneWorker {
    pub factory_id: String,
    pub task_id: String,
    pub workspace_id: String,
}

/// Workspaces of `done` tasks in active or paused factories that may be
/// archived: still active, not the lead's, attached to no unfinished task,
/// worked by no unsettled run, and with no session in `live_sessions` (a
/// session whose agent is still busy, waiting on a person, or running
/// background work, say the owner following up in it by hand).
pub fn done_worker_workspaces(
    db: &Database,
    live_sessions: &HashSet<String>,
) -> Result<Vec<DoneWorker>> {
    let factories: Vec<_> = db
        .list_factories()?
        .into_iter()
        .filter(|f| matches!(f.status, FactoryStatus::Active | FactoryStatus::Paused))
        .collect();
    if factories.is_empty() {
        return Ok(Vec::new());
    }
    let active_ws: HashSet<String> = db
        .list_workspaces()?
        .into_iter()
        .filter(|w| w.status == WorkspaceStatus::Active)
        .map(|w| w.id)
        .collect();
    let leads: HashSet<&str> = factories
        .iter()
        .map(|f| f.lead_workspace_id.as_str())
        .collect();
    // Across every open factory: a workspace one task finished with may be
    // held by another task or run.
    let mut held: HashSet<String> = HashSet::new();
    let mut candidates: HashMap<String, DoneWorker> = HashMap::new();
    for factory in &factories {
        for task in state::list_tasks(db, &factory.id)? {
            let Some(ws) = task.workspace_id else {
                continue;
            };
            if task.stage == TaskStage::Done {
                candidates.entry(ws.clone()).or_insert(DoneWorker {
                    factory_id: factory.id.clone(),
                    task_id: task.id,
                    workspace_id: ws,
                });
            } else {
                held.insert(ws);
            }
        }
        for run in runs::list_runs(db, &factory.id)? {
            if matches!(
                run.status,
                RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
            ) && let Some(ws) = run.workspace_id
            {
                held.insert(ws);
            }
        }
    }
    let mut out = Vec::new();
    for (ws, worker) in candidates {
        if held.contains(&ws) || leads.contains(ws.as_str()) || !active_ws.contains(&ws) {
            continue;
        }
        let live = db
            .list_chat_sessions_for_workspace(&ws, false)?
            .iter()
            .any(|s| live_sessions.contains(&s.id));
        if !live {
            out.push(worker);
        }
    }
    out.sort_by(|a, b| a.workspace_id.cmp(&b.workspace_id));
    Ok(out)
}

#[cfg(test)]
mod tests;
