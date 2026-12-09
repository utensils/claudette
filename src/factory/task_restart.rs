//! Starting a task over (D45).
//!
//! A task keeps its workspace for good (D41): a run on it continues there,
//! restores it when it is archived, or is refused. When that work cannot be
//! continued, or is not worth continuing, the lead (or the owner) starts
//! the task over: its workspace link is cleared and the task returns to the
//! backlog, so the next implement run gets a fresh workspace from the base
//! branch. Nothing is deleted and no git command runs here: the old
//! workspace row and its branch stay. An old workspace that is still
//! active is archived afterwards by the app, the way the owner archives
//! one.
//!
//! [`restart_task`] is one transaction (`Database::restart_factory_task`).
//! It writes a numbered decision tagged [`TASK_RESTARTED`] on the task, so
//! the restart shows wherever decisions do (the task's drawer, the lead's
//! status, the log) with its reason, the old workspace and its branch.

use serde::Serialize;

use crate::db::Database;
use crate::model::{FactoryEvent, FactoryEventKind, FactoryTask, TaskStage};

use super::outcome::{RestartOutcome, RestartRequest};
use super::review_merge::{REVIEW_GROUP, REVIEW_GROUP_MERGING, REVIEW_GROUP_RESOLVED};
use super::{FactoryError, Result};

/// `data.event` of the decision a restart writes.
pub const TASK_RESTARTED: &str = "task_restarted";
/// `data.event` of the note written when the old workspace, still active,
/// could not be archived after the restart.
pub const TASK_RESTART_ARCHIVE_FAILED: &str = "task_restart_archive_failed";
/// The error code of [`RestartRefusal`].
pub const TASK_RESTART_REFUSED: &str = "task_restart_refused";
/// Longest reason, in characters.
pub const REASON_MAX_CHARS: usize = 2_000;

/// Who asks. An agent may not undo the owner's approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartBy {
    /// The lead's `task_restart` tool, or the CLI inside an agent session.
    Agent,
    /// The owner's own CLI.
    Owner,
}

/// Why a restart was refused, where no other error code says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartRefusal {
    /// The task is done.
    Done,
    /// The owner approved the task; only the owner may start it over.
    Approved,
    /// A review group on the task is open: its merge has not run yet.
    ReviewOpen,
    /// The task is in the backlog with no workspace.
    NothingToRestart,
    /// The task's workspace changed while the restart was starting.
    WorkspaceChanged,
    /// The task's review loop is waiting on the owner; only they may start
    /// it over (which would reset the round count).
    ReviewLoopAsk,
}

impl std::fmt::Display for RestartRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Done => "it is done",
            Self::Approved => {
                "the owner approved it. Move it to done, or ask the owner: only they can start \
                 an approved task over (`claudette factory task restart` in their own terminal)"
            }
            Self::ReviewOpen => {
                "its review round is still open (the reviewers' reports are being merged); \
                 try again once the round has settled"
            }
            Self::NothingToRestart => {
                "it is already in the backlog with no workspace; an implement run for it gets a \
                 fresh workspace from the base branch"
            }
            Self::WorkspaceChanged => {
                "its workspace changed while the restart was starting; read factory_status and \
                 try again"
            }
            Self::ReviewLoopAsk => {
                "its review loop is waiting on the owner's answer; a restart would reset the \
                 rounds, so only the owner may start it over. Wait for their answer"
            }
        })
    }
}

/// The workspace a restarted task was detached from, as it was then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DetachedWorkspace {
    pub id: String,
    pub name: String,
    pub branch_name: String,
    /// It was archived already; an active one is archived afterwards.
    pub archived: bool,
}

/// A task that was started over.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TaskRestart {
    /// The task as it is now: in `backlog`, with no workspace.
    pub task: FactoryTask,
    /// The stage it was in.
    pub from: TaskStage,
    /// The workspace it was detached from, kept with its branch. `None`
    /// when the task had none (its workspace row was deleted earlier).
    pub workspace: Option<DetachedWorkspace>,
    /// The `task_restarted` decision.
    pub event: FactoryEvent,
}

/// `reason` trimmed; refused when empty or too long.
pub fn clean_reason(reason: &str) -> Result<&str> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(FactoryError::Invalid(
            "say why the task is started over (reason is empty)".into(),
        ));
    }
    if reason.chars().count() > REASON_MAX_CHARS {
        return Err(FactoryError::Invalid(format!(
            "the reason is longer than {REASON_MAX_CHARS} characters"
        )));
    }
    Ok(reason)
}

/// The workspace attached to `task_id`, a task of `factory_id`
/// (`not_found` for a missing task and for another factory's). The caller
/// locks it, then passes it to [`restart_task`] as `expected_workspace`.
pub fn attached_workspace(
    db: &Database,
    factory_id: &str,
    task_id: &str,
) -> Result<Option<String>> {
    match db.get_factory_task(task_id)? {
        Some(task) if task.factory_id == factory_id => Ok(task.workspace_id),
        _ => Err(FactoryError::not_found("task", task_id)),
    }
}

/// Start a task over, all or none in one transaction.
///
/// Refused, writing nothing, when: the task is not `factory_id`'s
/// (`not_found`); the factory is not active (`factory_not_active`); a run
/// on the task of any kind is unsettled (`task_has_active_run`); or, with
/// `task_restart_refused`, the task's review round is still open, the task
/// is `done`, the owner approved it and `by` is an agent, it is already in
/// the backlog with no workspace, or its workspace is not
/// `expected_workspace` any more.
///
/// Otherwise the task's workspace link is cleared, the task moves to
/// `backlog` (closing an open approval round exactly as any move out of
/// `awaiting_approval` does: its open approval requests are completed with
/// the reason "task left awaiting approval", which never approves), and a
/// numbered decision tagged [`TASK_RESTARTED`] records the reason, the old
/// workspace and its branch. The workspace row, its worktree and its branch
/// are not touched.
pub fn restart_task(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    reason: &str,
    by: RestartBy,
    expected_workspace: Option<&str>,
) -> Result<TaskRestart> {
    let reason = clean_reason(reason)?;
    let refused = |why| FactoryError::TaskRestartRefused {
        task_id: task_id.to_string(),
        why,
    };
    if by == RestartBy::Agent {
        // The loop waits on the owner even with no ask open (one closed by
        // hand, before the sweep asks again); the open ask is checked again
        // inside the transaction.
        let task = db
            .get_factory_task(task_id)?
            .filter(|t| t.factory_id == factory_id);
        let factory = db.get_factory(factory_id)?;
        if let (Some(task), Some(factory)) = (task, factory)
            && super::review_rounds::task_loop(db, &factory.recipe, &task, None)?
                .waiting_round()
                .is_some()
        {
            return Err(refused(RestartRefusal::ReviewLoopAsk));
        }
    }
    let outcome = db.restart_factory_task(&RestartRequest {
        factory_id,
        task_id,
        expected_workspace,
        by_agent: by == RestartBy::Agent,
        group_keys: (REVIEW_GROUP, REVIEW_GROUP_MERGING, REVIEW_GROUP_RESOLVED),
        event_key: TASK_RESTARTED,
        reason,
        loop_ask_key: super::review_rounds::REVIEW_LOOP_ASK,
    })?;
    match outcome {
        RestartOutcome::Restarted(done) => Ok(TaskRestart {
            task: done.task,
            from: done.from,
            workspace: done.workspace,
            event: done.event,
        }),
        RestartOutcome::NotFound => Err(FactoryError::not_found("task", task_id)),
        RestartOutcome::FactoryNotActive(status) => Err(FactoryError::FactoryNotActive {
            factory_id: factory_id.to_string(),
            status,
        }),
        RestartOutcome::ActiveRun(run_id) => Err(FactoryError::TaskHasActiveRun {
            task_id: task_id.to_string(),
            run_id,
        }),
        RestartOutcome::ReviewOpen => Err(refused(RestartRefusal::ReviewOpen)),
        RestartOutcome::Done => Err(refused(RestartRefusal::Done)),
        RestartOutcome::Approved => Err(refused(RestartRefusal::Approved)),
        RestartOutcome::NothingToRestart => Err(refused(RestartRefusal::NothingToRestart)),
        RestartOutcome::WorkspaceChanged(_) => Err(refused(RestartRefusal::WorkspaceChanged)),
        RestartOutcome::LoopAskOpen => Err(refused(RestartRefusal::ReviewLoopAsk)),
    }
}

/// Whether the old workspace may be archived now: no task has it attached
/// and no unsettled run works in it. A spawn that read the task before the
/// restart can have attached it again.
pub fn workspace_released(db: &Database, workspace_id: &str) -> Result<bool> {
    Ok(db.workspace_is_released(workspace_id)?)
}

/// Record that the old workspace could not be archived after the restart:
/// a note on the task, and an owner action (linked to no task, so it is
/// never part of an approval round) naming the workspace, as a worker that
/// cannot be archived with its factory gets. The restart stands; the
/// workspace stays active. Returns the note.
pub fn note_archive_failed(
    db: &Database,
    restart: &TaskRestart,
    error: &str,
) -> Result<FactoryEvent> {
    let name = restart.workspace.as_ref().map_or("", |w| w.name.as_str());
    super::journal::add_owner_action(
        db,
        &restart.task.factory_id,
        None,
        &format!(
            "Task \"{}\" was started over, but its old workspace `{name}` could not be \
             archived and is still active: {error}. Archive or delete it yourself.",
            restart.task.title
        ),
    )?;
    let (id, name) = restart
        .workspace
        .as_ref()
        .map(|w| (w.id.as_str(), w.name.as_str()))
        .unwrap_or_default();
    Ok(db.insert_factory_event(
        &restart.task.factory_id,
        Some(&restart.task.id),
        None,
        FactoryEventKind::Note,
        &format!(
            "The task was started over, but its old workspace `{name}` could not be archived \
             and stays active: {error}"
        ),
        Some(&serde_json::json!({
            "event": TASK_RESTART_ARCHIVE_FAILED,
            "restart_event_id": restart.event.id,
            "workspace_id": id,
            "error": error,
        })),
    )?)
}

#[cfg(test)]
mod tests;
