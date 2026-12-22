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
