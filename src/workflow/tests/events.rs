use super::*;
use crate::workflow::state::Position;

#[test]
fn an_event_before_the_start_is_ignored() {
    let mut sim = Sim::new(plan_to_pr());
    let id = sim.open().id;
    sim.state = RunState::new(commit("c0"));
    sim.refuse(finished(&id, "ready", "c0"), Ignored::NotStarted);
    sim.refuse(moved("c1"), Ignored::NotStarted);
}

#[test]
fn a_run_starts_once() {
    let sim = Sim::new(plan_to_pr());
    sim.refuse(Event::Start, Ignored::AlreadyStarted);
}

#[test]
fn a_result_counts_once() {
    let mut sim = Sim::at_review();
    sim.choose(&["one", "two"]);
    let ids: Vec<String> = sim.last.iter().map(|a| a.id.clone()).collect();
    let first = finished(&ids[0], "clean", "c1");
    sim.send(first.clone());
    // While the step still waits, and after it moved on.
    let duplicate = Ignored::Duplicate {
        action: ids[0].clone(),
    };
    sim.refuse(first.clone(), duplicate.clone());
    sim.refuse(finished(&ids[0], "blocking", "c1"), duplicate.clone());
    sim.refuse(failed(&ids[0]), duplicate);
    let last = finished(&ids[1], "clean", "c1");
    sim.send(last.clone());
    sim.expect("approve");
    for (event, id) in [(first, &ids[0]), (last, &ids[1])] {
        sim.refuse(event, Ignored::Late { action: id.clone() });
    }
}

#[test]
fn an_answer_counts_once_and_for_its_own_gate() {
    let mut sim = Sim::new(plan_to_pr());
    sim.finish("ready", "c0");
    let plan_gate = sim.open().id;
    sim.answer("approve");
    let twice = Ignored::Late {
        action: plan_gate.clone(),
    };
    sim.refuse(answered(&plan_gate, "approve"), twice.clone());

    // Both gates have an `approve`; a late click on one is not the other's.
    sim.finish("completed", "c1");
    sim.finish("passed", "c1");
    sim.review(&["reviewer"], "clean", "c1");
    sim.expect("approve");
    sim.refuse(answered(&plan_gate, "approve"), twice);
}

#[test]
fn an_attempt_that_was_replaced_is_late() {
    let mut sim = Sim::new(plan_to_pr());
    let first = sim.open().id;
    sim.fail();
    let late = Ignored::Late {
        action: first.clone(),
    };
    sim.refuse(failed(&first), late.clone());
    sim.refuse(finished(&first, "ready", "c0"), late);
    sim.finish("ready", "c0");
}

#[test]
fn unknown_events_are_ignored() {
    let sim = Sim::new(plan_to_pr());
    let id = sim.open().id;
    let action = "9/nowhere/run/1".to_string();
    sim.refuse(
        finished(&action, "ready", "c0"),
        Ignored::UnknownAction { action },
    );
    let why = Ignored::UnknownOutcome {
        action: id.clone(),
        outcome: "perfect".into(),
    };
    sim.refuse(finished(&id, "perfect", "c0"), why);
    let wrong = Ignored::WrongEvent { action: id.clone() };
    sim.refuse(answered(&id, "ready"), wrong.clone());
    sim.refuse(chosen(&id, &["planner"]), wrong);

    let newer = r#"{"type":"teleported","action":"1/plan/planner/1","to":"done"}"#;
    let event: Event = serde_json::from_str(newer).unwrap();
    assert_eq!(event, Event::Unknown);
    sim.refuse(event, Ignored::UnknownEvent);
}

#[test]
fn the_same_commit_again_changes_nothing() {
    Sim::at_approval().refuse(moved("c1"), Ignored::SameCommit);
}

#[test]
fn stop_cancels_everything_still_running_and_ends_the_run() {
    let mut sim = Sim::at_review();
    sim.choose(&["one", "two"]);
    let ids: Vec<String> = sim.last.iter().map(|a| a.id.clone()).collect();
    sim.send(finished(&ids[0], "clean", "c1"));
    sim.send(Event::Stop);
    assert_eq!(sim.cancelled(), [ids[1].clone()]);
    let step = Some("review".into());
    assert_eq!(sim.state.position, Position::Stopped { step });
    for event in [
        Event::Stop,
        Event::Start,
        moved("c2"),
        finished(&ids[1], "clean", "c1"),
    ] {
        sim.refuse(event, Ignored::RunOver);
    }
}

#[test]
fn a_state_from_another_definition_is_refused_not_skipped() {
    let mut sim = Sim::new(plan_to_pr());
    let Position::Working { step, .. } = &mut sim.state.position else {
        panic!("not working");
    };
    *step = "elsewhere".into();
    let id = sim.open().id;
    let step = "elsewhere".into();
    sim.refuse(finished(&id, "ready", "c0"), Ignored::NoSuchStep { step });
}
