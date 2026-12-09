//! Finding ids, and the check that a merged review loses none of them.
//!
//! When a merge run is planned, every blocking finding of every report it
//! is given gets an id, `<reviewer label>-<n>` (n from 1, in report order).
//! The ids go into the merge prompt and into the `review_group_merging`
//! note (`data.sources`). The merged report must then name each id exactly
//! once: in one finding's `sources`, or in `dropped` with a reason. A report
//! that misses, repeats or invents an id is refused, so a reviewer's
//! finding cannot disappear between its report and the merged one.
//!
//! `raisedBy` is derived here from `sources`; what the agent wrote there is
//! replaced.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::model::{FactoryRun, ReviewerReport, RoleKind};

use super::GroupIndex;
use crate::factory::{ReportError, Result};

/// One stamped reviewer finding: its id and the reviewer that raised it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    /// The reviewer's label, as in the merge prompt and the tallies.
    pub label: String,
}

/// The id of a reviewer's `n`th blocking finding (from 1).
pub fn finding_id(label: &str, n: usize) -> String {
    format!("{label}-{n}")
}

/// A copy of a reviewer's report with an `id` on each blocking finding, and
/// those ids in report order.
pub fn stamp_report(label: &str, report: &serde_json::Value) -> (serde_json::Value, Vec<Source>) {
    let count = report
        .get("blocking")
        .and_then(|b| b.as_array())
        .map_or(0, Vec::len);
    let ids: Vec<String> = (1..=count).map(|n| finding_id(label, n)).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let stamped = stamp_with(report, &refs).expect("one id per finding");
    let sources = ids
        .into_iter()
        .map(|id| Source {
            id,
            label: label.to_string(),
        })
        .collect();
    (stamped, sources)
}

/// A copy of a reviewer's report with `ids` on its blocking findings, in
/// order. `None` unless there is exactly one id per finding.
pub fn stamp_with(report: &serde_json::Value, ids: &[&str]) -> Option<serde_json::Value> {
    let mut stamped = report.clone();
    let mut none = Vec::new();
    let findings = stamped
        .get_mut("blocking")
        .and_then(|b| b.as_array_mut())
        .unwrap_or(&mut none);
    if findings.len() != ids.len() {
        return None;
    }
    for (finding, id) in findings.iter_mut().zip(ids) {
        finding.as_object_mut()?.insert("id".into(), (*id).into());
    }
    Some(stamped)
}

/// The ids stamped for `run`'s merge, from its group's merging note. `None`
/// when the run merges no stamped group (a note written before ids existed,
/// or a merge run planned outside a group).
pub fn stamped_sources(db: &Database, run: &FactoryRun) -> Result<Option<Vec<Source>>> {
    let index = GroupIndex::load(db, &run.factory_id)?;
    Ok(index
        .merging_of_run(&run.id)
        .and_then(|note| note.get("sources"))
        .and_then(|s| serde_json::from_value(s.clone()).ok()))
}

/// The merge-only fields a report uses, by wire name.
fn merge_fields_used(report: &ReviewerReport) -> Vec<&'static str> {
    let mut used = Vec::new();
    if report.blocking.iter().any(|f| !f.raised_by.is_empty()) {
        used.push("raisedBy");
    }
    if report.blocking.iter().any(|f| !f.sources.is_empty()) {
        used.push("sources");
    }
    if !report.dropped.is_empty() {
        used.push("dropped");
    }
    used
}

/// Refuse a report that is not a merged one but carries merge-only fields:
/// there are no stamped ids to check them against.
pub fn refuse_merge_fields(report: &ReviewerReport) -> std::result::Result<(), String> {
    let used = merge_fields_used(report);
    if used.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} may only appear in a merged review of stamped reviewer findings; leave {} out",
        used.join(", "),
        if used.len() == 1 { "it" } else { "them" }
    ))
}

/// Check a merged report against the ids stamped for it and set each
/// finding's `raisedBy`. Every id in `expected` must appear exactly once
/// across `blocking[].sources` and `dropped[].source`; no other id may
/// appear; every finding needs a source and every drop a reason. The error
/// names each offending id so the agent can correct the report.
pub fn account(
    report: &mut ReviewerReport,
    expected: &[Source],
) -> std::result::Result<(), String> {
    for id in report
        .blocking
        .iter_mut()
        .flat_map(|f| f.sources.iter_mut())
        .chain(report.dropped.iter_mut().map(|d| &mut d.source))
    {
        *id = id.trim().to_string();
    }
    let label_of: HashMap<&str, &str> = expected
        .iter()
        .map(|s| (s.id.as_str(), s.label.as_str()))
        .collect();

    let mut listed: Vec<&str> = Vec::new();
    let mut count: HashMap<&str, usize> = HashMap::new();
    let all = report
        .blocking
        .iter()
        .flat_map(|f| f.sources.iter())
        .chain(report.dropped.iter().map(|d| &d.source));
    for id in all {
        let n = count.entry(id.as_str()).or_default();
        *n += 1;
        if *n == 1 {
            listed.push(id.as_str());
        }
    }

    let quoted = |ids: Vec<&str>| ids.join(", ");
    let mut problems = Vec::new();
    let missing: Vec<&str> = expected
        .iter()
        .map(|s| s.id.as_str())
        .filter(|id| !count.contains_key(id))
        .collect();
    if !missing.is_empty() {
        problems.push(format!("Missing: {}.", quoted(missing)));
    }
    let repeated: Vec<&str> = listed.iter().copied().filter(|id| count[id] > 1).collect();
    if !repeated.is_empty() {
        problems.push(format!("Listed more than once: {}.", quoted(repeated)));
    }
    let unknown: Vec<&str> = listed
        .iter()
        .copied()
        .filter(|id| !label_of.contains_key(id))
        .collect();
    if !unknown.is_empty() {
        problems.push(format!("Not a reviewer finding id: {}.", quoted(unknown)));
    }
    let unsourced: Vec<String> = report
        .blocking
        .iter()
        .enumerate()
        .filter(|(_, f)| f.sources.is_empty())
        .map(|(i, _)| format!("blocking[{i}]"))
        .collect();
    if !unsourced.is_empty() {
        problems.push(format!(
            "No `sources` (a merged finding must come from a reviewer's finding): {}.",
            unsourced.join(", ")
        ));
    }
    let unexplained: Vec<&str> = report
        .dropped
        .iter()
        .filter(|d| d.reason.trim().is_empty())
        .map(|d| d.source.as_str())
        .collect();
    if !unexplained.is_empty() {
        problems.push(format!(
            "Dropped without a reason: {}.",
            quoted(unexplained)
        ));
    }
    if !problems.is_empty() {
        return Err(format!(
            "every reviewer finding id must appear exactly once, in one finding's `sources` or \
             as a `source` in `dropped`. {} Correct the report and call report_submit again.",
            problems.join(" ")
        ));
    }

    // Labels in panel order, each once.
    let mut order: Vec<&str> = Vec::new();
    for source in expected {
        if !order.contains(&source.label.as_str()) {
            order.push(&source.label);
        }
    }
    for finding in &mut report.blocking {
        let labels: HashSet<&str> = finding
            .sources
            .iter()
            .filter_map(|id| label_of.get(id.as_str()).copied())
            .collect();
        finding.raised_by = order
            .iter()
            .filter(|label| labels.contains(**label))
            .map(|label| label.to_string())
            .collect();
    }
    Ok(())
}

/// Validate the merge-only fields of a `ReviewerReport` submitted by `run`.
/// A merge run with stamped ids is accounted ([`account`]); any other run
/// may not use the fields at all.
pub fn check(
    db: &Database,
    run: &FactoryRun,
    mut report: ReviewerReport,
) -> Result<ReviewerReport> {
    let invalid = |message: String| {
        crate::factory::FactoryError::Report(ReportError::Invalid {
            role_kind: run.role_kind,
            message,
        })
    };
    let stamped = match run.role_kind {
        RoleKind::MergeReview => stamped_sources(db, run)?,
        _ => None,
    };
    match stamped {
        Some(expected) => account(&mut report, &expected).map_err(invalid)?,
        None => refuse_merge_fields(&report).map_err(invalid)?,
    }
    Ok(report)
}

/// How many findings a stored merged report dropped.
pub fn dropped_count(report: Option<&serde_json::Value>) -> usize {
    report
        .and_then(|r| r.get("dropped"))
        .and_then(|d| d.as_array())
        .map_or(0, Vec::len)
}

#[cfg(test)]
mod tests;
