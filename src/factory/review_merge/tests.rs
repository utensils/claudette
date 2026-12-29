use std::sync::{Arc, Barrier};

use super::*;
use crate::factory::orchestration::{advance_wake, format_wake_message, pending_wake};
use crate::factory::runs::QUEUED_RUN_GRACE;
use crate::factory::runs::{self, RunOutcome, mark_running, plan_run, settle_run};
use crate::factory::state::pause_factory;
use crate::factory::status::factory_status;
use crate::factory::test_support::*;
use crate::model::{Factory, FactoryTask, RecipeMerge, ReviewVerdict};

pub(super) fn approve(summary: &str) -> serde_json::Value {
    serde_json::json!({
        "verdict": "approve", "blocking": [], "nits": [], "risksChecked": [], "summary": summary,
    })
}

pub(super) fn changes(summary: &str) -> serde_json::Value {
    serde_json::json!({
        "verdict": "changes_requested",
        "blocking": [{"path": "a.rs", "line": 1, "scenario": "s", "fix": "f"}],
        "nits": [], "risksChecked": [], "summary": summary,
    })
}

/// A merged report: one finding standing for `sources` (none: no finding),
/// and `dropped` ids, each with a reason.
pub(super) fn merged(verdict: &str, sources: &[&str], dropped: &[&str]) -> serde_json::Value {
    let blocking = if sources.is_empty() {
        serde_json::json!([])
    } else {
        serde_json::json!([{
            "path": "a.rs", "line": 1, "scenario": "s", "fix": "f", "sources": sources,
        }])
    };
    let dropped: Vec<_> = dropped
        .iter()
        .map(|id| serde_json::json!({ "source": id, "reason": "no failure scenario" }))
        .collect();
    serde_json::json!({
        "verdict": verdict, "blocking": blocking, "nits": [], "risksChecked": [],
        "summary": "merged", "dropped": dropped,
    })
}

/// Give the review role two agents, a merge agent and `permission: full`.
pub(super) fn two_reviewer_recipe(db: &Database, f: &Factory) -> Factory {
    let mut factory = db.get_factory(&f.id).unwrap().unwrap();
    for role in &mut factory.recipe.roles {
        if role.kind == RoleKind::Review {
            role.agents = vec![
                RecipeAgent {
                    backend_id: Some("codex".into()),
                    ..Default::default()
                },
                RecipeAgent {
                    backend_id: Some("antigravity".into()),
                    ..Default::default()
                },
            ];
            role.merge = Some(RecipeMerge {
                agent: RecipeAgent {
                    backend_id: Some("claude".into()),
                    ..Default::default()
                },
                prompt: Default::default(),
            });
            role.permission = "full".into();
        } else {
            role.agents = vec![RecipeAgent::default()];
        }
    }
    db.update_factory(&factory).unwrap().unwrap()
}

/// A task whose implement run completed in `w1`, and a sealed group of `n`
/// running reviewers on it.
pub(super) fn group(db: &Database, f: &Factory, n: usize) -> (FactoryTask, ReviewGroup) {
    let f = two_reviewer_recipe(db, f);
    let t = add_task(db, &f, "Add login");
    // Each group's task gets its own worker workspace: w1, w2, ...
    let ws = format!("w{}", db.list_factory_tasks(&f.id).unwrap().len());
    let worker = plan_ok(db, &f, Some(&t), RoleKind::Implement);
    mark_running(db, &worker.id, &ws, &format!("worker-{ws}")).unwrap();
    settle_run(
        db,
        &worker.id,
        RunOutcome::Completed {
            report: Some(serde_json::json!({
                "status": "completed", "prUrl": null, "branch": "b", "checks": [],
                "decisions": [], "unverified": [], "summary": "done",
            })),
        },
    )
    .unwrap();
    let mut members = Vec::new();
    for i in 0..n {
        let mut req = plan(&f, Some(&t), RoleKind::Review);
        req.role_id = "review".into();
        req.permission = Some("review".into());
        let run = plan_run(db, req).unwrap();
        mark_running(db, &run.id, &ws, &format!("review-{ws}-{i}")).unwrap();
        members.push(run.id);
    }
    let mut g = ReviewGroup {
        group_id: new_group_id(),
        factory_id: f.id.clone(),
        task_id: Some(t.id.clone()),
        role_id: "review".into(),
        members,
        sealed_at: String::new(),
    };
    assert_eq!(seal_group(db, &g).unwrap(), SealOutcome::Sealed);
    g.sealed_at = groups(db, &f.id).unwrap().pop().unwrap().sealed_at;
    (t, g)
}

pub(super) fn complete(db: &Database, run_id: &str, report: serde_json::Value) {
    settle_run(
        db,
        run_id,
        RunOutcome::Completed {
            report: Some(report),
        },
    )
    .unwrap();
}

pub(super) fn merge_now(db: &Database, g: &ReviewGroup) -> MergeStart {
    let GroupState::Merge { role, .. } = group_state(db, g, chrono::Utc::now()).unwrap() else {
        panic!("not ready to merge");
    };
    start_group_merge(db, g, &role, merge_agent(&role), None).unwrap()
}

#[test]
fn a_sealed_group_is_found_by_id_and_by_member_and_sealed_once() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 2);
    // D35: a second group on the task is refused while this one is open.
    let second = ReviewGroup {
        group_id: new_group_id(),
        ..g.clone()
    };
    assert_eq!(
        seal_group(&db, &second).unwrap(),
        SealOutcome::ReviewInProgress
    );
    assert_eq!(groups(&db, &f.id).unwrap(), vec![g.clone()]);
    assert_eq!(
        group_of_member(&db, &f.id, &g.members[1]).unwrap(),
        Some(g.clone())
    );
    assert_eq!(group_of_member(&db, &f.id, "other").unwrap(), None);
    assert!(g.group_id.starts_with(GROUP_PREFIX));
}

#[test]
fn a_group_waits_for_every_member_then_merges_two_valid_reports() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 2);
    assert_eq!(
        group_state(&db, &g, chrono::Utc::now()).unwrap(),
        GroupState::Pending
    );
    complete(&db, &g.members[0], approve("a"));
    assert_eq!(
        group_state(&db, &g, chrono::Utc::now()).unwrap(),
        GroupState::Pending
    );
    complete(&db, &g.members[1], changes("b"));
    let MergeStart::Started(run) = merge_now(&db, &g) else {
        panic!("merge not started");
    };
    assert_eq!(run.role_kind, RoleKind::MergeReview);
    assert_eq!(run.status, RunStatus::Queued);
    assert_eq!(
        run.backend_id.as_deref(),
        Some("claude"),
        "the recipe's merge agent"
    );
    // D30: the role says `full`; a merge run never gets more than `review`.
    assert_eq!(run.permission.as_deref(), Some("review"));
    assert!(
        db.list_factory_leases(&f.id).unwrap().is_empty(),
        "no leases"
    );
    assert_eq!(
        group_state(&db, &g, chrono::Utc::now()).unwrap(),
        GroupState::Resolved
    );
    let again = start_group_merge(
        &db,
        &g,
        &recipe::resolve_role(&db.get_factory(&f.id).unwrap().unwrap().recipe, "review").unwrap(),
        RecipeAgent::default(),
        None,
    )
    .unwrap();
    assert_eq!(again, MergeStart::AlreadyResolved);
    let merges = runs::list_runs(&db, &f.id)
        .unwrap()
        .into_iter()
        .filter(|r| r.role_kind == RoleKind::MergeReview)
        .count();
    assert_eq!(merges, 1);
}

#[test]
fn one_valid_report_is_the_result_and_none_fails_the_group() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 2);
    complete(&db, &g.members[0], approve("a"));
    settle_run(&db, &g.members[1], RunOutcome::TimedOut).unwrap();
    let GroupState::Outcome(outcome) = group_state(&db, &g, chrono::Utc::now()).unwrap() else {
        panic!()
    };
    assert_eq!(
        outcome,
        GroupOutcome::Single {
            result_run_id: g.members[0].clone(),
            failed: vec![g.members[1].clone()],
        }
    );
    assert!(record_outcome(&db, &g, &outcome).unwrap());
    assert!(!record_outcome(&db, &g, &outcome).unwrap(), "once");
    assert_eq!(
        group_state(&db, &g, chrono::Utc::now()).unwrap(),
        GroupState::Resolved
    );

    let (_t2, g2) = group(&db, &f, 2);
    for m in &g2.members {
        settle_run(&db, m, RunOutcome::Failed { error: "x".into() }).unwrap();
    }
    assert_eq!(
        group_state(&db, &g2, chrono::Utc::now()).unwrap(),
        GroupState::Outcome(GroupOutcome::Failed {
            failed: g2.members.clone()
        })
    );
}

#[test]
fn racing_merge_starts_on_two_connections_plan_one_merge_run() {
    for _ in 0..5 {
        let (_dir, path, f) = file_db_with_factory();
        let db = open(&path);
        let (_t, g) = group(&db, &f, 2);
        complete(&db, &g.members[0], approve("a"));
        complete(&db, &g.members[1], changes("b"));
        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let (path, g, barrier) = (path.clone(), g.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let db = open(&path);
                    let role = recipe::resolve_role(
                        &db.get_factory(&g.factory_id).unwrap().unwrap().recipe,
                        "review",
                    )
                    .unwrap();
                    barrier.wait();
                    start_group_merge(&db, &g, &role, merge_agent(&role), None).unwrap()
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let started = results
            .iter()
            .filter(|r| matches!(r, MergeStart::Started(_)))
            .count();
        assert_eq!(started, 1, "{results:?}");
        assert!(results.contains(&MergeStart::AlreadyResolved));
        let merges = runs::list_runs(&db, &f.id)
            .unwrap()
            .into_iter()
            .filter(|r| r.role_kind == RoleKind::MergeReview)
            .count();
        assert_eq!(merges, 1);
        assert_eq!(
            db.list_factory_notes(&f.id, REVIEW_GROUP_MERGING)
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn a_refused_merge_writes_nothing_and_budget_is_final_but_pause_is_not() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 2);
    complete(&db, &g.members[0], approve("a"));
    complete(&db, &g.members[1], approve("b"));
    pause_factory(&db, &f.id).unwrap();
    let MergeStart::Refused(decision) = merge_now(&db, &g) else {
        panic!()
    };
    assert!(!refusal_is_final(&decision));
    assert!(
        db.list_factory_notes(&f.id, REVIEW_GROUP_MERGING)
            .unwrap()
            .is_empty()
    );
    assert!(!is_resolved(&db, &g.group_id).unwrap());
    let budget = SpawnDecision {
        blocked_by: Some(SpawnBlock::OverBudget),
        ..decision
    };
    assert!(refusal_is_final(&budget));
}

#[test]
fn merge_input_holds_every_validated_report_whatever_the_panels_size() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 2);
    complete(&db, &g.members[0], approve("a"));
    complete(&db, &g.members[1], changes("b"));
    let valid: Vec<_> = g
        .members
        .iter()
        .map(|m| db.get_factory_run(m).unwrap().unwrap())
        .collect();
    let inputs = merge_inputs(&valid, &[]);
    assert_eq!(
        inputs.labels,
        vec![
            ("default/default".to_string(), g.members[0].clone()),
            ("default/default#2".to_string(), g.members[1].clone()),
        ]
    );
    assert_eq!(
        inputs.reports[0],
        valid[0].report.as_ref().unwrap().to_string()
    );
    assert!(inputs.omitted.is_empty());

    // The input grows with the panel: five reports at the per-report cap
    // are all included, none left out for size.
    let big = |i: usize| {
        let mut run = valid[0].clone();
        run.id = format!("big-{i}");
        let mut report = changes("x");
        let room = MAX_REPORT_BYTES - report.to_string().len();
        report["summary"] = "x".repeat(room + 1).into();
        assert_eq!(report.to_string().len(), MAX_REPORT_BYTES);
        run.report = Some(report);
        run
    };
    let bigs: Vec<_> = (0..5).map(big).collect();
    let inputs = merge_inputs(&bigs, &[]);
    assert_eq!(inputs.reports.len(), 5);
    assert!(inputs.omitted.is_empty());
    assert_eq!(inputs.sources.len(), 5);
    // The cap is measured before stamping, so the ids never push one out.
    assert!(inputs.reports.iter().all(|r| r.len() > MAX_REPORT_BYTES));
}

#[test]
fn the_tasks_verdict_is_the_groups_result() {
    let (db, f) = db_with_factory();
    let (t, g) = group(&db, &f, 2);
    complete(&db, &g.members[0], approve("a"));
    complete(&db, &g.members[1], changes("b"));
    let verdict = |db: &Database| {
        factory_status(db, &f.id)
            .unwrap()
            .stages
            .iter()
            .flat_map(|c| c.tasks.iter())
            .find(|s| s.id == t.id)
            .unwrap()
            .latest_review_verdict
    };
    // Before the merge: the newest member's verdict, as today.
    assert_eq!(verdict(&db), Some(ReviewVerdict::ChangesRequested));
    let MergeStart::Started(merge) = merge_now(&db, &g) else {
        panic!()
    };
    // While the merge runs: the worst member verdict.
    assert_eq!(verdict(&db), Some(ReviewVerdict::ChangesRequested));
    mark_running(&db, &merge.id, "w1", "merge-session").unwrap();
    // The merge drops the one finding, on the record, and approves.
    complete(
        &db,
        &merge.id,
        merged("approve", &[], &["default/default#2-1"]),
    );
    assert_eq!(verdict(&db), Some(ReviewVerdict::Approve));
}

#[test]
fn with_no_completed_merge_the_worst_member_verdict_wins() {
    let (db, f) = db_with_factory();
    let (t, g) = group(&db, &f, 2);
    complete(&db, &g.members[0], changes("a"));
    complete(&db, &g.members[1], approve("b"));
    let MergeStart::Started(merge) = merge_now(&db, &g) else {
        panic!()
    };
    settle_run(&db, &merge.id, RunOutcome::Failed { error: "x".into() }).unwrap();
    let summary = factory_status(&db, &f.id)
        .unwrap()
        .stages
        .into_iter()
        .flat_map(|c| c.tasks.into_iter())
        .find(|s| s.id == t.id)
        .unwrap();
    // The newest member approved, but the worst verdict wins.
    assert_eq!(
        summary.latest_review_verdict,
        Some(ReviewVerdict::ChangesRequested)
    );
}

#[test]
fn the_lead_hears_about_a_group_once() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 2);
    // Clear what the setup produced (the worker's settle).
    advance_wake(&db, &pending_wake(&db, &f.id).unwrap().unwrap()).unwrap();
    complete(&db, &g.members[0], approve("a"));
    complete(&db, &g.members[1], changes("b"));
    // Member settles are not listed on their own.
    let batch = pending_wake(&db, &f.id).unwrap().unwrap();
    assert!(batch.items.is_empty(), "{batch:?}");
    advance_wake(&db, &batch).unwrap();
    let MergeStart::Started(merge) = merge_now(&db, &g) else {
        panic!()
    };
    mark_running(&db, &merge.id, "w1", "merge-session").unwrap();
    complete(
        &db,
        &merge.id,
        merged("changes_requested", &["default/default#2-1"], &[]),
    );
    let batch = pending_wake(&db, &f.id).unwrap().unwrap();
    assert_eq!(batch.items.len(), 1);
    let line = format_wake_message(&batch);
    assert!(line.contains(&format!("run {}", merge.id)), "{line}");
    assert!(line.contains("merged review of 2 reviewers"), "{line}");
    assert!(line.contains("changes_requested, 1 blocking"), "{line}");

    // A group with one valid report: one line naming the result and the failure.
    let (_t2, g2) = group(&db, &f, 2);
    advance_wake(&db, &pending_wake(&db, &f.id).unwrap().unwrap()).unwrap();
    complete(&db, &g2.members[0], approve("only one"));
    settle_run(&db, &g2.members[1], RunOutcome::TimedOut).unwrap();
    let GroupState::Outcome(outcome) = group_state(&db, &g2, chrono::Utc::now()).unwrap() else {
        panic!()
    };
    record_outcome(&db, &g2, &outcome).unwrap();
    let batch = pending_wake(&db, &f.id).unwrap().unwrap();
    assert_eq!(batch.items.len(), 1, "{batch:?}");
    let line = format_wake_message(&batch);
    assert!(line.contains(&format!("run {}", g2.members[0])), "{line}");
    assert!(
        line.contains(&format!("failed: {}", g2.members[1])),
        "{line}"
    );
    assert!(line.contains("approve, 0 blocking"), "{line}");
}

#[test]
fn a_single_reviewer_without_a_group_is_reported_as_before() {
    let (db, f) = db_with_factory();
    let f = two_reviewer_recipe(&db, &f);
    let t = add_task(&db, &f, "t");
    let worker = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
    mark_running(&db, &worker.id, "w1", "s").unwrap();
    settle_run(&db, &worker.id, RunOutcome::TimedOut).unwrap();
    let review = plan_run(&db, plan(&f, Some(&t), RoleKind::Review)).unwrap();
    mark_running(&db, &review.id, "w1", "r").unwrap();
    advance_wake(&db, &pending_wake(&db, &f.id).unwrap().unwrap()).unwrap();
    complete(&db, &review.id, approve("ok"));
    let batch = pending_wake(&db, &f.id).unwrap().unwrap();
    assert_eq!(batch.items.len(), 1);
    assert_eq!(batch.items[0].run_id, review.id);
}

// ----- fix round -----

#[test]
fn one_valid_report_never_starts_a_merge() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 2);
    complete(&db, &g.members[0], approve("a"));
    settle_run(&db, &g.members[1], RunOutcome::TimedOut).unwrap();
    let role =
        recipe::resolve_role(&db.get_factory(&f.id).unwrap().unwrap().recipe, "review").unwrap();
    assert_eq!(
        start_group_merge(&db, &g, &role, merge_agent(&role), None).unwrap(),
        MergeStart::NotReady
    );
    assert!(
        db.list_factory_notes(&f.id, REVIEW_GROUP_MERGING)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_member_with_no_run_waits_until_recorded_unplanned_or_the_grace_passes() {
    let (db, f) = db_with_factory();
    let (_t, mut g) = group(&db, &f, 1);
    g.members.push(uuid::Uuid::new_v4().to_string());
    complete(&db, &g.members[0], approve("a"));
    let now = chrono::Utc::now();
    assert_eq!(group_state(&db, &g, now).unwrap(), GroupState::Pending);
    let later = now + QUEUED_RUN_GRACE + chrono::Duration::minutes(1);
    assert!(matches!(
        group_state(&db, &g, later).unwrap(),
        GroupState::Outcome(GroupOutcome::Single { .. })
    ));
    let agy = RecipeAgent {
        backend_id: Some("antigravity".into()),
        model: Some("g".into()),
        effort: None,
        ..Default::default()
    };
    record_member_unplanned(&db, &g, &g.members[1], &agy, "not started: budget reached").unwrap();
    assert!(matches!(
        group_state(&db, &g, now).unwrap(),
        GroupState::Outcome(GroupOutcome::Single { .. })
    ));
    // Its tally names the agent and the reason.
    let line = format_tallies(&member_tallies(&db, &g).unwrap(), &[]);
    assert!(
        line.ends_with("antigravity/g not started: budget reached"),
        "{line}"
    );
}

#[test]
fn no_merge_while_a_worker_runs_or_after_the_factory_ended() {
    let (db, f) = db_with_factory();
    let (t, g) = group(&db, &f, 2);
    complete(&db, &g.members[0], approve("a"));
    complete(&db, &g.members[1], changes("b"));
    // The lead started a fix round from the members' reports.
    let fix = plan_run(&db, plan(&f, Some(&t), RoleKind::Fix)).unwrap();
    let role =
        recipe::resolve_role(&db.get_factory(&f.id).unwrap().unwrap().recipe, "review").unwrap();
    assert_eq!(
        start_group_merge(&db, &g, &role, merge_agent(&role), None).unwrap(),
        MergeStart::NotReady
    );
    let GroupState::Outcome(GroupOutcome::MergeRefused { reason, valid }) =
        group_state(&db, &g, chrono::Utc::now()).unwrap()
    else {
        panic!()
    };
    assert!(reason.contains(&fix.id), "{reason}");
    assert_eq!(valid.len(), 2);
    settle_run(&db, &fix.id, RunOutcome::TimedOut).unwrap();

    // A completed factory resolves without a merge.
    let mut factory = db.get_factory(&f.id).unwrap().unwrap();
    factory.status = FactoryStatus::Completed;
    db.update_factory(&factory).unwrap();
    let GroupState::Outcome(GroupOutcome::MergeRefused { reason, .. }) =
        group_state(&db, &g, chrono::Utc::now()).unwrap()
    else {
        panic!()
    };
    assert!(reason.contains("completed"), "{reason}");
}

#[test]
fn an_outcome_is_never_recorded_for_a_group_that_is_merging() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 2);
    complete(&db, &g.members[0], approve("a"));
    complete(&db, &g.members[1], approve("b"));
    assert!(matches!(merge_now(&db, &g), MergeStart::Started(_)));
    let outcome = GroupOutcome::Failed { failed: vec![] };
    assert!(!record_outcome(&db, &g, &outcome).unwrap());
    assert!(
        db.list_factory_notes(&f.id, REVIEW_GROUP_RESOLVED)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn reviewers_are_labelled_by_backend_and_model_with_their_tallies() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 2);
    complete(&db, &g.members[0], changes("a"));
    complete(&db, &g.members[1], approve("b"));
    let runs: Vec<_> = g
        .members
        .iter()
        .map(|m| db.get_factory_run(m).unwrap().unwrap())
        .collect();
    // Both members ran on the default agent: labels get made unique.
    let inputs = merge_inputs(&runs, &[]);
    assert_eq!(inputs.labels[0].0, "default/default");
    assert_eq!(inputs.labels[1].0, "default/default#2");
    let prompt = label_merge_prompt(
        "<reviewer_reports>\n<reviewer_report label=\"reviewer-1\">\nx\n</reviewer_report>\n\n\
         <reviewer_report label=\"reviewer-2\">\ny\n</reviewer_report>\n</reviewer_reports>",
        &inputs.labels,
    );
    assert!(
        prompt.contains("<reviewer_report label=\"default/default\">\n")
            && prompt.contains("<reviewer_report label=\"default/default#2\">\n")
    );
    assert!(!prompt.contains("reviewer-1"));
    let tallies = member_tallies(&db, &g).unwrap();
    let line = format_tallies(&tallies, &[]);
    assert_eq!(
        line,
        "reviewers: default/default changes_requested 1 blocking, default/default#2 approve 0 blocking"
    );
    record_fallback(
        &db,
        &runs[1],
        &RecipeAgent {
            backend_id: Some("codex".into()),
            model: Some("m".into()),
            effort: None,
            ..Default::default()
        },
        "disabled",
        Some("abandoned-tab"),
    )
    .unwrap();
    // D31: the tab the reviewer left stays capped.
    let info = crate::factory::orchestration::session_info(&db, "abandoned-tab").unwrap();
    assert_eq!(info.level_cap(Some("full")), Some("review"));
    let line = format_tallies(&member_tallies(&db, &g).unwrap(), &["x".into()]);
    assert!(
        line.contains("(fallback for codex/m)") && line.ends_with("omitted from the merge: x"),
        "{line}"
    );
    assert_eq!(
        line,
        "reviewers: default/default changes_requested 1 blocking, \
         default/default#2 approve 0 blocking (fallback for codex/m); omitted from the merge: x"
    );
    let long: Vec<Tally> = (0..50).map(|_| tallies[0].clone()).collect();
    let cut = format_tallies(&long, &[]);
    assert!(cut.chars().count() <= TALLY_CHARS + 1);
    assert!(cut.starts_with("reviewers: default/default changes_requested 1 blocking, "));
    assert!(cut.ends_with('…'));
}

#[test]
fn a_merge_that_did_not_complete_points_at_the_reviewers_and_every_group_line_has_tallies() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 2);
    advance_wake(&db, &pending_wake(&db, &f.id).unwrap().unwrap()).unwrap();
    complete(&db, &g.members[0], changes("a"));
    complete(&db, &g.members[1], approve("b"));
    let MergeStart::Started(merge) = merge_now(&db, &g) else {
        panic!()
    };
    settle_run(&db, &merge.id, RunOutcome::TimedOut).unwrap();
    let line = format_wake_message(&pending_wake(&db, &f.id).unwrap().unwrap());
    assert!(
        line.contains("did not complete; read the reviewers' reports:"),
        "{line}"
    );
    assert!(
        line.contains(&g.members[0]) && !line.contains("read its report"),
        "{line}"
    );
    assert!(
        line.contains("reviewers: default/default changes_requested 1 blocking"),
        "{line}"
    );
}

#[test]
fn racing_seals_on_two_connections_leave_one_group_per_task() {
    for _ in 0..5 {
        let (_dir, path, f) = file_db_with_factory();
        let db = open(&path);
        let t = add_task(&db, &f, "t");
        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let (path, barrier) = (path.clone(), barrier.clone());
                let g = ReviewGroup {
                    group_id: new_group_id(),
                    factory_id: f.id.clone(),
                    task_id: Some(t.id.clone()),
                    role_id: "review".into(),
                    members: vec!["m1".into(), "m2".into()],
                    sealed_at: String::new(),
                };
                std::thread::spawn(move || {
                    let db = open(&path);
                    barrier.wait();
                    seal_group(&db, &g).unwrap()
                })
            })
            .collect();
        let outcomes: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(
            outcomes
                .iter()
                .filter(|o| **o == SealOutcome::Sealed)
                .count(),
            1,
            "{outcomes:?}"
        );
        assert_eq!(groups(&db, &f.id).unwrap().len(), 1);
    }
}

#[test]
fn a_round_with_no_valid_report_clears_the_tasks_verdict_and_says_so() {
    let (db, f) = db_with_factory();
    let (t, g) = group(&db, &f, 2);
    let verdict = |db: &Database| {
        factory_status(db, &f.id)
            .unwrap()
            .stages
            .iter()
            .flat_map(|c| c.tasks.iter())
            .find(|s| s.id == t.id)
            .unwrap()
            .latest_review_verdict
    };
    // An earlier round approved.
    complete(&db, &g.members[0], approve("a"));
    complete(&db, &g.members[1], approve("b"));
    let MergeStart::Started(merge) = merge_now(&db, &g) else {
        panic!()
    };
    mark_running(&db, &merge.id, "w1", "merge").unwrap();
    complete(&db, &merge.id, approve("merged"));
    assert_eq!(verdict(&db), Some(ReviewVerdict::Approve));
    // The next round: every reviewer fails.
    let mut req = plan(&f, Some(&t), RoleKind::Review);
    req.role_id = "review".into();
    let a = plan_run(&db, req.clone()).unwrap();
    let b = plan_run(&db, req).unwrap();
    let g2 = ReviewGroup {
        group_id: new_group_id(),
        factory_id: f.id.clone(),
        task_id: Some(t.id.clone()),
        role_id: "review".into(),
        members: vec![a.id.clone(), b.id.clone()],
        sealed_at: String::new(),
    };
    assert_eq!(seal_group(&db, &g2).unwrap(), SealOutcome::Sealed);
    let g2 = groups(&db, &f.id).unwrap().pop().unwrap();
    advance_wake(&db, &pending_wake(&db, &f.id).unwrap().unwrap()).unwrap();
    for id in [&a.id, &b.id] {
        settle_run(&db, id, RunOutcome::TimedOut).unwrap();
    }
    let GroupState::Outcome(outcome) = group_state(&db, &g2, chrono::Utc::now()).unwrap() else {
        panic!()
    };
    record_outcome(&db, &g2, &outcome).unwrap();
    assert_eq!(
        verdict(&db),
        None,
        "no stale approve from the earlier round"
    );
    let line = format_wake_message(&pending_wake(&db, &f.id).unwrap().unwrap());
    assert!(line.contains("review produced no result"), "{line}");
}

#[test]
fn a_not_merged_line_keeps_every_id_whatever_the_reason() {
    let (db, f) = db_with_factory();
    let (_t, g) = group(&db, &f, 3);
    advance_wake(&db, &pending_wake(&db, &f.id).unwrap().unwrap()).unwrap();
    for m in &g.members {
        complete(&db, m, approve("ok"));
    }
    let outcome = GroupOutcome::MergeRefused {
        valid: g.members.clone(),
        reason: "budget reached ".repeat(40),
    };
    record_outcome(&db, &g, &outcome).unwrap();
    let line = format_wake_message(&pending_wake(&db, &f.id).unwrap().unwrap());
    for m in &g.members {
        assert!(line.contains(m.as_str()), "{m} missing from {line}");
    }
    assert!(line.contains("(reason: budget reached"), "{line}");
}

#[test]
fn an_abandoned_round_is_silent_and_frees_the_task() {
    let (db, f) = db_with_factory();
    let (t, g) = group(&db, &f, 2);
    advance_wake(&db, &pending_wake(&db, &f.id).unwrap().unwrap()).unwrap();
    record_outcome(
        &db,
        &g,
        &GroupOutcome::Abandoned {
            reason: "paused".into(),
        },
    )
    .unwrap();
    assert!(pending_wake(&db, &f.id).unwrap().unwrap().items.is_empty());
    assert!(!has_open_group(&db, &f.id, &t.id).unwrap());
}
