//! What an approval gate may rest on, and what may follow it.

use std::collections::BTreeMap;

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

/// A step, the gate it comes after, and whether it checks what a step wrote.
type Need = (&'static str, &'static str, bool);

/// One path through a definition, and what the person approved on it.
#[derive(Clone)]
struct Walk {
    state: RunState,
    /// Questions still open: their id, gate, and whether approving counts.
    asked: Vec<(String, String, bool)>,
    approved: BTreeMap<String, Option<String>>,
    /// Gates whose approval a step has written after.
    wrote: BTreeSet<String>,
    open: Vec<Action>,
    trail: Vec<Event>,
}

/// Every event that can come next, with commits numbered by `depth`.
fn next_events(workflow: &Workflow, walk: &Walk, depth: usize) -> Vec<Event> {
    let here = walk.state.commit.clone().unwrap();
    let new = format!("n{depth}");
    let mut events = vec![moved(&new)];
    for action in &walk.open {
        let step = &workflow.definition().steps[&action.step];
        match &action.kind {
            ActionKind::AskOwner { answers, .. } => {
                events.extend(answers.iter().map(|a| answered(&action.id, a)));
            }
            _ => {
                let at = if step.writes() { &new } else { &here };
                events.extend(step.on().keys().map(|o| finished(&action.id, o, at)));
                events.push(failed(&action.id));
            }
        }
    }
    events
}

/// Try every order of `depth` more events, and check each command and scm
/// action in `needs` against what was approved. `checked` collects the steps it saw run.
fn walk_all(
    workflow: &Workflow,
    walk: Walk,
    needs: &[Need],
    depth: usize,
    checked: &mut BTreeSet<String>,
) {
    if depth == 0 || walk.state.is_over() {
        return;
    }
    for event in next_events(workflow, &walk, depth) {
        let t = apply(workflow, &walk.state, &event);
        assert_eq!(t.ignored, None, "{event:?} after {:#?}", walk.trail);
        let mut walk = walk.clone();
        walk.trail.push(event.clone());
        if let Event::Answered { action, answer } = &event
            && answer == "approve"
            && let Some((_, gate, true)) = walk.asked.iter().find(|(id, ..)| id == action)
        {
            walk.approved
                .insert(gate.clone(), walk.state.commit.clone());
            walk.wrote.remove(gate);
        }
        for action in &t.actions {
            if let Some((_, gate, is_check)) = needs.iter().find(|(s, ..)| *s == action.step)
                && matches!(
                    action.kind,
                    ActionKind::RunCommand { .. } | ActionKind::RunScm { .. }
                )
            {
                checked.insert(action.step.clone());
                let approved = walk.approved.get(*gate);
                assert!(
                    approved == Some(&action.commit) || (*is_check && walk.wrote.contains(*gate)),
                    "{} ran on {:?}, but {gate} approved {approved:?}: {:#?}",
                    action.step,
                    action.commit,
                    walk.trail
                );
            }
            if let ActionKind::AskOwner { missing, .. } = &action.kind {
                let counts = missing.is_empty();
                walk.asked
                    .push((action.id.clone(), action.step.clone(), counts));
            }
            if workflow.definition().steps[&action.step].writes() && !is_cancel(action) {
                walk.wrote.extend(walk.approved.keys().cloned());
            }
        }
        walk.open = if t.actions.is_empty() {
            walk.open
        } else {
            t.actions.into_iter().filter(|a| !is_cancel(a)).collect()
        };
        walk.state = t.state;
        walk_all(workflow, walk, needs, depth - 1, checked);
    }
}

/// The rule itself, whatever the order of events: a command or scm step after
/// an approval gate runs only on the commit approved there. The exception is a
/// command that checks what a step wrote since, ahead of a new approval.
#[test]
fn nothing_after_a_gate_runs_on_a_commit_not_approved_there() {
    let cases: [(Value, &[Need]); 5] = [
        (released_after_approval(), &[("release", "approve", false)]),
        (notes_after_approval(), &[("release", "approve", false)]),
        (repair_after_approval(), &[("release", "approve", false)]),
        (
            changelog_between_approvals(),
            &[
                ("recheck", "approve", true),
                ("open_pr", "approve_again", false),
            ],
        ),
        (
            release_between_approvals(),
            &[
                ("release", "approve", false),
                ("announce", "approve_again", false),
                ("open_pr", "approve_again", false),
            ],
        ),
    ];
    for (mut def, needs) in cases {
        // Reach the owner in one failure, to look further in as many events.
        def["defaults"] = json!({ "failed": { "retry": 0 } });
        def["steps"]["approve"]["on"]["request_changes"] = json!("implement");
        let mut sim = Sim::new(def);
        sim.finish("completed", "c1");
        sim.finish("clean", "c1");
        let walk = Walk {
            asked: vec![(sim.open().id, "approve".into(), true)],
            open: vec![sim.open()],
            state: sim.state,
            approved: BTreeMap::new(),
            wrote: BTreeSet::new(),
            trail: Vec::new(),
        };
        let mut checked = BTreeSet::new();
        walk_all(&sim.workflow, walk, needs, 8, &mut checked);
        assert_eq!(checked.len(), needs.len(), "{checked:?}");
    }
}
