//! Results of the guarded `Database` factory operations
//! (`crate::db::factory::ops`): plumbing between the DB layer and the
//! service layer, mapped onto [`super::FactoryError`] there. Crate-private.
//! They live here rather than in `crate::db::factory` because that module is
//! private to `crate::db` and re-exporting from it would mean editing
//! `db/mod.rs`, a hot file.

use crate::model::{
    Factory, FactoryEvent, FactoryRun, FactoryStatus, FactoryTask, LeaseConflict, LeaseKind,
    SpawnDecision, TaskStage,
};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CreateFactoryOutcome {
    Created(Box<Factory>),
    WorkspaceMissing,
    WrongRepository {
        workspace_repository_id: String,
    },
    AlreadyLead {
        factory_id: String,
    },
    AlreadyWorker {
        factory_id: String,
        task_id: String,
    },
    /// The person creating it has no whole-machine grant any more.
    StarterWithoutAccess,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FactoryStatusOutcome {
    Changed(Factory),
    /// The stored status was not one of the expected ones; nothing written.
    Unchanged(Factory),
    /// Refused: this many runs are unsettled; nothing written.
    ActiveRuns(i64),
    NotFound,
    /// A resume, and the person it would run for has no whole-machine
    /// grant any more; nothing written.
    StarterWithoutAccess,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SettingsOutcome {
    Updated(Box<Factory>),
    /// The factory is archived; nothing written.
    Archived,
    NotFound,
}

/// An agent's move to `done`: what the move cannot read for itself.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AgentFinish<'a> {
    /// The task branch's head commit now, if it could be read.
    pub head: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StageMoveOutcome {
    Moved(FactoryTask),
    /// The stored stage was not the expected `from`; nothing written.
    StageChanged(FactoryTask),
    DependenciesUnmet(Vec<String>),
    /// Refused: this run on the task is unsettled; nothing written.
    ActiveRun(String),
    /// Refused: the owner's approval was required and, read inside the
    /// move's transaction, the round stands like this; nothing written.
    ApprovalRequired(super::approval::TaskApproval),
    /// Refused: the factory auto-approves and nobody was asked, but no
    /// review of the task's current work stands; nothing written.
    ReviewRequired(super::review_evidence::ReviewGap),
    NotFound,
}

/// Why a workspace cannot be attached to a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WorkspaceProblem {
    Missing,
    WrongRepository {
        factory_repository_id: String,
        actual: String,
    },
    IsLead {
        factory_id: String,
    },
    IsWorker {
        factory_id: String,
        task_id: String,
    },
    TaskHas {
        workspace_id: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum AttachOutcome {
    Attached(Box<FactoryTask>),
    Refused(WorkspaceProblem),
    NotFound,
}

/// What the service layer decides a run needs, given the factory and task
/// as read inside the plan transaction.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RunPlan {
    pub run: FactoryRun,
    pub leases: Vec<(LeaseKind, String)>,
    /// Check the spawn gate (status, budget).
    pub gate: bool,
    /// Also count `max_workers`.
    pub count_capacity: bool,
    /// Move the task between these stages, with a `stage_changed` event.
    pub stage_move: Option<(TaskStage, TaskStage)>,
    /// Every dependency must be `done` (implement from backlog).
    pub require_deps_done: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PlanRunOutcome {
    Planned(Box<FactoryRun>),
    LeaseHeld(LeaseConflict),
    Refused(SpawnDecision),
    DependenciesUnmet(Vec<String>),
    FactoryNotFound,
    TaskNotFound,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StartRunOutcome {
    Started(Box<FactoryRun>),
    WrongStatus(Box<FactoryRun>),
    LeaseHeld(LeaseConflict),
    FactoryNotActive(FactoryStatus),
    /// The task has no workspace and this one cannot be attached.
    Workspace(WorkspaceProblem),
    /// The task already has a different workspace.
    WorkspaceMismatch {
        task_workspace: String,
    },
    NotFound,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RunTransitionOutcome {
    Changed(FactoryRun),
    /// The status was not one of the expected ones (for a settle: another
    /// writer settled first); nothing written.
    Unchanged(FactoryRun),
    NotFound,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum OwnerActionOutcome {
    Completed(FactoryEvent),
    AlreadyDone,
    NotFound,
    /// The action is a review loop's ask: it is answered, not completed.
    ReviewLoopAsk(Option<String>, bool),
}

/// What `Database::close_round_and_note` did (D38).
#[derive(Debug)]
pub(crate) enum ChangeRequestOutcome {
    /// The note event, written after closing the open actions.
    Written(FactoryEvent),
    /// The round already ends in a change request: nothing was written.
    Existing(FactoryEvent),
    /// The task is not in `awaiting_approval` (now `stage`, `None` if gone).
    WrongStage(Option<String>),
}

/// What `Database::restart_factory_task` is asked to do (D45).
#[derive(Debug, Clone, Copy)]
pub(crate) struct RestartRequest<'a> {
    pub factory_id: &'a str,
    pub task_id: &'a str,
    /// The workspace the caller found attached (and locked); the restart
    /// is refused if the task's link is no longer this.
    pub expected_workspace: Option<&'a str>,
    /// An agent may not undo the owner's approval.
    pub by_agent: bool,
    /// The seal, merging and resolved note keys of a review group.
    pub group_keys: (&'a str, &'a str, &'a str),
    /// `data.event` of the event written.
    pub event_key: &'a str,
    pub reason: &'a str,
    /// `data.event` of a review loop's ask: an agent may not start a task
    /// over while one is open on it.
    pub loop_ask_key: &'a str,
}

pub(crate) use super::task_restart::DetachedWorkspace;

/// A committed restart.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Restarted {
    pub task: FactoryTask,
    pub from: TaskStage,
    /// `None` when the task had no workspace (its row was deleted).
    pub workspace: Option<DetachedWorkspace>,
    pub event: FactoryEvent,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RestartOutcome {
    Restarted(Box<Restarted>),
    /// No such task in this factory; nothing written (as for all below).
    NotFound,
    FactoryNotActive(FactoryStatus),
    /// This run on the task is unsettled.
    ActiveRun(String),
    /// A review group on the task is open (its merge has not run yet).
    ReviewOpen,
    Done,
    /// The owner approved the task and the caller is an agent.
    Approved,
    /// In `backlog` with no workspace: already as a restart leaves it.
    NothingToRestart,
    /// The caller is an agent and the task's review loop asks the owner.
    LoopAskOpen,
    /// The task's workspace is now this, not the one the caller expected.
    WorkspaceChanged(Option<String>),
}
