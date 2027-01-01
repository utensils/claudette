//! Factory read models: the compact status snapshot a
//! lead reads after a context reset, workspace membership, the spawn gate
//! and lease conflicts. IO-free.

use serde::{Deserialize, Serialize};

use super::factory::{
    DeliveryMode, FactoryStatus, LeaseKind, ReviewVerdict, RoleKind, RunStatus, TaskRisk, TaskStage,
};

/// How a workspace belongs to a factory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MembershipRole {
    /// The factory's own workspace, where the lead session runs.
    Lead,
    /// A worker workspace attached to one of the factory's tasks.
    Worker,
}

/// The factory a workspace belongs to, if any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryMembership {
    pub factory_id: String,
    /// The factory's status, so guards need no second read.
    pub status: FactoryStatus,
    pub role: MembershipRole,
    /// The task the workspace is attached to. `None` for the lead.
    pub task_id: Option<String>,
}

/// Why a spawn is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpawnBlock {
    /// The factory is not `active` (paused, completed or archived).
    NotActive,
    /// `max_workers` implement/fix runs are already queued, running or
    /// waiting on attention.
    AtCapacity,
    /// Spend has reached `budget_usd`.
    OverBudget,
}

/// The factory's spawn gate at one moment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpawnDecision {
    pub allowed: bool,
    /// The first gate that refused, checked in the order status, capacity,
    /// budget. `None` when `allowed`.
    pub blocked_by: Option<SpawnBlock>,
    pub status: FactoryStatus,
    /// Implement/fix runs in `queued | running | needs_attention`.
    pub active_workers: i64,
    pub max_workers: i64,
    /// `max_workers - active_workers`, never below zero.
    pub capacity_left: i64,
    /// Sum of `turn_usage.cost_usd` over the factory's run sessions, each
    /// session counted once. NULL costs count as zero.
    pub spent_usd: f64,
    pub budget_usd: Option<f64>,
}

/// A lease that blocked an operation, and the run holding it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseConflict {
    pub kind: LeaseKind,
    pub resource: String,
    pub holder_run_id: String,
}

/// One card in the snapshot: no spec, no acceptance bullets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSummary {
    pub id: String,
    pub title: String,
    pub risk: TaskRisk,
    pub blocked: bool,
    pub blocked_reason: Option<String>,
    pub workspace_id: Option<String>,
    pub issue_number: Option<i64>,
    pub issue_url: Option<String>,
    pub pr_number: Option<i64>,
    pub pr_url: Option<String>,
    /// Dependencies not yet `done`.
    pub waiting_on: Vec<String>,
    /// How many fix runs the task has had.
    pub fix_rounds: i64,
    /// Verdict of the newest completed review or merge-review report.
    pub latest_review_verdict: Option<ReviewVerdict>,
    /// `in_flight` or `in_review` with no unsettled run: nobody is working
    /// it. Also `true` when [`Self::stall`] is `no_run` or `run_silent`, so
    /// older readers see a silent run as stalled. Read `stall` for the
    /// cause; this flag is kept for readers that predate it.
    pub stalled: bool,
    /// For an `awaiting_approval` task: the oldest open owner action linked
    /// to it and opened after its latest move into that stage (D32).
    /// Completing it approves the task. `None` in every other stage.
    #[serde(default)]
    pub pending_approval_action_id: Option<i64>,
    /// For an `awaiting_approval` task: the latest "request
    /// changes" note since its latest move into that stage, in full. The
    /// owner's, unless [`Self::changes_requested_by_someone_else`]. `None`
    /// in every other stage.
    #[serde(default)]
    pub changes_requested: Option<String>,
    /// Whether another account's Owner asked, not the machine's owner
    /// (D101). Left out, and `false` from an older host, for the owner's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changes_requested_by_someone_else: bool,
    /// Why the task is not moving and what to do about it, when it is
    /// stuck. `None` for a task that is moving or simply waiting its turn.
    #[serde(default)]
    pub stall: Option<StallInfo>,
    /// The task's review round, 1-based since its last restart, when its
    /// review role runs a loop. `None` without a loop or before round 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_round: Option<u32>,
    /// Where the task's review loop stands. `None` without a loop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_loop_state: Option<ReviewLoopState>,
}

/// Where a task's review loop stands, for the board and the lead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewLoopState {
    /// A review round is out.
    Running,
    /// The last round asked for a fix, and another round may run after it.
    Fixing,
    /// The loop asked the owner (or stopped) and has no answer yet.
    WaitingOnOwner,
    /// The last round found nothing blocking.
    Converged,
    /// The change was accepted with its findings open.
    AcceptedOpen,
    /// A person took the task over: no further rounds.
    Stopped,
}

/// One board column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageColumn {
    pub stage: TaskStage,
    /// Board order; for `done`, the newest [`DONE_COLUMN_LIMIT`] by
    /// `updated_at`, newest first.
    pub tasks: Vec<TaskSummary>,
    /// Tasks in this stage, including any left out of `tasks`.
    pub total: usize,
}

/// How many tasks the snapshot lists in the `done` column.
pub const DONE_COLUMN_LIMIT: usize = 50;
/// How many open owner actions the snapshot lists.
pub const OWNER_ACTION_LIMIT: usize = 100;

/// A run in `queued | running | needs_attention`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub id: String,
    pub task_id: Option<String>,
    pub role: String,
    pub role_kind: RoleKind,
    pub backend_id: Option<String>,
    pub model: Option<String>,
    pub status: RunStatus,
    pub workspace_id: Option<String>,
    pub chat_session_id: Option<String>,
    /// Seconds since `started_at`, or since `created_at` while queued.
    pub age_seconds: i64,
    pub deadline_at: Option<String>,
    pub overdue: bool,
    /// When the run last produced output (see `FactoryRun::activity_at`).
    #[serde(default)]
    pub last_activity_at: Option<String>,
    /// Seconds since `last_activity_at`, for a `running` run.
    #[serde(default)]
    pub silent_seconds: Option<i64>,
    /// A `running` run with no output for at least the silence threshold.
    #[serde(default)]
    pub silent: bool,
}

/// Kind of interactive prompt a subagent is waiting on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingRequestKind {
    Question,
    Plan,
    Approval,
}

impl PendingRequestKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Question => "question",
            Self::Plan => "plan",
            Self::Approval => "approval",
        }
    }
}

/// One pending interactive prompt from a subagent run, surfaced to the factory lead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingSubagentRequest {
    pub run_id: String,
    pub task_id: Option<String>,
    pub role: String,
    pub request_id: String,
    pub kind: PendingRequestKind,
    pub tool_name: String,
    pub input: serde_json::Value,
}

/// Compact summary of one pending subagent prompt, attached to
/// [`FactoryStatusSnapshot`] when live session state has unanswered prompts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRequestSummary {
    pub run_id: String,
    pub request_id: String,
    pub kind: PendingRequestKind,
    pub summary: String,
}

/// A numbered event line (decision or owner action), first line only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventLine {
    pub event_id: i64,
    /// Decision number; `None` for owner actions.
    pub seq: Option<i64>,
    pub task_id: Option<String>,
    pub summary: String,
    pub created_at: String,
}

/// Why a paused factory is paused, when it was not simply paused by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    /// The person who created or last resumed it was removed, or no longer
    /// has the whole machine.
    StarterRemoved,
}

/// Everything a lead needs after a context reset, kept small: ids and
/// one-line summaries, never specs or report bodies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoryStatusSnapshot {
    pub factory_id: String,
    pub name: String,
    pub status: FactoryStatus,
    pub lead_workspace_id: String,
    pub lead_session_id: Option<String>,
    /// Every stage in board order, including empty ones.
    pub stages: Vec<StageColumn>,
    pub active_runs: Vec<RunSummary>,
    /// Open owner actions, newest first, at most [`OWNER_ACTION_LIMIT`].
    pub open_owner_actions: Vec<EventLine>,
    pub open_owner_actions_total: usize,
    /// The most recent decisions, oldest first.
    pub recent_decisions: Vec<EventLine>,
    pub spend: SpawnDecision,
    /// The owner stopped the lead; wakes wait until the owner messages the
    /// lead or resumes the factory ("Lead stopped by you; wakes held").
    #[serde(default)]
    pub lead_wakes_held: bool,
    /// Spend has reached the budget, so the lead is not being woken (but
    /// for one final wake) until the owner raises or clears the budget.
    #[serde(default)]
    pub budget_wakes_held: bool,
    /// The lead's own run has gone silent mid-turn.
    #[serde(default)]
    pub lead_stall: Option<StallInfo>,
    /// The silence threshold this snapshot was computed with, in seconds.
    #[serde(default)]
    pub silence_threshold_seconds: i64,
    /// A paused draft not started yet: no brief has gone to the lead and
    /// nothing has run. The first resume starts it. Always `false` once the
    /// factory is not paused (an archived or completed draft is not
    /// startable).
    #[serde(default)]
    pub never_started: bool,
    /// Why the factory is paused, when it was not simply paused by hand.
    /// Omitted otherwise, and whenever it is not paused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_reason: Option<PauseReason>,
    /// Compact summaries of pending subagent prompts the lead can inspect with
    /// `run_pending_requests` and answer with `run_respond`. Populated from live
    /// session state when non-empty; omitted when empty for backwards compatibility.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_requests: Vec<PendingRequestSummary>,
    #[serde(default)]
    pub delivery_mode: DeliveryMode,
    #[serde(default)]
    pub integration_branch: Option<String>,
    #[serde(default)]
    pub pr_number: Option<i64>,
    #[serde(default)]
    pub pr_url: Option<String>,
}

/// The default for how long a running agent may produce no output before
/// it counts as silent. The app setting
/// [`SILENCE_THRESHOLD_SETTING`] overrides it.
pub const DEFAULT_SILENCE_THRESHOLD_SECONDS: i64 = 600;
/// The smallest silence threshold the setting may choose.
pub const MIN_SILENCE_THRESHOLD_SECONDS: i64 = 30;
/// The app setting (seconds) that overrides the silence threshold.
pub const SILENCE_THRESHOLD_SETTING: &str = "factory_silence_threshold_seconds";

/// Why a task (or the lead) is stuck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StallCause {
    /// In flight or in review with no unsettled run: nobody is working it.
    NoRun,
    /// A run is `running` but has produced no output for too long.
    RunSilent,
    /// Ready to start but a lease it needs is held by another run.
    WaitingOnLease,
    /// An owner action (approval or a question) is open on it, or a run on
    /// it waits on a person.
    WaitingOnOwner,
}

/// What can be done about a stall. The first in a list is the suggestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StallAction {
    /// Start a fix round on the last implement or fix run
    /// (`factory_run_resume` with [`StallDetail::resume_run_id`]).
    Resume,
    /// Put the task back in the backlog for the lead to hand out again
    /// (a stage move to `backlog`).
    Reassign,
    /// Start the task over (`factory_task_restart`).
    Restart,
    /// Steer a short "are you still there" message into the silent run's
    /// running turn (`factory_run_nudge`).
    Nudge,
    /// Open the run's session.
    OpenSession,
    /// Stop the run (`factory_run_stop`).
    Stop,
    /// Nothing to do but wait for the holder to finish.
    WaitForLease,
    /// Answer the open owner action, or the run's question in its session.
    AnswerOwnerAction,
    /// Approve the task (complete its approval action).
    Approve,
}

/// How the task's last run ended, for a `no_run` stall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LastRunEnd {
    Completed,
    Failed,
    /// Failed because its turn ended twice without a report.
    MissingReport,
    TimedOut,
    Stopped,
}

/// The facts behind a stall, so the UI and CLI can write the sentence
/// without re-deriving them. Which fields are set depends on the cause;
/// every other field is `None`, `false` or empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StallDetail {
    // ----- no_run -----
    /// How the task's newest run ended, when it had one.
    pub last_run_end: Option<LastRunEnd>,
    /// The task's newest run, when it had one.
    pub last_run_id: Option<String>,
    /// The newest settled implement or fix run, which `Resume` resumes.
    pub resume_run_id: Option<String>,
    /// The task has no workspace, or its workspace row is gone.
    pub workspace_gone: bool,
    // ----- run_silent (and waiting_on_owner for a run in needs_attention) -----
    pub run_id: Option<String>,
    pub session_id: Option<String>,
    pub workspace_id: Option<String>,
    pub silent_seconds: Option<i64>,
    pub deadline_at: Option<String>,
    /// Seconds until `deadline_at`; negative once past.
    pub deadline_in_seconds: Option<i64>,
    // ----- waiting_on_lease -----
    pub lease_kind: Option<LeaseKind>,
    /// The leased resource; for a hot file, its repo-relative path.
    pub lease_resource: Option<String>,
    pub holder_run_id: Option<String>,
    pub holder_task_id: Option<String>,
    /// The holder's session, which `OpenSession` opens.
    pub holder_session_id: Option<String>,
    // ----- waiting_on_owner -----
    /// The open owner actions linked to the task, oldest first.
    pub owner_action_ids: Vec<i64>,
    /// The open action is the task's approval ask (else a question).
    pub approval: bool,
}

/// Why something is stuck, since when, and what to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StallInfo {
    pub cause: StallCause,
    /// When the condition began, RFC 3339.
    pub since: String,
    /// Seconds from `since` to the snapshot.
    pub seconds: i64,
    #[serde(default)]
    pub detail: StallDetail,
    /// What can be done; the first is the suggestion.
    #[serde(default)]
    pub actions: Vec<StallAction>,
}
