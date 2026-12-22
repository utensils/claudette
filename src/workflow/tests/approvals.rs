//! What an approval gate may rest on, and what may follow it.

use super::oracle::{Graph, Walk};
use super::validation::errors;
use super::*;
use crate::workflow::DefinitionError as E;
use crate::workflow::state::Position;

/// `implement`, then `steps`, with `approve` as the approval gate.
fn with_gate(after_implement: &str, on_approve: &str, steps: Value) -> Value {
    let mut def = json!({
        "version": 1, "id": "gated", "start": "implement",
        "steps": {
            "implement": writer(after_implement),
            "approve": gate(on_approve),
            "done": { "type": "end", "stage": "done" }
        }
    });
    let all = def["steps"].as_object_mut().unwrap();
    all.extend(steps.as_object().unwrap().clone());
    def
}

fn writer(to: &str) -> Value {
    json!({ "type": "agents", "use": ["a"], "access": "write", "stage": "in_flight",
        "on": { "completed": to } })
}

fn reviewer(to: &str) -> Value {
    json!({ "type": "agents", "use": ["r"], "report": "findings", "stage": "in_review",
        "on": { "clean": to } })
}

fn command(to: &str) -> Value {
    json!({ "type": "command", "run": ["make"], "stage": "in_flight", "on": { "passed": to } })
}

fn scm(to: &str) -> Value {
    json!({ "type": "scm", "action": "create_pull_request", "stage": "awaiting_approval",
        "on": { "created": to } })
}

fn gate(to: &str) -> Value {
    json!({ "type": "gate", "stage": "awaiting_approval", "on": { "approve": to } })
}

fn started(sim: &Sim, step: &str) -> bool {
    sim.actions.iter().any(|a| a.step == step)
}

fn released_after_approval() -> Value {
    with_gate(
        "review",
        "release",
        json!({ "review": reviewer("approve"), "release": command("done") }),
    )
}

#[test]
fn a_command_after_the_gate_never_starts_before_the_answer() {
    let mut sim = Sim::new(released_after_approval());
    sim.finish("completed", "c1");
    sim.finish("clean", "c1");
    assert!(matches!(sim.state.position, Position::Gate { .. }));
    assert_eq!(sim.missing(), [""; 0]);
    sim.send(moved("c2"));
    sim.expect("review");
    sim.finish("clean", "c2");
    sim.expect("approve");
    assert!(!started(&sim, "release"));
    sim.answer("approve");
    sim.expect("release");
}

#[test]
fn a_command_after_approval_does_not_restart_on_an_unapproved_commit() {
    let mut sim = Sim::new(released_after_approval());
    sim.finish("completed", "c1");
    sim.finish("clean", "c1");
    sim.answer("approve");
    let release = sim.open().id;
    sim.send(moved("c2"));
    assert_eq!(sim.cancelled(), [release]);
    sim.expect("review");
    sim.finish("clean", "c2");
    sim.expect("approve");
}

#[test]
fn a_step_that_writes_after_approval_needs_a_new_one() {
    // Without one, `open_pr` could never run.
    let steps = json!({ "changelog": writer("open_pr"), "open_pr": scm("done") });
    let never = E::ApprovalAlwaysStale {
        step: "open_pr".into(),
        gate: "approve".into(),
    };
    assert_eq!(errors(with_gate("approve", "changelog", steps)), [never]);

    let mut steps = json!({
        "checks": command("approve"),
        "changelog": writer("recheck"),
        "recheck": command("approve_changelog"),
        "approve_changelog": gate("open_pr"),
        "open_pr": scm("done"),
    });
    steps["approve_changelog"]["requires"] = json!(["recheck"]);
    let mut sim = Sim::new(with_gate("checks", "changelog", steps));
    sim.finish("completed", "c1");
    sim.finish("passed", "c1");
    sim.answer("approve");
    sim.finish("completed", "c2");
    sim.expect("recheck");
    sim.finish("passed", "c2");
    sim.expect("approve_changelog");
    assert_eq!(sim.missing(), [""; 0]);
    sim.answer("approve");
    sim.expect("open_pr");
    sim.finish("created", "c2");
    sim.expect("done");
}

#[test]
fn source_control_never_acts_on_what_was_written_after_approval() {
    // `open_pr` can run, but not on the path through `repair`.
    let mut steps = json!({
        "build": command("open_pr"),
        "repair": writer("open_pr"),
        "open_pr": scm("done"),
    });
    steps["build"]["on"]["failed"] = json!("repair");
    let mut sim = Sim::new(with_gate("approve", "build", steps));
    sim.finish("completed", "c1");
    sim.answer("approve");
    sim.finish("failed", "c1");
    sim.finish("completed", "c2");
    sim.expect("approve");
    assert!(!started(&sim, "open_pr"));
    sim.answer("approve");
    sim.finish("passed", "c2");
    sim.expect("open_pr");
}

fn stale(steps: &[&str]) -> Vec<E> {
    let stale = |requires: &&str| E::RequirementAlwaysStale {
        step: "approve".into(),
        requires: requires.to_string(),
    };
    steps.iter().map(stale).collect()
}

#[test]
fn a_gate_may_not_rest_on_a_result_that_is_always_stale() {
    let steps = json!({ "checks": command("format"), "format": writer("approve") });
    let def = with_gate("checks", "done", steps);
    assert_eq!(errors(def.clone()), stale(&["checks"]));
    // A path for failures gives no result, so it is no way out.
    let mut failing = def;
    failing["defaults"] = json!({ "failed": { "then": "approve" } });
    assert_eq!(errors(failing), stale(&["checks"]));

    // The last one writes itself: only its own result lasts.
    let mut review = reviewer("approve");
    review["access"] = json!("write");
    let steps = json!({ "checks": command("review"), "review": review });
    let mut def = with_gate("checks", "done", steps);
    assert_eq!(errors(def.clone()), stale(&["checks"]));
    def["steps"]["approve"]["requires"] = json!(["review"]);
    assert_eq!(errors(def), []);
}

#[test]
fn a_gate_may_not_rest_on_two_steps_that_write() {
    let review = || {
        let mut review = reviewer("approve");
        review["access"] = json!("write");
        review
    };
    let mut steps = json!({ "pick": command("one"), "one": review(), "two": review() });
    steps["pick"]["on"]["failed"] = json!("two");
    let mut def = with_gate("pick", "done", steps);
    def["steps"]["approve"]["requires"] = json!(["one", "two"]);
    assert_eq!(errors(def), stale(&["one", "two"]));
}

#[test]
fn a_gate_may_not_require_a_step_that_only_follows_it() {
    let mut def = released_after_approval();
    assert_eq!(errors(def.clone()), []);
    def["steps"]["approve"]["requires"] = json!(["review", "release"]);
    let after = E::RequirementNotBefore {
        step: "approve".into(),
        requires: "release".into(),
    };
    assert_eq!(errors(def), [after]);
}

#[test]
fn a_command_another_gate_offers_is_not_required_by_default() {
    let mut steps = json!({
        "triage": { "type": "gate", "stage": "in_review",
            "on": { "go": "approve", "publish": "release" } },
        "release": command("done"),
    });
    steps["triage"]["on"]["again"] = json!("implement");
    let mut sim = Sim::new(with_gate("triage", "done", steps));
    sim.finish("completed", "c1");
    sim.answer("go");
    sim.expect("approve");
    assert_eq!(sim.missing(), [""; 0]);
}

#[test]
fn a_factorys_implement_review_fix_approve_is_valid() {
    let mut steps = json!({ "review": reviewer("approve"), "fix": writer("review") });
    steps["review"]["on"]["blocking"] = json!("fix");
    steps["fix"]["max_rounds"] = json!(3);
    let mut def = with_gate("review", "done", steps);
    def["steps"]["approve"]["on"]["request_changes"] = json!("fix");
    assert_eq!(errors(def), []);
}

/// `released_after_approval`, approved on `c1`.
fn approved(def: Value) -> Sim {
    let mut sim = Sim::new(def);
    sim.finish("completed", "c1");
    sim.finish("clean", "c1");
    sim.answer("approve");
    sim
}

#[test]
fn a_retry_after_the_commit_moved_is_not_an_approval() {
    let mut sim = approved(released_after_approval());
    sim.fail();
    sim.fail();
    assert!(matches!(sim.state.position, Position::AskOwner { .. }));
    let ask = sim.open().id;
    sim.send(moved("c2"));
    sim.send(answered(&ask, "retry"));
    // Reviewed and approved again first.
    sim.expect("review");
    sim.finish("clean", "c2");
    sim.expect("approve");
    sim.answer("approve");
    sim.expect("release");

    // With the commit still, a retry is all it takes.
    let mut sim = approved(released_after_approval());
    sim.fail();
    sim.fail();
    sim.answer("retry");
    sim.expect("release");
}

/// A step that only reads, between the gate and the command.
fn notes_after_approval() -> Value {
    let mut def = released_after_approval();
    def["steps"]["approve"]["on"]["approve"] = json!("notes");
    def["steps"]["notes"] = json!({ "type": "agents", "use": ["n"], "stage": "in_review",
        "on": { "answered": "release" } });
    def
}

#[test]
fn a_commit_during_a_step_before_the_command_needs_a_new_approval() {
    let mut sim = approved(notes_after_approval());
    sim.send(moved("c2"));
    sim.expect("notes");
    sim.finish("answered", "c2");
    sim.expect("review");
    assert!(!started(&sim, "release"));
}

/// Two approvals, with a step that writes and its check between them.
fn changelog_between_approvals() -> Value {
    let mut steps = json!({
        "review": reviewer("approve"),
        "changelog": writer("recheck"),
        "recheck": command("approve_again"),
        "approve_again": gate("open_pr"),
        "open_pr": scm("done"),
    });
    steps["approve_again"]["requires"] = json!(["recheck"]);
    with_gate("review", "changelog", steps)
}

/// Two approvals, where the second rests on a command that needs the first.
fn release_between_approvals() -> Value {
    let mut steps = json!({
        "review": reviewer("approve"),
        "release": command("approve_again"),
        "approve_again": gate("announce"),
        "announce": command("open_pr"),
        "open_pr": scm("done"),
    });
    steps["approve_again"]["requires"] = json!(["release"]);
    with_gate("review", "release", steps)
}

/// A repair after approval that leads to the command again, and to no new gate.
fn repair_after_approval() -> Value {
    let mut def = released_after_approval();
    def["steps"]["release"]["on"]["failed"] = json!("repair");
    def["steps"]["repair"] = writer("release");
    def["steps"]["repair"]["max_rounds"] = json!(2);
    def
}

/// Only a command that leads to another gate may check what was written after
/// an approval.
#[test]
fn after_a_repair_only_a_check_for_another_gate_runs_unapproved() {
    // `release` fails, `repair` writes, and `next` follows on what it wrote.
    let run = |next: Value, more: Value| {
        let mut def = released_after_approval();
        def["steps"]["release"]["on"]["failed"] = json!("repair");
        def["steps"]["repair"] = writer("next");
        def["steps"]["next"] = next;
        def["steps"]
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let mut sim = approved(def);
        sim.finish("failed", "c1");
        sim.finish("completed", "c2");
        started(&sim, "next")
    };
    let again = |requires: &str| {
        let mut again = gate("done");
        again["requires"] = json!([requires]);
        json!({ "approve_again": again })
    };
    assert!(run(command("approve_again"), again("next")));
    // Back to the same gate: that can ask at once.
    assert!(!run(command("approve"), json!({})));
    // Source control always needs the approval, whatever its outcomes' names.
    let mut publish = scm("done");
    publish["on"] = json!({ "passed": "approve_again" });
    let mut more = again("release");
    more["release"] = command("next");
    more["release"]["on"]["failed"] = json!("repair");
    assert!(!run(publish, more));
}

/// A gate whose other answer leads to the repair, and so to the command.
fn repair_instead_of_approval() -> Value {
    let mut def = repair_after_approval();
    def["steps"]["release"]["on"]["passed"] = json!("open_pr");
    def["steps"]["open_pr"] = scm("done");
    def["steps"]["approve"]["on"]["request_changes"] = json!("repair");
    def
}

#[test]
fn asking_for_changes_does_not_approve_what_comes_of_them() {
    let mut sim = Sim::new(repair_instead_of_approval());
    sim.finish("completed", "c1");
    sim.finish("clean", "c1");
    sim.answer("request_changes");
    assert!(sim.state.current_approval().is_none());
    sim.finish("completed", "c2");
    // Reviewed first, then asked about.
    sim.expect("review");
    sim.finish("clean", "c2");
    sim.expect("approve");
    sim.answer("approve");
    sim.expect("release");
    assert_eq!(sim.open().commit, commit("c2"));
}

#[test]
fn another_answer_covers_only_the_commit_it_was_given_for() {
    // The other answer leads to a step that reads, then to the command.
    let mut def = notes_after_approval();
    def["steps"]["approve"]["on"]["approve"] = json!("release");
    def["steps"]["approve"]["on"]["write_notes"] = json!("notes");
    let run = |event: Option<Event>, at: &str| {
        let mut sim = Sim::new(def.clone());
        sim.finish("completed", "c1");
        sim.finish("clean", "c1");
        sim.answer("write_notes");
        if let Some(event) = event {
            sim.send(event);
        }
        sim.finish("answered", at);
        started(&sim, "release")
    };
    assert!(run(None, "c1"));
    assert!(!run(Some(moved("c2")), "c2"));
}

/// The command between two gates, repaired and run again.
fn release_repaired_between_approvals() -> Value {
    let mut def = release_between_approvals();
    def["steps"]["release"]["on"]["failed"] = json!("repair");
    def["steps"]["repair"] = writer("release");
    def["steps"]["repair"]["max_rounds"] = json!(2);
    def
}

#[test]
fn a_command_an_answer_covers_is_never_a_check_of_a_repair() {
    let mut sim = approved(release_repaired_between_approvals());
    sim.finish("failed", "c1");
    sim.expect("repair");
    sim.finish("completed", "c2");
    // `release` leads to another gate, but `approve` is what starts it.
    sim.expect("review");
    sim.finish("clean", "c2");
    sim.expect("approve");
}

#[test]
fn a_command_another_answer_covers_is_no_check_of_a_repair_either() {
    // Approving never leads to `verify`; asking for it does.
    let mut steps = json!({
        "verify": command("last"), "repair": writer("verify"), "last": gate("done")
    });
    steps["verify"]["on"]["failed"] = json!("repair");
    steps["repair"]["max_rounds"] = json!(2);
    let mut def = with_gate("approve", "done", steps);
    def["steps"]["approve"]["on"]["verify"] = json!("verify");
    let mut sim = Sim::new(def);
    sim.finish("completed", "c1");
    sim.answer("verify");
    sim.finish("failed", "c1");
    sim.finish("completed", "c2");
    sim.expect("approve");
    sim.answer("verify");
    sim.expect("verify");
}

#[test]
fn a_gate_does_not_start_what_the_person_turned_down() {
    // The second gate rests on `release`, which the first can skip.
    let mut def = release_between_approvals();
    def["steps"]["approve"]["on"]["skip"] = json!("approve_again");
    let mut sim = Sim::new(def);
    sim.finish("completed", "c1");
    sim.finish("clean", "c1");
    sim.answer("skip");
    assert!(!started(&sim, "release"));
    // Back to the gate that can start it.
    sim.expect("approve");
    sim.answer("approve");
    sim.expect("release");
    sim.finish("passed", "c1");
    sim.expect("approve_again");
}

#[test]
fn a_gate_gets_a_result_its_own_other_answer_can_start() {
    let mut def = changelog_between_approvals();
    def["steps"]["approve_again"]["on"]["recheck"] = json!("recheck");
    let mut sim = approved(def);
    sim.finish("completed", "c2");
    sim.finish("passed", "c2");
    sim.expect("approve_again");
    // Nobody has answered here yet, so the check simply runs again.
    sim.send(moved("c3"));
    sim.expect("recheck");
    sim.finish("passed", "c3");
    sim.answer("recheck");
    assert_eq!(sim.open().commit, commit("c3"));
    sim.finish("passed", "c3");
    sim.answer("approve");
    sim.expect("open_pr");
}

#[test]
fn source_control_that_loses_the_commit_loses_the_approval() {
    let steps = json!({
        "review": reviewer("approve"), "merge": scm("tag"), "tag": scm("done")
    });
    let mut sim = approved(with_gate("review", "merge", steps));
    sim.expect("merge");
    sim.send(Event::Finished {
        action: sim.open().id,
        outcome: "created".into(),
        commit: None,
    });
    assert_eq!(sim.state.commit, None);
    assert!(!started(&sim, "tag"));
    // Reading the old commit again does not bring the approval back.
    sim.send(moved("c1"));
    assert!(sim.state.current_approval().is_none());
    assert!(!started(&sim, "tag"));
}

#[test]
fn a_gate_does_not_start_what_only_another_gate_leads_to() {
    // `smoke` belongs to the path through `other`. The run took the one
    // through `write`, which has nothing to do with it.
    // It is no check of what `write` wrote, whichever answer leads to it.
    for answer in ["approve", "smoke"] {
        let mut steps = json!({
            "write": writer("last"),
            "other": gate("done"),
            "smoke": command("last"),
            "last": gate("done"),
        });
        steps["last"]["requires"] = json!(["smoke"]);
        steps["other"]["on"][answer] = json!("smoke");
        let mut def = with_gate("approve", "write", steps);
        def["steps"]["approve"]["on"]["other"] = json!("other");
        let mut sim = Sim::new(def);
        sim.finish("completed", "c1");
        sim.answer("approve");
        sim.finish("completed", "c2");
        assert!(!started(&sim, "smoke"));
        sim.expect("other");
        sim.answer(answer);
        sim.expect("smoke");
    }
}

#[test]
fn a_commit_that_moved_before_the_writing_needs_a_new_answer() {
    // `recheck` checks what `changelog` wrote, but not what `merge` brought in.
    let mut def = changelog_between_approvals();
    def["steps"]["approve"]["on"]["approve"] = json!("merge");
    def["steps"]["merge"] = scm("changelog");
    let run = |merged: &str| {
        let mut sim = approved(def.clone());
        sim.finish("created", merged);
        sim.expect("changelog");
        sim.finish("completed", "c3");
        started(&sim, "recheck")
    };
    assert!(run("c1"));
    assert!(!run("c2"));
}

/// `open_pr` follows a clean review, or approval of one that was not, and a
/// conflict leads back to the review.
fn pull_request_with_or_without_approval() -> Value {
    let mut steps = json!({
        "review": reviewer("open_pr"),
        "fix": writer("review"),
        "open_pr": scm("done"),
    });
    steps["review"]["on"]["blocking"] = json!("approve");
    steps["open_pr"]["on"]["conflict"] = json!("fix");
    steps["fix"]["max_rounds"] = json!(3);
    let mut def = with_gate("review", "open_pr", steps);
    def["steps"]["approve"]["on"]["request_changes"] = json!("fix");
    def
}

/// `pull_request_with_or_without_approval`, approved on `c1`.
fn opening_an_approved_pull_request() -> Sim {
    let mut sim = Sim::new(pull_request_with_or_without_approval());
    sim.finish("completed", "c1");
    sim.finish("blocking", "c1");
    sim.answer("approve");
    sim.expect("open_pr");
    sim
}

#[test]
fn a_way_around_the_gate_does_not_replace_a_lost_approval() {
    let mut sim = opening_an_approved_pull_request();
    sim.send(moved("c2"));
    sim.expect("review");
    sim.finish("blocking", "c2");
    sim.expect("approve");
    sim.answer("approve");
    sim.expect("open_pr");
    assert_eq!(sim.open().commit, commit("c2"));
}

#[test]
fn a_retry_does_not_take_the_way_around_the_gate() {
    let mut sim = opening_an_approved_pull_request();
    sim.fail();
    sim.fail();
    let ask = sim.open().id;
    sim.send(moved("c2"));
    sim.send(answered(&ask, "retry"));
    sim.expect("review");

    // With the commit still, a retry is all it takes.
    let mut sim = opening_an_approved_pull_request();
    sim.fail();
    sim.fail();
    sim.answer("retry");
    sim.expect("open_pr");
}

#[test]
fn a_clean_review_may_skip_the_gate_until_somebody_answers_it() {
    let mut sim = Sim::new(pull_request_with_or_without_approval());
    sim.finish("completed", "c1");
    sim.finish("clean", "c1");
    sim.expect("open_pr");
    sim.send(moved("c2"));
    sim.expect("open_pr");

    // From the first answer on, a person decides.
    let mut sim = Sim::new(pull_request_with_or_without_approval());
    sim.finish("completed", "c1");
    sim.finish("blocking", "c1");
    sim.answer("request_changes");
    sim.finish("completed", "c2");
    sim.finish("clean", "c2");
    sim.expect("approve");
    assert!(!started(&sim, "open_pr"));
}

#[test]
fn checks_and_a_push_ahead_of_the_gate_run_again_after_changes() {
    // The checks also follow approval, but it rests on them.
    let mut steps = json!({
        "push": scm("checks"),
        "checks": command("approve"),
        "fix": writer("push"),
    });
    steps["fix"]["max_rounds"] = json!(3);
    let mut def = with_gate("push", "checks", steps);
    def["steps"]["approve"]["on"]["request_changes"] = json!("fix");
    // An answer that is no approval may start the push, too.
    def["steps"]["approve"]["on"]["push_again"] = json!("push");
    def["steps"]["checks"]["on"]["failed"] = json!("done");
    let mut sim = Sim::new(def);
    sim.finish("completed", "c1");
    sim.finish("created", "c1");
    sim.finish("passed", "c1");
    sim.answer("approve");
    sim.expect("checks");
    sim.finish("passed", "c1");
    sim.answer("request_changes");
    sim.finish("completed", "c2");
    sim.expect("push");
    sim.finish("created", "c2");
    sim.expect("checks");
    sim.finish("passed", "c2");
    sim.expect("approve");
}

#[test]
fn only_the_latest_answer_counts() {
    let steps = json!({
        "write": writer("second"), "second": gate("merge"), "merge": scm("done")
    });
    let mut def = with_gate("approve", "second", steps);
    def["steps"]["second"]["on"]["request_changes"] = json!("write");
    def["steps"]["write"]["max_rounds"] = json!(2);
    let mut sim = Sim::new(def);
    sim.finish("completed", "c1");
    sim.answer("approve");
    sim.expect("second");
    sim.send(moved("c2"));
    sim.expect("second");
    // `approve` was answered for c1, and does not have to be again.
    sim.answer("approve");
    sim.expect("merge");
    assert_eq!(sim.open().commit, commit("c2"));
    assert_eq!(sim.state.decision.as_ref().unwrap().gate, "second");
    // Once that is lost too, only the second is asked.
    sim.send(moved("c3"));
    sim.expect("second");
}

/// Try every order of `depth` more events.
fn walk_all(workflow: &Workflow, graph: &Graph, walk: &Walk, depth: usize) {
    if depth == 0 || walk.state.is_over() {
        return;
    }
    for event in walk.next_events(workflow, depth) {
        let mut next = walk.clone();
        if let Err(why) = next.step(workflow, graph, event) {
            panic!("{why}: {:#?}", next.trail);
        }
        walk_all(workflow, graph, &next, depth - 1);
    }
}

/// The shapes that once went wrong, in every order of events. `generated`
/// looks for others.
#[test]
fn nothing_after_a_gate_runs_on_a_commit_not_decided_there() {
    for mut def in [
        released_after_approval(),
        notes_after_approval(),
        repair_after_approval(),
        repair_instead_of_approval(),
        changelog_between_approvals(),
        release_between_approvals(),
        release_repaired_between_approvals(),
        pull_request_with_or_without_approval(),
    ] {
        // Reach the owner in one failure, to look further in as many events.
        def["defaults"] = json!({ "failed": { "retry": 0 } });
        let workflow = Workflow::from_value(def.clone()).unwrap();
        let graph = Graph::new(&def);
        let mut walk = Walk::start(&workflow, &graph).unwrap();
        for (outcome, at) in [("completed", "c1"), ("clean", "c1")] {
            let event = finished(&walk.open[0].id, outcome, at);
            walk.step(&workflow, &graph, event).unwrap();
        }
        walk_all(&workflow, &graph, &walk, 6);
    }
}
