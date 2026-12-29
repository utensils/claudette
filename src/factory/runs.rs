//! Runs: planning (gate and leases, all or none), starting, attention,
//! settling (first writer wins, leases released), report validation, the
//! spawn gate, deadlines and reconciliation.
//!
//! Lifecycle: `queued` (planned, leases held, no session yet) -> `running`
//! (session attached) <-> `needs_attention` -> one of `completed | failed |
//! stopped | timed_out`. A `queued` run whose spawner died before starting
//! it is failed by [`reconcile`] once it is older than the grace period,
//! which releases its leases.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::agent_host::deadline::{DeadlineState, deadline_state};
use crate::db::Database;
use crate::model::{
    FactoryRun, FactoryTask, RecipeAgent, ReviewerReport, RoleKind, RunStatus, SpawnBlock,
    SpawnDecision, TaskStage, WorkerReport,
};

use super::leases::{is_worker_kind, required_leases};
use super::outcome::{
    AttachOutcome, PlanRunOutcome, RunPlan, RunTransitionOutcome, StartRunOutcome,
};
use super::review_merge::accounting;
use super::state::workspace_error;
use super::{FactoryError, ReportError, Result, parse_time, truncate_chars};

/// Statuses a run can still be settled from.
const ACTIVE: &[RunStatus] = &[
    RunStatus::Queued,
    RunStatus::Running,
    RunStatus::NeedsAttention,
];

/// The error stored on a run that completed without a valid report.
pub const MISSING_REPORT: &str = "missing_report";
/// The error stored on a run [`reconcile`] failed.
pub const SESSION_GONE: &str = "session_gone";
/// How long a `queued` run may wait for its session before [`reconcile`]
/// fails it.
pub const QUEUED_RUN_GRACE: chrono::Duration = chrono::Duration::minutes(5);
/// Largest report stored, as serialized JSON. A larger one fails the run.
pub const MAX_REPORT_BYTES: usize = 64 * 1024;
/// Longest error or stop reason stored, in characters; longer ones are cut.
pub const MAX_ERROR_CHARS: usize = 2000;
/// `data.event` of the owner action written when the budget refuses a plan.
pub const BUDGET_REACHED: &str = "budget_reached";

// ----- reads -----

pub fn get_run(db: &Database, run_id: &str) -> Result<FactoryRun> {
    db.get_factory_run(run_id)?
        .ok_or_else(|| FactoryError::not_found("run", run_id))
}

/// A factory's runs, oldest first.
pub fn list_runs(db: &Database, factory_id: &str) -> Result<Vec<FactoryRun>> {
    Ok(db.list_factory_runs(factory_id)?)
}

/// A task's runs, oldest first.
pub fn list_runs_for_task(db: &Database, task_id: &str) -> Result<Vec<FactoryRun>> {
    Ok(db.list_factory_runs_for_task(task_id)?)
}

/// The newest unsettled run bound to a chat session: how a session's tool
/// call (say, `report_submit`) finds the run it belongs to.
pub fn run_for_session(db: &Database, chat_session_id: &str) -> Result<Option<FactoryRun>> {
    Ok(db.active_factory_run_for_session(chat_session_id)?)
}

// ----- reports -----

/// A validated run report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "report", rename_all = "snake_case")]
pub enum Report {
    /// From implement and fix runs.
    Worker(WorkerReport),
    /// From review and merge-review runs.
    Reviewer(ReviewerReport),
}

impl Report {
    /// The report in its wire shape, as stored in `factory_runs.report_json`.
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Worker(r) => serde_json::to_value(r),
            Self::Reviewer(r) => serde_json::to_value(r),
        }
        .expect("report types always serialize")
    }
}

/// Validate `json` against the report schema of `role_kind`: implement and
/// fix runs return a `WorkerReport`, review and merge-review runs a
/// `ReviewerReport`. Unknown fields are rejected. The lead has no schema.
///
/// A review run's report may not carry the merge-only fields (`raisedBy`,
/// `sources`, `dropped`). A merge-review report is only checked for shape
/// here; [`validate_run_report`] accounts for its finding ids.
pub fn validate_report(
    role_kind: RoleKind,
    json: &serde_json::Value,
) -> std::result::Result<Report, ReportError> {
    let invalid = |message: String| ReportError::Invalid { role_kind, message };
    let shape = |e: serde_json::Error| invalid(e.to_string());
    match role_kind {
        RoleKind::Implement | RoleKind::Fix => WorkerReport::deserialize(json)
            .map(Report::Worker)
            .map_err(shape),
        RoleKind::Review => {
            let report = ReviewerReport::deserialize(json).map_err(shape)?;
            accounting::refuse_merge_fields(&report).map_err(invalid)?;
            Ok(Report::Reviewer(report))
        }
        RoleKind::MergeReview => ReviewerReport::deserialize(json)
            .map(Report::Reviewer)
            .map_err(shape),
        RoleKind::Lead => Err(ReportError::NoSchema(role_kind)),
    }
}

/// Validate the report `run` submitted: [`validate_report`], and for a
/// merge-review run the accounting of the reviewer finding ids stamped for
/// it (`review_merge::accounting`), which also sets each finding's
/// `raisedBy`. The returned report is the one to store, and is at most
/// [`MAX_REPORT_BYTES`] as stored (checked after `raisedBy` is filled in).
/// A report that fails is `FactoryError::Report`.
pub fn validate_run_report(
    db: &Database,
    run: &FactoryRun,
    json: &serde_json::Value,
) -> Result<Report> {
    let report = accounted_report(db, run, json)?;
    let size = report.to_json().to_string().len();
    if size > MAX_REPORT_BYTES {
        return Err(FactoryError::Report(ReportError::Invalid {
            role_kind: run.role_kind,
            message: format!(
                "the report is {size} bytes once `raisedBy` is filled in; the limit is \
                 {MAX_REPORT_BYTES} bytes. Shorten it and call report_submit again."
            ),
        }));
    }
    Ok(report)
}

/// [`validate_run_report`] without the size check.
fn accounted_report(db: &Database, run: &FactoryRun, json: &serde_json::Value) -> Result<Report> {
    match validate_report(run.role_kind, json).map_err(FactoryError::Report)? {
        Report::Reviewer(report) if run.role_kind == RoleKind::MergeReview => {
            Ok(Report::Reviewer(accounting::check(db, run, report)?))
        }
        other => Ok(other),
    }
}

// ----- the spawn gate -----

/// The factory's spawn gate: status `active`, fewer than `max_workers`
/// implement/fix runs queued, running or needing attention, and spend below
/// `budget_usd`. `plan_run` re-checks the same gate inside its transaction.
pub fn can_spawn(db: &Database, factory_id: &str) -> Result<SpawnDecision> {
    db.factory_spawn_decision(factory_id)?
        .ok_or_else(|| FactoryError::not_found("factory", factory_id))
}

// ----- planning and starting -----

/// What the lead (through the orchestrator) asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanRun {
    pub factory_id: String,
    /// Required for every kind but `lead`, which must have none.
    pub task_id: Option<String>,
    pub role_kind: RoleKind,
    /// The recipe role id. Must name a role of that kind in the factory's
    /// recipe (not checked for `lead`).
    pub role_id: String,
    pub agent: RecipeAgent,
    pub permission: Option<String>,
    /// RFC 3339; stored normalized to UTC.
    pub deadline_at: Option<String>,
    /// Why the lead picked this role and agent.
    pub choice_reason: Option<String>,
    /// For reviews and merges: the run they review.
    pub parent_run_id: Option<String>,
    /// The repository is on a case-insensitive filesystem: hot-file keys
    /// are lowercased so two spellings of one file collide.
    pub case_insensitive_paths: bool,
}

/// The stage a run of `kind` needs its task in, and the move it makes:
/// - implement: `backlog` (dependencies done) -> `in_flight`, or already
///   `in_flight`;
/// - fix: `in_review | awaiting_approval` -> `in_flight`, or already
///   `in_flight`;
/// - review: `in_flight` -> `in_review`, or already `in_review`;
/// - merge_review: any stage, no move.
///
/// Returns the move (if any) and whether dependencies must be done.
pub fn stage_rule(
    kind: RoleKind,
    task: &FactoryTask,
) -> Result<(Option<(TaskStage, TaskStage)>, bool)> {
    use TaskStage::*;
    let rule = match (kind, task.stage) {
        (RoleKind::Implement, Backlog) => Some((Some((Backlog, InFlight)), true)),
        (RoleKind::Implement | RoleKind::Fix, InFlight) => Some((None, false)),
        (RoleKind::Fix, InReview | AwaitingApproval) => Some((Some((task.stage, InFlight)), false)),
        (RoleKind::Review, InFlight) => Some((Some((InFlight, InReview)), false)),
        (RoleKind::Review, InReview) => Some((None, false)),
        (RoleKind::MergeReview, _) => Some((None, false)),
        _ => None,
    };
    rule.ok_or_else(|| FactoryError::TaskStageRefused {
        task_id: task.id.clone(),
        stage: task.stage,
        role_kind: kind,
    })
}

/// Plan a run, all or none, in one transaction that reads the factory and
/// task itself: checks the role is in the recipe, the task's stage suits
/// the role (see [`stage_rule`]) and its dependencies are done when leaving
/// backlog; passes the spawn gate (every kind but `lead`; only
/// implement/fix count against `max_workers`); takes the leases (see
/// `leases`); inserts the `queued` run; and moves the task's stage with a
/// `stage_changed` event. Any refusal writes nothing. A refusal for budget
/// also opens one owner action (`data.event = "budget_reached"`) if none is
/// open.
pub fn plan_run(db: &Database, req: PlanRun) -> Result<FactoryRun> {
    plan_run_as(db, req, uuid::Uuid::new_v4().to_string())
}

/// [`plan_run`] with the run id chosen by the caller (a review group names
/// its members before planning them). The id must be new.
pub fn plan_run_as(db: &Database, req: PlanRun, run_id: String) -> Result<FactoryRun> {
    let role_kind = req.role_kind;
    if req.role_id.trim().is_empty() {
        return Err(FactoryError::Invalid("role_id is empty".into()));
    }
    match (role_kind, &req.task_id) {
        (RoleKind::Lead, Some(_)) => {
            return Err(FactoryError::Invalid("a lead run has no task".into()));
        }
        (RoleKind::Lead, None) | (_, Some(_)) => {}
        (_, None) => {
            return Err(FactoryError::Invalid(format!(
                "a {role_kind} run needs a task"
            )));
        }
    }
    let deadline_at = req
        .deadline_at
        .as_deref()
        .map(|d| {
            parse_time(d)
                .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Micros, true))
                .ok_or_else(|| FactoryError::Invalid(format!("deadline_at {d:?} is not RFC 3339")))
        })
        .transpose()?;
    let factory_id = req.factory_id.clone();
    let task_id = req.task_id.clone();
    let outcome = db.plan_factory_run(&factory_id, task_id.as_deref(), |factory, task| {
        if role_kind != RoleKind::Lead
            && !factory
                .recipe
                .roles
                .iter()
                .any(|r| r.id == req.role_id && r.kind == role_kind)
        {
            return Err(FactoryError::UnknownRole {
                role_id: req.role_id.clone(),
                role_kind,
            });
        }
        let (stage_move, require_deps_done) = match task {
            Some(t) => stage_rule(role_kind, t)?,
            None => (None, false),
        };
        let leases = required_leases(
            role_kind,
            task,
            &factory.repository_id,
            req.case_insensitive_paths,
        )?;
        let run = FactoryRun {
            id: run_id,
            factory_id: factory.id.clone(),
            task_id: req.task_id,
            role: req.role_id,
            role_kind,
            parent_run_id: req.parent_run_id,
            workspace_id: None,
            chat_session_id: None,
            backend_id: req.agent.backend_id,
            model: req.agent.model,
            effort: req.agent.effort,
            permission: req.permission,
            status: RunStatus::Queued,
            choice_reason: req.choice_reason,
            deadline_at,
            report: None,
            error: None,
            started_at: None,
            finished_at: None,
            created_at: String::new(),
            last_activity_at: None,
        };
        Ok::<_, FactoryError>(RunPlan {
            run,
            leases,
            gate: role_kind != RoleKind::Lead,
            count_capacity: is_worker_kind(role_kind),
            stage_move,
            require_deps_done,
        })
    })?;
    match outcome {
        PlanRunOutcome::Planned(run) => Ok(*run),
        PlanRunOutcome::LeaseHeld(conflict) => Err(FactoryError::LeaseHeld(conflict)),
        PlanRunOutcome::Refused(decision) => {
            if decision.blocked_by == Some(SpawnBlock::OverBudget) {
                let body = super::budget_hold::owner_action_body(
                    decision.spent_usd,
                    decision.budget_usd.unwrap_or_default(),
                );
                db.add_owner_action_once(&factory_id, BUDGET_REACHED, &body)?;
            }
            Err(FactoryError::SpawnRefused(decision))
        }
        PlanRunOutcome::DependenciesUnmet(unmet) => Err(FactoryError::DependenciesUnmet {
            task_id: task_id.unwrap_or_default(),
            unmet,
        }),
        PlanRunOutcome::FactoryNotFound => Err(FactoryError::not_found("factory", &factory_id)),
        PlanRunOutcome::TaskNotFound => Err(FactoryError::not_found(
            "task",
            task_id.as_deref().unwrap_or_default(),
        )),
    }
}

/// The workspace for a `queued` run exists but is still being set up: link
/// it to the run and its task now, so the task's worker is known as one
/// before the run starts. Refused as `state::attach_workspace` is. If the
/// run settles without starting, settling it undoes the link.
pub fn attach_provisioning(db: &Database, run_id: &str, workspace_id: &str) -> Result<FactoryTask> {
    match db.attach_provisioning_workspace(run_id, workspace_id)? {
        AttachOutcome::Attached(task) => Ok(*task),
        AttachOutcome::Refused(problem) => {
            let run = get_run(db, run_id)?;
            Err(workspace_error(
                problem,
                run.task_id.as_deref().unwrap_or_default(),
                workspace_id,
            ))
        }
        AttachOutcome::NotFound => {
            let run = get_run(db, run_id)?;
            Err(FactoryError::IllegalRunStatus {
                run_id: run_id.to_string(),
                status: run.status,
                action: "attach a workspace to",
            })
        }
    }
}

/// A `queued` run's session is up: in one transaction, check the factory is
/// still `active`, attach the workspace to the run's task if it has none
/// (same checks as `state::attach_workspace`) or check it is the task's,
/// take the workspace lease for implement/fix runs, move the run to
/// `running` with its workspace and session, and write `run_spawned`. Any
/// refusal writes nothing; the caller should then settle the run.
pub fn mark_running(
    db: &Database,
    run_id: &str,
    workspace_id: &str,
    chat_session_id: &str,
) -> Result<FactoryRun> {
    let run = get_run(db, run_id)?;
    match db.start_factory_run(
        run_id,
        workspace_id,
        chat_session_id,
        is_worker_kind(run.role_kind),
    )? {
        StartRunOutcome::Started(run) => {
            // A run that just started is not silent.
            Ok(stamp_after_transition(db, *run))
        }
        StartRunOutcome::WrongStatus(run) => Err(FactoryError::IllegalRunStatus {
            run_id: run_id.to_string(),
            status: run.status,
            action: "start",
        }),
        StartRunOutcome::LeaseHeld(conflict) => Err(FactoryError::LeaseHeld(conflict)),
        StartRunOutcome::FactoryNotActive(status) => Err(FactoryError::FactoryNotActive {
            factory_id: run.factory_id,
            status,
        }),
        StartRunOutcome::Workspace(problem) => Err(workspace_error(
            problem,
            run.task_id.as_deref().unwrap_or_default(),
            workspace_id,
        )),
        StartRunOutcome::WorkspaceMismatch { task_workspace } => {
            Err(FactoryError::WorkspaceMismatch {
                task_id: run.task_id.unwrap_or_default(),
                task_workspace_id: task_workspace,
                workspace_id: workspace_id.to_string(),
            })
        }
        StartRunOutcome::NotFound => Err(FactoryError::not_found("run", run_id)),
    }
}

fn transition(
    db: &Database,
    run_id: &str,
    from: RunStatus,
    to: RunStatus,
    action: &'static str,
) -> Result<FactoryRun> {
    match db.set_factory_run_status(run_id, &[from], to)? {
        RunTransitionOutcome::Changed(run) => Ok(run),
        RunTransitionOutcome::Unchanged(run) => Err(FactoryError::IllegalRunStatus {
            run_id: run_id.to_string(),
            status: run.status,
            action,
        }),
        RunTransitionOutcome::NotFound => Err(FactoryError::not_found("run", run_id)),
    }
}

/// `running` -> `needs_attention` (the session is waiting on a person).
pub fn mark_needs_attention(db: &Database, run_id: &str) -> Result<FactoryRun> {
    transition(
        db,
        run_id,
        RunStatus::Running,
        RunStatus::NeedsAttention,
        "flag for attention",
    )
}

/// `needs_attention` -> `running`. The answer is activity: the silence
/// clock restarts.
pub fn clear_needs_attention(db: &Database, run_id: &str) -> Result<FactoryRun> {
    let run = transition(
        db,
        run_id,
        RunStatus::NeedsAttention,
        RunStatus::Running,
        "clear attention on",
    )?;
    Ok(stamp_after_transition(db, run))
}

/// Stamp `run`'s activity now, after a transition that already committed,
/// and return the row as stored. A failed stamp is logged, never returned:
/// the transition stands, and the next tick's flush or the fallback to
/// `started_at` covers it.
fn stamp_after_transition(db: &Database, run: FactoryRun) -> FactoryRun {
    match touch_activity(db, &run.id, Utc::now()).and_then(|_| get_run(db, &run.id)) {
        Ok(stamped) => stamped,
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                run_id = %run.id,
                error = %e,
                "could not stamp a run's activity"
            );
            run
        }
    }
}

/// Move an unsettled run's `last_activity_at` forward to `at`. Never moves
/// it back, and leaves settled runs alone. Returns whether it changed.
pub fn touch_activity(db: &Database, run_id: &str, at: DateTime<Utc>) -> Result<bool> {
    Ok(db.touch_factory_run_activity(run_id, &super::stall::stamp(at))?)
}

// ----- settling -----

/// How a run ended.
#[derive(Debug, Clone, PartialEq)]
pub enum RunOutcome {
    /// The agent finished. Every kind but `lead` must carry a report that
    /// validates against its role's schema and fits in
    /// [`MAX_REPORT_BYTES`], or the run is settled `failed` (error
    /// [`MISSING_REPORT`], or `report_too_large`). A lead's report is
    /// ignored.
    Completed {
        report: Option<serde_json::Value>,
    },
    /// `error` is cut to [`MAX_ERROR_CHARS`].
    Failed {
        error: String,
    },
    /// `reason` is cut to [`MAX_ERROR_CHARS`].
    Stopped {
        reason: Option<String>,
    },
    TimedOut,
}

/// The result of [`settle_run`].
#[derive(Debug, Clone, PartialEq)]
pub struct SettleResult {
    /// The run as stored after the call.
    pub run: FactoryRun,
    /// `false` when the run was already settled: nothing was written and
    /// `run` is the earlier writer's result.
    pub newly_settled: bool,
}

/// Settle a run: store its terminal status with the validated report or
/// the error, release its leases and write one `run_settled` event, all in
/// one transaction. The first writer wins; a later call changes nothing and
/// returns `newly_settled: false`.
pub fn settle_run(db: &Database, run_id: &str, outcome: RunOutcome) -> Result<SettleResult> {
    let run = get_run(db, run_id)?;
    let mut extra = None;
    let cut = |s: String| truncate_chars(&s, MAX_ERROR_CHARS);
    let (status, report, error) = match outcome {
        RunOutcome::Completed { report } => match (run.role_kind, report) {
            (RoleKind::Lead, _) => (RunStatus::Completed, None, None),
            (_, None) => (RunStatus::Failed, None, Some(MISSING_REPORT.to_string())),
            (_, Some(json)) => {
                let too_large = |size: usize| {
                    Some(format!(
                        "report_too_large: {size} bytes (max {MAX_REPORT_BYTES})"
                    ))
                };
                let size = json.to_string().len();
                if size > MAX_REPORT_BYTES {
                    (RunStatus::Failed, None, too_large(size))
                } else {
                    match accounted_report(db, &run, &json).map(|valid| valid.to_json()) {
                        // The stored report can be larger than the one
                        // submitted: `raisedBy` is filled in.
                        Ok(stored) if stored.to_string().len() > MAX_REPORT_BYTES => {
                            (RunStatus::Failed, None, too_large(stored.to_string().len()))
                        }
                        Ok(stored) => (RunStatus::Completed, Some(stored), None),
                        Err(FactoryError::Report(e)) => {
                            extra = Some(serde_json::json!({
                                "report_error": cut(e.to_string()),
                            }));
                            (RunStatus::Failed, None, Some(MISSING_REPORT.to_string()))
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
        },
        RunOutcome::Failed { error } => (RunStatus::Failed, None, Some(cut(error))),
        RunOutcome::Stopped { reason } => (RunStatus::Stopped, None, reason.map(cut)),
        RunOutcome::TimedOut => (RunStatus::TimedOut, None, None),
    };
    settle_expected(
        db,
        run_id,
        ACTIVE,
        status,
        report.as_ref(),
        error.as_deref(),
        extra.as_ref(),
    )
}

fn settle_expected(
    db: &Database,
    run_id: &str,
    expected: &[RunStatus],
    status: RunStatus,
    report: Option<&serde_json::Value>,
    error: Option<&str>,
    extra: Option<&serde_json::Value>,
) -> Result<SettleResult> {
    match db.settle_factory_run(run_id, expected, status, report, error, extra)? {
        RunTransitionOutcome::Changed(run) => Ok(SettleResult {
            run,
            newly_settled: true,
        }),
        RunTransitionOutcome::Unchanged(run) => Ok(SettleResult {
            run,
            newly_settled: false,
        }),
        RunTransitionOutcome::NotFound => Err(FactoryError::not_found("run", run_id)),
    }
}

// ----- deadlines and reconciliation -----

/// Unsettled runs, in every factory, whose `deadline_at` is before `now`.
/// A deadline that does not parse is logged and skipped. The caller
/// settles them (`RunOutcome::TimedOut`).
pub fn overdue_runs(db: &Database, now: DateTime<Utc>) -> Result<Vec<FactoryRun>> {
    Ok(db
        .list_active_factory_runs(None)?
        .into_iter()
        .filter(|run| is_overdue(run, now))
        .collect())
}

pub(crate) fn is_overdue(run: &FactoryRun, now: DateTime<Utc>) -> bool {
    match deadline_state(run.deadline_at.as_deref(), now) {
        DeadlineState::Passed => true,
        DeadlineState::None | DeadlineState::Ahead => false,
        DeadlineState::Unreadable => {
            tracing::warn!(
                target: "claudette::factory",
                run_id = %run.id,
                deadline = %run.deadline_at.as_deref().unwrap_or_default(),
                "factory run deadline does not parse; ignoring it"
            );
            false
        }
    }
}

/// What the orchestrator knows about live sessions when it reconciles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSessions {
    /// Chat sessions alive at `captured_at`.
    pub session_ids: HashSet<String>,
    /// When `session_ids` was captured. A run started at or after this is
    /// never failed: its session may simply be newer than the snapshot.
    pub captured_at: DateTime<Utc>,
    /// Runs whose spawn is in progress (say, a slow worktree setup). They
    /// are never failed for staying `queued` too long.
    pub spawning_run_ids: HashSet<String>,
}

/// [`reconcile_with_grace`] with [`QUEUED_RUN_GRACE`].
pub fn reconcile(
    db: &Database,
    live: &LiveSessions,
    now: DateTime<Utc>,
) -> Result<Vec<FactoryRun>> {
    reconcile_with_grace(db, live, now, QUEUED_RUN_GRACE)
}

/// Fail, with error [`SESSION_GONE`], every unsettled run whose session is
/// gone:
/// - `running` and `needs_attention` runs started before
///   `live.captured_at` whose `chat_session_id` is not in
///   `live.session_ids`;
/// - `queued` runs created more than `grace` before `now` (their spawner
///   died before starting them), unless listed in `live.spawning_run_ids`.
///
/// A run whose `started_at` does not parse is left alone. Each settle
/// expects the status this call observed, so a run that moved meanwhile is
/// left alone too. Returns the runs this call settled; their leases are
/// released.
pub fn reconcile_with_grace(
    db: &Database,
    live: &LiveSessions,
    now: DateTime<Utc>,
    grace: chrono::Duration,
) -> Result<Vec<FactoryRun>> {
    let mut settled = Vec::new();
    for run in db.list_active_factory_runs(None)? {
        if let Some(run) = reconcile_one(db, &run, live, now, grace)? {
            settled.push(run);
        }
    }
    Ok(settled)
}

/// Reconcile one run as observed by the caller. Returns the run if this
/// call settled it.
fn reconcile_one(
    db: &Database,
    observed: &FactoryRun,
    live: &LiveSessions,
    now: DateTime<Utc>,
    grace: chrono::Duration,
) -> Result<Option<FactoryRun>> {
    // A run the orchestrator is still spawning is never reconciled, whatever
    // its status: it stays in the set past `mark_running`, until its session
    // is live.
    if live.spawning_run_ids.contains(&observed.id) {
        return Ok(None);
    }
    // A lead run lives as long as its factory (D22/D23): only completing or
    // archiving the factory settles it, never a missing session.
    if observed.role_kind == RoleKind::Lead {
        return Ok(None);
    }
    let why = match observed.status {
        RunStatus::Queued => {
            // An unparseable stamp is treated as old: fail closed.
            let stale = parse_time(&observed.created_at).is_none_or(|t| t + grace < now);
            if !stale {
                return Ok(None);
            }
            "queued_expired"
        }
        RunStatus::Running | RunStatus::NeedsAttention => {
            let started_before_snapshot = observed
                .started_at
                .as_deref()
                .and_then(parse_time)
                .is_some_and(|t| t < live.captured_at);
            if !started_before_snapshot {
                return Ok(None);
            }
            let alive = observed
                .chat_session_id
                .as_ref()
                .is_some_and(|s| live.session_ids.contains(s));
            if alive {
                return Ok(None);
            }
            "session_not_live"
        }
        _ => return Ok(None),
    };
    let result = settle_expected(
        db,
        &observed.id,
        &[observed.status],
        RunStatus::Failed,
        None,
        Some(SESSION_GONE),
        Some(&serde_json::json!({ "reconcile": why })),
    )?;
    Ok(result.newly_settled.then_some(result.run))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::state::{attach_workspace, pause_factory, resume_factory};
    use crate::factory::test_support::*;
    use crate::model::{Factory, FactoryEventKind, LeaseKind};

    const WORKER: &str = r#"{"status":"completed","prUrl":null,"branch":"b",
        "checks":[],"decisions":[],"unverified":[],"summary":"done"}"#;
    const REVIEWER: &str = r#"{"verdict":"approve","blocking":[],"nits":[],
        "risksChecked":[],"summary":"ok"}"#;

    fn json(s: &str) -> serde_json::Value {
        serde_json::from_str(s).unwrap()
    }

    fn leases(db: &Database, f: &Factory) -> Vec<(LeaseKind, String, String)> {
        let mut l: Vec<_> = db
            .list_factory_leases(&f.id)
            .unwrap()
            .into_iter()
            .map(|l| (l.kind, l.resource, l.run_id))
            .collect();
        l.sort_by(|a, b| (a.0.as_str(), &a.1).cmp(&(b.0.as_str(), &b.1)));
        l
    }

    fn events(
        db: &Database,
        f: &Factory,
        kind: FactoryEventKind,
    ) -> Vec<crate::model::FactoryEvent> {
        db.list_factory_events(&f.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == kind)
            .collect()
    }

    fn settled_events(db: &Database, f: &Factory) -> usize {
        events(db, f, FactoryEventKind::RunSettled).len()
    }

    fn completed(report: &str) -> RunOutcome {
        RunOutcome::Completed {
            report: Some(json(report)),
        }
    }

    fn counts(db: &Database) -> (i64, i64, i64, Vec<String>) {
        let stages = db
            .conn()
            .prepare("SELECT stage FROM factory_tasks ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|s| s.unwrap())
            .collect();
        (
            count(db, "factory_runs"),
            count(db, "factory_leases"),
            count(db, "factory_events"),
            stages,
        )
    }

    fn at(s: &str) -> DateTime<Utc> {
        parse_time(s).unwrap()
    }

    fn live(sessions: &[&str], captured_at: DateTime<Utc>) -> LiveSessions {
        LiveSessions {
            session_ids: sessions.iter().map(|s| s.to_string()).collect(),
            captured_at,
            spawning_run_ids: HashSet::new(),
        }
    }

    // ----- reports -----

    #[test]
    fn reports_validate_against_their_role_kinds_schema() {
        for kind in [RoleKind::Implement, RoleKind::Fix] {
            assert!(matches!(
                validate_report(kind, &json(WORKER)),
                Ok(Report::Worker(_))
            ));
            assert!(matches!(
                validate_report(kind, &json(REVIEWER)),
                Err(ReportError::Invalid { .. })
            ));
        }
        for kind in [RoleKind::Review, RoleKind::MergeReview] {
            assert!(matches!(
                validate_report(kind, &json(REVIEWER)),
                Ok(Report::Reviewer(_))
            ));
            assert!(matches!(
                validate_report(kind, &json(WORKER)),
                Err(ReportError::Invalid { .. })
            ));
        }
        assert_eq!(
            validate_report(RoleKind::Lead, &json(WORKER)),
            Err(ReportError::NoSchema(RoleKind::Lead))
        );
        let mut extra = json(WORKER);
        extra["extra"] = true.into();
        assert!(validate_report(RoleKind::Implement, &extra).is_err());
    }

    // ----- planning: stages, roles, leases -----

    #[test]
    fn each_role_kind_plans_only_from_its_stages_and_moves_the_task_with_the_run() {
        use TaskStage::*;
        // (kind, stage before, stage after) for every allowed combination.
        let allowed = [
            (RoleKind::Implement, Backlog, InFlight),
            (RoleKind::Implement, InFlight, InFlight),
            (RoleKind::Fix, InFlight, InFlight),
            (RoleKind::Fix, InReview, InFlight),
            (RoleKind::Fix, AwaitingApproval, InFlight),
            (RoleKind::Review, InFlight, InReview),
            (RoleKind::Review, InReview, InReview),
            (RoleKind::MergeReview, Backlog, Backlog),
            (RoleKind::MergeReview, InFlight, InFlight),
            (RoleKind::MergeReview, InReview, InReview),
            (RoleKind::MergeReview, AwaitingApproval, AwaitingApproval),
            (RoleKind::MergeReview, Done, Done),
        ];
        for kind in [
            RoleKind::Implement,
            RoleKind::Fix,
            RoleKind::Review,
            RoleKind::MergeReview,
        ] {
            for &stage in TaskStage::ALL {
                let (db, f) = db_with_factory();
                let t = force_stage(&db, &add_task(&db, &f, "t"), stage);
                let want = allowed.iter().find(|a| a.0 == kind && a.1 == stage);
                let before = counts(&db);
                let result = plan_run(&db, plan(&f, Some(&t), kind));
                match want {
                    Some(&(_, _, after)) => {
                        let run = result.unwrap_or_else(|e| panic!("{kind} from {stage}: {e}"));
                        assert_eq!(db.get_factory_task(&t.id).unwrap().unwrap().stage, after);
                        let moves = events(&db, &f, FactoryEventKind::StageChanged);
                        if after == stage {
                            assert!(moves.is_empty());
                        } else {
                            assert_eq!(moves.len(), 1);
                            assert_eq!(moves[0].run_id.as_deref(), Some(run.id.as_str()));
                            assert_eq!(
                                moves[0].data,
                                Some(
                                    serde_json::json!({"from": stage.as_str(), "to": after.as_str()})
                                )
                            );
                        }
                    }
                    None => {
                        assert!(
                            matches!(&result, Err(FactoryError::TaskStageRefused { stage: s, role_kind: k, .. }) if *s == stage && *k == kind),
                            "{kind} from {stage}: {result:?}"
                        );
                        assert_eq!(counts(&db), before);
                    }
                }
            }
        }
    }

    #[test]
    fn implement_from_backlog_needs_every_dependency_done_and_writes_nothing_otherwise() {
        let (db, f) = db_with_factory();
        let a = add_task(&db, &f, "a");
        let b = add_task_with(&db, &f, "b", &[&a.id], &["src/b.rs"]);
        let before = counts(&db);
        assert!(matches!(
            plan_run(&db, plan(&f, Some(&b), RoleKind::Implement)),
            Err(FactoryError::DependenciesUnmet { unmet, .. }) if unmet == vec![a.id.clone()]
        ));
        assert_eq!(counts(&db), before);
        force_stage(&db, &a, TaskStage::Done);
        plan_ok(&db, &f, Some(&b), RoleKind::Implement);
    }

    #[test]
    fn plan_reads_the_task_inside_its_transaction() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        // The caller's copy is stale: hot files were added after it read the task.
        let stale = t.clone();
        crate::factory::state::update_task(
            &db,
            &t.id,
            crate::factory::state::TaskPatch {
                hot_files: Some(vec!["src/new.rs".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        let run = plan_ok(&db, &f, Some(&stale), RoleKind::Implement);
        assert!(leases(&db, &f).contains(&(LeaseKind::HotFile, "r1:src/new.rs".into(), run.id)));
    }

    #[test]
    fn the_role_must_be_in_the_recipe_with_that_kind() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let before = counts(&db);
        for req in [
            PlanRun {
                role_id: "nope".into(),
                ..plan(&f, Some(&t), RoleKind::Implement)
            },
            // "review" exists, but as a review role.
            PlanRun {
                role_id: "review".into(),
                ..plan(&f, Some(&t), RoleKind::Implement)
            },
        ] {
            assert!(matches!(
                plan_run(&db, req),
                Err(FactoryError::UnknownRole { .. })
            ));
        }
        assert_eq!(counts(&db), before);
        // The lead role is not looked up.
        plan_ok(&db, &f, None, RoleKind::Lead);
    }

    #[test]
    fn an_implement_run_is_queued_with_its_task_and_hot_file_leases() {
        let (db, f) = db_with_factory();
        let t = add_task_with(&db, &f, "t", &[], &["src/a.rs", "src/b.rs"]);
        let mut req = plan(&f, Some(&t), RoleKind::Implement);
        req.deadline_at = Some("2026-11-25T01:00:00+01:00".into());
        req.agent.model = Some("opus".into());
        let run = plan_run(&db, req).unwrap();
        assert_eq!(run.status, RunStatus::Queued);
        assert_eq!(
            run.deadline_at.as_deref(),
            Some("2026-11-25T00:00:00.000000Z")
        );
        assert_eq!(
            (run.model.as_deref(), run.choice_reason.as_deref()),
            (Some("opus"), Some("test"))
        );
        assert_eq!(
            leases(&db, &f),
            vec![
                (LeaseKind::HotFile, "r1:src/a.rs".into(), run.id.clone()),
                (LeaseKind::HotFile, "r1:src/b.rs".into(), run.id.clone()),
                (LeaseKind::Task, t.id.clone(), run.id.clone()),
            ]
        );
    }

    #[test]
    fn a_fix_run_on_a_task_with_a_workspace_also_takes_the_workspace_lease() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let t = attach_workspace(&db, &t.id, "w1").unwrap();
        let t = force_stage(&db, &t, TaskStage::InReview);
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Fix);
        assert_eq!(
            leases(&db, &f),
            vec![
                (LeaseKind::Task, t.id.clone(), run.id.clone()),
                (LeaseKind::Workspace, "w1".into(), run.id.clone()),
            ]
        );
    }

    #[test]
    fn reviews_take_no_leases_and_do_not_block_each_other() {
        let (db, f) = db_with_factory();
        let t = add_task_with(&db, &f, "t", &[], &["src/a.rs"]);
        let t = attach_workspace(&db, &t.id, "w1").unwrap();
        let worker = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let before = leases(&db, &f);
        plan_ok(&db, &f, Some(&t), RoleKind::Review);
        plan_ok(&db, &f, Some(&t), RoleKind::Review);
        plan_ok(&db, &f, Some(&t), RoleKind::MergeReview);
        assert_eq!(leases(&db, &f), before);
        assert!(before.iter().all(|l| l.2 == worker.id));
    }

    #[test]
    fn a_held_lease_refuses_the_plan_names_the_holder_and_writes_nothing() {
        let (db, f) = db_with_factory();
        let a = add_task_with(&db, &f, "a", &[], &["src/shared.rs"]);
        // The conflict is on b's last lease, so earlier ones would be partial rows.
        let b = add_task_with(&db, &f, "b", &[], &["src/own.rs", "./src/shared.rs"]);
        let holder = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
        let before = counts(&db);
        let err = plan_run(&db, plan(&f, Some(&b), RoleKind::Implement)).unwrap_err();
        match err {
            FactoryError::LeaseHeld(c) => {
                assert_eq!(c.kind, LeaseKind::HotFile);
                assert_eq!(c.resource, "r1:src/shared.rs");
                assert_eq!(c.holder_run_id, holder.id);
            }
            other => panic!("{other:?}"),
        }
        // Nothing written: no run, no lease, no event, and b is still in backlog.
        assert_eq!(counts(&db), before);
    }

    #[test]
    fn one_implementer_per_task() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let first = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        for kind in [RoleKind::Implement, RoleKind::Fix] {
            assert!(matches!(
                plan_run(&db, plan(&f, Some(&t), kind)),
                Err(FactoryError::LeaseHeld(c)) if c.kind == LeaseKind::Task && c.holder_run_id == first.id
            ));
        }
    }

    #[test]
    fn hot_file_keys_fold_case_only_when_asked() {
        let (db, f) = db_with_factory();
        db.conn()
            .execute("UPDATE factories SET max_workers = 9", [])
            .unwrap();
        let a = add_task_with(&db, &f, "a", &[], &["src/A.rs"]);
        let b = add_task_with(&db, &f, "b", &[], &["SRC/a.rs"]);
        plan_ok(&db, &f, Some(&a), RoleKind::Implement);
        plan_ok(&db, &f, Some(&b), RoleKind::Implement);
        let c = add_task_with(&db, &f, "c", &[], &["src/b.rs"]);
        let d = add_task_with(&db, &f, "d", &[], &["Src/B.rs"]);
        let mut req = plan(&f, Some(&c), RoleKind::Implement);
        req.case_insensitive_paths = true;
        plan_run(&db, req.clone()).unwrap();
        req.task_id = Some(d.id.clone());
        assert!(
            matches!(plan_run(&db, req), Err(FactoryError::LeaseHeld(c)) if c.resource == "r1:src/b.rs")
        );
    }

    #[test]
    fn plan_validates_its_request() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let other = crate::factory::state::create_factory(&db, new_factory("w3")).unwrap();
        let foreign = add_task(&db, &other, "x");
        let bad = |req: PlanRun| plan_run(&db, req).unwrap_err();
        assert!(matches!(
            bad(plan(&f, None, RoleKind::Implement)),
            FactoryError::Invalid(_)
        ));
        assert!(matches!(
            bad(plan(&f, Some(&t), RoleKind::Lead)),
            FactoryError::Invalid(_)
        ));
        assert!(matches!(
            bad(plan(&f, Some(&foreign), RoleKind::Review)),
            FactoryError::NotFound { .. }
        ));
        assert!(matches!(
            bad(PlanRun {
                role_id: " ".into(),
                ..plan(&f, Some(&t), RoleKind::Implement)
            }),
            FactoryError::Invalid(_)
        ));
        assert!(matches!(
            bad(PlanRun {
                deadline_at: Some("soon".into()),
                ..plan(&f, Some(&t), RoleKind::Implement)
            }),
            FactoryError::Invalid(_)
        ));
        assert!(matches!(
            bad(PlanRun {
                factory_id: "nope".into(),
                ..plan(&f, Some(&t), RoleKind::Implement)
            }),
            FactoryError::NotFound { .. }
        ));
        assert_eq!(count(&db, "factory_runs"), 0);
        // The lead's own run needs no task and passes no gate.
        pause_factory(&db, &f.id).unwrap();
        assert_eq!(
            plan_ok(&db, &f, None, RoleKind::Lead).role_kind,
            RoleKind::Lead
        );
    }

    #[test]
    fn two_connections_racing_to_plan_one_task_get_exactly_one_run() {
        for _ in 0..5 {
            let (_dir, path, f) = file_db_with_factory();
            let t = add_task_with(&open(&path), &f, "t", &[], &["src/a.rs"]);
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let (path, f, t, barrier) =
                        (path.clone(), f.clone(), t.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        let db = open(&path);
                        barrier.wait();
                        plan_run(&db, plan(&f, Some(&t), RoleKind::Implement))
                    })
                })
                .collect();
            let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
            let wins: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
            assert_eq!(wins.len(), 1, "{results:?}");
            assert!(results.iter().any(
                |r| matches!(r, Err(FactoryError::LeaseHeld(c)) if c.holder_run_id == wins[0].id)
            ));
            let db = open(&path);
            assert_eq!(count(&db, "factory_runs"), 1);
            assert_eq!(count(&db, "factory_leases"), 2);
            assert_eq!(events(&db, &f, FactoryEventKind::StageChanged).len(), 1);
        }
    }

    // ----- the spawn gate -----

    #[test]
    fn max_workers_counts_unsettled_implement_and_fix_runs_only() {
        let (db, f) = db_with_factory(); // max_workers = 2
        let tasks: Vec<_> = (0..4)
            .map(|i| add_task(&db, &f, &format!("t{i}")))
            .collect();
        let r0 = plan_ok(&db, &f, Some(&tasks[0]), RoleKind::Implement);
        let t1 = force_stage(&db, &tasks[1], TaskStage::InReview);
        let r1 = plan_ok(&db, &f, Some(&t1), RoleKind::Fix);
        mark_running(&db, &r1.id, "w1", "s1").unwrap();
        mark_needs_attention(&db, &r1.id).unwrap();
        let d = can_spawn(&db, &f.id).unwrap();
        assert_eq!(
            (d.allowed, d.blocked_by, d.active_workers, d.capacity_left),
            (false, Some(SpawnBlock::AtCapacity), 2, 0)
        );
        assert!(matches!(
            plan_run(&db, plan(&f, Some(&tasks[2]), RoleKind::Implement)),
            Err(FactoryError::SpawnRefused(d)) if d.blocked_by == Some(SpawnBlock::AtCapacity)
        ));
        // Reviews do not take a slot and are not refused at capacity.
        plan_ok(&db, &f, Some(&tasks[0]), RoleKind::Review);
        plan_ok(&db, &f, Some(&tasks[0]), RoleKind::MergeReview);
        assert_eq!(can_spawn(&db, &f.id).unwrap().active_workers, 2);
        // Settling frees the slot.
        settle_run(&db, &r0.id, RunOutcome::Stopped { reason: None }).unwrap();
        let d = can_spawn(&db, &f.id).unwrap();
        assert_eq!((d.allowed, d.active_workers, d.capacity_left), (true, 1, 1));
        plan_ok(&db, &f, Some(&tasks[2]), RoleKind::Implement);
    }

    #[test]
    fn two_planners_cannot_both_take_the_last_slot() {
        for _ in 0..5 {
            let (_dir, path, f) = file_db_with_factory();
            let db = open(&path);
            db.conn()
                .execute("UPDATE factories SET max_workers = 1", [])
                .unwrap();
            let a = add_task(&db, &f, "a");
            let b = add_task(&db, &f, "b");
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = [a, b]
                .into_iter()
                .map(|t| {
                    let (path, f, barrier) = (path.clone(), f.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        let db = open(&path);
                        barrier.wait();
                        plan_run(&db, plan(&f, Some(&t), RoleKind::Implement))
                    })
                })
                .collect();
            let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
            assert_eq!(
                results.iter().filter(|r| r.is_ok()).count(),
                1,
                "{results:?}"
            );
            assert!(
                results
                    .iter()
                    .any(|r| matches!(r, Err(FactoryError::SpawnRefused(_))))
            );
        }
    }

    #[test]
    fn only_an_active_factory_spawns() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let t2 = force_stage(&db, &add_task(&db, &f, "t2"), TaskStage::InFlight);
        pause_factory(&db, &f.id).unwrap();
        assert_eq!(
            can_spawn(&db, &f.id).unwrap().blocked_by,
            Some(SpawnBlock::NotActive)
        );
        for (task, kind) in [(&t, RoleKind::Implement), (&t2, RoleKind::Review)] {
            assert!(matches!(
                plan_run(&db, plan(&f, Some(task), kind)),
                Err(FactoryError::SpawnRefused(d)) if d.blocked_by == Some(SpawnBlock::NotActive)
            ));
        }
        assert!(matches!(
            can_spawn(&db, "nope"),
            Err(FactoryError::NotFound { .. })
        ));
    }

    #[test]
    fn budget_counts_run_and_lead_sessions_once_from_the_factorys_creation() {
        let (db, f) = db_with_factory();
        db.conn()
            .execute(
                "UPDATE factories SET budget_usd = 4.0, lead_session_id = 'lead-s'",
                [],
            )
            .unwrap();
        let t = add_task(&db, &f, "t");
        let other = crate::factory::state::create_factory(&db, new_factory("w3")).unwrap();
        let ot = add_task(&db, &other, "x");
        let impl_run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        mark_running(&db, &impl_run.id, "w1", "s1").unwrap();
        settle_run(&db, &impl_run.id, completed(WORKER)).unwrap();
        // The review moves the task to in_review; the fix round resumes the
        // implement session, which must not double-count.
        let review = plan_ok(&db, &f, Some(&t), RoleKind::Review);
        mark_running(&db, &review.id, "w1", "s2").unwrap();
        let fix = plan_ok(&db, &f, Some(&t), RoleKind::Fix);
        mark_running(&db, &fix.id, "w1", "s1").unwrap();
        let foreign = plan_ok(&db, &other, Some(&ot), RoleKind::Implement);
        mark_running(&db, &foreign.id, "w2", "s9").unwrap();
        let after = |secs: i64| {
            (parse_time(&f.created_at).unwrap() + chrono::Duration::seconds(secs)).to_rfc3339()
        };
        for (m, s, c, when) in [
            ("m1", "s1", Some(1.0), after(1)),
            ("m2", "s1", None, after(2)),
            ("m3", "s2", Some(1.5), after(3)),
            ("m4", "s9", Some(100.0), after(4)),
            ("m5", "unrelated", Some(100.0), after(5)),
            ("m6", "lead-s", Some(0.5), after(6)),
            // The lead session's turns from before the factory existed.
            ("m7", "lead-s", Some(100.0), after(-60)),
            // SQLite's own timestamp format parses too.
            (
                "m8",
                "lead-s",
                Some(100.0),
                "2000-01-01 00:00:00".to_string(),
            ),
        ] {
            let mut u = usage(m, s, c);
            u.created_at = when;
            db.upsert_turn_usage(&u).unwrap();
        }
        let d = can_spawn(&db, &f.id).unwrap();
        assert_eq!(
            (d.spent_usd, d.budget_usd, d.allowed),
            (3.0, Some(4.0), true)
        );
        let mut u = usage("m9", "s2", Some(1.0));
        u.created_at = after(9);
        db.upsert_turn_usage(&u).unwrap();
        let d = can_spawn(&db, &f.id).unwrap();
        assert_eq!(
            (d.spent_usd, d.blocked_by),
            (4.0, Some(SpawnBlock::OverBudget))
        );
    }

    #[test]
    fn a_budget_refusal_opens_one_owner_action_however_often_it_happens() {
        let (db, f) = db_with_factory();
        db.conn()
            .execute("UPDATE factories SET budget_usd = 0.0", [])
            .unwrap();
        let a = add_task(&db, &f, "a");
        let b = add_task(&db, &f, "b");
        for t in [&a, &b, &a] {
            assert!(matches!(
                plan_run(&db, plan(&f, Some(t), RoleKind::Implement)),
                Err(FactoryError::SpawnRefused(d)) if d.blocked_by == Some(SpawnBlock::OverBudget)
            ));
        }
        let open = crate::factory::journal::list_open_owner_actions(&db, &f.id).unwrap();
        assert_eq!(open.len(), 1);
        assert!(open[0].body.starts_with("Budget reached"));
        assert_eq!(
            open[0].data,
            Some(serde_json::json!({"event": BUDGET_REACHED}))
        );
        // Once the owner closes it, the next refusal opens a new one.
        crate::factory::journal::complete_owner_action(&db, &f.id, open[0].id, "raised").unwrap();
        assert!(plan_run(&db, plan(&f, Some(&a), RoleKind::Implement)).is_err());
        assert_eq!(
            crate::factory::journal::list_open_owner_actions(&db, &f.id)
                .unwrap()
                .len(),
            1
        );
        // Nothing else was written.
        assert_eq!(count(&db, "factory_runs"), 0);
    }

    // ----- running -----

    #[test]
    fn mark_running_attaches_the_workspace_takes_its_lease_and_logs_the_spawn() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let started = mark_running(&db, &run.id, "w1", "s1").unwrap();
        assert_eq!(started.status, RunStatus::Running);
        assert_eq!(
            (
                started.workspace_id.as_deref(),
                started.chat_session_id.as_deref()
            ),
            (Some("w1"), Some("s1"))
        );
        assert!(started.started_at.is_some());
        assert_eq!(
            db.get_factory_task(&t.id)
                .unwrap()
                .unwrap()
                .workspace_id
                .as_deref(),
            Some("w1")
        );
        assert!(leases(&db, &f).contains(&(LeaseKind::Workspace, "w1".into(), run.id.clone())));
        let spawned = events(&db, &f, FactoryEventKind::RunSpawned);
        assert_eq!(spawned.len(), 1);
        assert_eq!(spawned[0].run_id.as_deref(), Some(run.id.as_str()));
        assert!(matches!(
            mark_running(&db, &run.id, "w1", "s1"),
            Err(FactoryError::IllegalRunStatus {
                status: RunStatus::Running,
                ..
            })
        ));
        assert!(matches!(
            mark_running(&db, "nope", "w1", "s1"),
            Err(FactoryError::NotFound { .. })
        ));
    }

    #[test]
    fn mark_running_requires_the_tasks_workspace_or_one_it_may_attach() {
        let (db, f) = db_with_factory();
        let a = add_task(&db, &f, "a");
        let b = add_task(&db, &f, "b");
        let ra = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
        mark_running(&db, &ra.id, "w1", "s1").unwrap();
        // A review of a must run in a's workspace.
        let review = plan_ok(&db, &f, Some(&a), RoleKind::Review);
        assert!(matches!(
            mark_running(&db, &review.id, "w2", "s2"),
            Err(FactoryError::WorkspaceMismatch { task_workspace_id, .. }) if task_workspace_id == "w1"
        ));
        mark_running(&db, &review.id, "w1", "s3").unwrap();
        // b has no workspace: w1 is a's, lead is the factory's lead, other is
        // in another repository, nope does not exist.
        let rb = plan_ok(&db, &f, Some(&b), RoleKind::Implement);
        let before = counts(&db);
        let r = mark_running(&db, &rb.id, "w1", "sb");
        assert!(
            matches!(r, Err(FactoryError::WorkspaceIsWorker { .. })),
            "{r:?}"
        );
        let r = mark_running(&db, &rb.id, "lead", "sb");
        assert!(
            matches!(r, Err(FactoryError::WorkspaceIsLead { .. })),
            "{r:?}"
        );
        let r = mark_running(&db, &rb.id, "other", "sb");
        assert!(
            matches!(r, Err(FactoryError::WorkspaceWrongRepository { .. })),
            "{r:?}"
        );
        let r = mark_running(&db, &rb.id, "nope", "sb");
        assert!(
            matches!(r, Err(FactoryError::WorkspaceMissing { .. })),
            "{r:?}"
        );
        assert_eq!(counts(&db), before);
        let rb = db.get_factory_run(&rb.id).unwrap().unwrap();
        assert_eq!((rb.status, rb.chat_session_id), (RunStatus::Queued, None));
        assert_eq!(
            db.get_factory_task(&b.id).unwrap().unwrap().workspace_id,
            None
        );
    }

    #[test]
    fn a_provisioning_workspace_is_linked_until_an_unstarted_run_settles() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let ws = |id: &str| db.get_factory_task(id).unwrap().unwrap().workspace_id;
        let failed = || RunOutcome::Failed { error: "x".into() };

        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        attach_provisioning(&db, &run.id, "w1").unwrap();
        assert_eq!(ws(&t.id).as_deref(), Some("w1"));
        settle_run(&db, &run.id, failed()).unwrap();
        assert_eq!(ws(&t.id), None);
        assert_eq!(get_run(&db, &run.id).unwrap().workspace_id, None);
        assert!(matches!(
            attach_provisioning(&db, &run.id, "w1"),
            Err(FactoryError::IllegalRunStatus { .. })
        ));

        // Once started, the task keeps its workspace whatever the outcome,
        // and a retry that fails before starting does not take it away.
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        attach_provisioning(&db, &run.id, "w1").unwrap();
        mark_running(&db, &run.id, "w1", "s1").unwrap();
        settle_run(&db, &run.id, failed()).unwrap();
        assert_eq!(ws(&t.id).as_deref(), Some("w1"));
        let retry = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        settle_run(&db, &retry.id, failed()).unwrap();
        assert_eq!(ws(&t.id).as_deref(), Some("w1"));
    }

    #[test]
    fn mark_running_refuses_a_workspace_lease_another_run_holds() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        // A stray lease on w2 from another run.
        let other = plan_ok(&db, &f, None, RoleKind::Lead);
        db.insert_factory_lease(&crate::model::FactoryLease {
            kind: LeaseKind::Workspace,
            resource: "w2".into(),
            factory_id: f.id.clone(),
            run_id: other.id.clone(),
            acquired_at: "2026-11-25T00:00:00Z".into(),
        })
        .unwrap();
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let before = counts(&db);
        assert!(matches!(
            mark_running(&db, &run.id, "w2", "s2"),
            Err(FactoryError::LeaseHeld(c)) if c.resource == "w2" && c.holder_run_id == other.id
        ));
        assert_eq!(counts(&db), before);
        assert_eq!(
            db.get_factory_run(&run.id).unwrap().unwrap().status,
            RunStatus::Queued
        );
        // The attach rolled back with the refusal.
        assert_eq!(
            db.get_factory_task(&t.id).unwrap().unwrap().workspace_id,
            None
        );
    }

    #[test]
    fn a_run_queued_before_a_pause_does_not_start() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        pause_factory(&db, &f.id).unwrap();
        assert!(matches!(
            mark_running(&db, &run.id, "w1", "s1"),
            Err(FactoryError::FactoryNotActive {
                status: crate::model::FactoryStatus::Paused,
                ..
            })
        ));
        assert_eq!(
            db.get_factory_run(&run.id).unwrap().unwrap().status,
            RunStatus::Queued
        );
        resume_factory(&db, &f.id).unwrap();
        mark_running(&db, &run.id, "w1", "s1").unwrap();
    }

    #[test]
    fn attention_moves_only_between_running_and_needs_attention() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        assert!(matches!(
            mark_needs_attention(&db, &run.id),
            Err(FactoryError::IllegalRunStatus {
                status: RunStatus::Queued,
                ..
            })
        ));
        mark_running(&db, &run.id, "w1", "s1").unwrap();
        assert_eq!(
            mark_needs_attention(&db, &run.id).unwrap().status,
            RunStatus::NeedsAttention
        );
        assert!(matches!(
            mark_needs_attention(&db, &run.id),
            Err(FactoryError::IllegalRunStatus { .. })
        ));
        assert_eq!(
            clear_needs_attention(&db, &run.id).unwrap().status,
            RunStatus::Running
        );
        assert!(matches!(
            clear_needs_attention(&db, &run.id),
            Err(FactoryError::IllegalRunStatus { .. })
        ));
        assert!(matches!(
            clear_needs_attention(&db, "nope"),
            Err(FactoryError::NotFound { .. })
        ));
    }

    #[test]
    fn run_for_session_finds_the_newest_unsettled_run() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let first = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        mark_running(&db, &first.id, "w1", "s1").unwrap();
        settle_run(&db, &first.id, completed(WORKER)).unwrap();
        assert_eq!(run_for_session(&db, "s1").unwrap(), None);
        let review = plan_ok(&db, &f, Some(&t), RoleKind::Review);
        let fix = plan_ok(&db, &f, Some(&t), RoleKind::Fix);
        mark_running(&db, &fix.id, "w1", "s1").unwrap();
        assert_eq!(
            run_for_session(&db, "s1").unwrap().map(|r| r.id),
            Some(fix.id.clone())
        );
        assert_eq!(run_for_session(&db, "nope").unwrap(), None);
        let ids: Vec<_> = list_runs_for_task(&db, &t.id)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, [first.id, review.id, fix.id]);
        assert_eq!(list_runs(&db, &f.id).unwrap().len(), 3);
        assert!(matches!(
            get_run(&db, "nope"),
            Err(FactoryError::NotFound { .. })
        ));
    }

    // ----- settling -----

    #[test]
    fn settle_is_first_writer_wins_and_releases_leases_once() {
        let (db, f) = db_with_factory();
        let t = add_task_with(&db, &f, "t", &[], &["src/a.rs"]);
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        mark_running(&db, &run.id, "w1", "s1").unwrap();
        let first = settle_run(&db, &run.id, completed(WORKER)).unwrap();
        assert!(first.newly_settled);
        assert_eq!(first.run.status, RunStatus::Completed);
        assert_eq!(first.run.report, Some(json(WORKER)));
        assert!(first.run.finished_at.is_some());
        assert!(leases(&db, &f).is_empty());
        for late in [
            RunOutcome::Failed {
                error: "late".into(),
            },
            RunOutcome::TimedOut,
            RunOutcome::Stopped { reason: None },
            completed(WORKER),
        ] {
            let again = settle_run(&db, &run.id, late).unwrap();
            assert!(!again.newly_settled);
            assert_eq!(again.run, first.run);
        }
        assert_eq!(settled_events(&db, &f), 1);
        assert!(matches!(
            settle_run(&db, "nope", RunOutcome::TimedOut),
            Err(FactoryError::NotFound { .. })
        ));
        // The task can be planned again now.
        plan_ok(&db, &f, Some(&t), RoleKind::Implement);
    }

    #[test]
    fn concurrent_settles_have_exactly_one_winner_and_one_event() {
        for _ in 0..5 {
            let (_dir, path, f) = file_db_with_factory();
            let db = open(&path);
            let t = add_task(&db, &f, "t");
            let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
            mark_running(&db, &run.id, "w1", "s1").unwrap();
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = [completed(WORKER), RunOutcome::TimedOut]
                .into_iter()
                .map(|o| {
                    let (path, id, barrier) = (path.clone(), run.id.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        let db = open(&path);
                        barrier.wait();
                        settle_run(&db, &id, o).unwrap()
                    })
                })
                .collect();
            let results: Vec<SettleResult> =
                handles.into_iter().map(|h| h.join().unwrap()).collect();
            assert_eq!(results.iter().filter(|r| r.newly_settled).count(), 1);
            assert_eq!(results[0].run, results[1].run);
            assert_eq!(settled_events(&db, &f), 1);
            assert_eq!(count(&db, "factory_leases"), 0);
        }
    }

    #[test]
    fn completing_without_a_valid_report_fails_the_run() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let missing = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let r = settle_run(&db, &missing.id, RunOutcome::Completed { report: None }).unwrap();
        assert_eq!(
            (r.run.status, r.run.error.as_deref(), r.run.report),
            (RunStatus::Failed, Some(MISSING_REPORT), None)
        );

        // A reviewer report from a worker is not a valid worker report.
        let wrong = plan_ok(&db, &f, Some(&t), RoleKind::Fix);
        let r = settle_run(&db, &wrong.id, completed(REVIEWER)).unwrap();
        assert_eq!(
            (r.run.status, r.run.error.as_deref(), r.run.report),
            (RunStatus::Failed, Some(MISSING_REPORT), None)
        );
        let data = events(&db, &f, FactoryEventKind::RunSettled)
            .pop()
            .unwrap()
            .data
            .unwrap();
        assert_eq!(data["status"], "failed");
        assert!(
            data["report_error"]
                .as_str()
                .unwrap()
                .contains("invalid fix report")
        );

        // merge_review uses the reviewer schema.
        let merge = plan_ok(&db, &f, Some(&t), RoleKind::MergeReview);
        let r = settle_run(&db, &merge.id, completed(REVIEWER)).unwrap();
        assert_eq!(
            (r.run.status, r.run.report),
            (RunStatus::Completed, Some(json(REVIEWER)))
        );
    }

    #[test]
    fn a_lead_run_completes_with_or_without_a_report_and_stores_none() {
        let (db, f) = db_with_factory();
        for outcome in [completed(WORKER), RunOutcome::Completed { report: None }] {
            let lead = plan_ok(&db, &f, None, RoleKind::Lead);
            let r = settle_run(&db, &lead.id, outcome).unwrap().run;
            assert_eq!(
                (r.status, r.report, r.error),
                (RunStatus::Completed, None, None)
            );
        }
    }

    #[test]
    fn an_oversized_report_fails_the_run_and_long_errors_are_cut() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let mut big = json(WORKER);
        big["summary"] = "x".repeat(MAX_REPORT_BYTES).into();
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let r = settle_run(&db, &run.id, RunOutcome::Completed { report: Some(big) })
            .unwrap()
            .run;
        assert_eq!((r.status, r.report), (RunStatus::Failed, None));
        assert!(r.error.unwrap().starts_with("report_too_large: "));
        // Exactly at the limit is stored.
        let mut fits = json(WORKER);
        let room = MAX_REPORT_BYTES - json(WORKER).to_string().len();
        fits["summary"] = "y".repeat(room + "done".len()).into();
        assert_eq!(fits.to_string().len(), MAX_REPORT_BYTES);
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let r = settle_run(&db, &run.id, RunOutcome::Completed { report: Some(fits) })
            .unwrap()
            .run;
        assert_eq!(r.status, RunStatus::Completed);

        for outcome in [
            RunOutcome::Failed {
                error: "é".repeat(5000),
            },
            RunOutcome::Stopped {
                reason: Some("é".repeat(5000)),
            },
        ] {
            let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
            let r = settle_run(&db, &run.id, outcome).unwrap().run;
            assert_eq!(r.error.unwrap().chars().count(), MAX_ERROR_CHARS);
        }
    }

    #[test]
    fn failed_stopped_and_timed_out_store_their_error() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        for (outcome, status, error) in [
            (
                RunOutcome::Failed {
                    error: "crash".into(),
                },
                RunStatus::Failed,
                Some("crash"),
            ),
            (
                RunOutcome::Stopped {
                    reason: Some("owner".into()),
                },
                RunStatus::Stopped,
                Some("owner"),
            ),
            (RunOutcome::TimedOut, RunStatus::TimedOut, None),
        ] {
            let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
            let r = settle_run(&db, &run.id, outcome).unwrap().run;
            assert_eq!((r.status, r.error.as_deref()), (status, error));
        }
    }

    // ----- deadlines and reconciliation -----

    #[test]
    fn overdue_runs_compare_parsed_times_across_factories() {
        let (db, f) = db_with_factory();
        let other = crate::factory::state::create_factory(&db, new_factory("w3")).unwrap();
        let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
        let ot = force_stage(&db, &add_task(&db, &other, "o"), TaskStage::InReview);
        let with_deadline = |f: &Factory, t: &crate::model::FactoryTask, d: Option<&str>| {
            plan_run(
                &db,
                PlanRun {
                    deadline_at: d.map(Into::into),
                    ..plan(f, Some(t), RoleKind::Review)
                },
            )
            .unwrap()
        };
        let late = with_deadline(&f, &t, Some("2026-11-25T10:00:00Z"));
        let late_other = with_deadline(&other, &ot, Some("2026-11-25T11:00:00+01:00"));
        with_deadline(&f, &t, Some("2026-11-25T10:00:01Z"));
        with_deadline(&f, &t, None);
        let settled = with_deadline(&f, &t, Some("2026-11-25T09:00:00Z"));
        settle_run(&db, &settled.id, RunOutcome::TimedOut).unwrap();
        // Same instant, different spelling than the DB's microsecond stamp.
        let mut ids: Vec<_> = overdue_runs(&db, at("2026-11-25T10:00:00.500Z"))
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        ids.sort();
        let mut want = vec![late.id, late_other.id];
        want.sort();
        assert_eq!(ids, want);
    }

    #[test]
    fn reconcile_fails_runs_whose_session_is_gone_and_frees_their_leases() {
        let (db, f) = db_with_factory();
        let a = add_task_with(&db, &f, "a", &[], &["src/a.rs"]);
        let b = add_task(&db, &f, "b");
        let dead = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
        mark_running(&db, &dead.id, "w1", "dead-session").unwrap();
        let live_run = plan_ok(&db, &f, Some(&b), RoleKind::Implement);
        mark_running(&db, &live_run.id, "w2", "live-session").unwrap();
        let waiting = plan_ok(&db, &f, Some(&a), RoleKind::Review);
        mark_running(&db, &waiting.id, "w1", "dead-review").unwrap();
        mark_needs_attention(&db, &waiting.id).unwrap();

        let now = Utc::now();
        let snapshot = live(&["live-session"], now);
        let settled =
            reconcile_with_grace(&db, &snapshot, now, chrono::Duration::hours(1)).unwrap();
        let mut ids: Vec<_> = settled.iter().map(|r| r.id.clone()).collect();
        ids.sort();
        let mut want = vec![dead.id.clone(), waiting.id.clone()];
        want.sort();
        assert_eq!(ids, want);
        for r in &settled {
            assert_eq!(
                (r.status, r.error.as_deref()),
                (RunStatus::Failed, Some(SESSION_GONE))
            );
        }
        assert_eq!(
            db.get_factory_run(&live_run.id).unwrap().unwrap().status,
            RunStatus::Running
        );
        assert!(leases(&db, &f).iter().all(|l| l.2 == live_run.id));
        // Idempotent: a second pass settles nothing.
        assert!(
            reconcile_with_grace(&db, &snapshot, now, chrono::Duration::hours(1))
                .unwrap()
                .is_empty()
        );
        // The task is free for a new worker.
        plan_ok(&db, &f, Some(&a), RoleKind::Fix);
    }

    #[test]
    fn reconcile_spares_a_run_started_after_the_live_set_was_captured() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        // The orchestrator captures the live set, then a spawner starts the run.
        let captured_at = Utc::now() - chrono::Duration::milliseconds(1);
        mark_running(&db, &run.id, "w1", "new-session").unwrap();
        assert!(
            reconcile(&db, &live(&[], captured_at), Utc::now())
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            db.get_factory_run(&run.id).unwrap().unwrap().status,
            RunStatus::Running
        );
        // A later snapshot without the session does fail it.
        let later = live(&[], Utc::now() + chrono::Duration::seconds(1));
        assert_eq!(reconcile(&db, &later, Utc::now()).unwrap().len(), 1);
    }

    #[test]
    fn reconcile_fails_a_queued_run_whose_spawner_died_after_the_grace_period() {
        let (db, f) = db_with_factory();
        let t = add_task_with(&db, &f, "t", &[], &["src/a.rs"]);
        let orphan = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let created = parse_time(&orphan.created_at).unwrap();
        let none = no_live_sessions();
        // Inside the grace period it is left alone, leases held.
        assert!(
            reconcile_with_grace(
                &db,
                &none,
                created + chrono::Duration::minutes(4),
                QUEUED_RUN_GRACE
            )
            .unwrap()
            .is_empty()
        );
        assert_eq!(leases(&db, &f).len(), 2);
        let settled = reconcile(&db, &none, created + chrono::Duration::minutes(6)).unwrap();
        assert_eq!(settled.len(), 1);
        assert_eq!(
            (settled[0].status, settled[0].error.as_deref()),
            (RunStatus::Failed, Some(SESSION_GONE))
        );
        assert!(leases(&db, &f).is_empty());
        let data = events(&db, &f, FactoryEventKind::RunSettled)
            .pop()
            .unwrap()
            .data
            .unwrap();
        assert_eq!(data["reconcile"], "queued_expired");
    }

    #[test]
    fn reconcile_never_fails_a_queued_run_that_is_still_spawning() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let slow = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let mut snapshot = no_live_sessions();
        snapshot.spawning_run_ids.insert(slow.id.clone());
        let much_later = parse_time(&slow.created_at).unwrap() + chrono::Duration::hours(2);
        assert!(reconcile(&db, &snapshot, much_later).unwrap().is_empty());
        assert_eq!(
            db.get_factory_run(&slow.id).unwrap().unwrap().status,
            RunStatus::Queued
        );
    }

    #[test]
    fn reconcile_never_fails_a_running_run_that_is_still_spawning() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        // Marked running, but its session is not live yet and the
        // orchestrator has not removed it from the spawning set.
        mark_running(&db, &run.id, "w1", "s1").unwrap();
        let started = db.get_factory_run(&run.id).unwrap().unwrap();
        let later = parse_time(started.started_at.as_deref().unwrap()).unwrap()
            + chrono::Duration::hours(1);
        let mut snapshot = live(&[], later);
        snapshot.spawning_run_ids.insert(run.id.clone());
        assert!(reconcile(&db, &snapshot, later).unwrap().is_empty());
        assert_eq!(
            db.get_factory_run(&run.id).unwrap().unwrap().status,
            RunStatus::Running
        );
        // Once it leaves the set, the same dead session is reconciled.
        snapshot.spawning_run_ids.clear();
        assert_eq!(reconcile(&db, &snapshot, later).unwrap().len(), 1);
    }

    #[test]
    fn reconcile_never_settles_a_lead_run() {
        let (db, f) = db_with_factory();
        let lead = plan_ok(&db, &f, None, RoleKind::Lead);
        mark_running(&db, &lead.id, "lead", "lead-session").unwrap();
        let queued_lead = plan_ok(&db, &f, None, RoleKind::Lead);
        let started = db.get_factory_run(&lead.id).unwrap().unwrap();
        let later = parse_time(started.started_at.as_deref().unwrap()).unwrap()
            + chrono::Duration::hours(2);
        // Its session is not live and the queued one is long past the grace.
        assert!(reconcile(&db, &live(&[], later), later).unwrap().is_empty());
        let status = |id: &str| db.get_factory_run(id).unwrap().unwrap().status;
        assert_eq!(status(&lead.id), RunStatus::Running);
        assert_eq!(status(&queued_lead.id), RunStatus::Queued);
    }

    #[test]
    fn a_reconcile_settle_expects_the_status_it_observed() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let observed = db.get_factory_run(&run.id).unwrap().unwrap();
        let late = parse_time(&observed.created_at).unwrap() + chrono::Duration::hours(1);
        // Reconcile saw it queued and stale; meanwhile the orchestrator
        // started it in a session that is not in reconcile's live set.
        mark_running(&db, &run.id, "w1", "s1").unwrap();
        let settled =
            reconcile_one(&db, &observed, &live(&[], late), late, QUEUED_RUN_GRACE).unwrap();
        assert_eq!(settled, None);
        assert_eq!(
            db.get_factory_run(&run.id).unwrap().unwrap().status,
            RunStatus::Running
        );
        assert_eq!(settled_events(&db, &f), 0);
    }
}
