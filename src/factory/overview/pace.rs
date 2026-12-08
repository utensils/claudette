//! Stage times, pace, spend projection and acceptance progress.

use super::*;

/// When a task reached the stages the overview counts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StageTimes {
    /// Its first move to `awaiting_approval`, else its first to `done`.
    pub first_ready: Option<DateTime<Utc>>,
    pub latest_done: Option<DateTime<Utc>>,
    pub latest_awaiting: Option<DateTime<Utc>>,
    /// Its latest move into `in_review`.
    pub latest_in_review: Option<DateTime<Utc>>,
}

/// [`StageTimes`] per task, from `stage_changed` events (oldest first).
pub fn stage_times(events: &[FactoryEvent]) -> HashMap<String, StageTimes> {
    let mut out: HashMap<String, StageTimes> = HashMap::new();
    let mut first_done: HashMap<String, DateTime<Utc>> = HashMap::new();
    for e in events {
        if e.kind != FactoryEventKind::StageChanged {
            continue;
        }
        let (Some(task), Some(at)) = (e.task_id.as_ref(), parse_time(&e.created_at)) else {
            continue;
        };
        let t = out.entry(task.clone()).or_default();
        match data_str(e, "to").and_then(|s| s.parse::<TaskStage>().ok()) {
            Some(TaskStage::AwaitingApproval) => {
                t.first_ready.get_or_insert(at);
                t.latest_awaiting = Some(at);
            }
            Some(TaskStage::Done) => {
                first_done.entry(task.clone()).or_insert(at);
                t.latest_done = Some(at);
            }
            Some(TaskStage::InReview) => t.latest_in_review = Some(at),
            _ => {}
        }
    }
    for (task, at) in first_done {
        let t = out.entry(task).or_default();
        t.first_ready.get_or_insert(at);
    }
    out
}

/// Each task's first run start (lead runs have no task).
pub(super) fn first_starts(runs: &[FactoryRun]) -> HashMap<&str, DateTime<Utc>> {
    let mut out: HashMap<&str, DateTime<Utc>> = HashMap::new();
    for run in runs {
        if let (Some(task), Some(at)) = (run.task_id.as_deref(), run_start(run)) {
            out.entry(task)
                .and_modify(|t| *t = (*t).min(at))
                .or_insert(at);
        }
    }
    out
}

// ----- pace and spend -----

/// When each done task was done: its latest move to `done`, else its
/// `updated_at`.
pub(super) fn done_times(
    tasks: &[FactoryTask],
    times: &HashMap<String, StageTimes>,
) -> Vec<DateTime<Utc>> {
    tasks
        .iter()
        .filter(|t| t.stage == TaskStage::Done)
        .filter_map(|t| {
            times
                .get(&t.id)
                .and_then(|s| s.latest_done)
                .or_else(|| parse_time(&t.updated_at))
        })
        .collect()
}

/// Done counts per local day, ETA at the recent pace and the median time
/// to ready.
///
/// - `done_at`: when each done task was done.
/// - `to_ready`: seconds from first run to ready, one per task that got
///   there.
/// - `remaining`: tasks not done.
/// - The ETA divides the time from the first of the recent completions
///   (the last seven days, but at least the newest two) to `now` by their
///   number, so a pause since the last one slows it; `None` under two.
pub fn pace(
    done_at: &[DateTime<Utc>],
    to_ready: &[i64],
    remaining: usize,
    since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Pace {
    let mut per_day = vec![0i64; PACE_DAYS];
    for at in done_at {
        if *at >= since {
            per_day[PACE_DAYS - 1] += 1;
            continue;
        }
        // Days before today, counting a day as 24 hours back from `since`:
        // [since - 24h, since) is yesterday (1), its start included.
        let back = ((since - *at).num_seconds() + 86_399) / 86_400;
        if back < PACE_DAYS as i64 {
            per_day[PACE_DAYS - 1 - back as usize] += 1;
        }
    }
    let mut sorted = to_ready.to_vec();
    sorted.sort_unstable();
    let median = match sorted.len() {
        0 => None,
        n if n % 2 == 1 => Some(sorted[n / 2]),
        n => Some((sorted[n / 2 - 1] + sorted[n / 2]) / 2),
    };
    let mut done: Vec<DateTime<Utc>> = done_at.to_vec();
    done.sort();
    let eta = (done.len() >= 2).then(|| {
        let week = now - Duration::days(PACE_DAYS as i64);
        let recent_from = done
            .iter()
            .position(|t| *t >= week)
            .unwrap_or(done.len())
            .min(done.len() - 2);
        let recent = &done[recent_from..];
        let per_task = (secs(recent[0], now) / recent.len() as i64).max(1);
        per_task * remaining as i64
    });
    Pace {
        done_today: per_day[PACE_DAYS - 1],
        done_per_day: per_day,
        median_to_ready_seconds: median,
        eta_seconds: eta,
    }
}

/// Spend at completion from the done tasks' costs. `None` under two done.
pub fn projection(
    spent_usd: f64,
    budget_usd: Option<f64>,
    done_costs: &[f64],
    remaining: usize,
) -> SpendProjection {
    let projected_usd = (done_costs.len() >= 2).then(|| {
        let avg = done_costs.iter().sum::<f64>() / done_costs.len() as f64;
        spent_usd + avg * remaining as f64
    });
    let over_budget =
        budget_usd.is_some_and(|b| spent_usd >= b || projected_usd.is_some_and(|p| p > b));
    SpendProjection {
        spent_usd,
        budget_usd,
        projected_usd,
        over_budget,
    }
}

// ----- acceptance -----

/// A report's `acceptanceMet`, read leniently from the stored JSON;
/// `None` when the report does not carry the field.
fn reported_met(run: &FactoryRun) -> Option<Vec<usize>> {
    run.report
        .as_ref()
        .and_then(|r| r.get("acceptanceMet"))
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_u64())
                .map(|n| n as usize)
                .collect()
        })
}

/// A report's `acceptanceMet`, empty when it has none.
fn met_of(run: &FactoryRun) -> Vec<usize> {
    reported_met(run).unwrap_or_default()
}

/// What a review group's merge run says was met: its own `acceptanceMet`
/// when its report carries the field, else the bullets every member that
/// completed with a report marked met. A member's report without the
/// field marked none (an empty `acceptanceMet` is not stored); a member
/// that failed or left no report is skipped. None when no member reported.
fn merge_met(merge: &FactoryRun, members: &[String], runs: &[&FactoryRun]) -> Vec<usize> {
    if let Some(met) = reported_met(merge) {
        return met;
    }
    let mut every: Option<BTreeSet<usize>> = None;
    for id in members {
        let Some(run) = runs
            .iter()
            .find(|r| r.id == *id && r.status == RunStatus::Completed && r.report.is_some())
        else {
            continue;
        };
        let met: BTreeSet<usize> = met_of(run).into_iter().collect();
        every = Some(match every {
            Some(e) => e.intersection(&met).copied().collect(),
            None => met,
        });
    }
    every.map(|e| e.into_iter().collect()).unwrap_or_default()
}

/// The union of what the task's newest worker report and newest review
/// or merge report say they verified. Indices past the task's bullets
/// are ignored. `runs` are the task's, oldest first. `merges` maps a
/// review group's merge run id to its member run ids: a merge report
/// without `acceptanceMet` stands for what its members agreed on (see
/// [`merge_met`]). While a group's merge run has not completed, the
/// newest member report counts, as before.
pub fn acceptance(
    task: &FactoryTask,
    runs: &[&FactoryRun],
    merges: &HashMap<&str, &[String]>,
) -> AcceptanceProgress {
    let total = task.acceptance.len();
    let newest = |kinds: &[RoleKind]| {
        runs.iter().rev().find(|r| {
            kinds.contains(&r.role_kind) && r.status == RunStatus::Completed && r.report.is_some()
        })
    };
    let worker = newest(&[RoleKind::Implement, RoleKind::Fix])
        .map(|r| met_of(r))
        .unwrap_or_default();
    let review = newest(&[RoleKind::Review, RoleKind::MergeReview])
        .map(|r| match merges.get(r.id.as_str()) {
            Some(members) => merge_met(r, members, runs),
            None => met_of(r),
        })
        .unwrap_or_default();
    let indices: BTreeSet<usize> = worker
        .into_iter()
        .chain(review)
        .filter(|i| *i < total)
        .collect();
    AcceptanceProgress {
        met: indices.len(),
        total,
        indices: indices.into_iter().collect(),
    }
}
