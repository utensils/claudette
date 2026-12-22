use std::collections::BTreeMap;

use super::*;
use crate::workflow::state::{Position, Why};

const PANEL: [&str; 3] = ["reviewer", "security-reviewer", "codex-reviewer"];

fn at_panel() -> (Sim, Vec<String>) {
    let mut sim = Sim::at_review();
    sim.choose(&PANEL);
    let ids = sim.last.iter().map(|a| a.id.clone()).collect();
    (sim, ids)
}

#[track_caller]
fn assert_asking(sim: &Sim) -> Why {
    let Position::AskOwner { step, .. } = &sim.state.position else {
        panic!("not asking the owner: {:?}", sim.state.position);
    };
    let problem = sim.state.problem.clone().unwrap();
    assert_eq!(&problem.step, step);
    problem.why
}

#[test]
fn a_step_waits_for_every_agent_on_the_same_commit() {
    let (mut sim, ids) = at_panel();
    assert_eq!(ids.len(), 3);
    assert!(sim.last.iter().all(|a| a.commit == commit("c1")));
    // One blocking answer does not end it early.
    sim.send(finished(&ids[2], "blocking", "c1"));
    assert_eq!(sim.last, []);
    sim.send(finished(&ids[0], "clean", "c1"));
    assert_eq!(sim.last, []);
    sim.expect("review");
    sim.send(finished(&ids[1], "clean", "c1"));
    sim.expect("incorporate");
}

#[test]
fn the_worst_answer_wins_in_any_order() {
    for blocking in PANEL {
        let (mut sim, ids) = at_panel();
        for (agent, id) in PANEL.iter().zip(&ids) {
            let outcome = if *agent == blocking {
                "blocking"
            } else {
                "clean"
            };
            sim.send(finished(id, outcome, "c1"));
        }
        let evidence = &sim.state.evidence["review"];
        assert_eq!(evidence.outcome, "blocking");
        assert_eq!(evidence.agents[blocking], "blocking");
        sim.expect("incorporate");
    }
}

#[test]
fn a_failed_agent_is_retried_once_then_the_owner_is_asked() {
    let (mut sim, ids) = at_panel();
    sim.send(failed(&ids[1]));
    let retry = sim.open();
    assert_ne!(retry.id, ids[1]);
    assert!(
        matches!(&retry.kind, ActionKind::RunAgent { agent, .. } if agent == "security-reviewer")
    );
    sim.send(failed(&retry.id));
    // Out of retries, but the others are still working.
    assert_eq!(sim.last, []);
    sim.expect("review");
    sim.send(finished(&ids[0], "clean", "c1"));
    sim.send(finished(&ids[2], "clean", "c1"));

    let agents = BTreeMap::from([("security-reviewer".into(), "timed out".into())]);
    assert_eq!(assert_asking(&sim), Why::AgentsFailed { agents });
    assert!(!sim.state.evidence.contains_key("review"), "never clean");

    // The owner may only run it again or stop.
    let ask = sim.open();
    for answer in ["clean", "approve"] {
        let why = Ignored::UnknownOutcome {
            action: ask.id.clone(),
            outcome: answer.into(),
        };
        sim.refuse(answered(&ask.id, answer), why);
    }
    sim.answer("retry");
    sim.expect("review");
    sim.review(&PANEL, "clean", "c1");
    sim.expect("approve");
    sim.assert_ids_unique();
}

#[test]
fn a_retried_agent_that_answers_counts() {
    let (mut sim, ids) = at_panel();
    sim.send(finished(&ids[0], "clean", "c1"));
    sim.send(finished(&ids[2], "clean", "c1"));
    sim.send(failed(&ids[1]));
    sim.finish("clean", "c1");
    sim.expect("approve");
}

#[test]
fn a_command_that_cannot_run_is_retried_then_asks() {
    let mut sim = Sim::new(plan_to_pr());
    sim.finish("ready", "c0");
    sim.answer("approve");
    sim.finish("completed", "c1");
    sim.fail();
    assert!(matches!(sim.open().kind, ActionKind::RunCommand { .. }));
    sim.fail();
    let reason = "timed out".into();
    assert_eq!(assert_asking(&sim), Why::ActionFailed { reason });
    sim.answer("stop");
    let step = Some("checks".into());
    assert_eq!(sim.state.position, Position::Stopped { step });
}

#[test]
fn an_outcome_with_no_target_asks_the_owner() {
    let mut sim = Sim::new(plan_to_pr());
    sim.finish("ready", "c0");
    sim.answer("approve");
    sim.finish("needs_decision", "c1");
    let outcome = "needs_decision".into();
    assert_eq!(assert_asking(&sim), Why::UnhandledOutcome { outcome });
}

#[test]
fn an_outcome_may_lead_to_the_owner() {
    let mut def = plan_to_pr();
    def["steps"]["implement"]["on"]["blocked"] = json!("ask_owner");
    let mut sim = Sim::new(def);
    sim.finish("ready", "c0");
    sim.answer("approve");
    sim.finish("blocked", "c1");
    let outcome = "blocked".into();
    assert_eq!(assert_asking(&sim), Why::Asked { outcome });
    sim.answer("retry");
    sim.expect("implement");
}

#[test]
fn failures_follow_the_definitions_policy() {
    let mut def = plan_to_pr();
    def["defaults"] = json!({ "failed": { "retry": 0, "then": "stopped" } });
    let mut sim = Sim::new(def);
    sim.fail();
    sim.expect("stopped");
    assert!(sim.state.is_over());
}

#[test]
fn a_bad_choice_of_agents_asks_the_owner() {
    for bad in [&[][..], &[" "], &["reviewer", "reviewer"]] {
        let mut sim = Sim::at_review();
        sim.choose(bad);
        assert!(matches!(assert_asking(&sim), Why::ChoiceFailed { .. }));
        assert!(!sim.state.evidence.contains_key("review"));
    }
    let mut sim = Sim::at_review();
    sim.fail();
    assert!(matches!(assert_asking(&sim), Why::ChoiceFailed { .. }));
}

#[test]
fn a_plugin_cannot_choose_several_agents_that_write() {
    let step = json!({ "choose": "lua:pick", "access": "write", "on": { "completed": "done" } });
    let mut sim = Sim::new(one_step(step.clone()));
    sim.choose(&["one", "two"]);
    assert!(matches!(assert_asking(&sim), Why::ChoiceFailed { .. }));

    let mut sim = Sim::new(one_step(step));
    sim.choose(&["one"]);
    sim.finish("completed", "c1");
    sim.expect("done");
}
