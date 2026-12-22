use super::*;
use crate::workflow::state::{Position, Problem, Why};

#[test]
fn the_round_limit_leads_to_exhausted() {
    let sim = Sim::at_round_limit();
    assert_eq!(sim.state.rounds["incorporate"], 3);
    let ActionKind::AskOwner { problem, .. } = sim.open().kind else {
        panic!("not a question");
    };
    let why = Why::RoundsExhausted { rounds: 3 };
    let step = "incorporate".into();
    assert_eq!(problem, Some(Problem { step, why }));
}

#[test]
fn one_more_round_is_exactly_one() {
    let mut sim = Sim::at_round_limit();
    for granted in 1..=2 {
        sim.answer("one_more");
        sim.expect("incorporate");
        assert_eq!(sim.state.extra_rounds["incorporate"], granted);
        assert_eq!(sim.state.rounds["incorporate"], 3 + granted);
        let at = format!("d{granted}");
        sim.finish("completed", &at);
        sim.finish("failed", &at);
        sim.expect("ask_rounds");
    }
}

#[test]
fn a_person_choosing_a_round_below_the_limit_raises_nothing() {
    let mut sim = Sim::at_approval();
    sim.answer("request_changes");
    sim.expect("incorporate");
    assert_eq!(sim.state.rounds["incorporate"], 1);
    assert!(sim.state.extra_rounds.is_empty());
}

#[test]
fn a_limit_with_no_exhausted_asks_the_owner_and_retry_grants_one_round() {
    let mut def = plan_to_pr();
    let step = def["steps"]["incorporate"].as_object_mut().unwrap();
    step.remove("exhausted");
    step.insert("max_rounds".into(), json!(1));
    let mut sim = Sim::new(def);
    sim.finish("ready", "c0");
    sim.answer("approve");
    sim.finish("completed", "c1");
    sim.finish("failed", "c1");
    for round in 1..=3 {
        sim.expect("incorporate");
        assert_eq!(sim.state.rounds["incorporate"], round);
        let at = format!("d{round}");
        sim.finish("completed", &at);
        sim.finish("failed", &at);
        assert!(matches!(sim.state.position, Position::AskOwner { .. }));
        sim.answer("retry");
    }
    assert_eq!(sim.state.extra_rounds["incorporate"], 3);
}

#[test]
fn retrying_a_failed_round_does_not_spend_another() {
    let mut sim = Sim::at_review();
    sim.review(&["reviewer"], "blocking", "c1");
    sim.fail();
    sim.fail();
    sim.answer("retry");
    sim.expect("incorporate");
    assert_eq!(sim.state.rounds["incorporate"], 1);
    assert!(sim.state.extra_rounds.is_empty());
}

/// A review with `max_rounds`, whose limit leads to the gate that needs it.
fn limited_review(max_rounds: u32) -> Sim {
    Sim::new(json!({
        "version": 1, "id": "limited", "start": "implement",
        "steps": {
            "implement": { "type": "agents", "use": ["implementer"], "access": "write",
                "stage": "in_flight", "on": { "completed": "review" } },
            "review": { "type": "agents", "use": ["reviewer"], "report": "findings",
                "stage": "in_review", "max_rounds": max_rounds, "exhausted": "approve",
                "on": { "clean": "approve", "blocking": "implement" } },
            "approve": { "type": "gate", "stage": "awaiting_approval",
                "on": { "approve": "done" } },
            "done": { "type": "end", "stage": "done" }
        }
    }))
}

fn started(sim: &Sim, step: &str) -> usize {
    let run = |a: &&Action| a.step == step && matches!(a.kind, ActionKind::RunAgent { .. });
    sim.actions.iter().filter(run).count()
}

/// Review blocks and the work is done again, until the run asks a person.
fn block_until_asked(sim: &mut Sim) {
    while !matches!(sim.state.position, Position::Gate { .. }) {
        let at = format!("c{}", sim.state.visit);
        if sim.state.step() == Some("review") {
            let current = sim.state.commit.clone().unwrap();
            sim.finish("blocking", &current);
        } else {
            sim.finish("completed", &at);
        }
    }
}

#[test]
fn a_gate_does_not_restart_a_required_step_past_its_limit() {
    let mut sim = limited_review(1);
    block_until_asked(&mut sim);
    assert_eq!(
        (started(&sim, "review"), started(&sim, "implement")),
        (1, 2)
    );
    assert_eq!(sim.missing(), ["review"]);

    // A commit from outside does not either.
    sim.send(moved("outside"));
    sim.expect("approve");
    assert_eq!(started(&sim, "review"), 1);
}

#[test]
fn approving_past_the_limit_grants_the_missing_step_exactly_one_round() {
    let mut sim = limited_review(1);
    block_until_asked(&mut sim);
    for granted in 1..=2 {
        sim.answer("approve");
        sim.expect("review");
        assert!(sim.state.current_approval().is_none());
        block_until_asked(&mut sim);
        assert_eq!(started(&sim, "review"), 1 + granted);
        assert_eq!(started(&sim, "implement"), 2 + granted);
        assert_eq!(sim.state.extra_rounds["review"], granted as u32);
        assert_eq!(sim.missing(), ["review"]);
    }
    sim.answer("approve");
    sim.finish("clean", &sim.state.commit.clone().unwrap());
    sim.answer("approve");
    sim.expect("done");
}

#[test]
fn a_round_the_gate_starts_is_counted() {
    let mut sim = limited_review(2);
    sim.finish("completed", "c1");
    sim.finish("clean", "c1");
    sim.send(moved("c2"));
    sim.expect("review");
    assert_eq!(sim.state.rounds["review"], 2);
    assert!(sim.state.extra_rounds.is_empty());
    sim.finish("clean", "c2");
    // Both rounds are used, so the next commit waits for a person.
    sim.send(moved("c3"));
    sim.expect("approve");
    assert_eq!(sim.missing(), ["review"]);
    assert_eq!(started(&sim, "review"), 2);
}

#[test]
fn a_gate_past_one_limit_still_runs_the_other_missing_step() {
    let mut def = plan_to_pr();
    def["steps"]["review"]["max_rounds"] = json!(1);
    def["steps"]["review"]["exhausted"] = json!("approve");
    def["steps"]["approve"]["requires"] = json!(["review", "checks"]);
    let mut sim = Sim::new(def);
    sim.finish("ready", "c0");
    sim.answer("approve");
    sim.finish("completed", "c1");
    sim.finish("passed", "c1");
    sim.review(&["reviewer"], "clean", "c1");
    sim.send(moved("c2"));
    sim.expect("checks");
    sim.finish("passed", "c2");
    sim.expect("approve");
    assert_eq!(sim.missing(), ["review"]);
}
