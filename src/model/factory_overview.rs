//! Factory overview read models: what the Overview tab, the board cards,
//! the task drawer and the all-factories table read on top of the status
//! snapshot. IO-free; `crate::factory::overview` builds them.
//!
//! Core gives kinds and numbers, never prose: the UI and the CLI turn a
//! [`FactoryHealth`] or a [`WaitsOn`] into a sentence. Every field a later
//! version adds is `#[serde(default)]`, so a client a version apart still
//! reads the payload.

use serde::{Deserialize, Serialize};

use super::factory::{
    DeliveryMode, FactoryStatus, FindingPriority, ReviewVerdict, RoleKind, RunStatus,
};
use super::factory::{LeaseKind, TaskRisk, TaskStage};
use super::factory_review_loop::ReviewRoundRecord;
use super::factory_status::{StallCause, StallInfo};

/// Which sentence a factory's health line is. In precedence order: the
/// first that applies wins (see `crate::factory::overview::health`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthKind {
    /// Owner actions, approval asks or worker questions wait on the owner.
    WaitingOnYou,
    /// Spend reached the budget, or the lead's wakes are held for it.
    Budget,
    /// A task has nobody working it, a run went silent, or the lead did.
    Stalled,
    /// Every worker slot is busy and ready work waits for one.
    Capacity,
    /// Paused (and started before).
    Paused,
    /// A paused draft that was never started.
    NeverStarted,
    /// Completed or archived, or every task is done.
    Done,
    OnTrack,
}

/// The numbers behind a health line. Which fields are set depends on the
/// kind; every other field is `None` or `false`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HealthDetail {
    // ----- waiting_on_you, stalled -----
    /// Items waiting on the owner, or stalled tasks (plus the lead).
    pub count: Option<usize>,
    // ----- waiting_on_you -----
    pub oldest_seconds: Option<i64>,
    /// Distinct tasks the waiting items hold up (see `NeedItem::unblocks`).
    pub blocks_tasks: Option<usize>,
    // ----- budget -----
    pub spent_usd: Option<f64>,
    pub budget_usd: Option<f64>,
    /// The lead's wakes are held for the budget.
    pub held: bool,
    // ----- stalled -----
    pub longest_seconds: Option<i64>,
    /// The cause of the longest stall (`no_run` or `run_silent`).
    pub cause: Option<StallCause>,
    /// The lead itself is silent mid-turn.
    pub lead: bool,
    // ----- capacity -----
    /// Ready items waiting for a slot.
    pub queued: Option<usize>,
    // ----- paused -----
    /// Whether the owner paused it. Never populated: always `None`,
    /// because a pause note does not record who paused. Kept so a later
    /// version can fill it without a payload change.
    pub by_owner: Option<bool>,
    /// Seconds since the factory was paused.
    pub seconds: Option<i64>,
    // ----- on_track -----
    pub eta_seconds: Option<i64>,
}

/// A factory's health: one kind and its numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoryHealth {
    pub kind: HealthKind,
    #[serde(default)]
    pub detail: HealthDetail,
}

/// How fast tasks finish.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pace {
    /// Tasks whose latest move to `done` falls on or after the caller's
    /// local midnight.
    pub done_today: i64,
    /// Tasks moved to `done` on each of the last seven local days, oldest
    /// first; the last is today. Always seven entries.
    pub done_per_day: Vec<i64>,
    /// Median seconds from a task's first run starting to its first move
    /// to `awaiting_approval` (or `done`, if it never waited). `None` with
    /// no such task.
    pub median_to_ready_seconds: Option<i64>,
    /// Seconds until the tasks not yet done are done at the recent pace.
    /// `None` under two done tasks.
    pub eta_seconds: Option<i64>,
}

/// Spend so far and where it is heading.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpendProjection {
    pub spent_usd: f64,
    pub budget_usd: Option<f64>,
    /// Spend at completion: spend so far plus the average cost of a done
    /// task times the tasks not done. `None` under two done tasks.
    pub projected_usd: Option<f64>,
    /// A budget is set and spend, or the projection, exceeds it.
    pub over_budget: bool,
}

/// A review round's reviewers, counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoundTally {
    pub reviewers: usize,
    /// Reviewers whose run completed with a valid report.
    pub reported: usize,
    pub approve: usize,
    pub changes_requested: usize,
    /// Reviewers still working (queued, running or needing attention).
    pub reading: usize,
    /// Reviewers that ended without a report (failed, timed out, stopped)
    /// or never started.
    pub failed: usize,
    /// Blocking findings across the reports (the merged report's, once
    /// merged).
    pub blocking: usize,
    /// The round's verdict: the merged one, else the worst reported.
    pub verdict: Option<ReviewVerdict>,
    /// Blocking findings still open as the task's review loop counts them:
    /// only priorities in the loop's `blocking`, and not since fixed,
    /// declined or deferred. Set on an approval's tally (`NeedItem.review`)
    /// when a loop governs the task; `None` without a loop, or from an
    /// older build: read `blocking` then. `blocking` keeps the raw count
    /// and `verdict` the reviewers' raw verdict.
    pub open_blocking: Option<usize>,
}

/// What a "needs you" item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedKind {
    /// A task's approval ask (the owner action that approves it).
    Approval,
    /// A run waits on a person (`needs_attention`).
    Question,
    /// Any other open owner action.
    Action,
}

/// One thing that waits on the owner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NeedItem {
    pub kind: NeedKind,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub task_title: Option<String>,
    /// The owner action, for `approval` and `action`.
    #[serde(default)]
    pub event_id: Option<i64>,
    /// The run asking, for `question`.
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub chat_session_id: Option<String>,
    /// First line of the action. For a `question`: the first line of what
    /// the run asked (the attention note's `data.question`, else the run
    /// session's newest assistant message), else of the attention note.
    /// At most 160 characters.
    #[serde(default)]
    pub summary: String,
    /// Full text of the action or question, preserving newlines and without
    /// the 160-character summary cap. Absent from older backends (`None`).
    #[serde(default)]
    pub body: Option<String>,
    /// When it started waiting, RFC 3339.
    #[serde(default)]
    pub since: String,
    #[serde(default)]
    pub waiting_seconds: i64,
    /// Tasks not done that this item holds up: those depending on its
    /// task directly, and those whose every unmet dependency chain ends
    /// at it. 0 for an item with no task.
    #[serde(default)]
    pub unblocks: usize,
    #[serde(default)]
    pub pr_number: Option<i64>,
    #[serde(default)]
    pub pr_url: Option<String>,
    /// An approval's latest review round.
    #[serde(default)]
    pub review: Option<RoundTally>,
    /// For an `approval`: approving it also merges the task's PR (the
    /// factory's standing `merge_after_approval` permission). `false` for
    /// other kinds.
    #[serde(default)]
    pub merge_after_approval: bool,
    /// The factory's `budget_reached` owner action. It is listed here, but
    /// the health line reads it as `budget`, not `waiting_on_you`.
    #[serde(default)]
    pub budget_reached: bool,
}

/// Which of a task's acceptance bullets workers and reviewers verified.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AcceptanceProgress {
    pub met: usize,
    /// The task's bullets. 0: the UI hides the meter.
    pub total: usize,
    /// The met bullets' indices (0-based), ascending.
    pub indices: Vec<usize>,
}

/// The run (or review round) in a worker slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneRun {
    /// The lane's representative run: the merge run while it works, else
    /// the newest unsettled run of the round.
    pub run_id: String,
    /// Every run in the lane: one, or a review round's members and merge.
    #[serde(default)]
    pub run_ids: Vec<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub task_title: Option<String>,
    /// The recipe role id.
    pub role: String,
    /// The recipe role's label, else its id.
    #[serde(default)]
    pub role_label: String,
    pub role_kind: RoleKind,
    /// For a review: which review round of the task this is (1-based).
    #[serde(default)]
    pub review_round: Option<u32>,
    #[serde(default)]
    pub backend_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    pub status: RunStatus,
    /// Seconds since the lane's first run started (or was created).
    #[serde(default)]
    pub age_seconds: i64,
    /// What the lane's runs have cost so far.
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub acceptance: AcceptanceProgress,
    /// The run's stall when it is silent.
    #[serde(default)]
    pub stall: Option<StallInfo>,
    /// Joins the webview's live "last action" (core has none).
    #[serde(default)]
    pub chat_session_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    /// A review round's reviewers.
    #[serde(default)]
    pub review: Option<RoundTally>,
}

/// One worker slot. Slots are numbered from 1; a run keeps its slot while
/// it lives (the lowest free slot when it started, replayed from run start
/// order, never stored).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lane {
    pub slot: usize,
    /// `None`: the slot is free.
    #[serde(default)]
    pub run: Option<LaneRun>,
}

/// What the lead is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeadState {
    /// Mid-turn.
    Working,
    /// Idle between wakes.
    WaitingForRun,
    /// The owner stopped it; wakes wait.
    Held,
    /// Spend reached the budget; wakes wait.
    BudgetHeld,
    /// The factory is not active, or the lead has no live run.
    Stopped,
    /// Silent mid-turn.
    Silent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LeadLane {
    pub state: LeadState,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub backend_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub chat_session_id: Option<String>,
    #[serde(default)]
    pub stall: Option<StallInfo>,
}

/// A task by id and title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRef {
    pub id: String,
    pub title: String,
}

/// The one thing an upcoming task waits on. Precedence when several
/// apply: blocked, dependency, owner, lease, slot, ready.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WaitsOn {
    /// Nothing: it starts in this position (1-based) among the ready.
    Ready { position: usize },
    /// Every worker slot is busy.
    Slot,
    /// Dependencies not done yet.
    Dependency { tasks: Vec<TaskRef> },
    /// A lease another task's run holds.
    Lease {
        lease_kind: Option<LeaseKind>,
        resource: String,
        #[serde(default)]
        holder_run_id: Option<String>,
        #[serde(default)]
        holder_task_id: Option<String>,
        #[serde(default)]
        holder_task_title: Option<String>,
    },
    /// An open owner action on the task.
    Owner { event_id: i64 },
    /// Blocked outside the factory.
    Blocked { reason: String },
}

/// A task the lead will take next.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NextItem {
    pub task_id: String,
    pub title: String,
    /// `backlog`, or `in_review` for a review not started yet.
    pub stage: TaskStage,
    pub risk: TaskRisk,
    pub waits_on: WaitsOn,
}

/// A done or awaiting-approval task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinishedItem {
    pub task_id: String,
    pub title: String,
    pub stage: TaskStage,
    /// Its latest move into its stage.
    #[serde(default)]
    pub finished_at: Option<String>,
    /// First run start to `finished_at`. `None` with no run.
    #[serde(default)]
    pub cycle_seconds: Option<i64>,
    #[serde(default)]
    pub fix_rounds: i64,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub pr_number: Option<i64>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub pending_approval_action_id: Option<i64>,
    /// Changes were asked for and the task waits on them.
    #[serde(default)]
    pub changes_requested: bool,
    /// Whether another account's Owner asked, not the machine's owner
    /// (D101). Left out, and `false` from an older host, for the owner's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changes_requested_by_someone_else: bool,
}

/// Tasks in each board column, blocked ones included: the column counts
/// without the task lists of the status snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageCounts {
    pub backlog: usize,
    pub in_flight: usize,
    pub in_review: usize,
    pub awaiting_approval: usize,
    pub done: usize,
}

impl StageCounts {
    /// Count `stages`, one entry per task.
    pub fn of(stages: impl IntoIterator<Item = TaskStage>) -> Self {
        let mut counts = Self::default();
        for stage in stages {
            *match stage {
                TaskStage::Backlog => &mut counts.backlog,
                TaskStage::InFlight => &mut counts.in_flight,
                TaskStage::InReview => &mut counts.in_review,
                TaskStage::AwaitingApproval => &mut counts.awaiting_approval,
                TaskStage::Done => &mut counts.done,
            } += 1;
        }
        counts
    }
}

/// How many done tasks [`FactoryOverview::finished`] lists.
pub const FINISHED_DONE_LIMIT: usize = 50;

/// How many lead decisions [`FactoryOverview::decisions`] lists: the newest ones.
pub const OVERVIEW_DECISIONS_LIMIT: u32 = 200;

/// One numbered lead decision, with its full text and optional reason, for
/// the Overview tab's Lead panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionItem {
    pub event_id: i64,
    #[serde(default)]
    pub seq: Option<i64>,
    #[serde(default)]
    pub task_id: Option<String>,
    /// The full decision text (without the appended `\n\nReason: …` suffix).
    pub text: String,
    /// The `Reason:` the lead gave, when it gave one.
    #[serde(default)]
    pub reason: Option<String>,
    pub created_at: String,
}

/// Everything the Overview tab reads beyond the snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoryOverview {
    pub factory_id: String,
    pub name: String,
    pub status: FactoryStatus,
    #[serde(default)]
    pub never_started: bool,
    pub health: FactoryHealth,
    #[serde(default)]
    pub pace: Pace,
    #[serde(default)]
    pub spend: SpendProjection,
    /// Implement and fix runs holding a worker slot (queued, running or
    /// needing attention): what `max_workers` limits, the snapshot's
    /// `spend.active_workers`.
    #[serde(default)]
    pub workers_busy: usize,
    /// Occupied lanes: worker runs plus review rounds (a round is one).
    /// Can exceed `max_workers`, since reviews take no worker slot.
    #[serde(default)]
    pub lanes_busy: usize,
    #[serde(default)]
    pub max_workers: i64,
    /// Worker slots free for an implement or fix run (`max_workers -
    /// workers_busy`; 0 or less: full).
    #[serde(default)]
    pub capacity_left: i64,
    /// When every worker slot last filled up, RFC 3339; `None` unless the
    /// factory is full now (for "Full since ...").
    #[serde(default)]
    pub full_since: Option<String>,
    /// Seconds since `full_since`.
    #[serde(default)]
    pub full_seconds: Option<i64>,
    #[serde(default)]
    pub done: usize,
    #[serde(default)]
    pub total: usize,
    /// Tasks per board column; they add up to `total`. All zero from an
    /// app that predates it.
    #[serde(default)]
    pub stage_counts: StageCounts,
    /// Seconds since the factory was paused; `None` unless paused.
    #[serde(default)]
    pub paused_seconds: Option<i64>,
    /// Sorted by `unblocks`, most first, then oldest first.
    #[serde(default)]
    pub needs_you: Vec<NeedItem>,
    /// One per slot, slot order; at least `max_workers`.
    #[serde(default)]
    pub lanes: Vec<Lane>,
    pub lead: LeadLane,
    /// The lead's newest decisions (up to [`OVERVIEW_DECISIONS_LIMIT`]),
    /// newest first, with full text and optional reason.
    #[serde(default)]
    pub decisions: Vec<DecisionItem>,
    /// Board order.
    #[serde(default)]
    pub up_next: Vec<NextItem>,
    /// Awaiting approval first (oldest first), then the newest
    /// [`FINISHED_DONE_LIMIT`] done tasks, newest first.
    #[serde(default)]
    pub finished: Vec<FinishedItem>,
    /// Every task with acceptance bullets, by id, for the board cards.
    #[serde(default)]
    pub acceptance: std::collections::BTreeMap<String, AcceptanceProgress>,
    /// What each task not done has cost so far, by id, for the board cards
    /// (tasks with no priced turn are absent; done tasks carry theirs in
    /// `finished`).
    #[serde(default)]
    pub task_cost_usd: std::collections::BTreeMap<String, f64>,
    #[serde(default)]
    pub delivery_mode: DeliveryMode,
    #[serde(default)]
    pub integration_branch: Option<String>,
    #[serde(default)]
    pub pr_number: Option<i64>,
    #[serde(default)]
    pub pr_url: Option<String>,
}

// ----- the task drawer -----

/// One blocking finding, in a story line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryFinding {
    #[serde(default)]
    pub priority: Option<FindingPriority>,
    pub path: String,
    #[serde(default)]
    pub line: Option<i64>,
    /// First line of the failure scenario.
    pub scenario: String,
}

/// One line of a task's story, oldest first by `at`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoryEntry {
    Decision {
        event_id: i64,
        #[serde(default)]
        seq: Option<i64>,
        summary: String,
        /// The `Reason:` the lead gave, when it gave one.
        #[serde(default)]
        reason: Option<String>,
        at: String,
    },
    StageChanged {
        event_id: i64,
        #[serde(default)]
        from: Option<TaskStage>,
        #[serde(default)]
        to: Option<TaskStage>,
        at: String,
    },
    /// An implement or fix run.
    Run {
        run_id: String,
        role: String,
        role_kind: RoleKind,
        /// For a fix run: which fix round (1-based).
        #[serde(default)]
        fix_round: Option<u32>,
        #[serde(default)]
        backend_id: Option<String>,
        #[serde(default)]
        model: Option<String>,
        status: RunStatus,
        #[serde(default)]
        checks_passed: usize,
        #[serde(default)]
        checks_total: usize,
        #[serde(default)]
        unverified: usize,
        #[serde(default)]
        finished_at: Option<String>,
        at: String,
    },
    /// A review round: one review run, or a group and its merge run.
    ReviewRound {
        round: u32,
        run_ids: Vec<String>,
        tally: RoundTally,
        #[serde(default)]
        findings: Vec<StoryFinding>,
        #[serde(default)]
        finished_at: Option<String>,
        at: String,
    },
    OwnerAction {
        event_id: i64,
        summary: String,
        /// It is (or was) the task's approval ask.
        #[serde(default)]
        approval: bool,
        #[serde(default)]
        done_at: Option<String>,
        /// Another account's Owner answered it, not the machine's owner.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        done_by_someone_else: bool,
        at: String,
    },
    ChangeRequest {
        event_id: i64,
        /// First line of the note.
        note: String,
        /// Another account's Owner asked, not the machine's owner.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        by_someone_else: bool,
        at: String,
    },
}

/// What happens to a task next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NextStepKind {
    /// Blocked outside the factory.
    Unblock,
    /// Waits on dependencies.
    Dependencies,
    /// The lead starts it.
    Implement,
    /// A run is working on it.
    Wait,
    /// A review round starts.
    Review,
    /// A fix round addresses findings or the owner's changes.
    Fix,
    /// The owner approves it.
    Approve,
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextStep {
    pub kind: NextStepKind,
    /// Whether the owner will be asked before the task is done. Not a
    /// computed answer: it is `true` for every task not done, because
    /// moving any task to done needs the owner's approval (D32).
    pub owner_asked: bool,
    /// Merging follows the owner's approval (standing permission).
    #[serde(default)]
    pub merge_after_approval: bool,
    #[serde(default)]
    pub risky: bool,
}

/// One bar of the drawer's cost breakdown: `Implement`, `Review 1 ×2`,
/// `Fix 1`. Core gives the parts; `label` is the plain-English default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CostLine {
    pub label: String,
    pub role_kind: RoleKind,
    /// Review and fix rounds (1-based); `None` for implement.
    #[serde(default)]
    pub round: Option<u32>,
    /// Runs in the line (reviewers in a review round).
    #[serde(default)]
    pub runs: usize,
    pub usd: f64,
}

/// One acceptance bullet and whether it was verified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceItem {
    pub text: String,
    pub met: bool,
}

/// How many [`TaskStory::entries`] a story returns: the newest ones.
pub const STORY_ENTRY_LIMIT: usize = 200;

/// Everything the task drawer reads, merged and time-ordered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskStory {
    pub task_id: String,
    pub factory_id: String,
    pub title: String,
    pub stage: TaskStage,
    pub risk: TaskRisk,
    /// Oldest first; the newest [`STORY_ENTRY_LIMIT`] when there are more.
    #[serde(default)]
    pub entries: Vec<StoryEntry>,
    /// Older entries were left out (see [`STORY_ENTRY_LIMIT`]).
    #[serde(default)]
    pub truncated: bool,
    /// The task's unsettled runs (one lane each, a review round as one).
    #[serde(default)]
    pub right_now: Vec<LaneRun>,
    pub next: NextStep,
    #[serde(default)]
    pub cost_by_run: Vec<CostLine>,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub acceptance: AcceptanceProgress,
    #[serde(default)]
    pub acceptance_items: Vec<AcceptanceItem>,
    /// The task's review rounds since its last restart, oldest first, as
    /// the loop engine resolved them (empty before round 1).
    #[serde(default)]
    pub loop_rounds: Vec<ReviewRoundRecord>,
}
