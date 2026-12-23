//! Combining the reports of a step's reviewers in code, with no merge agent.
//!
//! [`combine`] is pure: the same reports give the same result in whatever
//! order they arrive. It never drops a finding and never judges one:
//!
//! - findings at the same place (normalized path, line and category) become
//!   one [`CombinedFinding`], which keeps each reviewer's own words;
//! - a finding with no path, line or category has no place. It is never
//!   joined with another, even one with the same text;
//! - what blocks is decided from the priority each reviewer gave, so joining
//!   can never make a blocking finding stop blocking.
//!
//! Ids follow the review ledger ([`crate::factory::review_rounds`]):
//! `F<round>-<k>`, kept while the finding is raised again. The ledger's own
//! matching treats two missing lines or categories as equal, so findings are
//! matched here and only the outcome rules are shared.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::factory::review_loop::{carry_forward, count_open_blocking};
use crate::factory::review_merge::accounting::finding_id;
use crate::factory::review_rounds::resolve::{next_ledger, normalize_path};
use crate::model::factory::{FindingPriority, RiskChecked};
use crate::model::factory_review_loop::{FindingDissent, LedgerFinding, ReviewLoop};
use crate::model::{BlockingFinding, ReviewVerdict, ReviewerReport};

/// One reviewer of the step and what it reported.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewerResult {
    /// The reviewer's name. Names should be unique within a step; a repeated
    /// one gets a `#2`, `#3`, … suffix.
    pub reviewer: String,
    /// `None` when the reviewer failed or never reported.
    pub report: Option<ReviewerReport>,
}

/// What a round is combined with, besides its reports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CombineOptions<'a> {
    /// The round, from 1. New findings are named after it.
    pub round: u32,
    /// The priorities that block; `None` for the review loop's default (P0
    /// and P1). A finding with no priority always blocks.
    pub blocking: Option<&'a [FindingPriority]>,
    /// The ledger the previous round returned, with the fixes since applied;
    /// empty in round 1.
    pub previous: &'a [LedgerFinding],
}

/// Where the step stands after a round. Only [`Clean`](Self::Clean) passes, and
/// a missing review is never clean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CombinedOutcome {
    /// Every reviewer reported and nothing blocks. Findings of a lower priority
    /// may still be listed.
    Clean,
    /// At least one finding blocks.
    Blocking,
    /// Nothing listed blocks, but a reviewer asked for changes without
    /// listing any: see [`CombinedReview::unexplained`].
    ChangesWithoutFindings,
    /// Nothing listed blocks, but a reviewer did not report.
    MissingReports,
    /// No reviewer reported.
    NoReports,
}

/// A finding as one reviewer wrote it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RaisedFinding {
    pub reviewer: String,
    /// `<reviewer>-<n>`: the reviewer's nth finding, from 1.
    pub source: String,
    pub priority: Option<FindingPriority>,
    pub scenario: String,
    pub fix: String,
}

/// One finding of the round, joined from everyone who raised it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombinedFinding {
    /// The ledger id, stable across rounds.
    pub id: String,
    /// As git prints it.
    pub path: String,
    pub line: Option<i64>,
    pub category: Option<String>,
    /// The highest priority any reviewer gave it; `None` when none did.
    pub priority: Option<FindingPriority>,
    /// Whether it blocks for any reviewer that raised it.
    pub blocking: bool,
    /// Who raised it, each once, in name order.
    pub raised_by: Vec<String>,
    /// Each reviewer's own wording, highest priority first.
    pub raised: Vec<RaisedFinding>,
}

/// The rest of a reviewer's report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewerSummary {
    pub reviewer: String,
    /// `None` when the reviewer did not report.
    pub verdict: Option<ReviewVerdict>,
    /// How many findings it listed, before joining.
    pub findings: usize,
    pub nits: Vec<String>,
    pub risks_checked: Vec<RiskChecked>,
    pub acceptance_met: Vec<usize>,
    pub summary: String,
}

/// Several reviewers' reports as one result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombinedReview {
    pub outcome: CombinedOutcome,
    /// Blocking first, then by priority and place.
    pub findings: Vec<CombinedFinding>,
    /// Every reviewer, in name order.
    pub reviewers: Vec<ReviewerSummary>,
    /// The reviewers that asked for changes but listed no finding.
    pub unexplained: Vec<String>,
    /// Every finding of the step so far. Pass it to the next round.
    pub ledger: Vec<LedgerFinding>,
}

/// Combine a round's reports. See the module docs for the rules.
///
/// Stricter than the factory's ledger, where any valid report counts. While a
/// reviewer has no report, the round is not [`CombinedOutcome::Clean`] and an
/// earlier finding nobody raised again stays open: the one who did not report
/// may be the one who raised it.
pub fn combine(results: &[ReviewerResult], options: &CombineOptions<'_>) -> CombinedReview {
    let mut rules = ReviewLoop::default();
    if let Some(blocking) = options.blocking {
        rules.blocking = blocking.to_vec();
    }
    let results = in_name_order(results);

    let mut findings = join(&results, &rules);
    let unexplained: Vec<String> = results
        .iter()
        .filter(|(_, report)| {
            report.is_some_and(|r| {
                r.verdict == ReviewVerdict::ChangesRequested && r.blocking.is_empty()
            })
        })
        .map(|(name, _)| name.clone())
        .collect();
    let reported = results.iter().any(|(_, report)| report.is_some());
    let complete = reported && results.iter().all(|(_, report)| report.is_some());

    let outcome = if !reported {
        CombinedOutcome::NoReports
    } else if findings.iter().any(|f| f.blocking) {
        CombinedOutcome::Blocking
    } else if !unexplained.is_empty() {
        CombinedOutcome::ChangesWithoutFindings
    } else if !complete {
        CombinedOutcome::MissingReports
    } else {
        CombinedOutcome::Clean
    };

    // An earlier finding nobody raised again counts as fixed, but only on
    // the word of reviewers who all said what they found.
    let settle_unraised = complete && unexplained.is_empty();
    let ledger = update_ledger(&mut findings, options, &rules, settle_unraised);

    CombinedReview {
        outcome,
        findings,
        reviewers: results.iter().map(|(n, r)| summarize(n, *r)).collect(),
        unexplained,
        ledger,
    }
}

/// The reports sorted by reviewer name, each name made unique. Reports that
/// share a name are told apart by their content, never by arrival.
fn in_name_order(results: &[ReviewerResult]) -> Vec<(String, Option<&ReviewerReport>)> {
    let mut sorted: Vec<&ReviewerResult> = results.iter().collect();
    sorted.sort_by_cached_key(|r| {
        let content = serde_json::to_string(&r.report).expect("a report always serializes");
        (r.reviewer.clone(), content)
    });
    let mut taken: HashSet<String> = results.iter().map(|r| r.reviewer.clone()).collect();
    let mut previous: Option<&str> = None;
    let mut out = Vec::with_capacity(sorted.len());
    for r in sorted {
        let name = if previous == Some(r.reviewer.as_str()) {
            (2..)
                .map(|n| format!("{}#{n}", r.reviewer))
                .find(|name| taken.insert(name.clone()))
                .expect("an unused suffix")
        } else {
            r.reviewer.clone()
        };
        previous = Some(&r.reviewer);
        out.push((name, r.report.as_ref()));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn summarize(name: &str, report: Option<&ReviewerReport>) -> ReviewerSummary {
    ReviewerSummary {
        reviewer: name.to_string(),
        verdict: report.map(|r| r.verdict),
        findings: report.map_or(0, |r| r.blocking.len()),
        nits: report.map_or_else(Vec::new, |r| r.nits.clone()),
        risks_checked: report.map_or_else(Vec::new, |r| r.risks_checked.clone()),
        acceptance_met: report.map_or_else(Vec::new, |r| r.acceptance_met.clone()),
        summary: report.map_or_else(String::new, |r| r.summary.clone()),
    }
}

// ----- joining -----

type Place = (String, i64, String);

/// Where a finding is, when it says so in full. A blank path or category, or
/// a line below 1, says nothing.
fn place(path: &str, line: Option<i64>, category: Option<&str>) -> Option<Place> {
    let path = normalize_path(path);
    let line = line.filter(|l| *l > 0)?;
    let category = trimmed(category)?;
    (!path.is_empty()).then_some((path, line, category))
}

fn trimmed(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// The round's findings, joined by place, in an order that depends only on
/// their content. Ids are still empty.
fn join(results: &[(String, Option<&ReviewerReport>)], rules: &ReviewLoop) -> Vec<CombinedFinding> {
    let mut placed: BTreeMap<Place, CombinedFinding> = BTreeMap::new();
    let mut out = Vec::new();
    for (reviewer, report) in results {
        let Some(report) = report else { continue };
        for (i, finding) in report.blocking.iter().enumerate() {
            let single = single(reviewer, i + 1, finding, rules);
            match place(&finding.path, finding.line, finding.category.as_deref()) {
                Some(place) => match placed.get_mut(&place) {
                    Some(joined) => absorb(joined, single),
                    None => {
                        placed.insert(place, single);
                    }
                },
                None => out.push(single),
            }
        }
    }
    out.extend(placed.into_values());
    for f in &mut out {
        f.raised.sort_by(|a, b| {
            (a.priority.is_none(), a.priority, a).cmp(&(b.priority.is_none(), b.priority, b))
        });
        f.raised_by = f.raised.iter().map(|r| r.reviewer.clone()).collect();
        f.raised_by.sort();
        f.raised_by.dedup();
    }
    out.sort_by_cached_key(|f| {
        (
            Reverse(f.blocking),
            (f.priority.is_none(), f.priority),
            (f.path.clone(), f.line, f.category.clone()),
            f.raised.clone(),
        )
    });
    out
}

fn single(
    reviewer: &str,
    n: usize,
    finding: &BlockingFinding,
    rules: &ReviewLoop,
) -> CombinedFinding {
    CombinedFinding {
        id: String::new(),
        path: normalize_path(&finding.path),
        line: finding.line,
        category: trimmed(finding.category.as_deref()),
        priority: finding.priority,
        blocking: count_open_blocking(rules, std::slice::from_ref(finding)) > 0,
        raised_by: Vec::new(),
        raised: vec![RaisedFinding {
            reviewer: reviewer.to_string(),
            source: finding_id(reviewer, n),
            priority: finding.priority,
            scenario: finding.scenario.clone(),
            fix: finding.fix.clone(),
        }],
    }
}

fn absorb(joined: &mut CombinedFinding, other: CombinedFinding) {
    // `P0` is the smallest. A missing priority is no priority, not the lowest.
    joined.priority = [joined.priority, other.priority]
        .into_iter()
        .flatten()
        .min();
    joined.blocking |= other.blocking;
    joined.raised.extend(other.raised);
}

// ----- ids and the ledger -----

/// Give each finding its id and return the ledger after the round.
fn update_ledger(
    findings: &mut [CombinedFinding],
    options: &CombineOptions<'_>,
    rules: &ReviewLoop,
    settle_unraised: bool,
) -> Vec<LedgerFinding> {
    let previous = options.previous;
    let matches = match_previous(findings, previous);
    let mut taken: HashSet<String> = previous.iter().map(|p| p.id.clone()).collect();
    let mut k = 0u32;
    for (finding, matched) in findings.iter_mut().zip(&matches) {
        finding.id = match matched {
            Some(i) => previous[*i].id.clone(),
            None => loop {
                k += 1;
                let id = format!("F{}-{k}", options.round);
                if taken.insert(id.clone()) {
                    break id;
                }
            },
        };
    }

    let mut ledger = Vec::with_capacity(previous.len() + findings.len());
    for (i, old) in previous.iter().enumerate() {
        let old = std::slice::from_ref(old);
        match matches.iter().position(|m| *m == Some(i)) {
            Some(f) => {
                let entry = ledger_entry(&findings[f], options.round, rules);
                let priority = entry.priority;
                let mut carried = carry_forward(old, vec![entry]);
                // `carry_forward` keeps the old priority when the new one is
                // missing, which could hide a finding that blocks.
                carried[0].priority = priority;
                ledger.extend(carried);
            }
            None if settle_unraised => {
                ledger.extend(next_ledger(old, options.round, Vec::new(), Vec::new()).0);
            }
            None => ledger.extend_from_slice(old),
        }
    }
    for (finding, matched) in findings.iter().zip(&matches) {
        if matched.is_none() {
            ledger.push(ledger_entry(finding, options.round, rules));
        }
    }
    ledger
}

/// The earlier finding each of `findings` raises again, by index. One earlier
/// finding is matched at most once.
///
/// A finding with a place matches by place. One without matches only the same
/// words about the same path, line and category, and prefers the entry its
/// own reviewer raised; reworded, it is a new finding.
fn match_previous(findings: &[CombinedFinding], previous: &[LedgerFinding]) -> Vec<Option<usize>> {
    let mut used = HashSet::new();
    let mut matches = vec![None; findings.len()];
    for same_reviewer in [true, false] {
        for (finding, matched) in findings.iter().zip(matches.iter_mut()) {
            if matched.is_some() {
                continue;
            }
            *matched = previous.iter().enumerate().position(|(i, old)| {
                !used.contains(&i)
                    && raised_again(finding, old)
                    && (!same_reviewer
                        || finding.raised_by.iter().any(|r| old.raised_by.contains(r)))
            });
            used.extend(*matched);
        }
    }
    matches
}

fn raised_again(finding: &CombinedFinding, old: &LedgerFinding) -> bool {
    let here = place(&finding.path, finding.line, finding.category.as_deref());
    let there = place(&old.path, old.line, old.category.as_deref());
    match (here, there) {
        (Some(here), Some(there)) => here == there,
        (None, None) => {
            let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
            let scenario = words(&finding.raised[0].scenario);
            !scenario.is_empty()
                && scenario == words(&old.scenario)
                && finding.path == normalize_path(&old.path)
                && finding.line == old.line
                && finding.category == trimmed(old.category.as_deref())
        }
        _ => false,
    }
}

fn ledger_entry(finding: &CombinedFinding, round: u32, rules: &ReviewLoop) -> LedgerFinding {
    // The ledger decides what is open and blocking from this one field. When
    // the finding blocks for a reason its highest priority does not show, leave
    // the priority out: that always blocks.
    let priority = finding
        .priority
        .filter(|p| !finding.blocking || rules.blocking.contains(p));
    // Whatever the entry does not say, so a priority left out is still kept.
    let mut dissent: Vec<FindingDissent> = Vec::new();
    for raised in &finding.raised {
        let entry = FindingDissent {
            reviewer: raised.reviewer.clone(),
            priority: raised.priority,
            ..FindingDissent::default()
        };
        if raised.priority.is_some() && raised.priority != priority && !dissent.contains(&entry) {
            dissent.push(entry);
        }
    }
    LedgerFinding {
        id: finding.id.clone(),
        round_raised: round,
        priority,
        category: finding.category.clone(),
        path: finding.path.clone(),
        line: finding.line,
        scenario: finding.raised[0].scenario.clone(),
        raised_by: finding.raised_by.clone(),
        dissent,
        ..LedgerFinding::default()
    }
}

#[cfg(test)]
mod tests;
