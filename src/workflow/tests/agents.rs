use std::collections::BTreeMap;

use super::*;
use crate::workflow::event::LateAnswer;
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
fn a_command_that_cannot_run_asks_and_is_never_retried() {
    let mut sim = Sim::new(plan_to_pr());
    sim.finish("ready", "c0");
    sim.answer("approve");
    sim.finish("completed", "c1");
    assert!(matches!(sim.open().kind, ActionKind::RunCommand { .. }));
    sim.fail();
    let reason = "timed out".into();
    assert_eq!(assert_asking(&sim), Why::ActionFailed { reason });
    sim.answer("stop");
    let step = Some("checks".into());
    assert_eq!(sim.state.position, Position::Stopped { step });
}

/// Whatever the definition says about failures: that is for agents.
#[test]
fn a_command_or_scm_action_without_a_result_always_goes_to_the_owner() {
    let steps = [
        json!({"type": "command", "run": ["make"], "needs_approval": false, "on": {"passed": "done", "failed": "done"}}),
        json!({"type": "scm", "action": "create_pull_request", "needs_approval": false, "on": {"created": "done"}}),
    ];
    for mut step in steps {
        step["stage"] = json!("in_flight");
        let mut sim = Sim::new(json!({
            "version": 1, "id": "one", "start": "work",
            "defaults": {"failed": {"retry": 5, "then": "done"}},
            "steps": {"work": step, "done": {"type": "end", "stage": "done"}},
        }));
        sim.fail();
        let reason = "timed out".into();
        assert_eq!(assert_asking(&sim), Why::ActionFailed { reason });
        // Only their answer runs it again.
        sim.answer("retry");
        assert!(!matches!(sim.open().kind, ActionKind::AskOwner { .. }));
        sim.expect("work");
        sim.assert_ids_unique();
    }
}

#[test]
fn a_commit_that_fails_asks_the_owner_and_starts_no_agent() {
    let commit_failed = |sim: &Sim| Event::CommitFailed {
        action: sim.open().id,
        reason: "a hook said no".into(),
    };
    let mut sim = Sim::new(plan_to_pr());
    // Nothing of a step that reads is committed.
    let action = sim.open().id;
    sim.refuse(commit_failed(&sim), Ignored::WrongEvent { action });
    sim.finish("ready", "c0");
    sim.answer("approve");
    sim.send(commit_failed(&sim));
    let reason = "a hook said no".into();
    assert_eq!(assert_asking(&sim), Why::CommitFailed { reason });
    assert!(!sim.state.evidence.contains_key("implement"));
    sim.answer("retry");
    sim.expect("implement");
    sim.finish("completed", "c1");
    sim.expect("checks");
    sim.assert_ids_unique();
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

/// A step that writes keeps going when the commit moves, unless the executor
/// says that the chosen agent has no part in it.
#[test]
fn a_chosen_step_that_writes_begins_again_only_on_request() {
    let definition = |step: Value| {
        let mut fix = json!({"type": "agents", "stage": "in_flight", "access": "write",
            "on": {"completed": "done"}});
        for (key, value) in step.as_object().unwrap() {
            fix[key] = value.clone();
        }
        json!({"version": 1, "id": "w", "start": "fix",
            "steps": {"fix": fix, "done": {"type": "end", "stage": "done"}}})
    };
    let again = |to: &str| Event::ChooseAgain {
        commit: commit(to),
        answer: None,
    };
    let choosing = |sim: &Sim| matches!(sim.state.position, Position::Choosing { .. });

    let mut sim = Sim::new(definition(json!({"choose": "lua:router"})));
    sim.choose(&["fixer"]);
    sim.send(Event::CommitChanged {
        commit: commit("own"),
    });
    assert!(!choosing(&sim));
    for n in 0..crate::workflow::engine::MAX_RECHECKS {
        sim.send(again(&format!("c{n}-new")));
        assert!(choosing(&sim));
        assert_eq!(sim.state.commit, commit(&format!("c{n}-new")));
        assert!(matches!(sim.last[0].kind, ActionKind::Cancel { .. }));
        sim.choose(&["fixer"]);
    }
    sim.send(again("last"));
    assert_eq!(assert_asking(&sim), Why::CommitKeptMoving);

    // An answer that brings the news has to be one the step waits for.
    let mut sim = Sim::new(definition(json!({"choose": "lua:router"})));
    sim.choose(&["fixer"]);
    let action = sim.last[0].id.clone();
    let late = |action: &str, outcome: &str| Event::ChooseAgain {
        commit: commit("new"),
        answer: Some(LateAnswer {
            action: action.into(),
            outcome: outcome.into(),
        }),
    };
    for refused in [late("other", "completed"), late(&action, "nonsense")] {
        let next = crate::workflow::engine::apply(&sim.workflow, &sim.state, &refused);
        assert!(next.ignored.is_some(), "{refused:?}");
    }
    sim.send(late(&action, "completed"));
    assert!(choosing(&sim));

    // No plugin chose here, so it is an ordinary commit of the step's own.
    let mut sim = Sim::new(definition(json!({"use": ["fixer"]})));
    sim.send(again("c1"));
    assert_eq!(
        (sim.last.len(), sim.state.commit.clone()),
        (0, commit("c1"))
    );
    assert!(matches!(sim.state.position, Position::Working { .. }));
}
