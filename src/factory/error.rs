//! The typed error every factory service function returns. `code()` is a
//! stable machine string for the CLI and MCP tools; `Display` is for people.

use serde::Serialize;

use crate::model::{FactoryStatus, LeaseConflict, RoleKind, RunStatus, SpawnDecision, TaskStage};

/// A report that does not match its role's schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportError {
    /// The role kind has no report schema (the lead).
    NoSchema(RoleKind),
    /// The JSON does not match the role's report schema.
    Invalid {
        role_kind: RoleKind,
        message: String,
    },
}

impl std::fmt::Display for ReportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSchema(kind) => write!(f, "{kind} runs have no report schema"),
            Self::Invalid { role_kind, message } => {
                write!(f, "invalid {role_kind} report: {message}")
            }
        }
    }
}

impl std::error::Error for ReportError {}

#[derive(Debug)]
pub enum FactoryError {
    Db(rusqlite::Error),
    NotFound {
        what: &'static str,
        id: String,
    },
    /// Input failed validation; the message says which field and why.
    Invalid(String),
    WorkspaceMissing {
        workspace_id: String,
    },
    WorkspaceWrongRepository {
        workspace_id: String,
        expected_repository_id: String,
        actual_repository_id: String,
    },
    /// The workspace is a factory's lead workspace.
    WorkspaceIsLead {
        workspace_id: String,
        factory_id: String,
    },
    /// The workspace is attached to a factory task.
    WorkspaceIsWorker {
        workspace_id: String,
        factory_id: String,
        task_id: String,
    },
    /// The task already has a different workspace.
    TaskHasWorkspace {
        task_id: String,
        workspace_id: String,
    },
    IllegalFactoryStatus {
        factory_id: String,
        from: FactoryStatus,
        to: FactoryStatus,
    },
    IllegalStageMove {
        task_id: String,
        from: TaskStage,
        to: TaskStage,
    },
    /// Another writer moved the task first.
    StageConflict {
        task_id: String,
        expected: TaskStage,
        actual: TaskStage,
    },
    DependenciesUnmet {
        task_id: String,
        unmet: Vec<String>,
    },
    LeaseHeld(LeaseConflict),
    SpawnRefused(SpawnDecision),
    /// The run is not in a status the action accepts.
    IllegalRunStatus {
        run_id: String,
        status: RunStatus,
        action: &'static str,
    },
    OwnerActionAlreadyDone {
        action_id: i64,
    },
    Report(ReportError),
    /// The factory's recipe has no role with this id and kind.
    UnknownRole {
        role_id: String,
        role_kind: RoleKind,
    },
    /// A run of this kind cannot be planned while the task is in this stage.
    TaskStageRefused {
        task_id: String,
        stage: TaskStage,
        role_kind: RoleKind,
    },
    /// Only a task in `awaiting_approval` can have changes requested (D38).
    NotAwaitingApproval {
        task_id: String,
        stage: TaskStage,
    },
    /// An agent moved a task to `done` without the owner's approval of its
    /// current round (D32, D38), as read inside the move's transaction.
    ApprovalRequired {
        task_id: String,
        approval: super::approval::TaskApproval,
    },
    /// An agent moved a task to `done` under `auto_approve_tasks` without a
    /// passed review of its current work, and the owner was not asked.
    ReviewRequired {
        task_id: String,
        gap: super::review_evidence::ReviewGap,
    },
    /// The task has an unsettled run.
    TaskHasActiveRun {
        task_id: String,
        run_id: String,
    },
    /// The factory is not `active`.
    FactoryNotActive {
        factory_id: String,
        status: FactoryStatus,
    },
    /// The run was started in a different workspace than its task's.
    WorkspaceMismatch {
        task_id: String,
        task_workspace_id: String,
        workspace_id: String,
    },
    /// The factory has unsettled runs.
    FactoryHasActiveRuns {
        factory_id: String,
        count: i64,
    },
    /// `task_restart` was refused for a reason no other code covers.
    TaskRestartRefused {
        task_id: String,
        why: super::task_restart::RestartRefusal,
    },
    /// A nudge was refused: the run's session has no running turn that can
    /// take a steered message (only a persistent Claude Code or Codex app-server session can).
    RunNotSteerable {
        run_id: String,
        why: String,
    },
    /// A nudge was refused: the run is not silent (it produced output
    /// within the silence threshold, waits on its own background task, or
    /// its factory is not active).
    RunNotSilent {
        run_id: String,
        silent_seconds: i64,
        threshold_seconds: i64,
    },
    /// The workspace leads a factory that is still active or paused, so it
    /// cannot be archived or deleted.
    LeadWorkspaceInUse {
        workspace_id: String,
        factory_id: String,
        /// Named in the message, so the owner sees which factory, not an id.
        factory_name: String,
        status: FactoryStatus,
    },
    /// The task's review loop has no round left to run (`review_spawn`) or
    /// is not waiting on a fix (`run_resume`): its rounds are used up, a
    /// growth stop is waiting on the owner, or the loop is closed. Wait for
    /// the owner.
    ReviewRoundCap {
        task_id: String,
        why: String,
    },
    /// The owner answered a review loop that is not waiting on them (no
    /// round asked, or that round was answered already).
    ReviewLoopNotWaiting {
        task_id: String,
        why: String,
    },
    /// "Done" on a review loop's ask: it is answered (run one more round,
    /// accept, or take it over), never ticked off.
    ReviewLoopAskNeedsAnswer {
        factory_id: String,
        task_id: String,
        action_id: i64,
        /// Whether the ask offers "run one more round".
        offered: bool,
    },
    /// The person the factory would run for (whoever creates or resumes it,
    /// or for an agent, its last starter) no longer has access to the whole
    /// machine.
    StarterWithoutAccess,
}

/// The serializable form of a [`FactoryError`] for the CLI, IPC and MCP
/// tools: a stable `code` and a human `message`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FactoryErrorBody {
    pub code: &'static str,
    pub message: String,
}

impl FactoryError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Db(_) => "db",
            Self::NotFound { .. } => "not_found",
            Self::Invalid(_) => "invalid",
            Self::WorkspaceMissing { .. } => "workspace_missing",
            Self::WorkspaceWrongRepository { .. } => "workspace_wrong_repository",
            Self::WorkspaceIsLead { .. } => "workspace_is_lead",
            Self::WorkspaceIsWorker { .. } => "workspace_is_worker",
            Self::TaskHasWorkspace { .. } => "task_has_workspace",
            Self::IllegalFactoryStatus { .. } => "illegal_factory_status",
            Self::IllegalStageMove { .. } => "illegal_stage_move",
            Self::StageConflict { .. } => "stage_conflict",
            Self::DependenciesUnmet { .. } => "dependencies_unmet",
            Self::LeaseHeld(_) => "lease_held",
            Self::SpawnRefused(_) => "spawn_refused",
            Self::IllegalRunStatus { .. } => "illegal_run_status",
            Self::OwnerActionAlreadyDone { .. } => "owner_action_already_done",
            Self::Report(_) => "invalid_report",
            Self::UnknownRole { .. } => "unknown_role",
            Self::TaskStageRefused { .. } => "task_stage_refused",
            Self::TaskHasActiveRun { .. } => "task_has_active_run",
            Self::FactoryNotActive { .. } => "factory_not_active",
            Self::WorkspaceMismatch { .. } => "workspace_mismatch",
            Self::FactoryHasActiveRuns { .. } => "factory_has_active_runs",
            Self::LeadWorkspaceInUse { .. } => "lead_workspace_in_use",
            Self::TaskRestartRefused { .. } => super::task_restart::TASK_RESTART_REFUSED,
            Self::NotAwaitingApproval { .. } => "not_awaiting_approval",
            Self::ApprovalRequired { .. } | Self::ReviewRequired { .. } => {
                super::approval::APPROVAL_REQUIRED
            }
            Self::RunNotSteerable { .. } => "run_not_steerable",
            Self::RunNotSilent { .. } => "run_not_silent",
            Self::ReviewRoundCap { .. } => "review_round_cap",
            Self::ReviewLoopNotWaiting { .. } => "review_loop_not_waiting",
            Self::ReviewLoopAskNeedsAnswer { .. } => "review_loop_ask_needs_answer",
            Self::StarterWithoutAccess => "starter_without_access",
        }
    }

    /// Every code [`FactoryError::code`] can return.
    pub const CODES: &'static [&'static str] = &[
        "db",
        "not_found",
        "invalid",
        "workspace_missing",
        "workspace_wrong_repository",
        "workspace_is_lead",
        "workspace_is_worker",
        "task_has_workspace",
        "illegal_factory_status",
        "illegal_stage_move",
        "stage_conflict",
        "dependencies_unmet",
        "lease_held",
        "spawn_refused",
        "illegal_run_status",
        "owner_action_already_done",
        "invalid_report",
        "unknown_role",
        "task_stage_refused",
        "task_has_active_run",
        "factory_not_active",
        "workspace_mismatch",
        "factory_has_active_runs",
        "lead_workspace_in_use",
        "not_awaiting_approval",
        "approval_required",
        "task_restart_refused",
        "run_not_steerable",
        "run_not_silent",
        "review_round_cap",
        "review_loop_not_waiting",
        "review_loop_ask_needs_answer",
        "starter_without_access",
    ];

    pub fn to_body(&self) -> FactoryErrorBody {
        FactoryErrorBody {
            code: self.code(),
            message: self.to_string(),
        }
    }

    pub(crate) fn not_found(what: &'static str, id: &str) -> Self {
        Self::NotFound {
            what,
            id: id.to_string(),
        }
    }
}

impl std::fmt::Display for FactoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(e) => write!(f, "database error: {e}"),
            Self::NotFound { what, id } => write!(f, "{what} {id} not found"),
            Self::Invalid(msg) => f.write_str(msg),
            Self::WorkspaceMissing { workspace_id } => {
                write!(f, "workspace {workspace_id} does not exist")
            }
            Self::WorkspaceWrongRepository {
                workspace_id,
                expected_repository_id,
                actual_repository_id,
            } => write!(
                f,
                "workspace {workspace_id} belongs to repository {actual_repository_id}, \
                 not {expected_repository_id}"
            ),
            Self::WorkspaceIsLead {
                workspace_id,
                factory_id,
            } => write!(
                f,
                "workspace {workspace_id} is the lead workspace of factory {factory_id}"
            ),
            Self::WorkspaceIsWorker {
                workspace_id,
                factory_id,
                task_id,
            } => write!(
                f,
                "workspace {workspace_id} is attached to task {task_id} of factory {factory_id}"
            ),
            Self::TaskHasWorkspace {
                task_id,
                workspace_id,
            } => write!(f, "task {task_id} already has workspace {workspace_id}"),
            Self::IllegalFactoryStatus {
                factory_id,
                from,
                to,
            } => write!(f, "factory {factory_id} cannot go from {from} to {to}"),
            Self::IllegalStageMove { task_id, from, to } => {
                write!(f, "task {task_id} cannot move from {from} to {to}")
            }
            Self::StageConflict {
                task_id,
                expected,
                actual,
            } => write!(
                f,
                "task {task_id} is now {actual}, not {expected}; another writer moved it"
            ),
            Self::DependenciesUnmet { task_id, unmet } => write!(
                f,
                "task {task_id} cannot leave backlog until these are done: {}",
                unmet.join(", ")
            ),
            Self::LeaseHeld(c) => write!(
                f,
                "{} lease on {} is held by run {}",
                c.kind, c.resource, c.holder_run_id
            ),
            Self::SpawnRefused(d) => write!(
                f,
                "spawn refused ({}): {} of {} workers active, ${:.2} spent{}",
                d.blocked_by
                    .map(|b| match b {
                        crate::model::SpawnBlock::NotActive => "factory not active",
                        crate::model::SpawnBlock::AtCapacity => "at capacity",
                        crate::model::SpawnBlock::OverBudget => "over budget",
                    })
                    .unwrap_or("unknown"),
                d.active_workers,
                d.max_workers,
                d.spent_usd,
                d.budget_usd
                    .map(|b| format!(" of ${b:.2}"))
                    .unwrap_or_default()
            ),
            Self::IllegalRunStatus {
                run_id,
                status,
                action,
            } => write!(f, "cannot {action} run {run_id}: it is {status}"),
            Self::OwnerActionAlreadyDone { action_id } => {
                write!(f, "owner action {action_id} is already done")
            }
            Self::Report(e) => e.fmt(f),
            Self::UnknownRole { role_id, role_kind } => write!(
                f,
                "the factory's recipe has no {role_kind} role {role_id:?}"
            ),
            Self::TaskStageRefused {
                task_id,
                stage,
                role_kind,
            } => write!(
                f,
                "cannot plan a {role_kind} run while task {task_id} is {stage}"
            ),
            Self::NotAwaitingApproval { task_id, stage } => write!(
                f,
                "task {task_id} is {stage}, not awaiting approval: changes can only be requested on a task awaiting your approval"
            ),
            Self::ApprovalRequired { task_id, approval } => f.write_str(
                &approval
                    .refusal(task_id)
                    .unwrap_or_else(|| format!("task {task_id} needs the owner's approval")),
            ),
            Self::ReviewRequired { task_id, gap } => f.write_str(&gap.refusal(task_id)),
            Self::TaskHasActiveRun { task_id, run_id } => {
                write!(f, "task {task_id} has an unsettled run {run_id}")
            }
            Self::FactoryNotActive { factory_id, status } => {
                write!(f, "factory {factory_id} is {status}, not active")
            }
            Self::WorkspaceMismatch {
                task_id,
                task_workspace_id,
                workspace_id,
            } => write!(
                f,
                "task {task_id} works in {task_workspace_id}, not {workspace_id}"
            ),
            Self::FactoryHasActiveRuns { factory_id, count } => write!(
                f,
                "factory {factory_id} has {count} unsettled run(s); settle them first"
            ),
            Self::LeadWorkspaceInUse {
                factory_name,
                status,
                ..
            } => write!(
                f,
                "this is the lead workspace of factory \"{factory_name}\", which is {status}; \
                 complete or archive the factory first"
            ),
            Self::TaskRestartRefused { task_id, why } => {
                write!(f, "task {task_id} was not started over: {why}")
            }
            Self::RunNotSteerable { run_id, why } => {
                write!(f, "run {run_id} cannot be nudged: {why}")
            }
            Self::RunNotSilent {
                run_id,
                silent_seconds,
                threshold_seconds,
            } => write!(
                f,
                "run {run_id} is not silent (no output for {silent_seconds}s; a nudge needs \
                 {threshold_seconds}s, no background task running and an active factory)"
            ),
            Self::ReviewRoundCap { task_id, why } => {
                write!(f, "no review round for task {task_id} now: {why}")
            }
            Self::ReviewLoopNotWaiting { task_id, why } => {
                write!(
                    f,
                    "the review loop of task {task_id} is not waiting on you: {why}"
                )
            }
            Self::ReviewLoopAskNeedsAnswer {
                factory_id,
                task_id,
                action_id,
                offered,
            } => write!(
                f,
                "owner action {action_id} is the review loop's question about task {task_id}; \
                 answer it instead of marking it done: {}",
                super::review_rounds::resolve::answer_command(factory_id, task_id, *offered)
            ),
            Self::StarterWithoutAccess => f.write_str(
                "the person starting this factory, or who last started it, no longer has \
                 access to this machine; the owner can resume it",
            ),
        }
    }
}

impl std::error::Error for FactoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Db(e) => Some(e),
            Self::Report(e) => Some(e),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for FactoryError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

impl From<ReportError> for FactoryError {
    fn from(e: ReportError) -> Self {
        Self::Report(e)
    }
}

/// Serializes as [`FactoryErrorBody`]: `{ "code": ..., "message": ... }`.
impl Serialize for FactoryError {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        self.to_body().serialize(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_serialize_as_a_stable_code_and_a_message() {
        let e = FactoryError::TaskHasActiveRun {
            task_id: "t1".into(),
            run_id: "r1".into(),
        };
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            serde_json::json!({
                "code": "task_has_active_run",
                "message": "task t1 has an unsettled run r1",
            })
        );
        // The codes are a wire contract (CLI, MCP tools): renaming one must
        // fail here.
        assert_eq!(
            FactoryError::CODES,
            [
                "db",
                "not_found",
                "invalid",
                "workspace_missing",
                "workspace_wrong_repository",
                "workspace_is_lead",
                "workspace_is_worker",
                "task_has_workspace",
                "illegal_factory_status",
                "illegal_stage_move",
                "stage_conflict",
                "dependencies_unmet",
                "lease_held",
                "spawn_refused",
                "illegal_run_status",
                "owner_action_already_done",
                "invalid_report",
                "unknown_role",
                "task_stage_refused",
                "task_has_active_run",
                "factory_not_active",
                "workspace_mismatch",
                "factory_has_active_runs",
                "lead_workspace_in_use",
                "not_awaiting_approval",
                "approval_required",
                "task_restart_refused",
                "run_not_steerable",
                "run_not_silent",
                "review_round_cap",
                "review_loop_not_waiting",
                "review_loop_ask_needs_answer",
                "starter_without_access",
            ]
        );
        let mut codes = FactoryError::CODES.to_vec();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), FactoryError::CODES.len());
        for e in [
            FactoryError::Invalid("x".into()),
            FactoryError::Db(rusqlite::Error::QueryReturnedNoRows),
            FactoryError::Report(ReportError::NoSchema(RoleKind::Lead)),
            FactoryError::FactoryHasActiveRuns {
                factory_id: "f".into(),
                count: 1,
            },
        ] {
            assert!(FactoryError::CODES.contains(&e.code()), "{}", e.code());
        }
    }
}
