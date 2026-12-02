//! Starting a task over (D45): one IMMEDIATE transaction that checks the
//! task may be restarted, clears its workspace link, returns it to
//! `backlog` and writes the event. All or none.

use rusqlite::{OptionalExtension, params};

use super::insert_event_in;
use super::ops::{active_run_on_task, get_factory_in, get_task_in, move_stage_in};
use super::orchestration_ops::open_review_group_in;
use crate::db::{Database, retry_on_busy};
use crate::factory::approval::{ROUND_NOTE_KEYS, TaskApproval, approval_from_events};
use crate::factory::outcome::{DetachedWorkspace, RestartOutcome, RestartRequest, Restarted};
use crate::model::{FactoryEventKind, FactoryStatus, TaskStage};

impl Database {
    /// Start `req.task_id` over, in one transaction. Refused, writing
    /// nothing, unless the task belongs to `req.factory_id`, the factory is
    /// `active`, no run on the task is unsettled and no review group on it
    /// is open, the task is not `done`, an agent's call does not undo the
    /// owner's approval (read here, as for an agent's move to `done`),
    /// there is something to start over, and the task's workspace is still
    /// the one the caller looked at.
    ///
    /// Then: the task's workspace link is cleared (the workspace row is
    /// not touched), the task moves to `backlog` with a `stage_changed`
    /// event (which closes an open approval round, as any move out of
    /// `awaiting_approval` does), and a numbered `decision` event tagged
    /// `req.event_key` records the reason and the old workspace.
    pub(crate) fn restart_factory_task(
        &self,
        req: &RestartRequest<'_>,
    ) -> rusqlite::Result<RestartOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let Some(task) =
                get_task_in(&tx, req.task_id)?.filter(|t| t.factory_id == req.factory_id)
            else {
                return Ok(RestartOutcome::NotFound);
            };
            let Some(factory) = get_factory_in(&tx, req.factory_id)? else {
                return Ok(RestartOutcome::NotFound);
            };
            if factory.status != FactoryStatus::Active {
                return Ok(RestartOutcome::FactoryNotActive(factory.status));
            }
            if let Some(run_id) = active_run_on_task(&tx, req.task_id)? {
                return Ok(RestartOutcome::ActiveRun(run_id));
            }
            if open_review_group_in(&tx, req.factory_id, req.task_id, req.group_keys)? {
                return Ok(RestartOutcome::ReviewOpen);
            }
            if task.stage == TaskStage::Done {
                return Ok(RestartOutcome::Done);
            }
            if req.by_agent && task.stage == TaskStage::AwaitingApproval {
                // On `self.conn`, the transaction's own connection.
                let events = self.list_factory_timeline_events(req.factory_id, ROUND_NOTE_KEYS)?;
                if approval_from_events(&events, req.task_id) == TaskApproval::Approved {
                    return Ok(RestartOutcome::Approved);
                }
            }
            if task.stage == TaskStage::Backlog && task.workspace_id.is_none() {
                return Ok(RestartOutcome::NothingToRestart);
            }
            if task.workspace_id.as_deref() != req.expected_workspace {
                return Ok(RestartOutcome::WorkspaceChanged(task.workspace_id));
            }
            let workspace = match task.workspace_id.as_deref() {
                Some(id) => tx
                    .query_row(
                        "SELECT name, branch_name, status FROM workspaces WHERE id = ?1",
                        [id],
                        |r| {
                            Ok(DetachedWorkspace {
                                id: id.to_string(),
                                name: r.get(0)?,
                                branch_name: r.get(1)?,
                                archived: r.get::<_, String>(2)? == "archived",
                            })
                        },
                    )
                    .optional()?,
                None => None,
            };
            tx.execute(
                "UPDATE factory_tasks SET workspace_id = NULL, updated_at = ?2 WHERE id = ?1",
                params![req.task_id, super::now()],
            )?;
            let from = task.stage;
            let moved = if from == TaskStage::Backlog {
                get_task_in(&tx, req.task_id)?
            } else {
                move_stage_in(
                    &tx,
                    req.task_id,
                    from,
                    TaskStage::Backlog,
                    None,
                    Some(&format!("Task started over: {}", req.reason)),
                )?
            };
            let Some(moved) = moved else {
                // The row was read in this transaction; it cannot be gone.
                return Ok(RestartOutcome::NotFound);
            };
            let kept = match &workspace {
                Some(ws) => format!(
                    " Its workspace `{}` (branch `{}`) was detached and kept.",
                    ws.name, ws.branch_name
                ),
                None => String::new(),
            };
            let event = insert_event_in(
                &tx,
                req.factory_id,
                Some(req.task_id),
                None,
                FactoryEventKind::Decision,
                &format!(
                    "Started task over from the base branch: {}.{kept}\n\nReason: {}",
                    moved.title, req.reason
                ),
                Some(&serde_json::json!({
                    "event": req.event_key,
                    "reason": req.reason,
                    "from": from.as_str(),
                    "by": if req.by_agent { "agent" } else { "owner" },
                    "workspace_id": workspace.as_ref().map(|w| w.id.as_str()),
                    "workspace_name": workspace.as_ref().map(|w| w.name.as_str()),
                    "branch": workspace.as_ref().map(|w| w.branch_name.as_str()),
                    "workspace_was_archived": workspace.as_ref().map(|w| w.archived),
                })),
            )?;
            tx.commit()?;
            Ok(RestartOutcome::Restarted(Box::new(Restarted {
                task: moved,
                from,
                workspace,
                event,
            })))
        })
    }

    /// Whether `workspace_id` is free of the factories: attached to no
    /// task, and the workspace of no unsettled run.
    pub(crate) fn workspace_is_released(&self, workspace_id: &str) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM factory_tasks WHERE workspace_id = ?1)
                AND NOT EXISTS(SELECT 1 FROM factory_runs
                    WHERE workspace_id = ?1
                      AND status IN ('queued', 'running', 'needs_attention'))",
            [workspace_id],
            |r| r.get(0),
        )
    }
}
