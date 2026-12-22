//! What an approval gate may rest on, and what may follow it.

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
