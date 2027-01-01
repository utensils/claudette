//! What the Overview tab, the board cards, the task drawer and the
//! all-factories table read: health, pace, spend projection, what needs
//! the owner, who works on what, what comes next and what got done.
//!
//! Computed once here so the GUI, the CLI and a paired client agree.
//! Read-only: [`load`] makes one pass over the factory's rows (tasks, runs,
//! open owner actions, the timeline events, review groups, each task's
//! review loop, turn usage) next to the status snapshot
//! ([`super::status::factory_status_with`]), and the pure functions below
//! build every part from those facts and `now`. Stalls come from the snapshot (`stall.rs`); nothing here judges
//! one.
//!
//! "Today" and the seven days of [`Pace::done_per_day`] start at the
//! caller's local midnight (`since`); earlier days are taken as 24 hours
//! each.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};

use crate::db::Database;
use crate::model::factory_overview::{
    AcceptanceItem, AcceptanceProgress, CostLine, DecisionItem, FINISHED_DONE_LIMIT, FactoryHealth,
    FactoryOverview, FinishedItem, HealthDetail, HealthKind, Lane, LaneRun, LeadLane, LeadState,
    NeedItem, NeedKind, NextItem, NextStep, NextStepKind, OVERVIEW_DECISIONS_LIMIT, Pace,
    RoundTally, STORY_ENTRY_LIMIT, SpendProjection, StageCounts, StoryEntry, StoryFinding, TaskRef,
    TaskStory, WaitsOn,
};
use crate::model::{
    Factory, FactoryEvent, FactoryEventKind, FactoryRun, FactoryStatus, FactoryStatusSnapshot,
    FactoryTask, ReviewVerdict, ReviewerReport, RoleKind, RunStatus, StallCause, TaskRisk,
    TaskStage, TaskSummary, WorkerReport,
};

use super::orchestration::{LEAD_SESSION_MISSING, RUN_NEEDS_ATTENTION};
use super::owner_review::OWNER_CHANGES_REQUESTED;
use super::review_merge::GroupIndex;
use super::review_rounds::{TaskLoop, factory_loops};
use super::runs::BUDGET_REACHED;
use super::stall::StallInputs;
use super::{FactoryError, Result, one_line, parse_time};

/// `data.event` of the note a factory status change writes.
const FACTORY_STATUS_CHANGED: &str = "factory_status_changed";
/// Longest one-line summary, in characters.
const SUMMARY_CHARS: usize = 160;
/// How many days [`Pace::done_per_day`] covers.
pub const PACE_DAYS: usize = 7;

// ----- facts -----

/// What one overview is built from: the snapshot and the rows behind it.
pub(crate) struct Facts {
    pub factory: Factory,
    pub snap: FactoryStatusSnapshot,
    pub tasks: Vec<FactoryTask>,
    /// Oldest first.
    pub runs: Vec<FactoryRun>,
    /// Every open owner action, oldest first (no cap).
    pub open: Vec<FactoryEvent>,
    /// Stage changes, owner actions and their completions, attention,
    /// status-change and change-request notes, oldest first.
    pub events: Vec<FactoryEvent>,
    /// The newest lead decisions (up to [`OVERVIEW_DECISIONS_LIMIT`]), oldest first.
    pub decisions: Vec<FactoryEvent>,
    pub groups: GroupIndex,
    /// Known cost per run id.
    pub run_cost: HashMap<String, f64>,
    /// Sessions with a turn in flight (the lead counts as working).
    pub busy_sessions: HashSet<String>,
    /// What each `needs_attention` run asked, by run id: the newest
    /// assistant message in its session (absent when there is none).
    pub questions: HashMap<String, String>,
    /// Each task's review loop, by task id.
    pub loops: HashMap<String, TaskLoop>,
    /// Member runs with a prompt the lead left unanswered past the
    /// escalation threshold (`prompt_escalation`): listed for the owner
    /// even while the lead can handle prompts.
    pub escalated: HashSet<String>,
}

/// One read pass for `factory_id`, with the snapshot judged by `inputs`.
pub(crate) fn load(
    db: &Database,
    factory_id: &str,
    now: DateTime<Utc>,
    inputs: &StallInputs,
) -> Result<Facts> {
    let snap = super::status::factory_status_with(db, factory_id, now, inputs)?;
    let factory = db
        .get_factory(factory_id)?
        .ok_or_else(|| FactoryError::not_found("factory", factory_id))?;
    let tasks = db.list_factory_tasks(factory_id)?;
    let runs = db.list_factory_runs(factory_id)?;
    let open = db.list_open_factory_owner_actions(factory_id)?;
    let events = db.list_factory_timeline_events(
        factory_id,
        &[
            RUN_NEEDS_ATTENTION,
            FACTORY_STATUS_CHANGED,
            OWNER_CHANGES_REQUESTED,
        ],
    )?;
    let decisions = db.list_recent_factory_decisions(factory_id, OVERVIEW_DECISIONS_LIMIT)?;
    let groups = GroupIndex::load(db, factory_id)?;
    let loops = factory_loops(db, &factory.recipe, &tasks, &open)?;
    let (run_cost, _) = super::usage::run_costs(db, &factory, &runs)?;
    let mut questions = HashMap::new();
    for run in runs
        .iter()
        .filter(|r| r.status == RunStatus::NeedsAttention)
    {
        if let Some(text) = run
            .chat_session_id
            .as_deref()
            .map(|s| newest_assistant_text(db, s))
            .transpose()?
            .flatten()
        {
            questions.insert(run.id.clone(), text);
        }
    }
    let escalated = super::prompt_escalation::escalated_or_due_runs(
        db,
        factory_id,
        &runs,
        now,
        super::prompt_escalation::escalation_threshold(db)?,
    )?;
    Ok(Facts {
        factory,
        snap,
        tasks,
        runs,
        open,
        events,
        decisions,
        groups,
        run_cost,
        busy_sessions: inputs.busy_sessions.clone(),
        questions,
        loops,
        escalated,
    })
}

/// How many of a session's newest messages [`newest_assistant_text`] reads.
const QUESTION_LOOKBACK: i64 = 10;

/// The newest non-empty assistant message of `chat_session_id`, among its
/// last [`QUESTION_LOOKBACK`] messages: what a run that stopped for the
/// owner said last.
fn newest_assistant_text(db: &Database, chat_session_id: &str) -> Result<Option<String>> {
    Ok(db
        .list_chat_messages_page(chat_session_id, QUESTION_LOOKBACK, None)?
        .into_iter()
        .rev()
        .find(|m| m.role == crate::model::ChatRole::Assistant && !m.content.trim().is_empty())
        .map(|m| m.content))
}

fn is_unsettled(run: &FactoryRun) -> bool {
    matches!(
        run.status,
        RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
    )
}

fn secs(from: DateTime<Utc>, to: DateTime<Utc>) -> i64 {
    (to - from).num_seconds().max(0)
}

fn run_start(run: &FactoryRun) -> Option<DateTime<Utc>> {
    parse_time(run.started_at.as_deref().unwrap_or(&run.created_at))
}

fn worker_report(run: &FactoryRun) -> Option<WorkerReport> {
    serde_json::from_value(run.report.clone()?).ok()
}

fn reviewer_report(run: &FactoryRun) -> Option<ReviewerReport> {
    serde_json::from_value(run.report.clone()?).ok()
}

/// `data.<key>` of an event, as a string.
fn data_str<'a>(e: &'a FactoryEvent, key: &str) -> Option<&'a str> {
    e.data.as_ref()?.get(key)?.as_str()
}

// ----- needs you -----

/// How many tasks not done `task` holds up: those depending on it
/// directly, and those whose every chain of unmet dependencies ends at it.
/// A dependency that is not a task here counts as unmet and not `task`.
pub fn unblocks(task: &str, tasks: &[FactoryTask]) -> usize {
    blocked_by(task, tasks).len()
}

/// The ids of the tasks [`unblocks`] counts, in `tasks` order.
pub fn blocked_by(task: &str, tasks: &[FactoryTask]) -> Vec<String> {
    let by_id: HashMap<&str, &FactoryTask> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    let unmet = |id: &str| by_id.get(id).is_none_or(|t| t.stage != TaskStage::Done);
    let unmet_deps = |t: &FactoryTask| -> Vec<String> {
        t.depends_on.iter().filter(|d| unmet(d)).cloned().collect()
    };
    tasks
        .iter()
        .filter(|u| u.id != task && u.stage != TaskStage::Done)
        .filter(|u| {
            let deps = unmet_deps(u);
            if deps.is_empty() {
                return false;
            }
            if deps.iter().any(|d| d == task) {
                return true;
            }
            // The leaves of u's unmet dependencies, not expanding `task`.
            let mut leaves: HashSet<String> = HashSet::new();
            let mut seen: HashSet<String> = HashSet::new();
            let mut stack = deps;
            while let Some(d) = stack.pop() {
                if !seen.insert(d.clone()) {
                    continue;
                }
                let next = if d == task {
                    Vec::new()
                } else {
                    by_id
                        .get(d.as_str())
                        .map(|t| unmet_deps(t))
                        .unwrap_or_default()
                };
                if next.is_empty() {
                    leaves.insert(d);
                } else {
                    stack.extend(next);
                }
            }
            leaves.len() == 1 && leaves.contains(task)
        })
        .map(|u| u.id.clone())
        .collect()
}

/// Whether the factory's lead is able to receive and answer subagent prompts
/// right now. When true, routine subagent prompts stay with the lead instead
/// of surfacing as owner blockers in `needs_you`; when false (paused,
/// budget-held, lead stopped by the owner, or lead session missing/stopped),
/// they escalate to `needs_you` so the owner can unblock them directly.
/// Either way a prompt the lead left unanswered past the escalation
/// threshold is listed ([`Facts::escalated`]).
fn lead_can_handle_prompts(f: &Facts) -> bool {
    let has_live_lead_run = f
        .runs
        .iter()
        .any(|r| r.role_kind == RoleKind::Lead && is_unsettled(r));
    let lead_missing = f
        .open
        .iter()
        .any(|e| data_str(e, "event") == Some(LEAD_SESSION_MISSING));
    f.factory.status == FactoryStatus::Active
        && !f.snap.budget_wakes_held
        && !f.snap.lead_wakes_held
        && f.factory.lead_session_id.is_some()
        && has_live_lead_run
        && !lead_missing
}

fn needs_you(f: &Facts, units: &[ReviewUnit<'_>], now: DateTime<Utc>) -> Vec<NeedItem> {
    let task_of: HashMap<&str, &FactoryTask> = f.tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    let cards: HashMap<&str, &TaskSummary> = f
        .snap
        .stages
        .iter()
        .flat_map(|c| &c.tasks)
        .map(|t| (t.id.as_str(), t))
        .collect();
    let mut out = Vec::new();
    let mut push = |kind: NeedKind,
                    task_id: Option<&str>,
                    event: Option<&FactoryEvent>,
                    run: Option<&FactoryRun>,
                    summary: String,
                    body: Option<String>,
                    since: &str| {
        let task = task_id.and_then(|t| task_of.get(t)).copied();
        let review = (kind == NeedKind::Approval)
            .then(|| {
                units
                    .iter()
                    .rev()
                    .find(|u| u.task_id.is_some() && u.task_id == task_id)
                    .map(|u| RoundTally {
                        open_blocking: task_id
                            .and_then(|t| f.loops.get(t))
                            .and_then(|l| open_blocking(u, l, &f.runs)),
                        ..tally(u)
                    })
            })
            .flatten();
        out.push(NeedItem {
            kind,
            task_id: task_id.map(str::to_string),
            task_title: task.map(|t| one_line(&t.title, SUMMARY_CHARS)),
            event_id: event.map(|e| e.id),
            run_id: run.map(|r| r.id.clone()),
            chat_session_id: run.and_then(|r| r.chat_session_id.clone()),
            summary,
            body,
            since: since.to_string(),
            waiting_seconds: parse_time(since).map_or(0, |t| secs(t, now)),
            unblocks: task_id.map_or(0, |t| unblocks(t, &f.tasks)),
            pr_number: task.and_then(|t| t.pr_number),
            pr_url: task.and_then(|t| t.pr_url.clone()),
            review,
            merge_after_approval: kind == NeedKind::Approval
                && f.factory.permissions.merge_after_approval,
            budget_reached: event.is_some_and(|e| data_str(e, "event") == Some(BUDGET_REACHED)),
        });
    };
    for action in &f.open {
        let approval = action.task_id.as_deref().is_some_and(|t| {
            cards
                .get(t)
                .and_then(|c| c.pending_approval_action_id)
                .is_some_and(|id| id == action.id)
        });
        let trimmed = action.body.trim();
        push(
            if approval {
                NeedKind::Approval
            } else {
                NeedKind::Action
            },
            action.task_id.as_deref(),
            Some(action),
            None,
            one_line(&action.body, SUMMARY_CHARS),
            (!trimmed.is_empty()).then(|| trimmed.to_string()),
            &action.created_at,
        );
    }
    let lead_handles_subagents = lead_can_handle_prompts(f);
    for run in f
        .runs
        .iter()
        .filter(|r| r.status == RunStatus::NeedsAttention)
    {
        if run.role_kind != RoleKind::Lead
            && lead_handles_subagents
            && !f.escalated.contains(&run.id)
        {
            continue;
        }
        let note = f.events.iter().rev().find(|e| {
            e.run_id.as_deref() == Some(run.id.as_str())
                && data_str(e, "event") == Some(RUN_NEEDS_ATTENTION)
        });
        let raw = note
            .and_then(|n| data_str(n, "summary").or_else(|| data_str(n, "question")))
            .or(f.questions.get(&run.id).map(String::as_str))
            .or(note.map(|n| n.body.as_str()));
        push(
            NeedKind::Question,
            run.task_id.as_deref(),
            None,
            Some(run),
            raw.map(|q| one_line(q, SUMMARY_CHARS)).unwrap_or_default(),
            raw.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            note.map_or(run.activity_at(), |n| n.created_at.as_str()),
        );
    }
    out.sort_by(|a, b| {
        b.unblocks
            .cmp(&a.unblocks)
            .then(b.waiting_seconds.cmp(&a.waiting_seconds))
    });
    out
}

// ----- up next -----

fn up_next(f: &Facts, times: &HashMap<String, StageTimes>) -> Vec<NextItem> {
    let stage_of: HashMap<&str, &FactoryTask> =
        f.tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    let cards: HashMap<&str, &TaskSummary> = f
        .snap
        .stages
        .iter()
        .flat_map(|c| &c.tasks)
        .map(|t| (t.id.as_str(), t))
        .collect();
    let mut by_task: HashMap<&str, Vec<&FactoryRun>> = HashMap::new();
    for run in &f.runs {
        if let Some(t) = run.task_id.as_deref() {
            by_task.entry(t).or_default().push(run);
        }
    }
    let review_not_started = |t: &FactoryTask| {
        let runs = by_task.get(t.id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
        if runs.iter().any(|r| is_unsettled(r)) {
            return false;
        }
        let since = times.get(&t.id).and_then(|s| s.latest_in_review);
        !runs.iter().any(|r| {
            matches!(r.role_kind, RoleKind::Review | RoleKind::MergeReview)
                && match (since, run_start(r)) {
                    (Some(s), Some(at)) => at >= s,
                    _ => true,
                }
        })
    };
    let mut tasks: Vec<&FactoryTask> = f
        .tasks
        .iter()
        .filter(|t| {
            t.stage == TaskStage::Backlog
                || (t.stage == TaskStage::InReview && review_not_started(t))
        })
        .collect();
    tasks.sort_by_key(|t| t.sort_order);
    let mut ready = 0;
    tasks
        .into_iter()
        .map(|t| {
            let deps: Vec<TaskRef> = t
                .depends_on
                .iter()
                .filter(|d| {
                    stage_of
                        .get(d.as_str())
                        .is_none_or(|x| x.stage != TaskStage::Done)
                })
                .map(|d| TaskRef {
                    id: d.clone(),
                    title: stage_of
                        .get(d.as_str())
                        .map(|x| one_line(&x.title, SUMMARY_CHARS))
                        .unwrap_or_default(),
                })
                .collect();
            let owner = f
                .open
                .iter()
                .find(|e| e.task_id.as_deref() == Some(t.id.as_str()));
            let lease = cards
                .get(t.id.as_str())
                .and_then(|c| c.stall.as_ref())
                .filter(|s| s.cause == StallCause::WaitingOnLease);
            let waits_on = if let Some(reason) = &t.blocked_reason {
                WaitsOn::Blocked {
                    reason: one_line(reason, SUMMARY_CHARS),
                }
            } else if !deps.is_empty() {
                WaitsOn::Dependency { tasks: deps }
            } else if let Some(e) = owner {
                WaitsOn::Owner { event_id: e.id }
            } else if let Some(s) = lease {
                let d = &s.detail;
                WaitsOn::Lease {
                    lease_kind: d.lease_kind,
                    resource: d.lease_resource.clone().unwrap_or_default(),
                    holder_run_id: d.holder_run_id.clone(),
                    holder_task_title: d
                        .holder_task_id
                        .as_deref()
                        .and_then(|h| stage_of.get(h))
                        .map(|x| one_line(&x.title, SUMMARY_CHARS)),
                    holder_task_id: d.holder_task_id.clone(),
                }
            } else if t.stage == TaskStage::Backlog && f.snap.spend.capacity_left <= 0 {
                WaitsOn::Slot
            } else {
                ready += 1;
                WaitsOn::Ready { position: ready }
            };
            NextItem {
                task_id: t.id.clone(),
                title: one_line(&t.title, SUMMARY_CHARS),
                stage: t.stage,
                risk: t.risk,
                waits_on,
            }
        })
        .collect()
}

// ----- finished -----

fn finished(
    f: &Facts,
    times: &HashMap<String, StageTimes>,
    starts: &HashMap<&str, DateTime<Utc>>,
    task_cost: &HashMap<&str, f64>,
) -> Vec<FinishedItem> {
    let cards: HashMap<&str, &TaskSummary> = f
        .snap
        .stages
        .iter()
        .flat_map(|c| &c.tasks)
        .map(|t| (t.id.as_str(), t))
        .collect();
    let fixes = |id: &str| {
        f.runs
            .iter()
            .filter(|r| r.task_id.as_deref() == Some(id) && r.role_kind == RoleKind::Fix)
            .count() as i64
    };
    let item = |t: &FactoryTask, at: Option<DateTime<Utc>>| {
        let card = cards.get(t.id.as_str());
        FinishedItem {
            task_id: t.id.clone(),
            title: one_line(&t.title, SUMMARY_CHARS),
            stage: t.stage,
            finished_at: at.map(|a| a.to_rfc3339()),
            cycle_seconds: match (starts.get(t.id.as_str()), at) {
                (Some(s), Some(a)) => Some(secs(*s, a)),
                _ => None,
            },
            fix_rounds: fixes(&t.id),
            cost_usd: task_cost.get(t.id.as_str()).copied().unwrap_or(0.0),
            pr_number: t.pr_number,
            pr_url: t.pr_url.clone(),
            pending_approval_action_id: card.and_then(|c| c.pending_approval_action_id),
            changes_requested: card.is_some_and(|c| c.changes_requested.is_some()),
            changes_requested_by_someone_else: card
                .is_some_and(|c| c.changes_requested_by_someone_else),
        }
    };
    let at = |t: &FactoryTask, pick: fn(&StageTimes) -> Option<DateTime<Utc>>| {
        times
            .get(&t.id)
            .and_then(pick)
            .or_else(|| parse_time(&t.updated_at))
    };
    let mut awaiting: Vec<(Option<DateTime<Utc>>, &FactoryTask)> = f
        .tasks
        .iter()
        .filter(|t| t.stage == TaskStage::AwaitingApproval)
        .map(|t| (at(t, |s| s.latest_awaiting), t))
        .collect();
    awaiting.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
    let mut done: Vec<(Option<DateTime<Utc>>, &FactoryTask)> = f
        .tasks
        .iter()
        .filter(|t| t.stage == TaskStage::Done)
        .map(|t| (at(t, |s| s.latest_done), t))
        .collect();
    done.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.id.cmp(&a.1.id)));
    done.truncate(FINISHED_DONE_LIMIT);
    awaiting
        .into_iter()
        .chain(done)
        .map(|(at, t)| item(t, at))
        .collect()
}

/// Seconds since the factory was last paused: its newest status-change
/// note to `paused`, else its `updated_at`. `None` unless paused.
fn paused_seconds(f: &Facts, now: DateTime<Utc>) -> Option<i64> {
    if f.factory.status != FactoryStatus::Paused {
        return None;
    }
    let at = f
        .events
        .iter()
        .rev()
        .find(|e| {
            data_str(e, "event") == Some(FACTORY_STATUS_CHANGED)
                && data_str(e, "to") == Some(FactoryStatus::Paused.as_str())
        })
        .map(|e| e.created_at.as_str())
        .unwrap_or(&f.factory.updated_at);
    Some(parse_time(at).map_or(0, |t| secs(t, now)))
}

// ----- the overview -----

/// Build the overview from `f`. `since` is the caller's local midnight.
pub(crate) fn build(f: &Facts, since: DateTime<Utc>, now: DateTime<Utc>) -> FactoryOverview {
    let times = stage_times(&f.events);
    let starts = first_starts(&f.runs);
    let units = review_units(&f.runs, &f.groups);
    let runs_of = runs_by_task(&f.runs);
    let mut task_cost: HashMap<&str, f64> = HashMap::new();
    for run in &f.runs {
        if let (Some(t), Some(c)) = (run.task_id.as_deref(), f.run_cost.get(&run.id)) {
            *task_cost.entry(t).or_default() += c;
        }
    }
    let progress = progress_of(&f.tasks, &runs_of, &units);

    // Pace and spend.
    let total = f.tasks.len();
    let done = f
        .tasks
        .iter()
        .filter(|t| t.stage == TaskStage::Done)
        .count();
    let remaining = total - done;
    let to_ready: Vec<i64> = f
        .tasks
        .iter()
        .filter_map(|t| {
            let start = starts.get(t.id.as_str())?;
            let ready = times.get(&t.id)?.first_ready?;
            (ready >= *start).then(|| secs(*start, ready))
        })
        .collect();
    let pace = pace(
        &done_times(&f.tasks, &times),
        &to_ready,
        remaining,
        since,
        now,
    );
    let done_costs: Vec<f64> = f
        .tasks
        .iter()
        .filter(|t| t.stage == TaskStage::Done)
        .map(|t| task_cost.get(t.id.as_str()).copied().unwrap_or(0.0))
        .collect();
    let spend = projection(
        f.snap.spend.spent_usd,
        f.factory.budget_usd,
        &done_costs,
        remaining,
    );

    // Lanes.
    let occ = occupants(&f.runs, &units);
    let live = assign_slots(&occ);
    let ctx = lane_ctx(f, &units, progress.clone(), now);
    let mut lane_runs: BTreeMap<usize, LaneRun> = BTreeMap::new();
    for (slot, i) in &live {
        if let Some(run) = ctx.lane_run(&occ[*i]) {
            lane_runs.insert(*slot, run);
        }
    }
    let max_workers = f.factory.max_workers;
    let slots = (max_workers.max(0) as usize).max(lane_runs.keys().max().copied().unwrap_or(0));
    let lanes: Vec<Lane> = (1..=slots)
        .map(|slot| Lane {
            slot,
            run: lane_runs.remove(&slot),
        })
        .collect();
    let lanes_busy = lanes.iter().filter(|l| l.run.is_some()).count();
    let capacity_left = f.snap.spend.capacity_left;
    let full_at = (capacity_left <= 0)
        .then(|| full_since(&f.runs, max_workers))
        .flatten();

    let needs = needs_you(f, &units, now);
    let next = up_next(f, &times);
    let paused = paused_seconds(f, now);
    let stalls: Vec<(i64, StallCause)> = f
        .snap
        .stages
        .iter()
        .flat_map(|c| &c.tasks)
        .filter_map(|t| t.stall.as_ref())
        .filter(|s| matches!(s.cause, StallCause::NoRun | StallCause::RunSilent))
        .map(|s| (s.seconds, s.cause))
        .collect();
    let health = health(&HealthInputs {
        status: Some(f.factory.status),
        never_started: f.snap.never_started,
        // The budget's own owner action reads as `budget`, not as waiting.
        needs: needs
            .iter()
            .filter(|n| !n.budget_reached)
            .map(|n| {
                (
                    n.waiting_seconds,
                    n.task_id
                        .as_deref()
                        .map(|t| blocked_by(t, &f.tasks))
                        .unwrap_or_default(),
                )
            })
            .collect(),
        spent_usd: f.snap.spend.spent_usd,
        budget_usd: f.factory.budget_usd,
        budget_wakes_held: f.snap.budget_wakes_held,
        stalls,
        lead_silent_seconds: f.snap.lead_stall.as_ref().map(|s| s.seconds),
        capacity_left: f.snap.spend.capacity_left,
        queued: next
            .iter()
            .filter(|n| matches!(n.waits_on, WaitsOn::Slot))
            .count(),
        paused_seconds: paused,
        done,
        total,
        eta_seconds: pace.eta_seconds,
    });

    FactoryOverview {
        factory_id: f.factory.id.clone(),
        name: f.factory.name.clone(),
        status: f.factory.status,
        never_started: f.snap.never_started,
        health,
        pace,
        spend,
        workers_busy: f.snap.spend.active_workers.max(0) as usize,
        lanes_busy,
        max_workers,
        capacity_left,
        full_since: full_at.map(|t| t.to_rfc3339()),
        full_seconds: full_at.map(|t| secs(t, now)),
        done,
        total,
        stage_counts: StageCounts::of(f.tasks.iter().map(|t| t.stage)),
        paused_seconds: paused,
        needs_you: needs,
        lanes,
        lead: lead_lane(f),
        decisions: f
            .decisions
            .iter()
            .rev()
            .map(|e| {
                let (text, reason) = story::split_reason(&e.body);
                DecisionItem {
                    event_id: e.id,
                    seq: e.seq,
                    task_id: e.task_id.clone(),
                    text: text.to_string(),
                    reason: reason.map(str::to_string),
                    created_at: e.created_at.clone(),
                }
            })
            .collect(),
        up_next: next,
        finished: finished(f, &times, &starts, &task_cost),
        acceptance: progress
            .into_iter()
            .filter(|(_, p)| p.total > 0)
            .map(|(id, p)| (id.to_string(), p))
            .collect(),
        task_cost_usd: f
            .tasks
            .iter()
            .filter(|t| t.stage != TaskStage::Done)
            .filter_map(|t| Some((t.id.clone(), *task_cost.get(t.id.as_str())?)))
            .collect(),
        delivery_mode: f.factory.delivery_mode,
        integration_branch: f.factory.integration_branch.clone(),
        pr_number: f.factory.pr_number,
        pr_url: f.factory.pr_url.clone(),
    }
}

/// The overview of `factory_id`, with stalls judged by `inputs` and
/// "today" starting at `since` (the caller's local midnight).
pub fn factory_overview_with(
    db: &Database,
    factory_id: &str,
    since: DateTime<Utc>,
    now: DateTime<Utc>,
    inputs: &StallInputs,
) -> Result<FactoryOverview> {
    Ok(build(&load(db, factory_id, now, inputs)?, since, now))
}

/// [`factory_overview_with`] with the settings' silence threshold and no
/// live-session facts.
pub fn factory_overview(
    db: &Database,
    factory_id: &str,
    since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<FactoryOverview> {
    factory_overview_with(db, factory_id, since, now, &StallInputs::from_settings(db)?)
}

mod health;
mod lanes;
mod pace;
mod rounds;
mod story;

pub use health::{HealthInputs, health};
use lanes::*;
pub use pace::{StageTimes, acceptance, pace, projection, stage_times};
use pace::{done_times, first_starts};
use rounds::*;
pub use story::{task_story, task_story_with};

#[cfg(test)]
mod tests;
