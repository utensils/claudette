use super::*;
use crate::workflow::engine::MAX_RECHECKS;
use crate::workflow::state::{Position, Why};

fn unreadable() -> Event {
    Event::CommitChanged { commit: None }
}

#[test]
fn a_new_commit_makes_checks_reviews_and_approval_stale() {
    let mut sim = Sim::at_approval();
    assert!(sim.state.current_evidence("checks").is_some());
    assert!(sim.state.current_evidence("review").is_some());
    let old = sim.open().id;

    sim.send(moved("c2"));
    assert!(sim.state.current_evidence("checks").is_none());
    assert!(sim.state.current_evidence("review").is_none());
    // The question is withdrawn, and an answer to it no longer counts.
    assert_eq!(sim.cancelled(), std::slice::from_ref(&old));
    sim.refuse(
        answered(&old, "approve"),
        Ignored::Late {
            action: old.clone(),
        },
    );

    // Both run again on the new commit before the owner is asked.
    sim.expect("checks");
    assert_eq!(sim.open().commit, commit("c2"));
    sim.finish("passed", "c2");
    sim.review(&["reviewer"], "clean", "c2");
    sim.expect("approve");
    sim.answer("approve");
    sim.expect("open_pr");
}

#[test]
fn results_stay_stale_when_the_branch_returns_to_their_commit() {
    let mut sim = Sim::at_approval();
    sim.send(moved("c2"));
    sim.send(moved("c1"));
    assert_eq!(sim.state.commit, commit("c1"));
    assert!(sim.state.current_evidence("review").is_none());
}

#[test]
fn a_result_or_approval_counts_only_on_its_own_commit() {
    let mut sim = Sim::at_approval();
    sim.answer("approve");
    assert!(sim.state.current_approval().is_some());
    // Even if nothing had marked them stale.
    sim.state.commit = commit("c2");
    assert!(sim.state.current_evidence("review").is_none());
    assert!(sim.state.current_approval().is_none());
}

#[test]
fn another_answer_replaces_an_earlier_approval() {
    let mut def = plan_to_pr();
    def["steps"]["approve"]["on"]["draft"] = json!("open_draft");
    def["steps"]["open_draft"] = json!({
        "type": "scm", "action": "create_draft", "stage": "awaiting_approval",
        "on": { "created": "done" }
    });
    let mut sim = Sim::new(def);
    sim.finish("ready", "c0");
    sim.answer("approve");
    sim.finish("completed", "c1");
    sim.finish("passed", "c1");
    sim.review(&["reviewer"], "clean", "c1");
    sim.answer("approve");
    sim.send(moved("c2"));
    sim.finish("passed", "c2");
    sim.review(&["reviewer"], "clean", "c2");
    // The stale approval of `c1` must not send this back to the gate.
    sim.answer("draft");
    sim.expect("open_draft");
}

#[test]
fn work_after_a_review_makes_it_stale_without_a_new_commit() {
    let mut sim = Sim::at_approval();
    sim.answer("request_changes");
    sim.finish("completed", "c1");
    assert_eq!(sim.state.commit, commit("c1"));
    assert!(sim.state.current_evidence("review").is_none());
}

#[test]
fn an_approval_without_a_review_of_the_commit_does_not_count() {
    let mut sim = Sim::at_round_limit();
    // Accepting the failed checks does not stand in for the review.
    sim.answer("accept");
    sim.expect("review");
    sim.review(&["reviewer"], "blocking", "c4");
    sim.expect("ask_rounds");
    sim.answer("accept");
    // Checked and reviewed, and the owner accepts what they found.
    sim.expect("approve");
    assert_eq!(sim.missing(), [""; 0]);
    sim.answer("approve");
    sim.expect("open_pr");
}

#[test]
fn approving_while_results_are_missing_runs_them_instead() {
    let mut sim = Sim::at_approval();
    // Use up the automatic repeats, so the gate opens without results.
    for i in 0..=MAX_RECHECKS {
        sim.send(moved(&format!("d{i}")));
    }
    assert!(matches!(sim.state.position, Position::AskOwner { .. }));

    let mut sim = Sim::at_approval();
    sim.state.rechecks = MAX_RECHECKS;
    sim.send(moved("c2"));
    sim.expect("approve");
    assert_eq!(sim.missing(), ["checks", "review"]);
    sim.answer("approve");
    assert_eq!(sim.state.approval, None);
    sim.expect("checks");
}

#[test]
fn a_commit_during_a_review_runs_it_again_for_a_limited_number_of_times() {
    let mut sim = Sim::at_review();
    sim.choose(&["reviewer", "docs-reviewer"]);
    let first: Vec<String> = sim.last.iter().map(|a| a.id.clone()).collect();
    sim.send(finished(&first[0], "clean", "c1"));

    sim.send(moved("d1"));
    // Only what is still running is cancelled; the choice is made again.
    assert_eq!(sim.cancelled(), [first[1].clone()]);
    assert!(matches!(sim.open().kind, ActionKind::ChooseAgents { .. }));
    let late = Ignored::Late {
        action: first[1].clone(),
    };
    sim.refuse(finished(&first[1], "clean", "c1"), late);

    for i in 2..=MAX_RECHECKS {
        sim.send(moved(&format!("d{i}")));
        sim.expect("review");
    }
    sim.send(moved("last"));
    assert!(matches!(sim.state.position, Position::AskOwner { .. }));
    assert_eq!(
        sim.state.problem.as_ref().unwrap().why,
        Why::CommitKeptMoving
    );
    sim.answer("retry");
    sim.expect("review");
    assert_eq!(sim.state.rechecks, 0);
    sim.assert_ids_unique();
}

#[test]
fn a_result_about_another_commit_is_not_accepted() {
    let mut sim = Sim::at_review();
    sim.choose(&["reviewer"]);
    sim.finish("clean", "c2");
    sim.expect("review");
    assert_eq!(sim.state.commit, commit("c2"));
    assert!(!sim.state.evidence.contains_key("review"));
}

#[test]
fn a_commit_during_a_step_that_writes_does_not_restart_it() {
    let mut sim = Sim::new(plan_to_pr());
    sim.finish("ready", "c0");
    sim.answer("approve");
    let implement = sim.open().id;
    sim.send(moved("wip"));
    assert_eq!(sim.last, []);
    sim.send(finished(&implement, "completed", "c1"));
    sim.expect("checks");
    assert_eq!(sim.state.commit, commit("c1"));
}

#[test]
fn a_commit_after_approval_goes_back_before_source_control_acts() {
    let mut sim = Sim::at_approval();
    sim.answer("approve");
    let open_pr = sim.open().id;
    sim.send(moved("c2"));
    assert_eq!(sim.cancelled(), [open_pr]);
    assert!(sim.state.current_approval().is_none());
    sim.expect("checks");
    sim.finish("passed", "c2");
    sim.review(&["reviewer"], "clean", "c2");
    sim.expect("approve");
}

#[test]
fn a_step_that_writes_after_approval_needs_a_new_one() {
    let mut def = plan_to_pr();
    def["steps"]["approve"]["on"]["approve"] = json!("changelog");
    def["steps"]["changelog"] = json!({
        "type": "agents", "use": ["writer"], "access": "write",
        "stage": "awaiting_approval", "on": { "completed": "open_pr" }
    });
    let mut sim = Sim::new(def);
    sim.finish("ready", "c0");
    sim.answer("approve");
    sim.finish("completed", "c1");
    sim.finish("passed", "c1");
    sim.review(&["reviewer"], "clean", "c1");
    sim.answer("approve");
    sim.expect("changelog");
    sim.finish("completed", "c2");
    sim.expect("checks");
    let scm = |a: &Action| matches!(a.kind, ActionKind::RunScm { .. });
    assert!(!sim.actions.iter().any(scm));
}

#[test]
fn an_unknown_commit_never_counts_as_current() {
    let mut sim = Sim::at_approval();
    sim.send(unreadable());
    assert_eq!(sim.state.commit, None);
    let unread = |action: &str, outcome: &str| Event::Finished {
        action: action.into(),
        outcome: outcome.into(),
        commit: None,
    };
    sim.send(unread(&sim.open().id, "passed"));
    // Same commit as far as anyone knows, which is not at all.
    assert_eq!(sim.state.evidence["checks"].commit, None);
    assert!(sim.state.current_evidence("checks").is_none());
}

#[test]
fn a_gate_that_approves_no_commit_stays_open() {
    let mut sim = Sim::at_round_limit();
    let ask = sim.open().id;
    sim.send(moved("c9"));
    assert_eq!(sim.last, []);
    sim.send(answered(&ask, "one_more"));
    sim.expect("incorporate");
    assert_eq!(sim.open().commit, commit("c9"));
}

#[test]
fn requires_names_what_an_approval_rests_on() {
    let mut def = plan_to_pr();
    def["steps"]["approve"]["requires"] = json!(["review"]);
    let mut sim = Sim::new(def);
    sim.finish("ready", "c0");
    sim.answer("approve");
    sim.finish("completed", "c1");
    sim.finish("passed", "c1");
    sim.review(&["reviewer"], "clean", "c1");
    sim.send(moved("c2"));
    sim.expect("review");
}

/// Factories let the owner approve work their recipe never reviews, so a
/// definition may too. The approval still belongs to one readable commit.
#[test]
fn with_nothing_to_check_or_review_a_person_still_approves_one_commit() {
    let mut def = one_step(json!({
        "use": ["one"], "access": "write", "on": { "completed": "approve" }
    }));
    def["steps"]["approve"] = json!({
        "type": "gate", "stage": "awaiting_approval", "on": { "approve": "done" }
    });
    let mut sim = Sim::new(def);
    sim.finish("completed", "c1");
    let old = sim.open().id;
    sim.send(moved("c2"));
    assert_eq!(sim.cancelled(), std::slice::from_ref(&old));
    sim.refuse(
        answered(&old, "approve"),
        Ignored::Late {
            action: old.clone(),
        },
    );

    sim.send(unreadable());
    sim.answer("approve");
    sim.expect("approve");
    assert_eq!(sim.state.approval, None);

    sim.send(moved("c3"));
    sim.answer("approve");
    assert_eq!(sim.state.current_approval().unwrap().commit, commit("c3"));
    sim.expect("done");
}
