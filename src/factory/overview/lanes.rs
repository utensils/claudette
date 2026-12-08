//! Worker lanes: who occupies which slot, replayed from run history,
//! and the lead's lane.

use super::*;

/// What occupies a worker slot: an implement or fix run, or a review round.
#[derive(Debug, Clone)]
pub(super) struct Occupant<'a> {
    pub(super) runs: Vec<&'a FactoryRun>,
    pub(super) review: Option<ReviewUnit<'a>>,
    pub(super) start: DateTime<Utc>,
    /// `None` while any of its runs is unsettled.
    pub(super) end: Option<DateTime<Utc>>,
    /// Position of its first run, to break start-time ties.
    pub(super) order: usize,
}

pub(super) fn occupants<'a>(runs: &'a [FactoryRun], units: &[ReviewUnit<'a>]) -> Vec<Occupant<'a>> {
    let position: HashMap<&str, usize> = runs
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.as_str(), i))
        .collect();
    let epoch = DateTime::<Utc>::UNIX_EPOCH;
    let make = |runs: Vec<&'a FactoryRun>, review: Option<ReviewUnit<'a>>| {
        let start = runs
            .iter()
            .filter_map(|r| run_start(r))
            .min()
            .unwrap_or(epoch);
        let end = if runs.iter().any(|r| is_unsettled(r)) {
            None
        } else {
            Some(
                runs.iter()
                    .filter_map(|r| r.finished_at.as_deref().and_then(parse_time))
                    .max()
                    .unwrap_or(start),
            )
        };
        let order = runs
            .iter()
            .filter_map(|r| position.get(r.id.as_str()).copied())
            .min()
            .unwrap_or(usize::MAX);
        Occupant {
            runs,
            review,
            start,
            end,
            order,
        }
    };
    let mut out: Vec<Occupant<'a>> = runs
        .iter()
        .filter(|r| matches!(r.role_kind, RoleKind::Implement | RoleKind::Fix))
        .map(|r| make(vec![r], None))
        .collect();
    out.extend(units.iter().map(|u| make(u.runs.clone(), Some(u.clone()))));
    out.sort_by(|a, b| a.start.cmp(&b.start).then(a.order.cmp(&b.order)));
    out
}

/// Replay every occupant in start order: each takes the lowest slot free
/// when it starts, and frees it when it ends. Returns the slot of each
/// live occupant (by index into `occ`). A live run keeps its slot however
/// others start and settle around it, without storing anything.
pub(super) fn assign_slots(occ: &[Occupant<'_>]) -> Vec<(usize, usize)> {
    let mut active: Vec<(usize, usize)> = Vec::new(); // (slot, index)
    for (i, o) in occ.iter().enumerate() {
        active.retain(|(_, j)| occ[*j].end.is_none_or(|end| end > o.start));
        let mut slot = 1;
        while active.iter().any(|(s, _)| *s == slot) {
            slot += 1;
        }
        active.push((slot, i));
    }
    active.retain(|(_, j)| occ[*j].end.is_none());
    active.sort();
    active
}

pub(super) fn role_label(factory: &Factory, role: &str) -> String {
    factory
        .recipe
        .roles
        .iter()
        .find(|r| r.id == role && !r.label.trim().is_empty())
        .map_or_else(|| role.to_string(), |r| r.label.clone())
}

/// Review round numbers by the round's first run id, per task.
pub(super) fn round_numbers(units: &[ReviewUnit<'_>]) -> HashMap<String, u32> {
    let mut seen: HashMap<&str, u32> = HashMap::new();
    let mut out = HashMap::new();
    for u in units {
        let n = seen.entry(u.task_id.unwrap_or("")).or_default();
        *n += 1;
        if let Some(first) = u.runs.first() {
            out.insert(first.id.clone(), *n);
        }
    }
    out
}

pub(super) struct LaneCtx<'a> {
    pub(super) f: &'a Facts,
    pub(super) title: HashMap<&'a str, &'a str>,
    pub(super) progress: HashMap<&'a str, AcceptanceProgress>,
    pub(super) rounds: HashMap<String, u32>,
    pub(super) cards: HashMap<&'a str, &'a TaskSummary>,
    pub(super) now: DateTime<Utc>,
}

impl LaneCtx<'_> {
    pub(super) fn lane_run(&self, o: &Occupant<'_>) -> Option<LaneRun> {
        let merge = o.review.as_ref().and_then(|u| u.merge.as_deref());
        let rep = o
            .runs
            .iter()
            .find(|r| Some(r.id.as_str()) == merge && is_unsettled(r))
            .or_else(|| o.runs.iter().rev().find(|r| is_unsettled(r)))?;
        let task_id = rep.task_id.clone();
        let stall = task_id
            .as_deref()
            .and_then(|t| self.cards.get(t))
            .and_then(|c| c.stall.clone())
            .filter(|s| {
                s.cause == StallCause::RunSilent
                    && s.detail
                        .run_id
                        .as_deref()
                        .is_some_and(|id| o.runs.iter().any(|r| r.id == id))
            });
        Some(LaneRun {
            run_id: rep.id.clone(),
            run_ids: o.runs.iter().map(|r| r.id.clone()).collect(),
            task_title: task_id
                .as_deref()
                .and_then(|t| self.title.get(t))
                .map(|t| t.to_string()),
            acceptance: task_id
                .as_deref()
                .and_then(|t| self.progress.get(t))
                .cloned()
                .unwrap_or_default(),
            task_id,
            role: rep.role.clone(),
            role_label: role_label(&self.f.factory, &rep.role),
            role_kind: if o.review.is_some() {
                RoleKind::Review
            } else {
                rep.role_kind
            },
            review_round: o
                .review
                .as_ref()
                .and_then(|u| u.runs.first())
                .and_then(|r| self.rounds.get(&r.id).copied()),
            backend_id: rep.backend_id.clone(),
            model: rep.model.clone(),
            status: rep.status,
            age_seconds: secs(o.start, self.now),
            cost_usd: o
                .runs
                .iter()
                .filter_map(|r| self.f.run_cost.get(&r.id))
                .fold(0.0, |a, c| a + c),
            stall,
            chat_session_id: rep.chat_session_id.clone(),
            workspace_id: rep.workspace_id.clone(),
            review: o.review.as_ref().map(tally),
        })
    }
}

/// Each task's acceptance progress; `runs_of` is each task's runs, oldest
/// first, and `units` every review round.
pub(super) fn progress_of<'a>(
    tasks: &'a [FactoryTask],
    runs_of: &HashMap<&str, Vec<&FactoryRun>>,
    units: &[ReviewUnit<'_>],
) -> HashMap<&'a str, AcceptanceProgress> {
    let merges = merge_members(units);
    tasks
        .iter()
        .map(|t| {
            let runs = runs_of.get(t.id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
            (t.id.as_str(), acceptance(t, runs, &merges))
        })
        .collect()
}

pub(super) fn lane_ctx<'a>(
    f: &'a Facts,
    units: &[ReviewUnit<'_>],
    progress: HashMap<&'a str, AcceptanceProgress>,
    now: DateTime<Utc>,
) -> LaneCtx<'a> {
    LaneCtx {
        f,
        title: f
            .tasks
            .iter()
            .map(|t| (t.id.as_str(), t.title.as_str()))
            .collect(),
        progress,
        rounds: round_numbers(units),
        cards: cards(&f.snap),
        now,
    }
}

/// The snapshot's cards by task id.
pub(super) fn cards(snap: &FactoryStatusSnapshot) -> HashMap<&str, &TaskSummary> {
    snap.stages
        .iter()
        .flat_map(|c| &c.tasks)
        .map(|t| (t.id.as_str(), t))
        .collect()
}

/// Each task's runs, oldest first.
pub(super) fn runs_by_task(runs: &[FactoryRun]) -> HashMap<&str, Vec<&FactoryRun>> {
    let mut out: HashMap<&str, Vec<&FactoryRun>> = HashMap::new();
    for run in runs {
        if let Some(t) = run.task_id.as_deref() {
            out.entry(t).or_default().push(run);
        }
    }
    out
}

pub(super) fn lead_lane(f: &Facts) -> LeadLane {
    let lead = f
        .runs
        .iter()
        .rev()
        .find(|r| r.role_kind == RoleKind::Lead && is_unsettled(r));
    let state = if f.factory.status != FactoryStatus::Active {
        LeadState::Stopped
    } else if f.snap.lead_wakes_held {
        LeadState::Held
    } else if f.snap.budget_wakes_held {
        LeadState::BudgetHeld
    } else if f.snap.lead_stall.is_some() {
        LeadState::Silent
    } else if let Some(run) = lead {
        if run
            .chat_session_id
            .as_ref()
            .is_some_and(|s| f.busy_sessions.contains(s))
        {
            LeadState::Working
        } else {
            LeadState::WaitingForRun
        }
    } else {
        LeadState::Stopped
    };
    LeadLane {
        state,
        run_id: lead.map(|r| r.id.clone()),
        backend_id: lead.and_then(|r| r.backend_id.clone()),
        model: lead.and_then(|r| r.model.clone()),
        chat_session_id: lead
            .and_then(|r| r.chat_session_id.clone())
            .or_else(|| f.factory.lead_session_id.clone()),
        stall: f.snap.lead_stall.clone(),
    }
}

/// When the implement and fix runs last came to fill every one of
/// `max_workers` slots, replayed from their plan and settle times (a run
/// holds a slot from being planned, as the spawn gate counts it). `None`
/// unless they fill every slot now.
pub(super) fn full_since(runs: &[FactoryRun], max_workers: i64) -> Option<DateTime<Utc>> {
    if max_workers <= 0 {
        return None;
    }
    // (time, +1 / -1); at one instant a settle frees before a plan takes.
    let mut moves: Vec<(DateTime<Utc>, i64)> = Vec::new();
    for run in runs
        .iter()
        .filter(|r| matches!(r.role_kind, RoleKind::Implement | RoleKind::Fix))
    {
        let Some(planned) = parse_time(&run.created_at) else {
            continue;
        };
        if is_unsettled(run) {
            moves.push((planned, 1));
        } else if let Some(end) = run.finished_at.as_deref().and_then(parse_time) {
            moves.push((planned, 1));
            moves.push((end.max(planned), -1));
        }
    }
    moves.sort();
    let mut busy = 0;
    let mut since = None;
    for (at, d) in moves {
        let was_full = busy >= max_workers;
        busy += d;
        if busy >= max_workers && !was_full {
            since = Some(at);
        } else if busy < max_workers {
            since = None;
        }
    }
    since
}
