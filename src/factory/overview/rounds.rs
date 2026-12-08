//! Review rounds: a group's runs as one unit, their tally and findings.

use super::*;
use crate::factory::review_rounds::{fix_reports_after, is_open_blocking};

/// A review round: a group's members and merge run, or one review run.
#[derive(Debug, Clone)]
pub(super) struct ReviewUnit<'a> {
    pub(super) task_id: Option<&'a str>,
    /// Members in the role's order (some may never have run).
    pub(super) members: Vec<String>,
    pub(super) merge: Option<String>,
    /// The runs that exist, oldest first.
    pub(super) runs: Vec<&'a FactoryRun>,
}

impl ReviewUnit<'_> {
    pub(super) fn start(&self) -> Option<DateTime<Utc>> {
        self.runs.iter().filter_map(|r| run_start(r)).min()
    }
}

/// Every review round, in run order of their first run.
pub(super) fn review_units<'a>(runs: &'a [FactoryRun], groups: &GroupIndex) -> Vec<ReviewUnit<'a>> {
    let by_id: HashMap<&str, &FactoryRun> = runs.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut claimed: HashSet<&str> = HashSet::new();
    let mut units: Vec<(usize, ReviewUnit<'a>)> = Vec::new();
    let position: HashMap<&str, usize> = runs
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.as_str(), i))
        .collect();
    for g in &groups.groups {
        let merge = groups
            .merging
            .get(&g.group_id)
            .and_then(|d| d.get("merge_run_id"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let mut ids: Vec<&str> = g.members.iter().map(String::as_str).collect();
        ids.extend(merge.as_deref());
        let mut unit_runs: Vec<&FactoryRun> =
            ids.iter().filter_map(|id| by_id.get(id).copied()).collect();
        if unit_runs.is_empty() {
            continue;
        }
        unit_runs.sort_by_key(|r| position.get(r.id.as_str()).copied());
        for r in &unit_runs {
            claimed.insert(r.id.as_str());
        }
        let first = position[unit_runs[0].id.as_str()];
        units.push((
            first,
            ReviewUnit {
                task_id: g.task_id.as_deref().and_then(|t| {
                    unit_runs
                        .iter()
                        .find_map(|r| r.task_id.as_deref().filter(|rt| *rt == t))
                }),
                members: g.members.clone(),
                merge,
                runs: unit_runs,
            },
        ));
    }
    for (i, run) in runs.iter().enumerate() {
        if matches!(run.role_kind, RoleKind::Review | RoleKind::MergeReview)
            && !claimed.contains(run.id.as_str())
        {
            units.push((
                i,
                ReviewUnit {
                    task_id: run.task_id.as_deref(),
                    members: vec![run.id.clone()],
                    merge: None,
                    runs: vec![run],
                },
            ));
        }
    }
    units.sort_by_key(|(i, _)| *i);
    units.into_iter().map(|(_, u)| u).collect()
}

/// Each review group's merge run id, with the group's member run ids.
pub(super) fn merge_members<'a>(units: &'a [ReviewUnit<'_>]) -> HashMap<&'a str, &'a [String]> {
    units
        .iter()
        .filter_map(|u| Some((u.merge.as_deref()?, u.members.as_slice())))
        .collect()
}

pub(super) fn severity(v: ReviewVerdict) -> u8 {
    match v {
        ReviewVerdict::Approve => 0,
        ReviewVerdict::ChangesRequested => 1,
    }
}

/// The round's reviewers counted; its verdict is the completed merge's,
/// else the worst reported.
pub(super) fn tally(unit: &ReviewUnit<'_>) -> RoundTally {
    let by_id: HashMap<&str, &FactoryRun> = unit.runs.iter().map(|r| (r.id.as_str(), *r)).collect();
    let mut t = RoundTally {
        reviewers: unit.members.len(),
        ..Default::default()
    };
    let mut worst: Option<ReviewVerdict> = None;
    for id in &unit.members {
        match by_id.get(id.as_str()) {
            Some(run) if is_unsettled(run) => t.reading += 1,
            Some(run) if run.status == RunStatus::Completed => match reviewer_report(run) {
                Some(report) => {
                    t.reported += 1;
                    match report.verdict {
                        ReviewVerdict::Approve => t.approve += 1,
                        ReviewVerdict::ChangesRequested => t.changes_requested += 1,
                    }
                    t.blocking += report.blocking.len();
                    if worst.is_none_or(|w| severity(report.verdict) > severity(w)) {
                        worst = Some(report.verdict);
                    }
                }
                None => t.failed += 1,
            },
            _ => t.failed += 1,
        }
    }
    let merged = unit
        .merge
        .as_deref()
        .and_then(|id| by_id.get(id))
        .filter(|r| r.status == RunStatus::Completed)
        .and_then(|r| reviewer_report(r));
    if let Some(m) = merged {
        t.blocking = m.blocking.len();
        t.verdict = Some(m.verdict);
    } else {
        t.verdict = worst;
    }
    t
}

/// The round's blocking findings still open as the task's review loop
/// counts them; `None` when no loop governs the task.
///
/// Once the task's newest round resolved, the loop's ledger after its
/// newest counted round, with the fix reports since applied: open (or
/// carried) findings at a priority in the loop's `blocking`. While the
/// newest round is still resolving, the round's findings at such a
/// priority.
pub(super) fn open_blocking(
    unit: &ReviewUnit<'_>,
    state: &TaskLoop,
    runs: &[FactoryRun],
) -> Option<usize> {
    let review_loop = state.review_loop.as_ref()?;
    let resolved = state.latest().is_some_and(|r| r.resolved.is_some());
    match state.last_counted().filter(|_| resolved) {
        Some(counted) => {
            let task_runs = runs
                .iter()
                .filter(|r| r.task_id.as_deref() == Some(state.task_id.as_str()));
            let fixes = fix_reports_after(task_runs, counted.resolved_at.as_deref());
            Some(
                state
                    .ledger(&fixes)
                    .iter()
                    .filter(|f| is_open_blocking(review_loop, f))
                    .count(),
            )
        }
        None => Some(
            findings(unit)
                .iter()
                .filter(|f| f.priority.is_none_or(|p| review_loop.blocking.contains(&p)))
                .count(),
        ),
    }
}

/// The blocking findings of a round: the merged report's, else every
/// member's.
pub(super) fn findings(unit: &ReviewUnit<'_>) -> Vec<StoryFinding> {
    let merged = unit
        .merge
        .as_deref()
        .and_then(|id| unit.runs.iter().find(|r| r.id == id))
        .filter(|r| r.status == RunStatus::Completed)
        .and_then(|r| reviewer_report(r));
    let reports: Vec<ReviewerReport> = match merged {
        Some(m) => vec![m],
        None => unit
            .runs
            .iter()
            .filter(|r| Some(r.id.as_str()) != unit.merge.as_deref())
            .filter(|r| r.status == RunStatus::Completed)
            .filter_map(|r| reviewer_report(r))
            .collect(),
    };
    reports
        .into_iter()
        .flat_map(|r| r.blocking)
        .map(|f| StoryFinding {
            priority: f.priority,
            path: f.path,
            line: f.line,
            scenario: one_line(&f.scenario, SUMMARY_CHARS),
        })
        .collect()
}
