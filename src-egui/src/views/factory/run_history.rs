//! A task's run history, oldest first:
//! each settled run with its outcome and report, and a review round with
//! several reviewers as one entry, the member runs under the consolidated
//! result. A round whose notes are not among the events is not guessed at.

use std::collections::{BTreeMap, HashMap, HashSet};

use egui::Ui;
use serde_json::Value;

use claudette::factory::review_merge::{
    MEMBER_UNPLANNED, REVIEW_GROUP, REVIEW_GROUP_MERGING, REVIEW_GROUP_RESOLVED,
};
use claudette::model::{FactoryEvent, FactoryEventKind, FactoryRun, RoleKind};

use super::{meta, model, para};
use crate::i18n::{t as tr, tf, try_t};
use crate::theme::ThemeTokens;
use crate::theme::fonts::Type;

const NS: &str = "factory";

#[derive(Debug, PartialEq)]
struct Member<'a> {
    run: Option<&'a FactoryRun>,
    label: Option<String>,
    /// For a member with no run, why it did not start.
    status: Option<String>,
    fallback_from: Option<String>,
    is_result: bool,
}

#[derive(Debug, PartialEq)]
struct Round<'a> {
    at: String,
    /// The `round.state_*` suffix.
    state: &'static str,
    members: Vec<Member<'a>>,
    merge: Option<&'a FactoryRun>,
    reason: String,
    /// The member findings a consolidated report names by source id.
    sources: BTreeMap<String, Value>,
}

#[derive(Debug, PartialEq)]
enum Entry<'a> {
    Run(&'a FactoryRun),
    Round(Round<'a>),
}

fn string(v: &Value, key: &str) -> Option<String> {
    v.get(key)?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn array<'a>(v: Option<&'a Value>, key: &str) -> &'a [Value] {
    v.and_then(|v| v.get(key))
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Id `<label>-<n>` is finding `n` (from 1) of that label's report.
fn sources(note: &Value, runs: &HashMap<&str, &FactoryRun>) -> BTreeMap<String, Value> {
    let run_of: HashMap<&str, &str> = array(Some(note), "labels")
        .iter()
        .filter_map(|pair| Some((pair.get(0)?.as_str()?, pair.get(1)?.as_str()?)))
        .collect();
    array(Some(note), "sources")
        .iter()
        .filter_map(|source| {
            let (id, label) = (string(source, "id")?, string(source, "label")?);
            let n: usize = id.strip_prefix(&label)?.strip_prefix('-')?.parse().ok()?;
            let report = runs.get(run_of.get(label.as_str())?)?.report.as_ref()?;
            let finding = report.get("blocking")?.get(n.checked_sub(1)?)?;
            Some((id, finding.clone()))
        })
        .collect()
}

fn rounds<'a>(runs: &'a [FactoryRun], events: &[FactoryEvent], task_id: &str) -> Vec<Round<'a>> {
    let by_id: HashMap<&str, &FactoryRun> = runs.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut sealed: BTreeMap<String, (&str, &Value)> = BTreeMap::new();
    let mut resolved: BTreeMap<String, (bool, &Value)> = BTreeMap::new();
    let mut unplanned: HashMap<&str, &Value> = HashMap::new();
    for e in events {
        let Some(data) = e.data.as_ref().filter(|_| e.kind == FactoryEventKind::Note) else {
            continue;
        };
        let Some(name) = data.get("event").and_then(Value::as_str) else {
            continue;
        };
        if name == MEMBER_UNPLANNED
            && let Some(run) = &e.run_id
        {
            unplanned.insert(run, data);
            continue;
        }
        if e.task_id.as_deref() != Some(task_id) {
            continue;
        }
        let Some(group) = string(data, "group_id").or_else(|| e.run_id.clone()) else {
            continue;
        };
        if name == REVIEW_GROUP {
            sealed.insert(group, (&e.created_at, data));
        } else if (name == REVIEW_GROUP_MERGING || name == REVIEW_GROUP_RESOLVED)
            // Should both notes exist, the merge is what ran.
            && !resolved.get(&group).is_some_and(|r| r.0)
        {
            resolved.insert(group, (name == REVIEW_GROUP_MERGING, data));
        }
    }
    let groups: std::collections::BTreeSet<&String> =
        sealed.keys().chain(resolved.keys()).collect();
    let mut out = Vec::new();
    for group in groups {
        let seal = sealed.get(group);
        let end = resolved.get(group).map(|r| r.1);
        let merging = resolved.get(group).is_some_and(|r| r.0);
        let ids = |v: Option<&Value>| -> Vec<String> {
            array(v, "members")
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        };
        let mut member_ids = ids(seal.map(|s| s.1));
        if member_ids.is_empty() {
            member_ids = ids(end);
        }
        if member_ids.is_empty() {
            continue;
        }
        let merge = end
            .filter(|_| merging)
            .and_then(|n| by_id.get(string(n, "merge_run_id")?.as_str()).copied());
        let state = match end {
            None => "pending",
            Some(_) if merging => match merge.map(|r| model::run_status_key(r.status)) {
                Some("completed") => "merged",
                Some("failed" | "stopped" | "timed_out") => "merge_failed",
                _ => "merging",
            },
            Some(n) => match n.get("outcome").and_then(Value::as_str) {
                Some("single") => "single",
                Some("merge_refused") => "merge_refused",
                Some("abandoned") => "abandoned",
                _ => "failed",
            },
        };
        let result = end
            .filter(|_| state == "single")
            .and_then(|n| string(n, "result_run_id"));
        let members: Vec<Member> = member_ids
            .iter()
            .map(|id| {
                let tally = array(end, "tallies")
                    .iter()
                    .find(|t| t.get("run_id").and_then(Value::as_str) == Some(id));
                let never = unplanned.get(id.as_str()).copied();
                let run = by_id.get(id.as_str()).copied();
                let of = |v: Option<&Value>, key| v.and_then(|v| string(v, key));
                Member {
                    run,
                    label: of(tally, "label").or_else(|| of(never, "label")),
                    status: match run {
                        Some(_) => None,
                        None => of(never, "reason").or_else(|| of(tally, "status")),
                    },
                    fallback_from: of(tally, "fallback_from"),
                    is_result: result.as_ref() == Some(id),
                }
            })
            .collect();
        let first = members
            .iter()
            .filter_map(|m| m.run)
            .map(|r| r.created_at.as_str());
        let at = seal
            .map(|s| s.0)
            .or_else(|| first.min())
            .unwrap_or_default();
        out.push(Round {
            at: at.to_owned(),
            state,
            reason: end.and_then(|n| string(n, "reason")).unwrap_or_default(),
            sources: end
                .filter(|_| merging)
                .map(|n| sources(n, &by_id))
                .unwrap_or_default(),
            merge,
            members,
        });
    }
    out
}

fn history<'a>(runs: &'a [FactoryRun], events: &[FactoryEvent], task_id: &str) -> Vec<Entry<'a>> {
    let rounds = rounds(runs, events, task_id);
    let grouped: HashSet<&str> = rounds
        .iter()
        .flat_map(|r| r.members.iter().filter_map(|m| m.run).chain(r.merge))
        .map(|r| r.id.as_str())
        .collect();
    let mut out: Vec<(String, Entry)> = runs
        .iter()
        .filter(|r| r.task_id.as_deref() == Some(task_id) && !grouped.contains(r.id.as_str()))
        .map(|r| (r.created_at.clone(), Entry::Run(r)))
        .collect();
    out.extend(rounds.into_iter().map(|r| (r.at.clone(), Entry::Round(r))));
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.into_iter().map(|e| e.1).collect()
}

fn state_key(state: &str) -> &'static str {
    match state {
        "pending" => "round.state_pending",
        "merging" => "round.state_merging",
        "merged" => "round.state_merged",
        "merge_failed" => "round.state_merge_failed",
        "single" => "round.state_single",
        "merge_refused" => "round.state_merge_refused",
        "abandoned" => "round.state_abandoned",
        _ => "round.state_failed",
    }
}

fn role(kind: RoleKind) -> &'static str {
    tr(
        NS,
        match kind {
            RoleKind::Lead => "role_kind.lead",
            RoleKind::Implement => "role_kind.implement",
            RoleKind::Review => "role_kind.review",
            RoleKind::MergeReview => "role_kind.merge_review",
            RoleKind::Fix => "role_kind.fix",
        },
    )
}

/// One run: who ran it, how it ended, its summary and its report.
fn run_body(
    ui: &mut Ui,
    t: &ThemeTokens,
    run: &FactoryRun,
    title: Option<&str>,
    note: Option<String>,
    round: Option<(usize, &BTreeMap<String, Value>)>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        para(
            ui,
            title.unwrap_or(role(run.role_kind)),
            Type::BodyStrong,
            t.c.text_primary,
        );
        let agent = model::agent_label(run.backend_id.as_deref(), run.model.as_deref());
        meta(ui, agent, t.c.text_dim);
        let status = format!("run_status.{}", model::run_status_key(run.status));
        meta(ui, try_t(NS, &status).unwrap_or_default(), t.c.text_muted);
        let field = |key| run.report.as_ref().and_then(|r| r.get(key)?.as_str());
        let outcome = match field("verdict") {
            Some(v @ ("approve" | "changes_requested")) => {
                try_t(NS, &format!("verdict.{v}")).map(str::to_owned)
            }
            _ => field("status").map(|s| {
                try_t(NS, &format!("report_status.{s}")).map_or_else(|| s.to_owned(), str::to_owned)
            }),
        };
        if let Some(outcome) = outcome {
            meta(ui, outcome, t.c.text_muted);
        }
        let when = run.finished_at.as_ref().or(run.started_at.as_ref());
        let when = when.unwrap_or(&run.created_at);
        meta(
            ui,
            crate::format::format_timestamp_short(when),
            t.c.text_faint,
        );
    });
    if let Some(note) = note {
        para(ui, note, Type::Caption, t.c.text_muted);
    }
    if let Some(e) = &run.error {
        para(ui, e.clone(), Type::Caption, t.c.status_stopped);
    }
    if let Some(report) = &run.report {
        if let Some(sum) = report.get("summary").and_then(Value::as_str) {
            para(ui, sum, Type::Caption, t.c.text_dim);
        }
        super::run_report::show_in_round(ui, t, &run.id, report, round);
    }
}

fn member_note(m: &Member) -> Option<String> {
    let label = |key, value: &Option<String>| value.as_ref().map(|v| tf(NS, key, &[("label", v)]));
    let parts: Vec<String> = [
        label("round.member_label", &m.label),
        label("round.fallback_for", &m.fallback_from),
        m.is_result
            .then(|| tr(NS, "round.member_result").to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

pub(super) fn show(
    ui: &mut Ui,
    t: &ThemeTokens,
    runs: &[FactoryRun],
    events: &[FactoryEvent],
    task_id: &str,
) {
    let entries = history(runs, events, task_id);
    if entries.is_empty() {
        para(ui, tr(NS, "drawer.no_runs"), Type::Body, t.c.text_dim);
    }
    for (i, entry) in entries.iter().enumerate() {
        ui.push_id(("history", i), |ui| match entry {
            Entry::Run(run) => run_body(ui, t, run, None, None, None),
            Entry::Round(round) => {
                para(
                    ui,
                    tr(NS, "round.title"),
                    Type::BodyStrong,
                    t.c.text_primary,
                );
                let count = tf(NS, "round.reviewers", &[("count", &round.members.len())]);
                let state = tf(NS, state_key(round.state), &[("reason", &round.reason)]);
                para(
                    ui,
                    format!("{count} · {state}"),
                    Type::Caption,
                    t.c.text_muted,
                );
                ui.indent("round", |ui| {
                    if let Some(run) = round.merge {
                        let title = tr(NS, "round.consolidated");
                        let of = Some((round.members.len(), &round.sources));
                        run_body(ui, t, run, Some(title), None, of);
                    }
                    para(ui, tr(NS, "round.members"), Type::Caption, t.c.text_muted);
                    for (n, m) in round.members.iter().enumerate() {
                        ui.push_id(n, |ui| match m.run {
                            Some(run) => run_body(ui, t, run, None, member_note(m), None),
                            None => {
                                let reason = m.status.clone();
                                let reason = reason
                                    .unwrap_or_else(|| tr(NS, "round.reason_unknown").to_owned());
                                let line = [
                                    Some(tr(NS, "role_kind.review").to_owned()),
                                    m.label.clone(),
                                    Some(tf(
                                        NS,
                                        "round.member_not_started",
                                        &[("reason", &reason)],
                                    )),
                                ];
                                let line: Vec<_> = line.into_iter().flatten().collect();
                                para(ui, line.join(" · "), Type::Caption, t.c.text_muted);
                            }
                        });
                    }
                });
            }
        });
        ui.add_space(6.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(id: &str, status: &str, report: Value) -> FactoryRun {
        serde_json::from_value(json!({
            "id": id, "factory_id": "f", "task_id": "t", "role_kind": "review",
            "role": "review", "status": status, "report": report,
            "created_at": format!("2026-01-01T00:00:0{}Z", id.len()),
        }))
        .unwrap()
    }

    fn note(run_id: &str, data: Value) -> FactoryEvent {
        serde_json::from_value(json!({
            "id": 1, "factory_id": "f", "task_id": "t", "run_id": run_id, "kind": "note",
            "data": data, "created_at": "2026-01-01T00:00:00Z",
        }))
        .unwrap()
    }

    #[test]
    fn a_consolidated_round_is_one_entry_with_its_members() {
        let finding = json!({ "path": "a.rs", "scenario": "boom" });
        let runs = [
            run("a", "completed", json!({ "blocking": [finding] })),
            run("merge", "completed", json!({})),
            run("solo1", "failed", json!({})),
        ];
        let events = [
            note(
                "g",
                json!({ "event": REVIEW_GROUP, "group_id": "g", "members": ["a", "bb"] }),
            ),
            note(
                "g",
                json!({ "event": REVIEW_GROUP_MERGING, "group_id": "g", "merge_run_id": "merge",
                    "labels": [["one", "a"]], "sources": [{ "id": "one-1", "label": "one" }],
                    "tallies": [{ "run_id": "bb", "status": "quota" }] }),
            ),
        ];
        let entries = history(&runs, &events, "t");
        assert_eq!(entries.len(), 2);
        let Entry::Round(round) = &entries[0] else {
            panic!("round first");
        };
        assert_eq!(round.state, "merged");
        assert_eq!(round.members[1].status.as_deref(), Some("quota"));
        assert_eq!(round.sources["one-1"], finding);
        assert!(matches!(entries[1], Entry::Run(r) if r.id == "solo1"));
        // Without the notes, every run stands alone.
        assert_eq!(history(&runs, &[], "t").len(), 3);
    }
}
