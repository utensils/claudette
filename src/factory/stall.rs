//! Why a task (or the lead) is stuck, since when, and what to do about it.
//!
//! [`task_stall`] and [`lead_stall`] are pure over a task's facts, the
//! factory's status, [`StallInputs`] and `now`; [`gather`] reads those facts
//! for the status snapshot. Causes, by precedence when several apply:
//!
//! 1. `waiting_on_owner`: an open owner action is linked to the task (its
//!    approval ask, or any other), or one of its runs is `needs_attention`.
//! 2. `run_silent`: a `running` run has produced no output for at least the
//!    silence threshold.
//! 3. `no_run`: the task is in flight or in review and nothing is working
//!    it (the old `stalled` rule), unless its review round is being merged
//!    or the lead is mid-turn: a settled run wakes the lead, and the task
//!    waits on the lead's next move, not on nobody.
//! 4. `waiting_on_lease`: a ready backlog task needs a lease another run
//!    holds.
//!
//! A paused or ended factory reports only `waiting_on_owner`: nothing else
//! is expected to move. Also here: the nudge a silent run gets (at most one
//! per silence episode) and the lead's wake line when a run turns silent.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};

use crate::db::Database;
use crate::model::{
    DEFAULT_SILENCE_THRESHOLD_SECONDS, Factory, FactoryEvent, FactoryLease, FactoryRun,
    FactoryStatus, FactoryTask, LastRunEnd, LeaseKind, MIN_SILENCE_THRESHOLD_SECONDS, RoleKind,
    RunStatus, SILENCE_THRESHOLD_SETTING, StallAction, StallCause, StallDetail, StallInfo,
    TaskStage,
};

use super::status::ApprovalFacts;
use super::{FactoryError, Result, parse_time};

/// The note written when a run is first seen silent in an episode; it
/// wakes the lead (`orchestration::pending_wake`).
pub const RUN_SILENT: &str = "run_silent";
/// The note that claims a silence episode's one nudge.
pub const RUN_NUDGED: &str = "run_nudged";

/// What the snapshot needs from outside the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StallInputs {
    /// A `running` run with no output for at least this long is silent.
    pub silence_threshold_seconds: i64,
    /// Sessions whose running turn can take a steered message (a
    /// persistent session (Claude Code or Codex app-server) with a turn in flight).
    pub steerable_sessions: HashSet<String>,
    /// Sessions with a turn in flight. The lead counts as silent only
    /// mid-turn: between wakes it is idle by design.
    pub busy_sessions: HashSet<String>,
    /// Sessions with background tasks the agent started still running (or
    /// their completion turn about to be injected). Their runs are waiting
    /// on their own work, not silent.
    pub background_sessions: HashSet<String>,
    /// Runs whose prompt waits for a bot that edits files in the workspace.
    /// Their agent has nothing to do yet, so they are not silent.
    pub waiting_runs: HashSet<String>,
    /// Newest in-memory activity observed per chat session. May be ahead of
    /// the run's persisted `last_activity_at` until the supervisor flushes it.
    pub session_activity: HashMap<String, DateTime<Utc>>,
    /// Hot-file keys fold case (as `PlanRun::case_insensitive_paths`).
    pub case_insensitive_paths: bool,
}

impl Default for StallInputs {
    fn default() -> Self {
        Self {
            silence_threshold_seconds: DEFAULT_SILENCE_THRESHOLD_SECONDS,
            steerable_sessions: HashSet::new(),
            busy_sessions: HashSet::new(),
            background_sessions: HashSet::new(),
            waiting_runs: HashSet::new(),
            session_activity: HashMap::new(),
            case_insensitive_paths: cfg!(any(target_os = "macos", windows)),
        }
    }
}

impl StallInputs {
    /// The defaults with the threshold from the app settings.
    pub fn from_settings(db: &Database) -> Result<Self> {
        Ok(Self {
            silence_threshold_seconds: silence_threshold(db)?,
            ..Default::default()
        })
    }
}

/// The silence threshold: the [`SILENCE_THRESHOLD_SETTING`] app setting
/// when it is a whole number (raised to [`MIN_SILENCE_THRESHOLD_SECONDS`]),
/// else [`DEFAULT_SILENCE_THRESHOLD_SECONDS`].
pub fn silence_threshold(db: &Database) -> Result<i64> {
    Ok(threshold_from(
        db.get_app_setting(SILENCE_THRESHOLD_SETTING)?.as_deref(),
    ))
}

fn threshold_from(setting: Option<&str>) -> i64 {
    setting
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map(|n| n.max(MIN_SILENCE_THRESHOLD_SECONDS))
        .unwrap_or(DEFAULT_SILENCE_THRESHOLD_SECONDS)
}

/// The snapshot-wide facts every stall is judged against.
#[derive(Debug, Clone, Copy)]
pub struct StallContext<'a> {
    pub factory_status: FactoryStatus,
    pub inputs: &'a StallInputs,
    pub now: DateTime<Utc>,
}

impl StallContext<'_> {
    fn moving(&self) -> bool {
        self.factory_status == FactoryStatus::Active
    }

    fn seconds_since(&self, at: &str) -> i64 {
        parse_time(at)
            .map(|t| (self.now - t).num_seconds().max(0))
            .unwrap_or(0)
    }
}

/// A lease a ready backlog task needs, held by another task's run.
#[derive(Debug, Clone, Copy)]
pub struct LeaseWait<'a> {
    pub lease: &'a FactoryLease,
    pub holder: &'a FactoryRun,
}

/// One task's facts.
#[derive(Debug, Clone, Copy)]
pub struct TaskFacts<'a> {
    pub task: &'a FactoryTask,
    /// The task's runs, oldest first.
    pub runs: &'a [&'a FactoryRun],
    /// Some dependency is not `done`.
    pub unmet_deps: bool,
    /// A review group on the task is still open or being merged.
    pub review_in_progress: bool,
    /// The task's newest stage move.
    pub stage_moved_at: Option<&'a str>,
    /// The task's workspace row still exists (`false` with no workspace).
    pub workspace_exists: bool,
    /// Open owner actions linked to the task, oldest first.
    pub open_actions: &'a [&'a FactoryEvent],
    /// The open action that is the task's approval ask, if any.
    pub approval_action_id: Option<i64>,
    pub lease_wait: Option<LeaseWait<'a>>,
    /// The factory's lead is mid-turn ([`lead_mid_turn`]).
    pub lead_busy: bool,
}

/// The factory's lead run is unsettled and its session has a turn in
/// flight: the lead is acting, most often on the wake a settled run sent it.
pub(crate) fn lead_mid_turn(runs: &[FactoryRun], inputs: &StallInputs) -> bool {
    runs.iter().any(|r| {
        r.role_kind == RoleKind::Lead
            && is_unsettled(r)
            && r.chat_session_id
                .as_ref()
                .is_some_and(|s| inputs.busy_sessions.contains(s))
    })
}

fn is_unsettled(run: &FactoryRun) -> bool {
    matches!(
        run.status,
        RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
    )
}

/// Effective newest activity time of `run`, taking the later of its persisted
/// `activity_at()` and any newer in-memory observation in
/// `inputs.session_activity`.
pub(crate) fn effective_activity_at(
    run: &FactoryRun,
    inputs: &StallInputs,
) -> Option<DateTime<Utc>> {
    let persisted = parse_time(run.activity_at());
    let noted = run
        .chat_session_id
        .as_deref()
        .and_then(|s| inputs.session_activity.get(s))
        .copied();
    match (persisted, noted) {
        (Some(p), Some(n)) => Some(p.max(n)),
        (p, n) => p.or(n),
    }
}

/// Effective activity timestamp formatted as RFC 3339, preserving
/// `run.activity_at()` verbatim when no newer in-memory observation exists.
pub(crate) fn effective_activity_stamp(run: &FactoryRun, inputs: &StallInputs) -> String {
    let persisted = parse_time(run.activity_at());
    let noted = run
        .chat_session_id
        .as_deref()
        .and_then(|s| inputs.session_activity.get(s))
        .copied();
    match (persisted, noted) {
        (Some(p), Some(n)) if n > p => stamp(n),
        (None, Some(n)) => stamp(n),
        _ => run.activity_at().to_string(),
    }
}

/// Seconds since a `running` run last produced output; `None` in any
/// other status (a queued run has not started; one waiting on a person is
/// not silent).
pub fn silent_seconds(run: &FactoryRun, now: DateTime<Utc>) -> Option<i64> {
    (run.status == RunStatus::Running).then(|| {
        parse_time(run.activity_at())
            .map(|t| (now - t).num_seconds().max(0))
            .unwrap_or(0)
    })
}

/// Like [`silent_seconds`], also honoring any newer in-memory observation in
/// `inputs.session_activity`.
pub fn silent_seconds_with(
    run: &FactoryRun,
    now: DateTime<Utc>,
    inputs: &StallInputs,
) -> Option<i64> {
    (run.status == RunStatus::Running).then(|| {
        effective_activity_at(run, inputs)
            .map(|t| (now - t).num_seconds().max(0))
            .unwrap_or(0)
    })
}

/// [`silent_seconds_with`] when the run counts as silent: the factory is
/// active, the silence reached the threshold, its session has no background
/// task still running, and a lead run is mid-turn.
pub fn silence(run: &FactoryRun, ctx: &StallContext<'_>) -> Option<i64> {
    if !ctx.moving() || ctx.inputs.waiting_runs.contains(&run.id) {
        return None;
    }
    if run
        .chat_session_id
        .as_ref()
        .is_some_and(|s| ctx.inputs.background_sessions.contains(s))
    {
        return None;
    }
    if run.role_kind == RoleKind::Lead
        && !run
            .chat_session_id
            .as_ref()
            .is_some_and(|s| ctx.inputs.busy_sessions.contains(s))
    {
        return None;
    }
    silent_seconds_with(run, ctx.now, ctx.inputs)
        .filter(|s| *s >= ctx.inputs.silence_threshold_seconds)
}

fn run_detail(run: &FactoryRun, ctx: &StallContext<'_>) -> StallDetail {
    StallDetail {
        run_id: Some(run.id.clone()),
        session_id: run.chat_session_id.clone(),
        workspace_id: run.workspace_id.clone(),
        silent_seconds: silent_seconds_with(run, ctx.now, ctx.inputs),
        deadline_at: run.deadline_at.clone(),
        deadline_in_seconds: run
            .deadline_at
            .as_deref()
            .and_then(parse_time)
            .map(|d| (d - ctx.now).num_seconds()),
        ..Default::default()
    }
}

fn info(
    cause: StallCause,
    since: &str,
    detail: StallDetail,
    actions: Vec<StallAction>,
    ctx: &StallContext<'_>,
) -> StallInfo {
    StallInfo {
        cause,
        seconds: ctx.seconds_since(since),
        since: since.to_string(),
        detail,
        actions,
    }
}

/// `waiting_on_owner` for a task whose review loop waits on the owner's
/// answer (`review_rounds::TaskLoop::waiting_round`), since the round
/// resolved, with the round's ask when there is one.
pub(crate) fn waiting_on_review_loop(
    since: &str,
    ask_action_id: Option<i64>,
    ctx: &StallContext<'_>,
) -> StallInfo {
    let detail = StallDetail {
        owner_action_ids: ask_action_id.into_iter().collect(),
        ..StallDetail::default()
    };
    info(
        StallCause::WaitingOnOwner,
        since,
        detail,
        vec![StallAction::AnswerOwnerAction],
        ctx,
    )
}

fn silent_info(run: &FactoryRun, ctx: &StallContext<'_>, can_stop: bool) -> StallInfo {
    let steerable = run
        .chat_session_id
        .as_ref()
        .is_some_and(|s| ctx.inputs.steerable_sessions.contains(s));
    let mut actions = Vec::new();
    if steerable {
        actions.push(StallAction::Nudge);
    }
    actions.push(StallAction::OpenSession);
    if can_stop {
        actions.push(StallAction::Stop);
    }
    let since = effective_activity_stamp(run, ctx.inputs);
    info(
        StallCause::RunSilent,
        &since,
        run_detail(run, ctx),
        actions,
        ctx,
    )
}

fn later<'a>(a: Option<&'a str>, b: Option<&'a str>) -> Option<&'a str> {
    match (a, b) {
        (Some(x), Some(y)) => match (parse_time(x), parse_time(y)) {
            (Some(tx), Some(ty)) if ty > tx => Some(y),
            _ => Some(x),
        },
        (x, y) => x.or(y),
    }
}

fn last_run_end(run: &FactoryRun) -> Option<LastRunEnd> {
    Some(match run.status {
        RunStatus::Completed => LastRunEnd::Completed,
        RunStatus::Failed if run.error.as_deref() == Some(super::runs::MISSING_REPORT) => {
            LastRunEnd::MissingReport
        }
        RunStatus::Failed => LastRunEnd::Failed,
        RunStatus::TimedOut => LastRunEnd::TimedOut,
        RunStatus::Stopped => LastRunEnd::Stopped,
        _ => return None,
    })
}

/// The stall of one task, or `None` when it is moving or simply waiting
/// its turn. See the module docs for the causes and their precedence.
pub fn task_stall(f: &TaskFacts<'_>, ctx: &StallContext<'_>) -> Option<StallInfo> {
    let task = f.task;
    if task.stage == TaskStage::Done {
        return None;
    }
    // 1. waiting_on_owner
    let asking = f
        .runs
        .iter()
        .rev()
        .find(|r| r.status == RunStatus::NeedsAttention);
    if !f.open_actions.is_empty() || asking.is_some() {
        let mut detail = asking.map(|r| run_detail(r, ctx)).unwrap_or_default();
        detail.silent_seconds = None;
        detail.owner_action_ids = f.open_actions.iter().map(|e| e.id).collect();
        detail.approval = f.approval_action_id.is_some();
        let since = f
            .open_actions
            .first()
            .map(|e| e.created_at.as_str())
            .or(asking.map(|r| r.activity_at()))
            .unwrap_or(&task.updated_at);
        let action = if detail.approval {
            StallAction::Approve
        } else {
            StallAction::AnswerOwnerAction
        };
        return Some(info(
            StallCause::WaitingOnOwner,
            since,
            detail,
            vec![action],
            ctx,
        ));
    }
    if !ctx.moving() {
        return None;
    }
    // 2. run_silent
    if let Some(run) = f
        .runs
        .iter()
        .rev()
        .find(|r| is_unsettled(r) && silence(r, ctx).is_some())
    {
        return Some(silent_info(run, ctx, true));
    }
    // 3. no_run
    let active = f.runs.iter().any(|r| is_unsettled(r));
    if matches!(task.stage, TaskStage::InFlight | TaskStage::InReview) && !active {
        if task.stage == TaskStage::InReview && f.review_in_progress {
            return None;
        }
        // The lead is handling the run that just settled (or something
        // else first); it is not stuck until the lead ends its turn
        // without moving it.
        if f.lead_busy {
            return None;
        }
        let last = f.runs.last();
        let resume = f.runs.iter().rev().find(|r| {
            matches!(r.role_kind, RoleKind::Implement | RoleKind::Fix) && !is_unsettled(r)
        });
        let detail = StallDetail {
            last_run_end: last.and_then(|r| last_run_end(r)),
            last_run_id: last.map(|r| r.id.clone()),
            resume_run_id: resume.map(|r| r.id.clone()),
            workspace_gone: !f.workspace_exists,
            ..Default::default()
        };
        let mut actions = if detail.workspace_gone {
            vec![StallAction::Restart]
        } else if matches!(
            detail.last_run_end,
            Some(LastRunEnd::Failed | LastRunEnd::TimedOut | LastRunEnd::MissingReport)
        ) {
            vec![
                StallAction::Resume,
                StallAction::Reassign,
                StallAction::Restart,
            ]
        } else {
            vec![StallAction::Resume, StallAction::Reassign]
        };
        // Nothing to resume: offer only what can be done.
        if detail.resume_run_id.is_none() {
            actions.retain(|a| *a != StallAction::Resume);
        }
        let since = later(
            last.and_then(|r| r.finished_at.as_deref()),
            f.stage_moved_at,
        )
        .unwrap_or(&task.updated_at);
        return Some(info(StallCause::NoRun, since, detail, actions, ctx));
    }
    // 4. waiting_on_lease
    if task.stage == TaskStage::Backlog
        && !f.unmet_deps
        && task.blocked_reason.is_none()
        && let Some(wait) = f.lease_wait
    {
        let resource = match wait.lease.kind {
            LeaseKind::HotFile => wait
                .lease
                .resource
                .split_once(':')
                .map_or(wait.lease.resource.as_str(), |(_, path)| path),
            _ => wait.lease.resource.as_str(),
        };
        let detail = StallDetail {
            lease_kind: Some(wait.lease.kind),
            lease_resource: Some(resource.to_string()),
            holder_run_id: Some(wait.holder.id.clone()),
            holder_task_id: wait.holder.task_id.clone(),
            holder_session_id: wait.holder.chat_session_id.clone(),
            ..Default::default()
        };
        return Some(info(
            StallCause::WaitingOnLease,
            &wait.lease.acquired_at,
            detail,
            vec![StallAction::WaitForLease, StallAction::OpenSession],
            ctx,
        ));
    }
    None
}

/// The lead's stall: its run is silent mid-turn. A lead run is never
/// stopped (it ends with its factory), so `Stop` is not offered.
pub fn lead_stall(lead: &FactoryRun, ctx: &StallContext<'_>) -> Option<StallInfo> {
    (lead.role_kind == RoleKind::Lead && silence(lead, ctx).is_some())
        .then(|| silent_info(lead, ctx, false))
}

/// Every task's stall and the lead's, read for the status snapshot.
/// `tasks`, `runs`, `open` and `approvals` are what the snapshot already
/// read.
#[allow(clippy::too_many_arguments)]
pub(crate) fn gather(
    db: &Database,
    factory: &Factory,
    tasks: &[FactoryTask],
    runs: &[FactoryRun],
    open: &[FactoryEvent],
    approvals: &HashMap<String, ApprovalFacts>,
    inputs: &StallInputs,
    now: DateTime<Utc>,
) -> Result<(HashMap<String, StallInfo>, Option<StallInfo>)> {
    let ctx = StallContext {
        factory_status: factory.status,
        inputs,
        now,
    };
    let mut by_task: HashMap<&str, Vec<&FactoryRun>> = HashMap::new();
    for run in runs {
        if let Some(t) = run.task_id.as_deref() {
            by_task.entry(t).or_default().push(run);
        }
    }
    let mut actions_by_task: HashMap<&str, Vec<&FactoryEvent>> = HashMap::new();
    for event in open {
        if let Some(t) = event.task_id.as_deref() {
            actions_by_task.entry(t).or_default().push(event);
        }
    }
    let stage_of: HashMap<&str, TaskStage> =
        tasks.iter().map(|t| (t.id.as_str(), t.stage)).collect();
    let moves = db.factory_task_stage_moves(&factory.id)?;
    let ws_ids: Vec<&str> = tasks
        .iter()
        .filter_map(|t| t.workspace_id.as_deref())
        .collect();
    let existing = db.existing_workspace_ids(&ws_ids)?;
    let leases = db.list_factory_leases(&factory.id)?;
    let run_by_id: HashMap<&str, &FactoryRun> = runs.iter().map(|r| (r.id.as_str(), r)).collect();
    let lead_busy = lead_mid_turn(runs, inputs);
    let none: Vec<&FactoryRun> = Vec::new();
    let no_actions: Vec<&FactoryEvent> = Vec::new();
    let mut out = HashMap::new();
    for task in tasks {
        let task_runs = by_task.get(task.id.as_str()).unwrap_or(&none);
        let unmet_deps = task
            .depends_on
            .iter()
            .any(|d| stage_of.get(d.as_str()) != Some(&TaskStage::Done));
        let review_in_progress = task.stage == TaskStage::InReview
            && !task_runs.iter().any(|r| is_unsettled(r))
            && super::review_merge::review_in_progress(db, &factory.id, &task.id)?;
        let lease_wait = if task.stage == TaskStage::Backlog
            && !unmet_deps
            && task.blocked_reason.is_none()
            && ctx.moving()
        {
            lease_wait(
                task,
                &factory.repository_id,
                inputs.case_insensitive_paths,
                &leases,
                &run_by_id,
            )?
        } else {
            None
        };
        let facts = TaskFacts {
            task,
            runs: task_runs,
            unmet_deps,
            review_in_progress,
            stage_moved_at: moves.get(&task.id).map(String::as_str),
            workspace_exists: task
                .workspace_id
                .as_ref()
                .is_some_and(|w| existing.contains(w)),
            open_actions: actions_by_task.get(task.id.as_str()).unwrap_or(&no_actions),
            approval_action_id: approvals.get(&task.id).and_then(|a| a.pending_action_id),
            lease_wait,
            lead_busy,
        };
        if let Some(stall) = task_stall(&facts, &ctx) {
            out.insert(task.id.clone(), stall);
        }
    }
    let lead = runs
        .iter()
        .rev()
        .find(|r| r.role_kind == RoleKind::Lead && is_unsettled(r))
        .and_then(|r| lead_stall(r, &ctx));
    Ok((out, lead))
}

/// The first lease `task` would need to start that another task's
/// unsettled run holds.
fn lease_wait<'a>(
    task: &FactoryTask,
    repository_id: &str,
    case_insensitive: bool,
    leases: &'a [FactoryLease],
    run_by_id: &HashMap<&str, &'a FactoryRun>,
) -> Result<Option<LeaseWait<'a>>> {
    let required = super::leases::required_leases(
        RoleKind::Implement,
        Some(task),
        repository_id,
        case_insensitive,
    )?;
    for (kind, resource) in required {
        let Some(lease) = leases
            .iter()
            .find(|l| l.kind == kind && l.resource == resource)
        else {
            continue;
        };
        let Some(holder) = run_by_id.get(lease.run_id.as_str()) else {
            continue;
        };
        if is_unsettled(holder) && holder.task_id.as_deref() != Some(task.id.as_str()) {
            return Ok(Some(LeaseWait { lease, holder }));
        }
    }
    Ok(None)
}

// ----- activity, nudges and wake lines -----

/// RFC 3339 with microseconds and `Z`: the one format `last_activity_at`
/// is written in, so stored times compare as text.
pub fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

/// The nudge steered into a silent run's turn. A lead has no report to
/// submit, so it is only asked where things stand.
pub fn nudge_text(kind: RoleKind, silent_seconds: i64) -> String {
    let minutes = (silent_seconds / 60).max(1);
    let finish = match kind {
        RoleKind::Lead => "If you are waiting on something, say what; otherwise carry on.",
        _ => "If you are done or stuck, submit your report with `report_submit` now.",
    };
    format!(
        "Factory check-in: this run has had no output for about {minutes} min. \
         If you are still working, carry on and say briefly what you are doing. {finish}"
    )
}

/// Claim the one nudge of `run`'s current silence episode (the episode is
/// its `activity_at`). Exactly one caller per episode gets the note. A run
/// that is not `running` is refused, and so is one that is not silent by
/// [`silence`] at `now` (`run_not_silent`): a working turn is never told
/// to wrap up. Flush the session's activity before calling, and claim only
/// after checking the session can be steered: a refused nudge must not
/// spend the claim.
pub fn claim_nudge(
    db: &Database,
    run_id: &str,
    inputs: &StallInputs,
    now: DateTime<Utc>,
) -> Result<Option<FactoryEvent>> {
    let run = super::runs::get_run(db, run_id)?;
    if run.status != RunStatus::Running {
        return Err(FactoryError::IllegalRunStatus {
            run_id: run.id,
            status: run.status,
            action: "nudge",
        });
    }
    let factory = super::state::get_factory(db, &run.factory_id)?;
    let ctx = StallContext {
        factory_status: factory.status,
        inputs,
        now,
    };
    if silence(&run, &ctx).is_none() {
        return Err(FactoryError::RunNotSilent {
            silent_seconds: silent_seconds(&run, now).unwrap_or(0),
            threshold_seconds: inputs.silence_threshold_seconds,
            run_id: run.id,
        });
    }
    Ok(db.insert_factory_episode_note_once(
        &run.factory_id,
        run.task_id.as_deref(),
        &run.id,
        RUN_NUDGED,
        run.activity_at(),
        "Nudged a silent run",
        &serde_json::json!({}),
    )?)
}

/// Record that `run` turned silent, once per silence episode: the note
/// wakes the lead with one line. Returns the note when this call wrote it.
pub fn note_run_silent(
    db: &Database,
    run: &FactoryRun,
    silent_seconds: i64,
) -> Result<Option<FactoryEvent>> {
    Ok(db.insert_factory_episode_note_once(
        &run.factory_id,
        run.task_id.as_deref(),
        &run.id,
        RUN_SILENT,
        run.activity_at(),
        "Run has gone silent",
        &serde_json::json!({
            "silent_seconds": silent_seconds,
            "deadline_at": run.deadline_at,
        }),
    )?)
}

/// The wake line's outcome for a [`RUN_SILENT`] note: "has had no output
/// for N min; deadline in M min" (the deadline part only when it has one).
pub fn silent_outcome(event: &FactoryEvent) -> String {
    let data = event.data.as_ref();
    let silent = data
        .and_then(|d| d.get("silent_seconds"))
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    let mut out = format!("has had no output for {} min", silent / 60);
    let deadline = data
        .and_then(|d| d.get("deadline_at"))
        .and_then(serde_json::Value::as_str)
        .and_then(parse_time);
    if let (Some(deadline), Some(at)) = (deadline, parse_time(&event.created_at)) {
        let left = (deadline - at).num_minutes().max(0);
        out.push_str(&format!("; deadline in {left} min"));
    }
    out
}

#[cfg(test)]
#[path = "stall/tests.rs"]
mod tests;
