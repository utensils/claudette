use super::super::tests::{approve, changes, complete, group, merge_now, merged};
use super::super::*;
use super::*;
use crate::factory::orchestration::{
    advance_wake, format_wake_message, pending_wake, submit_report,
};
use crate::factory::runs::{
    MAX_REPORT_BYTES, MISSING_REPORT, RunOutcome, mark_running, settle_run, validate_report,
    validate_run_report,
};
use crate::factory::test_support::*;
use crate::factory::{FactoryError, ReportError};
use crate::model::{Factory, RunStatus};

fn sources(pairs: &[(&str, &str)]) -> Vec<Source> {
    pairs
        .iter()
        .map(|(id, label)| Source {
            id: id.to_string(),
            label: label.to_string(),
        })
        .collect()
}

/// A panel of two reviewers with three findings between them.
fn panel() -> Vec<Source> {
    sources(&[
        ("codex/m-1", "codex/m"),
        ("codex/m-2", "codex/m"),
        ("claude/o-1", "claude/o"),
    ])
}

fn report(value: serde_json::Value) -> ReviewerReport {
    serde_json::from_value(value).unwrap()
}

/// A merged report with one finding per entry of `findings` (its sources)
/// and the `dropped` ids.
fn merged_of(findings: &[&[&str]], dropped: &[&str]) -> ReviewerReport {
    let blocking: Vec<_> = findings
        .iter()
        .map(|ids| {
            serde_json::json!({
                "path": "a.rs", "line": 1, "scenario": "s", "fix": "f", "sources": ids,
            })
        })
        .collect();
    let dropped: Vec<_> = dropped
        .iter()
        .map(|id| serde_json::json!({ "source": id, "reason": "no failure scenario" }))
        .collect();
    report(serde_json::json!({
        "verdict": "changes_requested", "blocking": blocking, "nits": [], "risksChecked": [],
        "summary": "merged", "dropped": dropped,
    }))
}

fn two_findings(summary: &str) -> serde_json::Value {
    serde_json::json!({
        "verdict": "changes_requested",
        "blocking": [
            {"path": "a.rs", "line": 1, "scenario": "one", "fix": "f"},
            {"path": "b.rs", "line": null, "scenario": "two", "fix": "f"},
        ],
        "nits": [], "risksChecked": [], "summary": summary,
    })
}

/// A group of two reviewers that reported (`a` then `b`) and its running
/// merge run.
fn merging(
    db: &Database,
    f: &Factory,
    a: serde_json::Value,
    b: serde_json::Value,
) -> (ReviewGroup, FactoryRun) {
    let (_t, g) = group(db, f, 2);
    complete(db, &g.members[0], a);
    complete(db, &g.members[1], b);
    let MergeStart::Started(merge) = merge_now(db, &g) else {
        panic!("the merge did not start")
    };
    let merge = mark_running(db, &merge.id, "w1", "merge-session").unwrap();
    (g, merge)
}

#[test]
fn ids_are_the_label_and_a_number_from_one_in_report_order() {
    let (stamped, ids) = stamp_report("codex/m", &two_findings("x"));
    assert_eq!(
        ids,
        sources(&[("codex/m-1", "codex/m"), ("codex/m-2", "codex/m")])
    );
    assert_eq!(stamped["blocking"][0]["id"], "codex/m-1");
    assert_eq!(stamped["blocking"][1]["id"], "codex/m-2");
    // Nothing else changes, and stamping twice gives the same ids.
    assert_eq!(stamped["blocking"][1]["scenario"], "two");
    assert_eq!(stamp_report("codex/m", &two_findings("x")).1, ids);
    assert!(stamp_report("codex/m", &approve("clean")).1.is_empty());
}

#[test]
fn merge_inputs_stamp_every_finding_and_label_repeats_like_the_tallies() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 3);
    // The first reviewer failed; the other two share its backend/model.
    settle_run(&db, &g.members[0], RunOutcome::TimedOut).unwrap();
    complete(&db, &g.members[1], two_findings("b"));
    complete(&db, &g.members[2], changes("c"));
    let valid: Vec<_> = g.members[1..]
        .iter()
        .map(|m| db.get_factory_run(m).unwrap().unwrap())
        .collect();
    let tallies = member_tallies(&db, &g).unwrap();
    let inputs = merge_inputs(&valid, &tallies);
    // The labels are the tallies', so a failed first reviewer keeps its name.
    let labels: Vec<&str> = inputs.labels.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(labels, ["default/default#2", "default/default#3"]);
    let ids: Vec<&str> = inputs.sources.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "default/default#2-1",
            "default/default#2-2",
            "default/default#3-1"
        ]
    );
    assert!(inputs.reports[0].contains(r#""id":"default/default#2-2""#));
    assert_eq!(merge_inputs(&valid, &tallies), inputs);

    // The merging note records the same ids for the check.
    let MergeStart::Started(merge) = merge_now(&db, &g) else {
        panic!()
    };
    assert_eq!(stamped_sources(&db, &merge).unwrap(), Some(inputs.sources));
}

#[test]
fn only_a_report_over_the_report_cap_is_left_out_and_it_has_no_ids() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 2);
    complete(&db, &g.members[0], changes("a"));
    let first = db.get_factory_run(&g.members[0]).unwrap().unwrap();
    // No validated report is this large: settling refuses it.
    let mut big = first.clone();
    big.id = "big".into();
    let mut report = changes("big");
    report["summary"] = "x".repeat(MAX_REPORT_BYTES).into();
    big.report = Some(report);
    let inputs = merge_inputs(&[first, big], &[]);
    assert_eq!(inputs.omitted, ["big"]);
    assert_eq!(
        inputs.sources,
        sources(&[("default/default-1", "default/default")])
    );
}

#[test]
fn the_prompt_is_stamped_from_the_ids_the_merging_note_recorded() {
    let (db, f) = db_with_factory();
    let (g, merge) = merging(&db, &f, two_findings("a"), changes("b"));
    let (inputs, tallies) = planned_merge_inputs(&db, &merge).unwrap();
    let recorded = stamped_sources(&db, &merge).unwrap().unwrap();
    assert_eq!(inputs.sources, recorded);
    assert_eq!(tallies, member_tallies(&db, &g).unwrap());
    // Every id shown on a finding in the prompt's reports is a recorded id,
    // in order.
    let shown: Vec<String> = inputs
        .reports
        .iter()
        .flat_map(|r| {
            let report: serde_json::Value = serde_json::from_str(r).unwrap();
            let findings = report["blocking"].as_array().unwrap().clone();
            findings
                .into_iter()
                .map(|f| f["id"].as_str().unwrap().to_string())
        })
        .collect();
    let ids: Vec<String> = recorded.iter().map(|s| s.id.clone()).collect();
    assert_eq!(shown, ids);
    assert_eq!(shown.len(), 3);

    // The note decides, not a recount: with other ids recorded, those show.
    let note = db
        .list_factory_notes(&f.id, REVIEW_GROUP_MERGING)
        .unwrap()
        .pop()
        .unwrap();
    let mut data = note.data.clone().unwrap();
    data["sources"][0]["id"] = "renamed-9".into();
    db.conn()
        .execute(
            "UPDATE factory_events SET data_json = ?1 WHERE id = ?2",
            rusqlite::params![data.to_string(), note.id],
        )
        .unwrap();
    let (inputs, _) = planned_merge_inputs(&db, &merge).unwrap();
    assert!(
        inputs.reports[0].contains(r#""id":"renamed-9""#),
        "{}",
        inputs.reports[0]
    );

    // A merge run outside a group has nothing recorded.
    let t = add_task(&db, &f, "other");
    let loose = plan_ok(&db, &f, Some(&t), RoleKind::MergeReview);
    assert!(planned_merge_inputs(&db, &loose).is_err());
}

#[test]
fn the_report_cap_applies_to_the_stored_report_with_raised_by_filled_in() {
    let (db, f) = db_with_factory();
    let (_g, merge) = merging(&db, &f, approve("a"), changes("b"));
    // Exactly at the cap as submitted; raisedBy then takes it over.
    let fill = |extra: usize| {
        let mut report = merged("changes_requested", &["default/default#2-1"], &[]);
        let room = MAX_REPORT_BYTES - report.to_string().len();
        report["summary"] = format!("merged{}", "x".repeat(room + extra)).into();
        report
    };
    let at_cap = fill(0);
    assert_eq!(at_cap.to_string().len(), MAX_REPORT_BYTES);
    let error = submit_report(&db, &merge, at_cap.clone())
        .unwrap_err()
        .to_string();
    assert!(error.contains("once `raisedBy` is filled in"), "{error}");
    assert_eq!(
        db.get_factory_run(&merge.id).unwrap().unwrap().status,
        RunStatus::Running
    );
    // Settled directly, the same report fails as too large and stores nothing.
    let (db, f) = db_with_factory();
    let (_g, other) = merging(&db, &f, approve("a"), changes("b"));
    let settled = settle_run(
        &db,
        &other.id,
        RunOutcome::Completed {
            report: Some(at_cap),
        },
    )
    .unwrap();
    assert_eq!(settled.run.status, RunStatus::Failed);
    assert!(settled.run.error.unwrap().starts_with("report_too_large"));
    assert_eq!(settled.run.report, None);
}

#[test]
fn a_complete_merge_is_accepted_and_raised_by_comes_from_its_sources() {
    let mut merged = merged_of(&[&["claude/o-1", "codex/m-1"]], &["codex/m-2"]);
    // What the agent wrote in raisedBy is replaced.
    merged.blocking[0].raised_by = vec!["someone else".into()];
    account(&mut merged, &panel()).unwrap();
    // Panel order, not the order the agent listed the sources in.
    assert_eq!(merged.blocking[0].raised_by, ["codex/m", "claude/o"]);

    // Two findings of one reviewer merged into one: that reviewer once.
    let mut merged = merged_of(&[&["codex/m-1", "codex/m-2"], &[" claude/o-1 "]], &[]);
    account(&mut merged, &panel()).unwrap();
    assert_eq!(merged.blocking[0].raised_by, ["codex/m"]);
    assert_eq!(merged.blocking[1].raised_by, ["claude/o"]);
    assert_eq!(merged.blocking[1].sources, ["claude/o-1"]);

    // A clean panel: nothing to account for.
    let mut clean = report(approve("clean"));
    account(&mut clean, &[]).unwrap();
}

#[test]
fn a_lost_a_repeated_and_an_unknown_id_are_each_refused_by_name() {
    let refused = |findings: &[&[&str]], dropped: &[&str]| {
        account(&mut merged_of(findings, dropped), &panel()).unwrap_err()
    };
    // Lost: claude/o-1 is in neither list.
    let lost = refused(&[&["codex/m-1"]], &["codex/m-2"]);
    assert!(lost.contains("Missing: claude/o-1."), "{lost}");
    assert!(
        !lost.contains("more than once") && !lost.contains("Not a reviewer"),
        "{lost}"
    );
    // Repeated: in two findings, and in a finding and dropped.
    let twice = refused(
        &[&["codex/m-1", "claude/o-1"], &["codex/m-1", "codex/m-2"]],
        &[],
    );
    assert!(
        twice.contains("Listed more than once: codex/m-1."),
        "{twice}"
    );
    let both = refused(&[&["codex/m-1", "codex/m-2", "claude/o-1"]], &["codex/m-2"]);
    assert!(both.contains("Listed more than once: codex/m-2."), "{both}");
    // Unknown: an id nobody stamped, as a source or as a drop.
    let unknown = refused(
        &[&["codex/m-1", "codex/m-2", "claude/o-1", "codex/m-3"]],
        &[],
    );
    assert!(
        unknown.contains("Not a reviewer finding id: codex/m-3."),
        "{unknown}"
    );
    let unknown = refused(&[&["codex/m-1", "codex/m-2", "claude/o-1"]], &["gpt-1"]);
    assert!(
        unknown.contains("Not a reviewer finding id: gpt-1."),
        "{unknown}"
    );
    // All at once: every problem is named, and the agent is told what to do.
    let all = refused(&[&["codex/m-1", "codex/m-1", "x-1"]], &[]);
    assert!(
        all.contains("Missing: codex/m-2, claude/o-1.")
            && all.contains("Listed more than once: codex/m-1.")
            && all.contains("Not a reviewer finding id: x-1.")
            && all.ends_with("call report_submit again."),
        "{all}"
    );
}

#[test]
fn a_finding_of_the_mergers_own_and_a_drop_without_a_reason_are_refused() {
    // Every id is accounted for, but one finding has no source.
    let mut own = merged_of(&[&["codex/m-1", "codex/m-2", "claude/o-1"], &[]], &[]);
    let error = account(&mut own, &panel()).unwrap_err();
    assert!(
        error.contains("No `sources`") && error.contains("blocking[1]"),
        "{error}"
    );

    let mut silent = merged_of(&[&["codex/m-1", "codex/m-2"]], &["claude/o-1"]);
    silent.dropped[0].reason = "  ".into();
    let error = account(&mut silent, &panel()).unwrap_err();
    assert!(
        error.contains("Dropped without a reason: claude/o-1."),
        "{error}"
    );
}

#[test]
fn a_reviewers_own_report_may_not_carry_the_merge_fields() {
    let with = |pointer: &str, key: &str, value: serde_json::Value| {
        let mut json = changes("mine");
        json.pointer_mut(pointer).unwrap()[key] = value;
        json
    };
    for (json, field) in [
        (
            with("/blocking/0", "sources", serde_json::json!(["a-1"])),
            "sources",
        ),
        (
            with("/blocking/0", "raisedBy", serde_json::json!(["a"])),
            "raisedBy",
        ),
        (
            with(
                "",
                "dropped",
                serde_json::json!([{"source": "a-1", "reason": "r"}]),
            ),
            "dropped",
        ),
    ] {
        let Err(ReportError::Invalid { message, .. }) = validate_report(RoleKind::Review, &json)
        else {
            panic!("{field} accepted on a reviewer's report")
        };
        assert!(message.starts_with(field), "{message}");
    }
    // Priority and category are every reviewer's to set.
    let mut json = with("/blocking/0", "priority", "P1".into());
    json["blocking"][0]["category"] = "regression".into();
    assert!(validate_report(RoleKind::Review, &json).is_ok());

    // A merge run that merges no stamped group is held to the same rule.
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let merge = plan_ok(&db, &f, Some(&t), RoleKind::MergeReview);
    assert!(validate_run_report(&db, &merge, &changes("plain")).is_ok());
    let json = with("/blocking/0", "sources", serde_json::json!(["a-1"]));
    assert!(matches!(
        validate_run_report(&db, &merge, &json),
        Err(FactoryError::Report(ReportError::Invalid { .. }))
    ));
}

#[test]
fn a_merge_that_loses_a_finding_is_refused_at_submit_and_can_be_corrected() {
    let (db, f) = db_with_factory();
    let (_g, merge) = merging(&db, &f, two_findings("a"), changes("b"));
    // Loses default/default-2.
    let lossy = merged(
        "changes_requested",
        &["default/default-1", "default/default#2-1"],
        &[],
    );
    let error = submit_report(&db, &merge, lossy).unwrap_err().to_string();
    assert!(error.contains("Missing: default/default-2."), "{error}");
    // Refused, not settled: the agent can submit again in the same turn.
    assert_eq!(
        db.get_factory_run(&merge.id).unwrap().unwrap().status,
        RunStatus::Running
    );

    let complete = merged(
        "changes_requested",
        &["default/default#2-1", "default/default-1"],
        &["default/default-2"],
    );
    let settled = submit_report(&db, &merge, complete).unwrap();
    assert!(settled.newly_settled);
    assert_eq!(settled.run.status, RunStatus::Completed);
    // The stored report carries the derived raisedBy and the drop.
    let stored = settled.run.report.unwrap();
    assert_eq!(
        stored["blocking"][0]["raisedBy"],
        serde_json::json!(["default/default", "default/default#2"])
    );
    assert_eq!(stored["dropped"][0]["source"], "default/default-2");
}

#[test]
fn a_merge_run_that_ends_with_a_lossy_report_fails_and_the_lead_reads_the_reviewers() {
    let (db, f) = db_with_factory();
    let (g, merge) = merging(&db, &f, approve("a"), changes("b"));
    advance_wake(&db, &pending_wake(&db, &f.id).unwrap().unwrap()).unwrap();
    // The one finding is neither kept nor dropped.
    let settled = settle_run(
        &db,
        &merge.id,
        RunOutcome::Completed {
            report: Some(approve("lost it")),
        },
    )
    .unwrap();
    assert_eq!(settled.run.status, RunStatus::Failed);
    assert_eq!(settled.run.error.as_deref(), Some(MISSING_REPORT));
    assert_eq!(settled.run.report, None);
    let line = format_wake_message(&pending_wake(&db, &f.id).unwrap().unwrap());
    assert!(
        line.contains("did not complete; read the reviewers' reports"),
        "{line}"
    );
    assert!(line.contains(&g.members[1]), "{line}");
}

#[test]
fn the_merged_wake_line_counts_what_was_dropped() {
    let (db, f) = db_with_factory();
    let (_g, merge) = merging(&db, &f, two_findings("a"), changes("b"));
    advance_wake(&db, &pending_wake(&db, &f.id).unwrap().unwrap()).unwrap();
    complete(
        &db,
        &merge.id,
        merged(
            "changes_requested",
            &["default/default-1"],
            &["default/default-2", "default/default#2-1"],
        ),
    );
    let line = format_wake_message(&pending_wake(&db, &f.id).unwrap().unwrap());
    assert!(line.contains("changes_requested, 1 blocking"), "{line}");
    assert!(
        line.contains("default/default#2 changes_requested 1 blocking (2 dropped)"),
        "{line}"
    );

    // Nothing dropped: the tally is as it was.
    let note = serde_json::json!({ "tallies": [] });
    assert_eq!(
        merged_tallies(&note, Some(&approve("x"))),
        tallies_of_note(&note)
    );
    assert_eq!(merged_tallies(&note, None), tallies_of_note(&note));
}

#[test]
fn the_panel_section_lists_every_member_with_its_outcome() {
    let tally = |label: &str, run: &str, status: &str, fallback: Option<&str>| Tally {
        label: label.into(),
        run_id: run.into(),
        status: status.into(),
        verdict: None,
        blocking: None,
        fallback_from: fallback.map(str::to_string),
    };
    let tallies = [
        tally("codex/m", "r1", "completed", None),
        tally("claude/o", "r2", "completed", Some("claude/big")),
        tally("agy/g", "r3", "timed_out", None),
        tally("agy/g#2", "r4", "skipped: no usable agent", None),
        tally("codex/x", "r5", "completed", None),
    ];
    let inputs = MergeInputs {
        labels: vec![
            ("codex/m".into(), "r1".into()),
            ("claude/o".into(), "r2".into()),
        ],
        reports: vec![],
        omitted: vec!["r5".into()],
        sources: sources(&[("codex/m-1", "codex/m"), ("codex/m-2", "codex/m")]),
    };
    let text = panel_section(&tallies, &inputs);
    assert!(
        text.starts_with(
            "<review_panel>\n3 of 5 reviewers reported.\n\n\
             - `codex/m`: reported 2 findings: `codex/m-1`, `codex/m-2`\n\
             - `claude/o`: reported, clean (no blocking findings) (fallback for `claude/big`)\n\
             - `agy/g`: no report (timed_out)\n\
             - `agy/g#2`: no report (skipped: no usable agent)\n\
             - `codex/x`: reported, but its report is too large and is not below\n\n\
             Each blocking finding"
        ),
        "{text}"
    );
    assert!(text.contains("exactly once"));
    assert!(text.ends_with("\n</review_panel>"), "{text}");

    // A clean panel says there is nothing to account for.
    let clean = MergeInputs {
        sources: vec![],
        ..inputs
    };
    let text = panel_section(&tallies[..2], &clean);
    assert!(text.contains("2 of 2 reviewers reported."), "{text}");
    assert!(
        text.ends_with("no `sources` and no `dropped`.\n</review_panel>"),
        "{text}"
    );
}
