//! Factory read models: the compact status snapshot a
//! lead reads after a context reset, workspace membership, the spawn gate
//! and lease conflicts. IO-free.

use serde::{Deserialize, Serialize};

use super::factory::{
    FactoryStatus, LeaseKind, ReviewVerdict, RoleKind, RunStatus, TaskRisk, TaskStage,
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
    /// `in_flight` or `in_review` with no unsettled run: nobody is working it.
    pub stalled: bool,
    /// For an `awaiting_approval` task: the oldest open owner action linked
    /// to it and opened after its latest move into that stage (D32).
    /// Completing it approves the task. `None` in every other stage.
    #[serde(default)]
    pub pending_approval_action_id: Option<i64>,
    /// For an `awaiting_approval` task: the owner's latest "request
    /// changes" note since its latest move into that stage, first line
    /// only. `None` in every other stage.
    #[serde(default)]
    pub changes_requested: Option<String>,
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
    /// A paused draft not started yet: no brief has gone to the lead and
    /// nothing has run. The first resume starts it. Always `false` once the
    /// factory is not paused (an archived or completed draft is not
    /// startable).
    #[serde(default)]
    pub never_started: bool,
}
