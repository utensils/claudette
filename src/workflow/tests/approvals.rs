//! What an approval gate may rest on, and what may follow it.

use super::oracle::{Marks, Walk};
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

/// `step`, which may run on code nobody approved.
fn free(mut step: Value) -> Value {
    step["needs_approval"] = json!(false);
    step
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

fn before_gate(step: &str) -> E {
    E::NeedsApprovalBeforeGate { step: step.into() }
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
    for open_pr in [scm("done"), command("done")] {
        let steps = json!({ "changelog": writer("open_pr"), "open_pr": open_pr });
        let never = E::ApprovalAlwaysStale {
            step: "open_pr".into(),
            gate: "approve".into(),
        };
        assert_eq!(errors(with_gate("approve", "changelog", steps)), [never]);
        let steps = json!({ "changelog": writer("open_pr"), "open_pr": free(open_pr) });
        assert_eq!(errors(with_gate("approve", "changelog", steps)), []);
    }

    let mut steps = json!({
        "checks": free(command("approve")),
        "changelog": writer("recheck"),
        "recheck": free(command("approve_changelog")),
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
    let steps = json!({ "checks": free(command("format")), "format": writer("approve") });
    let def = with_gate("checks", "done", steps);
    assert_eq!(errors(def.clone()), stale(&["checks"]));
    // A path for failures gives no result, so it is no way out.
    let mut failing = def;
    failing["defaults"] = json!({ "failed": { "then": "approve" } });
    assert_eq!(errors(failing), stale(&["checks"]));

    // The last one writes itself: only its own result lasts.
    let mut review = reviewer("approve");
    review["access"] = json!("write");
    let steps = json!({ "checks": free(command("review")), "review": review });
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
    let mut steps = json!({ "pick": free(command("one")), "one": review(), "two": review() });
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
    let needs_approval = E::RequirementNeedsApproval {
        step: "approve".into(),
        requires: "release".into(),
    };
    assert_eq!(errors(def.clone()), [needs_approval]);
    def["steps"]["release"] = free(command("done"));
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
        "release": free(command("done")),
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
        "recheck": free(command("approve_again")),
        "approve_again": gate("open_pr"),
        "open_pr": scm("done"),
    });
    steps["approve_again"]["requires"] = json!(["recheck"]);
    with_gate("review", "changelog", steps)
}

/// Two approvals, with a command that needs the first between them.
fn release_between_approvals() -> Value {
    let steps = json!({
        "review": reviewer("approve"),
        "release": command("approve_again"),
        "approve_again": gate("announce"),
        "announce": command("open_pr"),
        "open_pr": scm("done"),
    });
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

/// What a step does after a repair is what it says it needs, not what it
/// leads to.
#[test]
fn after_a_repair_only_a_step_that_needs_no_approval_runs() {
    // `release` fails, `repair` writes, and `next` follows on what it wrote.
    // `next` also follows `release`, so an approval can start it.
    let definition = |next: Value| {
        let mut def = released_after_approval();
        def["steps"]["release"]["on"] = json!({ "passed": "next", "failed": "repair" });
        def["steps"]["repair"] = writer("next");
        def["steps"]["next"] = next;
        def["steps"]["approve_again"] = gate("done");
        def
    };
    let run = |next: Value| {
        let mut sim = approved(definition(next));
        sim.finish("failed", "c1");
        sim.finish("completed", "c2");
        started(&sim, "next")
    };
    for to in ["approve_again", "approve", "done"] {
        for mut next in [command(to), scm(to)] {
            next["on"]["failed"] = json!("done");
            assert!(!run(next.clone()), "{next}");
            assert!(run(free(next.clone())), "{next}");
        }
    }
    // With no other way to it, nothing could ever start it.
    let mut def = definition(command("done"));
    def["steps"]["release"]["on"]["passed"] = json!("done");
    let never = E::ApprovalAlwaysStale {
        step: "next".into(),
        gate: "approve".into(),
    };
    assert_eq!(errors(def), [never]);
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
    // The second gate may not rest on `release`, which the first can skip.
    let mut def = release_between_approvals();
    def["steps"]["approve_again"]["requires"] = json!(["release"]);
    let refused = E::RequirementNeedsApproval {
        step: "approve_again".into(),
        requires: "release".into(),
    };
    assert_eq!(errors(def), [refused]);

    let mut def = release_between_approvals();
    def["steps"]["approve"]["on"]["skip"] = json!("approve_again");
    let mut sim = Sim::new(def);
    sim.finish("completed", "c1");
    sim.finish("clean", "c1");
    sim.answer("skip");
    sim.expect("approve_again");
    assert_eq!(sim.missing(), [""; 0]);
    sim.answer("approve");
    sim.expect("announce");
    assert!(!started(&sim, "release"));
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
    // `smoke` belongs to the path through `other`. The run takes the one
    // through `write`, which has nothing to do with it.
    for answer in ["approve", "smoke"] {
        let mut steps = json!({
            "write": writer("last"),
            "other": gate("done"),
            "smoke": command("last"),
            "last": gate("done"),
        });
        steps["other"]["on"][answer] = json!("smoke");
        let mut def = with_gate("approve", "write", steps);
        def["steps"]["approve"]["on"]["other"] = json!("other");
        let mut resting = def.clone();
        resting["steps"]["last"]["requires"] = json!(["smoke"]);
        let refused = E::RequirementNeedsApproval {
            step: "last".into(),
            requires: "smoke".into(),
        };
        assert_eq!(errors(resting), [refused]);

        let mut sim = Sim::new(def.clone());
        sim.finish("completed", "c1");
        sim.answer("approve");
        sim.finish("completed", "c2");
        sim.expect("last");
        assert_eq!(sim.missing(), [""; 0]);
        assert!(!started(&sim, "smoke"));

        let mut sim = Sim::new(def);
        sim.finish("completed", "c1");
        sim.answer("other");
        sim.answer(answer);
        sim.expect("smoke");
    }
}

#[test]
fn a_commit_an_approved_step_makes_needs_a_new_answer() {
    let mut def = changelog_between_approvals();
    def["steps"]["approve"]["on"]["approve"] = json!("merge");
    def["steps"]["merge"] = scm("deploy");
    def["steps"]["deploy"] = command("changelog");
    let run = |merged: &str| {
        let mut sim = approved(def.clone());
        sim.finish("created", merged);
        sim
    };
    let mut sim = run("c1");
    sim.expect("deploy");
    sim.finish("passed", "c1");
    sim.finish("completed", "c3");
    // It checks what `changelog` wrote, and says so.
    sim.expect("recheck");

    let mut sim = run("c2");
    assert!(!started(&sim, "deploy"));
    sim.expect("review");
    sim.finish("clean", "c2");
    sim.expect("approve");
}

#[test]
fn another_gate_opening_ends_an_answer() {
    // `scm` follows `approve` past `look`, but this run goes there by way of
    // `second`, which first gets the review it lacks.
    let mut steps = json!({
        "look": free(command("second")),
        "second": gate("done"),
        "review": reviewer("scm"),
        "scm": scm("done"),
    });
    steps["look"]["on"]["failed"] = json!("scm");
    steps["review"]["on"]["blocking"] = json!("second");
    steps["second"]["requires"] = json!(["review"]);
    let mut def = with_gate("approve", "look", steps);
    def["steps"]["approve"]["on"]["review"] = json!("review");
    let answered = || {
        let mut sim = Sim::new(def.clone());
        sim.finish("completed", "c1");
        sim.answer("approve");
        sim
    };
    let mut sim = answered();
    sim.finish("failed", "c1");
    sim.expect("scm");

    let mut sim = answered();
    sim.finish("passed", "c1");
    sim.expect("review");
    assert!(sim.state.current_approval().is_none());
    sim.finish("clean", "c1");
    assert!(!started(&sim, "scm"));
    sim.expect("approve");
}

#[test]
fn a_step_that_needs_approval_waits_even_if_no_gate_was_answered() {
    // `approve` gets the review it lacks, and that leads on to `scm`, which
    // only an answer at `sign_off` can start.
    let mut steps = json!({
        "sign_off": gate("review"),
        "review": reviewer("scm"),
        "scm": scm("done"),
    });
    steps["review"]["on"]["blocking"] = json!("approve");
    let mut def = with_gate("approve", "sign_off", steps);
    def["steps"]["implement"]["on"]["needs_decision"] = json!("sign_off");
    def["steps"]["approve"]["requires"] = json!(["review"]);
    let mut sim = Sim::new(def);
    sim.finish("completed", "c1");
    sim.expect("review");
    sim.finish("clean", "c1");
    assert!(!started(&sim, "scm"));
    assert_eq!(sim.state.decision, None);
    sim.expect("sign_off");
    sim.answer("approve");
    sim.finish("clean", "c1");
    sim.expect("scm");
}

#[test]
fn a_gate_about_no_commit_leaves_the_answer_standing() {
    let triage = json!({ "type": "gate", "stage": "in_review", "on": { "go": "release" } });
    let steps = json!({ "triage": triage, "release": command("done") });
    let mut sim = Sim::new(with_gate("approve", "triage", steps));
    sim.finish("completed", "c1");
    sim.answer("approve");
    sim.answer("go");
    sim.expect("release");
}

#[test]
fn an_answer_stays_lost_when_the_branch_returns_to_its_commit() {
    let steps = json!({
        "merge": scm("undo"), "undo": free(scm("release")), "release": command("done")
    });
    let mut sim = Sim::new(with_gate("approve", "merge", steps));
    sim.finish("completed", "c1");
    sim.answer("approve");
    sim.finish("created", "c2");
    sim.finish("created", "c1");
    sim.expect("approve");
    assert!(!started(&sim, "release"));
}

#[test]
fn an_answer_is_lost_to_writing_that_makes_no_commit() {
    let mut sim = approved(repair_after_approval());
    sim.finish("failed", "c1");
    sim.finish("completed", "c1");
    // Whatever `repair` left there, nobody has seen it.
    sim.expect("review");
}

/// `open_pr` follows approval, and a conflict leads back to the review. A
/// clean review leads to `clean`.
fn pull_request_after_review(clean: &str) -> Value {
    let mut steps = json!({
        "review": reviewer(clean),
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

/// `pull_request_after_review`, approved on `c1`.
fn opening_an_approved_pull_request() -> Sim {
    let mut sim = Sim::new(pull_request_after_review("approve"));
    sim.finish("completed", "c1");
    sim.finish("blocking", "c1");
    sim.answer("approve");
    sim.expect("open_pr");
    sim
}

#[test]
fn a_way_around_the_gate_is_refused_and_a_lost_approval_is_asked_for_again() {
    let around = pull_request_after_review("open_pr");
    assert_eq!(errors(around), [before_gate("open_pr")]);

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
fn a_retry_on_another_commit_goes_back_to_the_gate() {
    let mut sim = opening_an_approved_pull_request();
    sim.fail();
    let ask = sim.open().id;
    sim.send(moved("c2"));
    sim.send(answered(&ask, "retry"));
    sim.expect("review");

    // With the commit still, a retry is all it takes.
    let mut sim = opening_an_approved_pull_request();
    sim.fail();
    sim.answer("retry");
    sim.expect("open_pr");
}

#[test]
fn a_step_that_needs_no_approval_never_waits_for_one() {
    let mut def = pull_request_after_review("open_pr");
    def["steps"]["open_pr"]["needs_approval"] = json!(false);
    let mut sim = Sim::new(def.clone());
    sim.finish("completed", "c1");
    sim.finish("clean", "c1");
    sim.expect("open_pr");
    sim.send(moved("c2"));
    sim.expect("open_pr");

    // Nor after somebody has answered.
    let mut sim = Sim::new(def);
    sim.finish("completed", "c1");
    sim.finish("blocking", "c1");
    sim.answer("request_changes");
    sim.finish("completed", "c2");
    sim.finish("clean", "c2");
    sim.expect("open_pr");
}

/// `release` leads back to the gate, and so looks like a check for it.
fn release_that_returns_to_the_gate(clean: &str) -> Value {
    let mut steps = json!({
        "review": reviewer(clean),
        "release": command("done"),
        "fix": writer("review"),
    });
    steps["review"]["on"]["blocking"] = json!("approve");
    steps["release"]["on"]["failed"] = json!("approve");
    steps["fix"]["max_rounds"] = json!(3);
    let mut def = with_gate("review", "release", steps);
    def["steps"]["approve"]["on"]["request_changes"] = json!("fix");
    def
}

#[test]
fn a_gate_never_starts_a_guarded_command_as_its_own_evidence() {
    let around = release_that_returns_to_the_gate("release");
    assert_eq!(errors(around), [before_gate("release")]);

    let mut sim = Sim::new(release_that_returns_to_the_gate("approve"));
    sim.finish("completed", "c1");
    sim.finish("blocking", "c1");
    sim.expect("approve");
    assert_eq!(sim.missing(), [""; 0]);
    assert!(!started(&sim, "release"));
    sim.answer("approve");
    sim.finish("failed", "c1");
    // It ran, but the gate does not rest on it, on this commit or the next.
    sim.expect("approve");
    sim.answer("approve");
    sim.expect("release");
    sim.send(moved("c2"));
    sim.expect("review");
    sim.finish("clean", "c2");
    sim.expect("approve");
}

/// `deploy` follows approval with a writing step between, and a failure leads
/// back to the review.
fn deploy_after_a_changelog(clean: &str) -> Value {
    let mut steps = json!({
        "review": reviewer(clean),
        "changelog": writer("deploy"),
        "deploy": command("done"),
        "fix": writer("review"),
    });
    steps["review"]["on"]["blocking"] = json!("approve");
    steps["deploy"]["on"]["failed"] = json!("fix");
    steps["fix"]["max_rounds"] = json!(3);
    let mut def = with_gate("review", "changelog", steps);
    def["steps"]["approve"]["requires"] = json!(["review"]);
    def["steps"]["approve"]["on"]["request_changes"] = json!("fix");
    def
}

/// Only a clean review leads to `merge`, whatever a person answers.
fn merge_after_a_clean_review() -> Value {
    let mut def = deploy_after_a_changelog("merge");
    let steps = def["steps"].as_object_mut().unwrap();
    steps.remove("changelog");
    steps.remove("deploy");
    steps.insert("merge".into(), scm("done"));
    def["steps"]["merge"]["on"]["conflict"] = json!("fix");
    def["steps"]["approve"]["on"]["approve"] = json!("done");
    def
}

#[test]
fn a_failure_that_leads_back_to_the_gate_does_not_make_a_step_a_check() {
    let never = || E::ApprovalAlwaysStale {
        step: "deploy".into(),
        gate: "approve".into(),
    };
    let around = deploy_after_a_changelog("deploy");
    assert_eq!(errors(around), [before_gate("deploy"), never()]);
    assert_eq!(errors(deploy_after_a_changelog("approve")), [never()]);
    assert_eq!(errors(merge_after_a_clean_review()), [before_gate("merge")]);

    // With an answer that leads to it, `deploy` waits for that one.
    let mut def = deploy_after_a_changelog("approve");
    def["steps"]["approve"]["on"]["approve"] = json!("deploy");
    def["steps"]["approve"]["on"]["changelog"] = json!("changelog");
    let mut sim = Sim::new(def);
    sim.finish("completed", "c1");
    sim.finish("blocking", "c1");
    sim.answer("changelog");
    sim.finish("completed", "c2");
    assert!(!started(&sim, "deploy"));
    sim.expect("review");
    sim.finish("clean", "c2");
    sim.answer("approve");
    sim.expect("deploy");
}

#[test]
fn a_step_that_needs_approval_needs_a_gate_about_a_commit_before_it() {
    // Approving a plan is not enough, and failing is a way there, too.
    let plan = json!({ "type": "gate", "stage": "in_flight", "on": { "approve": "ship" } });
    let steps = json!({ "plan": plan, "ship": scm("approve") });
    let def = with_gate("plan", "done", steps);
    assert_eq!(errors(def), [before_gate("ship")]);
    let mut def = released_after_approval();
    def["defaults"] = json!({ "failed": { "then": "release" } });
    assert!(errors(def).contains(&before_gate("release")));
}

#[test]
fn checks_and_a_push_ahead_of_the_gate_run_again_after_changes() {
    // The checks also follow approval, which rests on them.
    let mut steps = json!({
        "push": free(scm("checks")),
        "checks": free(command("approve")),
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
    def["steps"]["approve"]["on"]["skip"] = json!("merge");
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
fn walk_all(workflow: &Workflow, marks: &Marks, walk: &Walk, depth: usize) {
    if depth == 0 || walk.state.is_over() {
        return;
    }
    for event in walk.next_events(workflow, depth) {
        let mut next = walk.clone();
        if let Err(why) = next.step(workflow, marks, event) {
            panic!("{why}: {:#?}", next.trail);
        }
        walk_all(workflow, marks, &next, depth - 1);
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
        pull_request_after_review("approve"),
        release_that_returns_to_the_gate("approve"),
    ] {
        // Reach the owner in one failure, to look further in as many events.
        def["defaults"] = json!({ "failed": { "retry": 0 } });
        let workflow = Workflow::from_value(def.clone()).unwrap();
        let marks = Marks::new(&def);
        let mut walk = Walk::start(&workflow, &marks).unwrap();
        for (outcome, at) in [("completed", "c1"), ("clean", "c1")] {
            let event = finished(&walk.open[0].id, outcome, at);
            walk.step(&workflow, &marks, event).unwrap();
        }
        walk_all(&workflow, &marks, &walk, 6);
    }
}

// ----- whether the owner is asked before a push -----

fn asks(sim: &Sim) -> Option<bool> {
    crate::workflow::engine::asks_before_push(sim.workflow.definition(), &sim.state)
}

/// After the approval a command runs, and then the pull request opens with no
/// further question, unless the commit moves first.
#[test]
fn an_approval_that_stands_is_the_last_question_before_a_push() {
    let def = || {
        let steps = json!({ "release": free(command("open")), "open": scm("done") });
        with_gate("approve", "release", steps)
    };
    let mut sim = Sim::new(def());
    assert_eq!(asks(&sim), Some(true), "nothing is written yet");
    sim.finish("completed", "c1");
    sim.expect("approve");
    assert_eq!(asks(&sim), Some(true), "it is asking");
    sim.answer("approve");
    sim.expect("release");
    assert_eq!(asks(&sim), Some(false));
    sim.send(moved("c2"));
    assert_eq!(asks(&sim), Some(true), "nobody approved c2");
    sim.finish("passed", "c2");
    sim.expect("approve");
    sim.answer("approve");
    assert_eq!(asks(&sim), Some(false));
    sim.finish("passed", "c2");
    sim.expect("open");
    sim.finish("created", "c2");
    assert_eq!(asks(&sim), None, "over");

    // A step that may push what nobody approved.
    let steps = json!({ "open": free(scm("done")) });
    assert_eq!(
        asks(&Sim::new(with_gate("open", "done", steps))),
        Some(false)
    );
    let steps = json!({ "release": command("done") });
    let none = Sim::new(with_gate("approve", "release", steps));
    assert_eq!(asks(&none), None, "it has no such step");
}

/// A step that writes ends the approval, and the step after it that needs one
/// asks again, whatever the push itself needs.
#[test]
fn a_step_that_needs_an_approval_asks_for_the_push_after_it() {
    let def = || {
        let steps = json!({
            "rework": writer("deploy"),
            "deploy": command("open"),
            "open": free(scm("done")),
        });
        let mut def = with_gate("approve", "deploy", steps);
        def["steps"]["approve"]["on"]["request_changes"] = json!("rework");
        def
    };
    let mut sim = Sim::new(def());
    sim.finish("completed", "c1");
    sim.answer("request_changes");
    sim.expect("rework");
    assert_eq!(asks(&sim), Some(true), "deploy has to ask");
    sim.finish("completed", "c2");
    sim.expect("approve");
    sim.answer("approve");
    sim.expect("deploy");
    assert_eq!(asks(&sim), Some(false), "it is at work");
    sim.finish("passed", "c2");
    sim.expect("open");
    assert_eq!(asks(&sim), Some(false));
}
