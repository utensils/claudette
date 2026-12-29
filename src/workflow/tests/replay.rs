use super::*;

fn round_trip<T>(value: &T) -> T
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let back: T = serde_json::from_str(&serde_json::to_string(value).unwrap()).unwrap();
    assert_eq!(&back, value);
    back
}

/// A run that meets every kind of event, action and position.
pub(super) fn eventful() -> Sim {
    let mut sim = Sim::at_review();
    sim.choose(&["one", "two"]);
    let ids: Vec<String> = sim.last.iter().map(|a| a.id.clone()).collect();
    sim.send(failed(&ids[0]));
    sim.send(failed(&sim.open().id));
    sim.send(finished(&ids[1], "clean", "c1"));
    sim.answer("retry");
    sim.send(moved("c2"));
    sim.review(&["one"], "clean", "c2");
    sim.expect("checks");
    sim.finish("passed", "c2");
    sim.expect("review");
    sim.review(&["one", "two"], "clean", "c2");
    sim.expect("approve");
    sim.answer("approve");
    sim.expect("open_pr");
    sim.send(Event::Stop);
    sim
}

/// What #1385 does: save after every event, and load before the next.
#[test]
fn storing_and_loading_between_events_changes_nothing() {
    let sim = eventful();
    let mut workflow = sim.workflow.clone();
    let mut state = RunState::new(commit("c0"));
    let mut actions = Vec::new();
    for event in &sim.events {
        workflow = round_trip(&workflow);
        state = round_trip(&state);
        let t = apply(&workflow, &state, &round_trip(event));
        assert_eq!(t.ignored, None);
        actions.extend(t.actions.iter().map(round_trip));
        state = t.state;
    }
    assert_eq!(round_trip(&state), sim.state);
    assert_eq!(actions, sim.actions);
    sim.assert_ids_unique();
}

#[test]
fn replaying_events_gives_the_same_state_and_ids() {
    let (a, b) = (eventful(), eventful());
    assert_eq!(a.events, b.events);
    assert_eq!(a.state, b.state);
    assert_eq!(a.actions, b.actions);
}

#[test]
fn stored_shapes_are_pinned() {
    let sim = Sim::new(plan_to_pr());
    assert_eq!(
        serde_json::to_value(sim.open()).unwrap(),
        json!({
            "id": "1/plan/planner/1", "step": "plan", "commit": "c0",
            "type": "run_agent", "agent": "planner", "access": "read",
            "report": "plan", "session": null
        })
    );
    assert_eq!(
        serde_json::to_value(&sim.state).unwrap(),
        json!({
            "position": { "at": "working", "step": "plan", "work": [{
                "agent": "planner", "action": "1/plan/planner/1", "attempt": 1,
                "status": { "status": "running" }
            }] },
            "commit": "c0", "visit": 1, "rounds": {}, "extra_rounds": {},
            "rechecks": 0, "evidence": {}, "decision": null, "problem": null,
            "issued": ["1/plan/planner/1"]
        })
    );
    assert_eq!(
        serde_json::to_value(finished("1/plan/planner/1", "ready", "c0")).unwrap(),
        json!({
            "type": "finished", "action": "1/plan/planner/1",
            "outcome": "ready", "commit": "c0"
        })
    );
    round_trip(&Ignored::Late { action: "x".into() });
}
