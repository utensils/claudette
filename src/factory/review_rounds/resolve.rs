//! Resolving a review round once its reviewers (and its merge run) have
//! settled: the merged findings, the ledger, the growth numbers, the loop's
//! step, and, in the same transaction as the resolution note, the owner's
//! ask or the automatic acceptance.
//!
//! [`sweep`] runs after every group resolution pass (each lead-wake trigger)
//! and on every supervisor tick, so a round whose last reviewer settled
//! while the app was down resolves on the next start.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use chrono::{DateTime, Utc};

use super::*;
use crate::factory::review_loop::{carry_forward, count_open_blocking, growth_stops, next_step};
use crate::factory::review_merge::{self as groups, GroupIndex, MEMBER_UNPLANNED, Source};
use crate::model::factory_review_loop::{
    FindingDissent, GrowthNumbers, MergedRound, RoundReviewer,
};
use crate::model::{FactoryRun, FactoryStatus, ReviewerReport, TaskStage};

/// The most open findings an ask lists.
pub const ASK_MAX_FINDINGS: usize = 20;

// ----- git facts -----

/// The branch's head commit and its merge base with `base_branch`, read in
/// `worktree`. A git failure (no worktree, not a repository, an unknown
/// base) gives `None`: the round is still recorded, without growth numbers.
pub async fn branch_shas(worktree: &str, base_branch: &str) -> (Option<String>, Option<String>) {
    if worktree.trim().is_empty() || !Path::new(worktree).is_dir() {
        return (None, None);
    }
    let head = crate::git::head_commit(worktree)
        .await
        .ok()
        .filter(|s| !s.is_empty());
    let base = match (&head, base_branch.trim()) {
        (Some(_), b) if !b.is_empty() => crate::diff::merge_base(worktree, "HEAD", b)
            .await
            .ok()
            .filter(|s| !s.is_empty()),
        _ => None,
    };
    (head, base)
}

/// Whether a changed path is a test or a doc, which the growth numbers
/// leave out. By path convention only:
///
/// - docs: `.md`, `.mdx`, `.rst`, `.adoc`, `.txt`; a `docs/` or `doc/`
///   directory; `README*`, `CHANGELOG*`;
/// - tests: a `tests/`, `test/`, `__tests__/`, `spec/`, `testdata/` or
///   `fixtures/` directory; `tests.rs`, `*_test(s).rs`, `*_test.go`,
///   `test_*.py`, `*_test.py`, `*.test.*`, `*.spec.*`, `*Test.java`,
///   `*Tests.swift`.
pub fn is_test_or_doc(path: &str) -> bool {
    let path = normalize_path(path);
    let mut parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let Some(file) = parts.pop() else {
        return false;
    };
    let dirs = parts;
    const DOC_DIRS: &[&str] = &["docs", "doc"];
    const TEST_DIRS: &[&str] = &["tests", "test", "__tests__", "spec", "testdata", "fixtures"];
    if dirs.iter().any(|d| {
        let d = d.to_ascii_lowercase();
        DOC_DIRS.contains(&d.as_str()) || TEST_DIRS.contains(&d.as_str())
    }) {
        return true;
    }
    let lower = file.to_ascii_lowercase();
    let (stem, ext) = match lower.rsplit_once('.') {
        Some((s, e)) => (s, e),
        None => (lower.as_str(), ""),
    };
    if matches!(ext, "md" | "mdx" | "rst" | "adoc" | "txt")
        || stem.starts_with("readme")
        || stem.starts_with("changelog")
    {
        return true;
    }
    stem == "tests"
        || stem == "test"
        || stem.ends_with("_test")
        || stem.ends_with("_tests")
        || stem.starts_with("test_")
        || stem.ends_with(".test")
        || stem.ends_with(".spec")
        || file.ends_with("Test.java")
        || file.ends_with("Tests.swift")
}

/// A changed or reported path as git prints it: forward slashes, no
/// leading `./` or `/`, no empty or `.` segments. A reviewer that writes
/// `./src/a.rs` means git's `src/a.rs`.
pub fn normalize_path(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// The line counts and added-line ranges a round's growth numbers come
/// from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Measured {
    /// Non-test, non-doc lines changed from the base to round 1's head.
    pub original_lines: u64,
    /// The same, from round 1's head to this round's head.
    pub fix_lines: u64,
    /// Lines added since round 1's head (`-U0` hunks), by path.
    pub fix_ranges: HashMap<String, Vec<(u64, u64)>>,
    /// Lines the whole branch added, by path.
    pub branch_ranges: HashMap<String, Vec<(u64, u64)>>,
}

fn counted_lines(stat: &[(String, u64, u64)]) -> u64 {
    stat.iter()
        .filter(|(path, _, _)| !is_test_or_doc(path))
        .map(|(_, a, d)| a + d)
        .sum()
}

/// Intersect two sets of `(start, count)` added-line ranges (both in `head`'s
/// line coordinates). Used when `base != first_base` so lines merged in from
/// an advancing base/integration branch (which are absent from `base..head`) are
/// excluded from `fix_ranges`.
fn intersect_line_ranges(
    a: &HashMap<String, Vec<(u64, u64)>>,
    b: &HashMap<String, Vec<(u64, u64)>>,
) -> HashMap<String, Vec<(u64, u64)>> {
    let mut out = HashMap::new();
    for (path, spans_a) in a {
        let Some(spans_b) = b.get(path) else {
            continue;
        };
        let mut kept = Vec::new();
        for &(s1, c1) in spans_a {
            let e1 = s1.saturating_add(c1);
            for &(s2, c2) in spans_b {
                let e2 = s2.saturating_add(c2);
                let start = s1.max(s2);
                let end = e1.min(e2);
                if start < end {
                    kept.push((start, end - start));
                }
            }
        }
        if !kept.is_empty() {
            kept.sort_unstable();
            let mut merged: Vec<(u64, u64)> = Vec::with_capacity(kept.len());
            for (start, count) in kept {
                if let Some(last) = merged.last_mut()
                    && start <= last.0.saturating_add(last.1)
                {
                    let end = last
                        .0
                        .saturating_add(last.1)
                        .max(start.saturating_add(count));
                    last.1 = end - last.0;
                } else {
                    merged.push((start, count));
                }
            }
            out.insert(path.clone(), merged);
        }
    }
    out
}

/// Measure the branch in `worktree`: `None` when a commit is unknown or
/// git fails. `round1_base` and `round1_head` are the first counted
/// round's; `base` and `head` this round's. The original change is
/// `round1_base..round1_head`. The fixes are `round1_head..head`, except
/// when the base moved (the branch merged the base/integration branch in):
/// then `fix_lines` counts only the branch's own non-merge commits since
/// round 1, and `fix_ranges` is intersected with `branch_ranges` (`base..head`)
/// so lines brought in from the moved base are not falsely counted as fix code.
pub async fn measure(
    worktree: &str,
    round1_base: Option<&str>,
    base: Option<&str>,
    round1_head: Option<&str>,
    head: Option<&str>,
) -> Option<Measured> {
    let (first_base, first, head) = (round1_base.or(base)?, round1_head?, head?);
    let base = base.unwrap_or(first_base);
    if !Path::new(worktree).is_dir() {
        return None;
    }
    let original = crate::git::diff_numstat(worktree, first_base, first)
        .await
        .ok()?;
    let branch_ranges = crate::diff::added_line_ranges(worktree, base, head)
        .await
        .ok()?;
    let (fix_lines, fix_ranges) = if first == head {
        (0, HashMap::new())
    } else {
        let fix = if base == first_base {
            crate::git::diff_numstat(worktree, first, head).await.ok()?
        } else {
            crate::git::log_numstat_own_commits(worktree, first, head, base)
                .await
                .ok()?
        };
        let raw_ranges = crate::diff::added_line_ranges(worktree, first, head)
            .await
            .ok()?;
        let ranges = if base == first_base {
            raw_ranges
        } else {
            intersect_line_ranges(&raw_ranges, &branch_ranges)
        };
        (counted_lines(&fix), ranges)
    };
    Some(Measured {
        original_lines: counted_lines(&original),
        fix_lines,
        fix_ranges,
        branch_ranges,
    })
}

fn in_ranges(ranges: &HashMap<String, Vec<(u64, u64)>>, path: &str, line: Option<i64>) -> bool {
    let (Some(spans), Some(line)) = (ranges.get(normalize_path(path).as_str()), line) else {
        return false;
    };
    let Ok(line) = u64::try_from(line) else {
        return false;
    };
    spans
        .iter()
        .any(|&(start, count)| line >= start && line < start + count)
}

/// The growth numbers of a round's merged findings. A finding is on fix
/// code when its line was added since round 1's head; a P0 predates the
/// change when its path is not in the branch diff, or its line is not one
/// the branch added.
pub fn growth_numbers(
    review_loop: &ReviewLoop,
    measured: &Measured,
    findings: &[BlockingFinding],
) -> GrowthNumbers {
    let blocking: Vec<&BlockingFinding> = findings
        .iter()
        .filter(|f| f.priority.is_none_or(|p| review_loop.blocking.contains(&p)))
        .collect();
    let on_fix = blocking
        .iter()
        .filter(|f| in_ranges(&measured.fix_ranges, &f.path, f.line))
        .count();
    let preexisting = findings
        .iter()
        .filter(|f| f.priority == Some(FindingPriority::P0))
        .filter(
            |f| match measured.branch_ranges.get(normalize_path(&f.path).as_str()) {
                None => true,
                Some(_) => f.line.is_some() && !in_ranges(&measured.branch_ranges, &f.path, f.line),
            },
        )
        .count();
    GrowthNumbers {
        original_lines: measured.original_lines,
        fix_lines: measured.fix_lines,
        blocking: count_open_blocking(review_loop, findings),
        blocking_on_fix_code: u32::try_from(on_fix).unwrap_or(u32::MAX),
        preexisting_p0: u32::try_from(preexisting).unwrap_or(u32::MAX),
    }
}

// ----- the ledger -----

fn same_place(a: &LedgerFinding, b: &LedgerFinding) -> bool {
    normalize_path(&a.path) == normalize_path(&b.path)
        && a.line == b.line
        && a.category == b.category
}

/// A reviewer's finding the merged report left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedEntry {
    pub finding: LedgerFinding,
    pub reason: String,
}

/// The ledger after round `round`: `prev` (the fix reports since already
/// applied) re-judged by this round's findings, `found`, in order.
///
/// - a finding raised again keeps its id and is `carried` (open again, even
///   if a fix declined it or reported it fixed);
/// - an earlier finding not raised again is `fixed` (a `declined` or
///   `deferred` one stays so);
/// - a new finding gets the id `F<round>-<k>`, unique across rounds;
/// - a finding the merge dropped is kept with its dissent, `declined`, and
///   never counts as open (an earlier finding it matches keeps its outcome
///   and gains the dissent).
///
/// Returns the ledger and the ledger id of each of `found`, same order.
pub fn next_ledger(
    prev: &[LedgerFinding],
    round: u32,
    found: Vec<LedgerFinding>,
    dropped: Vec<DroppedEntry>,
) -> (Vec<LedgerFinding>, Vec<String>) {
    let mut next_k = 0u32;
    let mut mint = || {
        next_k += 1;
        format!("F{round}-{next_k}")
    };
    let mut assigned: Vec<LedgerFinding> = Vec::new();
    let mut ids = Vec::with_capacity(found.len());
    let mut raised_again: HashSet<String> = HashSet::new();
    for mut f in found {
        let id = match prev
            .iter()
            .chain(assigned.iter())
            .find(|old| same_place(old, &f))
        {
            Some(old) => old.id.clone(),
            None => mint(),
        };
        if prev.iter().any(|p| p.id == id) {
            raised_again.insert(id.clone());
        }
        f.id = id.clone();
        f.round_raised = prev
            .iter()
            .find(|p| p.id == id)
            .map_or(round, |p| p.round_raised);
        f.outcome = FindingOutcome::Open;
        ids.push(id);
        assigned.push(f);
    }
    let mut ledger = carry_forward(prev, assigned);
    for entry in &mut ledger {
        let earlier = prev.iter().any(|p| p.id == entry.id);
        if earlier && !raised_again.contains(&entry.id) {
            entry.outcome = match entry.outcome {
                FindingOutcome::Declined => FindingOutcome::Declined,
                FindingOutcome::Deferred => FindingOutcome::Deferred,
                _ => FindingOutcome::Fixed,
            };
        }
    }
    for d in dropped {
        match ledger.iter_mut().find(|old| same_place(old, &d.finding)) {
            Some(old) => {
                for dissent in d.finding.dissent {
                    if !old.dissent.contains(&dissent) {
                        old.dissent.push(dissent);
                    }
                }
            }
            None => ledger.push(LedgerFinding {
                id: mint(),
                round_raised: round,
                outcome: FindingOutcome::Declined,
                reason: Some(format!("dropped by the merge: {}", d.reason)),
                ..d.finding
            }),
        }
    }
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(id.clone()));
    (ledger, ids)
}

fn ledger_entry(f: &BlockingFinding, round: u32, raised_by: Vec<String>) -> LedgerFinding {
    LedgerFinding {
        id: String::new(),
        round_raised: round,
        priority: f.priority,
        category: f.category.clone(),
        path: normalize_path(&f.path),
        line: f.line,
        scenario: f.scenario.clone(),
        raised_by,
        dissent: Vec::new(),
        on_fix_code: false,
        outcome: FindingOutcome::Open,
        reason: None,
    }
}

// ----- gathering a round -----

/// A settled round's reports, read back.
#[derive(Debug, Clone, Default)]
struct Gathered {
    reviewers: Vec<RoundReviewer>,
    /// The merged blocking findings (the merge run's, else every valid
    /// report's), with who raised each.
    merged: Vec<(BlockingFinding, Vec<String>, Vec<FindingDissent>)>,
    nits: u32,
    dropped: Vec<DroppedEntry>,
    /// At least one valid report: the round counts.
    valid: bool,
    result_run_id: Option<String>,
}

fn report_of(run: &FactoryRun) -> Option<ReviewerReport> {
    if run.status != RunStatus::Completed {
        return None;
    }
    serde_json::from_value(run.report.clone()?).ok()
}

fn unsettled(run: &FactoryRun) -> bool {
    matches!(
        run.status,
        RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
    )
}

/// Read a round's reports, or `None` while a reviewer, the group or its
/// merge run has not settled. A member with no run counts as failed once
/// recorded unplanned, or once the round is older than the queued-run
/// grace (its spawner died).
fn gather(
    db: &Database,
    round: &RoundView,
    groups_index: &GroupIndex,
    now: DateTime<Utc>,
) -> Result<Option<Gathered>> {
    let old = crate::factory::parse_time(&round.opened_at)
        .is_none_or(|t| t + crate::factory::runs::QUEUED_RUN_GRACE < now);
    let mut members: Vec<(String, String, Option<FactoryRun>)> = Vec::new();
    for (i, id) in round.opened.members.iter().enumerate() {
        let label = round.opened.labels.get(i).cloned().unwrap_or_default();
        match db.get_factory_run(id)? {
            Some(run) if unsettled(&run) => return Ok(None),
            Some(run) => members.push((id.clone(), groups::run_label(&run), Some(run))),
            None if old || db.factory_run_note_exists(id, MEMBER_UNPLANNED)? => {
                members.push((id.clone(), label, None))
            }
            None => return Ok(None),
        }
    }
    let mut merge_run = None;
    let mut merging_note = None;
    if let Some(group_id) = &round.opened.group_id {
        if !groups_index.is_resolved(group_id) {
            if old && members.iter().all(|(_, _, r)| r.is_none()) {
                // Sealed, then the spawner died before any member planned.
            } else {
                return Ok(None);
            }
        }
        if let Some(note) = groups_index.merging.get(group_id) {
            merging_note = Some(note.clone());
            if let Some(id) = note.get("merge_run_id").and_then(|v| v.as_str()) {
                match db.get_factory_run(id)? {
                    Some(run) if unsettled(&run) => return Ok(None),
                    other => merge_run = other,
                }
            }
        }
    }

    let mut out = Gathered::default();
    let reports: Vec<(String, String, Option<ReviewerReport>)> = members
        .iter()
        .map(|(id, label, run)| (id.clone(), label.clone(), run.as_ref().and_then(report_of)))
        .collect();
    for (id, label, report) in &reports {
        out.reviewers.push(RoundReviewer {
            label: label.clone(),
            run_id: Some(id.clone()),
            verdict: report.as_ref().map(|r| r.verdict),
            blocking: report
                .as_ref()
                .map_or(0, |r| u32::try_from(r.blocking.len()).unwrap_or(u32::MAX)),
            categories: report.as_ref().map_or_else(Vec::new, |r| {
                let mut seen = Vec::new();
                for f in &r.blocking {
                    let c = f.category.as_deref().map_or("", str::trim);
                    if !c.is_empty() && !seen.iter().any(|s: &String| s == c) {
                        seen.push(c.to_string());
                    }
                }
                seen
            }),
        });
    }
    let merged_report = merge_run.as_ref().and_then(report_of);
    match (merged_report, merging_note) {
        (Some(merged), Some(note)) => {
            out.valid = true;
            out.result_run_id = merge_run.as_ref().map(|r| r.id.clone());
            out.nits = u32::try_from(merged.nits.len()).unwrap_or(u32::MAX);
            let sources: Vec<Source> = note
                .get("sources")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let labels: Vec<(String, String)> = note
                .get("labels")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let source_finding = |id: &str| -> Option<(String, BlockingFinding)> {
                let label = sources.iter().find(|s| s.id == id)?.label.clone();
                let n = sources
                    .iter()
                    .filter(|s| s.label == label)
                    .position(|s| s.id == id)?;
                let run_id = labels.iter().find(|(l, _)| *l == label)?.1.clone();
                let report = reports
                    .iter()
                    .find(|(rid, _, _)| *rid == run_id)?
                    .2
                    .as_ref()?;
                Some((label, report.blocking.get(n)?.clone()))
            };
            for f in &merged.blocking {
                let mut dissent = Vec::new();
                for source in &f.sources {
                    if let Some((label, original)) = source_finding(source)
                        && original.priority.is_some()
                        && original.priority != f.priority
                    {
                        dissent.push(FindingDissent {
                            reviewer: label,
                            priority: original.priority,
                            dropped: false,
                            reason: None,
                        });
                    }
                }
                out.merged.push((f.clone(), f.raised_by.clone(), dissent));
            }
            for d in &merged.dropped {
                let Some((label, original)) = source_finding(&d.source) else {
                    continue;
                };
                let mut finding = ledger_entry(&original, round.opened.round, vec![label.clone()]);
                finding.dissent.push(FindingDissent {
                    reviewer: label,
                    priority: original.priority,
                    dropped: true,
                    reason: Some(d.reason.clone()),
                });
                out.dropped.push(DroppedEntry {
                    finding,
                    reason: d.reason.clone(),
                });
            }
        }
        _ => {
            for (id, label, report) in &reports {
                let Some(report) = report else { continue };
                out.valid = true;
                out.result_run_id.get_or_insert_with(|| id.clone());
                out.nits += u32::try_from(report.nits.len()).unwrap_or(u32::MAX);
                for f in &report.blocking {
                    out.merged
                        .push((f.clone(), vec![label.clone()], Vec::new()));
                }
            }
        }
    }
    Ok(Some(out))
}

// ----- resolving -----

/// A round this sweep resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedRound {
    pub task_id: String,
    pub round: u32,
    pub loop_on: bool,
    pub step: Option<LoopStep>,
    /// The owner's ask this resolution opened.
    pub asked: bool,
}

/// What to resolve a round with, read in one pass.
struct Pending {
    task: FactoryTask,
    state: TaskLoop,
    round: RoundView,
    gathered: Gathered,
    worktree: Option<String>,
    prev_ledger: Vec<LedgerFinding>,
    round1_head: Option<String>,
    round1_base: Option<String>,
    /// What the task's runs had cost when the previous round resolved.
    cost_before: Option<f64>,
}

/// Whether any unresolved review round in `factory_id` has all of its
/// reviewers settled and is ready for [`sweep`] to resolve.
pub fn has_ready_round(db: &Database, factory_id: &str, now: DateTime<Utc>) -> Result<bool> {
    let Some(factory) = db.get_factory(factory_id)? else {
        return Ok(false);
    };
    let tasks = db.list_factory_tasks(factory_id)?;
    let open = db.list_open_factory_owner_actions(factory_id)?;
    let loops = factory_loops(db, &factory.recipe, &tasks, &open)?;
    let index = GroupIndex::load(db, factory_id)?;
    for task in &tasks {
        let Some(latest) = loops.get(&task.id).and_then(TaskLoop::latest) else {
            continue;
        };
        if latest.resolved.is_none() && gather(db, latest, &index, now)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Resolve every round of the factory whose reviewers have settled, and
/// keep each task's asks in step with its loop: an ask whose round no
/// longer waits (a restarted task, an ended factory) is closed, and a
/// round that waits on the owner with no open ask (one closed by hand
/// before asks were refused, or left by a lowered `auto_rounds`) is asked
/// once more. Exactly once per round, also across connections and
/// processes. Returns the rounds this call resolved (the caller wakes the
/// lead when one has a loop).
pub async fn sweep(
    db_path: &Path,
    factory_id: &str,
    now: DateTime<Utc>,
) -> Result<Vec<ResolvedRound>> {
    let pending = {
        let db = Database::open(db_path)?;
        let Some(factory) = db.get_factory(factory_id)? else {
            return Ok(Vec::new());
        };
        let tasks = db.list_factory_tasks(factory_id)?;
        let open = db.list_open_factory_owner_actions(factory_id)?;
        let loops = factory_loops(&db, &factory.recipe, &tasks, &open)?;
        let index = GroupIndex::load(&db, factory_id)?;
        let mut workspaces: Option<HashMap<String, Option<String>>> = None;
        let mut pending = Vec::new();
        let ended = matches!(
            factory.status,
            FactoryStatus::Completed | FactoryStatus::Archived
        );
        for task in &tasks {
            let Some(state) = loops.get(&task.id) else {
                continue;
            };
            close_stale_asks(&db, state, ended)?;
            if !ended {
                ask_again(&db, task, state)?;
            }
            let Some(latest) = state.latest() else {
                continue;
            };
            if latest.resolved.is_some() {
                continue;
            }
            let Some(gathered) = gather(&db, latest, &index, now)? else {
                continue;
            };
            let worktree = match &task.workspace_id {
                Some(ws) => {
                    let map = match &mut workspaces {
                        Some(m) => m,
                        None => workspaces.insert(
                            db.list_workspaces()?
                                .into_iter()
                                .map(|w| (w.id, w.worktree_path))
                                .collect(),
                        ),
                    };
                    map.get(ws).cloned().flatten()
                }
                None => None,
            };
            // The ledger goes on from the newest round that counted: one
            // with no reports re-judged nothing.
            let prev = state.rounds.iter().rev().skip(1).find(|r| r.counts());
            let prev_ledger = match prev {
                Some(p) => {
                    let reports = fix_reports_since(&db, &task.id, p.resolved_at.as_deref())?;
                    let mut ledger = p
                        .resolved
                        .as_ref()
                        .map(|r| r.ledger.clone())
                        .unwrap_or_default();
                    apply_fix_reports(&mut ledger, &reports);
                    ledger
                }
                None => Vec::new(),
            };
            // The original change is what the first counted round
            // reviewed (this round, when none has counted yet).
            let first = state.rounds.iter().find(|r| r.counts()).unwrap_or(latest);
            let round1_head = first.opened.head_sha.clone();
            let round1_base = first.opened.base_sha.clone();
            let cost_before = state
                .rounds
                .iter()
                .rev()
                .skip(1)
                .find_map(|r| r.resolved.as_ref().and_then(|x| x.cost_usd));
            pending.push(Pending {
                task: task.clone(),
                state: state.clone(),
                round: latest.clone(),
                gathered,
                worktree,
                prev_ledger,
                round1_head,
                round1_base,
                cost_before,
            });
        }
        pending
    };

    let mut out = Vec::new();
    for p in pending {
        let measured = match &p.worktree {
            Some(wt) => {
                measure(
                    wt,
                    p.round1_base.as_deref(),
                    p.round.opened.base_sha.as_deref(),
                    p.round1_head.as_deref(),
                    p.round.opened.head_sha.as_deref(),
                )
                .await
            }
            None => None,
        };
        let db = Database::open(db_path)?;
        if let Some(r) = resolve_one(&db, factory_id, p, measured.as_ref())? {
            out.push(r);
        }
    }
    Ok(out)
}

fn close_stale_asks(db: &Database, state: &TaskLoop, ended: bool) -> Result<()> {
    // An ended factory waits on no one: every ask closes.
    let keep = state
        .waiting_round()
        .filter(|_| !ended)
        .map(|r| r.key.as_str());
    if state
        .open_asks
        .iter()
        .any(|(_, key)| Some(key.as_str()) != keep)
    {
        db.close_stale_review_loop_asks(
            &factory_of(state, db)?,
            &state.task_id,
            REVIEW_LOOP_ASK,
            keep,
            crate::factory::owner_review::REVIEW_LOOP_CLOSED_REASON,
        )?;
    }
    Ok(())
}

/// Ask the owner about the round waiting on them when no ask is open for
/// it: written once, also across connections (see
/// `Database::ask_review_loop_once`). Only while the task is being worked
/// (in flight or in review, not blocked): an approved or blocked task's
/// loop asks nothing.
fn ask_again(db: &Database, task: &FactoryTask, state: &TaskLoop) -> Result<()> {
    let Some(round) = state.waiting_round() else {
        return Ok(());
    };
    if !matches!(task.stage, TaskStage::InFlight | TaskStage::InReview)
        || task.blocked_reason.is_some()
        || round.ask_open
    {
        return Ok(());
    }
    let Some(resolved) = round.resolved.as_ref() else {
        return Ok(());
    };
    let rules = state.review_loop.clone().unwrap_or_default();
    let reason = state.waiting_reason(round);
    let (body, data) = ask_event(
        task,
        resolved,
        state.counted(),
        state.allowed(),
        &reason,
        state.run_round_offered(),
        &rules,
    );
    db.ask_review_loop_once(
        &task.factory_id,
        &task.id,
        &round.key,
        REVIEW_LOOP_ASK,
        REVIEW_LOOP_ANSWER,
        &body,
        &data,
    )?;
    Ok(())
}

/// The owner's ask about a resolved round: its body and data.
fn ask_event(
    task: &FactoryTask,
    resolved: &RoundResolved,
    rounds_done: u32,
    allowed: u32,
    reason: &LoopReason,
    offered: bool,
    rules: &ReviewLoop,
) -> (String, serde_json::Value) {
    let body = ask_text(task, resolved, rounds_done, reason, offered);
    let open: Vec<serde_json::Value> = resolved
        .ledger
        .iter()
        .filter(|f| is_open_blocking(rules, f))
        .take(ASK_MAX_FINDINGS)
        .map(|f| {
            serde_json::json!({
                "id": f.id,
                "priority": f.priority,
                "path": f.path,
                "line": f.line,
                "scenario": crate::factory::one_line(&f.scenario, FINDING_LINE_CHARS),
            })
        })
        .collect();
    let data = serde_json::json!({
        "event": REVIEW_LOOP_ASK,
        "round": resolved.record.round,
        "rounds_done": rounds_done,
        "rounds_allowed": allowed,
        "reason": reason,
        "reason_text": reason_text(reason),
        "open_blocking": resolved.open_blocking,
        "open_findings": open,
        "growth": resolved.record.growth,
        "cost_usd": resolved.cost_usd,
        "round_cost_usd": resolved.round_cost_usd,
        "options": answer_options(offered),
        "commands": answer_commands(&task.factory_id, &task.id, offered),
    });
    (body, data)
}

/// The answers an ask offers, in order.
pub fn answer_options(offered: bool) -> Vec<&'static str> {
    let mut options = Vec::new();
    if offered {
        options.push(LoopAnswer::RunRound.as_str());
    }
    options.extend([LoopAnswer::Accept.as_str(), LoopAnswer::TakeOver.as_str()]);
    options
}

/// The CLI commands that answer a task's ask, one per answer offered, in
/// [`answer_options`] order.
pub fn answer_commands(factory_id: &str, task_id: &str, offered: bool) -> Vec<String> {
    answer_options(offered)
        .into_iter()
        .map(|o| {
            format!(
                "claudette factory review-loop {factory_id} {task_id} --{}",
                o.replace('_', "-")
            )
        })
        .collect()
}

/// [`answer_commands`] as one sentence: each in backticks, "or" before
/// the last.
pub fn answer_command(factory_id: &str, task_id: &str, offered: bool) -> String {
    let quoted: Vec<String> = answer_commands(factory_id, task_id, offered)
        .into_iter()
        .map(|c| format!("`{c}`"))
        .collect();
    match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

fn factory_of(state: &TaskLoop, db: &Database) -> Result<String> {
    Ok(db
        .get_factory_task(&state.task_id)?
        .ok_or_else(|| FactoryError::not_found("task", &state.task_id))?
        .factory_id)
}

/// Resolve one gathered round: build the record and ledger, decide the
/// step, and write the resolution with its ask or decision once.
fn resolve_one(
    db: &Database,
    factory_id: &str,
    p: Pending,
    measured: Option<&Measured>,
) -> Result<Option<ResolvedRound>> {
    let Pending {
        task,
        state,
        round,
        gathered,
        prev_ledger,
        cost_before,
        ..
    } = p;
    let n = round.opened.round;
    let review_loop = state.review_loop.clone();
    let loop_on = review_loop.is_some();
    let rules = review_loop.clone().unwrap_or_default();
    let findings: Vec<BlockingFinding> =
        gathered.merged.iter().map(|(f, _, _)| f.clone()).collect();
    let found: Vec<LedgerFinding> = gathered
        .merged
        .iter()
        .map(|(f, by, dissent)| {
            let mut entry = ledger_entry(f, n, by.clone());
            entry.dissent = dissent.clone();
            entry.on_fix_code = measured.is_some_and(|m| in_ranges(&m.fix_ranges, &f.path, f.line));
            entry
        })
        .collect();
    let (ledger, ids) = if gathered.valid {
        next_ledger(&prev_ledger, n, found, gathered.dropped.clone())
    } else {
        (prev_ledger.clone(), Vec::new())
    };
    let open_blocking = count_open_blocking(&rules, &findings);
    let growth = measured.map(|m| growth_numbers(&rules, m, &findings));
    let counted_before = state.counted();
    // Rounds with no report do not count, so without this a lead could
    // retry them for ever: after MAX_ROUNDS_WITHOUT_REPORTS in a row the
    // loop asks the owner.
    let unreported = state.unreported_in_a_row(state.rounds.len().saturating_sub(1)) + 1;
    let step = match (&review_loop, gathered.valid) {
        (Some(l), true) => {
            let stops = growth
                .as_ref()
                .map(|g| growth_stops(l, counted_before + 1, g))
                .unwrap_or_default();
            Some(next_step(
                l,
                counted_before + 1,
                open_blocking,
                &stops,
                state.grants,
            ))
        }
        (Some(_), false) if unreported >= MAX_ROUNDS_WITHOUT_REPORTS => Some(LoopStep::AskOwner {
            reason: LoopReason::NoReports { rounds: unreported },
        }),
        _ => None,
    };
    let record = ReviewRoundRecord {
        round: n,
        head_sha: round.opened.head_sha.clone(),
        base_sha: round.opened.base_sha.clone(),
        counts: gathered.valid,
        reviewers: gathered.reviewers.clone(),
        merged: MergedRound {
            blocking: u32::try_from(findings.len()).unwrap_or(u32::MAX),
            nits: gathered.nits,
            dropped: u32::try_from(gathered.dropped.len()).unwrap_or(u32::MAX),
        },
        growth,
        findings: ids.clone(),
        step: step.clone(),
    };
    let entries: Vec<LedgerEntryFinding> = gathered
        .merged
        .iter()
        .zip(ids_per_finding(&ledger, &gathered.merged))
        .map(|((f, _, _), id)| LedgerEntryFinding {
            id,
            finding: f.clone(),
        })
        .collect();
    let cost_usd = crate::factory::usage::factory_usage(db, factory_id)
        .ok()
        .and_then(|u| u.by_task.into_iter().find(|t| t.task_id == task.id))
        .map(|t| t.cost);
    let round_cost_usd = cost_usd.map(|c| (c - cost_before.unwrap_or(0.0)).max(0.0));
    let resolved = RoundResolved {
        record,
        ledger: ledger.clone(),
        findings: entries,
        open_blocking,
        loop_on,
        abandoned: false,
        cost_usd,
        round_cost_usd,
        result_run_id: gathered.result_run_id.clone(),
    };
    let data = serde_json::to_value(&resolved).expect("a round always serializes");
    let body = resolution_body(&resolved);

    let mut extra = Vec::new();
    let mut asked = false;
    let ask_body;
    let decision_body;
    match &step {
        Some(LoopStep::AskOwner { reason } | LoopStep::Stop { reason }) => {
            let rounds_done = counted_before + u32::from(gathered.valid);
            // Offered from where the count stands, whatever stopped the
            // round: with `then: stop`, once a round was granted and the
            // allowance is used up again, no further round is offered.
            let allowed = state.allowed();
            let offered =
                !(rules.then == LoopThen::Stop && state.grants > 0 && rounds_done >= allowed);
            let (body, data) = ask_event(
                &task,
                &resolved,
                rounds_done,
                allowed,
                reason,
                offered,
                &rules,
            );
            ask_body = body;
            extra.push((FactoryEventKind::OwnerAction, ask_body.as_str(), data));
            asked = true;
        }
        Some(LoopStep::AcceptOpen) => {
            decision_body = format!(
                "Review loop on \u{201c}{}\u{201d}: {} round(s) done; accepted with {} blocking \
                 finding(s) open (the loop's `then: continue`)",
                crate::factory::one_line(&task.title, 80),
                counted_before + 1,
                open_blocking
            );
            extra.push((
                FactoryEventKind::Decision,
                decision_body.as_str(),
                serde_json::json!({ "event": REVIEW_LOOP_AUTO_ACCEPT, "round": n }),
            ));
        }
        _ => {}
    }
    let written = db.resolve_review_round_once(
        factory_id,
        &task.id,
        &round.key,
        REVIEW_ROUND_RESOLVED,
        &body,
        &data,
        &extra,
    )?;
    Ok(written.map(|_| ResolvedRound {
        task_id: task.id.clone(),
        round: n,
        loop_on,
        step,
        asked,
    }))
}

/// The ledger id of each merged finding (by place), same order.
fn ids_per_finding(
    ledger: &[LedgerFinding],
    merged: &[(BlockingFinding, Vec<String>, Vec<FindingDissent>)],
) -> Vec<String> {
    merged
        .iter()
        .map(|(f, _, _)| {
            ledger
                .iter()
                .rev()
                .find(|l| {
                    l.path == normalize_path(&f.path)
                        && l.line == f.line
                        && l.category == f.category
                })
                .map(|l| l.id.clone())
                .unwrap_or_default()
        })
        .collect()
}

fn resolution_body(r: &RoundResolved) -> String {
    let n = r.record.round;
    if !r.record.counts {
        return format!("Review round {n} resolved: no reviewer reported");
    }
    let step = match &r.record.step {
        None => String::new(),
        Some(s) => format!("; {}", step_text(s)),
    };
    format!(
        "Review round {n} resolved: {} blocking finding(s) open{step}",
        r.open_blocking
    )
}

/// What the loop does next, in words.
pub fn step_text(step: &LoopStep) -> String {
    match step {
        LoopStep::Converged => "converged: no blocking findings".into(),
        LoopStep::FixThenReview => {
            "fix then review: send the ledger's open findings to a fix run (run_resume), then \
             review again"
                .into()
        }
        LoopStep::AskOwner { reason } => format!("asked the owner ({})", reason_text(reason)),
        LoopStep::Stop { reason } => {
            format!("stopped; asked the owner once ({})", reason_text(reason))
        }
        LoopStep::AcceptOpen => "accepted with the findings open".into(),
    }
}

fn ask_text(
    task: &FactoryTask,
    r: &RoundResolved,
    rounds_done: u32,
    reason: &LoopReason,
    offered: bool,
) -> String {
    let cost = r
        .cost_usd
        .map(|c| format!(", ${c:.2} spent on the task"))
        .unwrap_or_default();
    let growth = r
        .record
        .growth
        .map(|g| {
            format!(
                "; fixes {} lines against {} original, {} of {} blocking on fix code, {} \
                 pre-existing P0",
                g.fix_lines, g.original_lines, g.blocking_on_fix_code, g.blocking, g.preexisting_p0
            )
        })
        .unwrap_or_default();
    format!(
        "Review loop on \u{201c}{}\u{201d} needs your call: {rounds_done} round(s) done, {} \
         blocking finding(s) open ({}){growth}{cost}. Answer in the task drawer, or with {}.",
        crate::factory::one_line(&task.title, 80),
        r.open_blocking,
        reason_text(reason),
        answer_command(&task.factory_id, &task.id, offered)
    )
}

// ----- the lead's wake line -----

/// The lead's one line for a resolved round with a loop: the round and the
/// step. A round without a loop, or one that never started, says nothing
/// (the group's or reviewer's own line already did).
pub fn wake_item(
    db: &Database,
    event: &FactoryEvent,
) -> Result<Option<crate::factory::orchestration::WakeItem>> {
    let r: RoundResolved = data_of(event);
    if !r.loop_on || r.abandoned {
        return Ok(None);
    }
    let task_title = match event.task_id.as_deref() {
        Some(id) => db
            .get_factory_task(id)?
            .map(|t| crate::factory::one_line(&t.title, 80))
            .unwrap_or_else(|| id.to_string()),
        None => String::new(),
    };
    let step = match &r.record.step {
        Some(s) => step_text(s),
        None => "no reviewer reported; the round does not count".into(),
    };
    Ok(Some(crate::factory::orchestration::WakeItem {
        event_id: event.id,
        run_id: r.result_run_id.clone().unwrap_or_default(),
        role: "review loop".into(),
        task_title,
        outcome: format!(
            "round {} resolved, {} blocking open: {step}",
            r.record.round, r.open_blocking
        ),
        summary: None,
        detail: None,
    }))
}
