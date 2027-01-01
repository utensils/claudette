use super::*;
use crate::workflow::DefinitionError as E;
use crate::workflow::format::Definition;
use crate::workflow::state::Position;

pub(super) fn errors(definition: Value) -> Vec<E> {
    match Workflow::from_value(definition) {
        Ok(_) => Vec::new(),
        Err(errors) => errors,
    }
}

/// The errors in `plan-to-pr` after `change` to its steps.
fn changed(change: impl FnOnce(&mut Value)) -> Vec<E> {
    let mut def = plan_to_pr();
    change(&mut def["steps"]);
    errors(def)
}

fn remove(step: &mut Value, field: &str) {
    step.as_object_mut().unwrap().remove(field).unwrap();
}

#[test]
fn the_example_is_valid_and_round_trips() {
    let workflow = Workflow::parse(PLAN_TO_PR).unwrap();
    let stored = serde_json::to_string(&workflow).unwrap();
    assert_eq!(serde_json::from_str::<Workflow>(&stored).unwrap(), workflow);
}

#[test]
fn unknown_versions() {
    for (version, found) in [(json!(2), "2"), (json!(0), "0"), (json!("1"), "\"1\"")] {
        let mut def = plan_to_pr();
        def["version"] = version;
        // A newer format's other fields are not judged by this one's rules.
        def["steps"]["plan"]["type"] = json!("teleport");
        assert_eq!(
            errors(def),
            [E::UnknownVersion {
                found: found.into()
            }]
        );
    }
    let mut def = plan_to_pr();
    remove(&mut def, "version");
    assert_eq!(
        errors(def),
        [E::UnknownVersion {
            found: "none".into()
        }]
    );

    let mut built: Definition = serde_json::from_value(plan_to_pr()).unwrap();
    built.version = 2;
    let found = "2".into();
    assert_eq!(Workflow::new(built), Err(vec![E::UnknownVersion { found }]));
}

#[test]
fn an_unknown_step_type_is_an_error_everywhere() {
    let found = "\"teleport\"".to_string();
    let error = E::UnknownStepType {
        step: "plan".into(),
        found,
    };
    let mut def = plan_to_pr();
    def["steps"]["plan"]["type"] = json!("teleport");
    assert_eq!(errors(def.clone()), std::slice::from_ref(&error));
    // A stored copy is no way around it, nor are the bare types.
    let load = serde_json::from_value::<Workflow>(def.clone());
    assert!(load.unwrap_err().to_string().contains(&error.to_string()));
    assert!(serde_json::from_value::<Definition>(def).is_err());

    let error = E::UnknownStepType {
        step: "plan".into(),
        found: "none".into(),
    };
    assert_eq!(changed(|s| remove(&mut s["plan"], "type")), [error]);
}

#[test]
fn a_missing_start() {
    let mut def = plan_to_pr();
    def["start"] = json!("begin");
    assert_eq!(
        errors(def.clone()),
        [E::MissingStart {
            start: "begin".into()
        }]
    );
    remove(&mut def, "start");
    assert_eq!(errors(def), [E::MissingStart { start: "".into() }]);
}

#[test]
fn unknown_targets() {
    let unknown = |step: &str, outcome: &str| {
        [E::UnknownTarget {
            step: step.into(),
            outcome: outcome.into(),
            target: "nowhere".into(),
        }]
    };
    let nowhere = json!("nowhere");
    let on = changed(|s| s["checks"]["on"]["passed"] = nowhere.clone());
    assert_eq!(on, unknown("checks", "passed"));
    let exhausted = changed(|s| s["incorporate"]["exhausted"] = nowhere.clone());
    assert_eq!(exhausted, unknown("incorporate", "exhausted"));
    let mut def = plan_to_pr();
    def["defaults"]["failed"]["then"] = nowhere;
    assert_eq!(errors(def), unknown("defaults", "failed"));
}

#[test]
fn an_automatic_loop_needs_a_limit() {
    let unlimited = |steps: &[&str]| {
        [E::UnlimitedLoop {
            steps: steps.iter().map(|s| s.to_string()).collect(),
        }]
    };
    let no_limit = changed(|s| {
        remove(&mut s["incorporate"], "max_rounds");
        remove(&mut s["incorporate"], "exhausted");
    });
    assert_eq!(no_limit, unlimited(&["checks", "incorporate", "review"]));

    let own = changed(|s| s["checks"]["on"]["failed"] = json!("checks"));
    assert_eq!(own, unlimited(&["checks"]));

    // The limit runs out, and its `exhausted` goes round again.
    let around = changed(|s| s["incorporate"]["exhausted"] = json!("checks"));
    assert_eq!(around, unlimited(&["checks", "incorporate", "review"]));

    // Failing is automatic too.
    let mut def = plan_to_pr();
    def["defaults"]["failed"]["then"] = json!("plan");
    assert_eq!(errors(def), unlimited(&["plan"]));
}

#[test]
fn a_loop_through_a_gate_needs_no_limit() {
    assert_eq!(
        changed(|s| s["checks"]["on"]["failed"] = json!("approve_plan")),
        []
    );
}

#[test]
fn every_step_must_reach_an_end() {
    let stuck = |step: &str| E::NoWayToEnd { step: step.into() };
    assert_eq!(
        changed(|s| s["open_pr"]["on"] = json!({})),
        [stuck("open_pr")]
    );
    // Asking the owner is not an end.
    let asks = changed(|s| s["open_pr"]["on"]["created"] = json!("ask_owner"));
    assert_eq!(asks, [stuck("open_pr")]);
    // Two gates that only lead to each other.
    let pair = changed(|s| {
        s["a"] = json!({ "type": "gate", "stage": "in_flight", "on": { "go": "b" } });
        s["b"] = json!({ "type": "gate", "stage": "in_flight", "on": { "go": "a" } });
    });
    assert_eq!(pair, [stuck("a"), stuck("b")]);
}

#[test]
fn a_limit_is_a_way_to_end_only_when_the_run_can_reach_it() {
    let stuck = |steps: &[&str]| -> Vec<E> {
        let stuck = |step: &&str| E::NoWayToEnd {
            step: step.to_string(),
        };
        steps.iter().map(stuck).collect()
    };
    let limited = |on: Value| {
        one_step(json!({
            "use": ["a"], "max_rounds": 1, "exhausted": "done", "on": on
        }))
    };
    let gate = |to: &str| json!({ "type": "gate", "stage": "in_flight", "on": { "go": to } });

    // Entered once.
    assert_eq!(errors(limited(json!({}))), stuck(&["work"]));

    // Entered again only by a person, who raises the limit each time.
    let mut def = limited(json!({ "answered": "again" }));
    def["steps"]["again"] = gate("work");
    assert_eq!(errors(def.clone()), stuck(&["again", "work"]));

    // The person's choice leads to a step that enters it: the limit holds.
    def["steps"]["again"] = gate("before");
    def["steps"]["before"] = json!({
        "type": "agents", "use": ["b"], "stage": "in_flight", "on": { "answered": "work" }
    });
    assert_eq!(errors(def.clone()), []);
    let mut sim = Sim::new(def);
    sim.finish("answered", "c0");
    sim.answer("go");
    sim.finish("answered", "c0");
    sim.expect("done");

    // Entered again with nobody asked.
    let mut sim = Sim::new(limited(json!({ "answered": "work" })));
    sim.finish("answered", "c0");
    sim.expect("done");
}

#[test]
fn a_step_that_writes_has_one_agent() {
    let agents = vec!["one".to_string(), "two".to_string()];
    let step = "implement".into();
    let several = changed(|s| s["implement"]["use"] = json!(agents));
    assert_eq!(several, [E::WriteStepWithSeveralAgents { step, agents }]);
    assert_eq!(changed(|s| s["plan"]["use"] = json!(["one", "two"])), []);
}

#[test]
fn agents_steps() {
    let step = || "review".to_string();
    let on_review = |field: &str, value: Value| changed(|s| s["review"][field] = value);
    assert_eq!(
        on_review("use", json!(["r"])),
        [E::UseAndChoose { step: step() }]
    );
    for choose in ["review-router", "lua:"] {
        let bad = E::BadChoose {
            step: step(),
            choose: choose.into(),
        };
        assert_eq!(on_review("choose", json!(choose)), [bad]);
    }
    let session = "checks".to_string();
    let unknown = E::UnknownSession {
        step: step(),
        session,
    };
    assert_eq!(on_review("session", json!("checks")), [unknown]);
    let unlimited = E::ExhaustedWithoutLimit { step: step() };
    assert_eq!(on_review("exhausted", json!("stopped")), [unlimited]);

    let none = E::NoAgents { step: step() };
    assert_eq!(changed(|s| remove(&mut s["review"], "choose")), [none]);
    let twice = changed(|s| s["plan"]["use"] = json!(["a", "a"]));
    assert_eq!(
        twice,
        [E::DuplicateAgent {
            step: "plan".into(),
            agent: "a".into()
        }]
    );
    // Handles are the same in any case.
    let twice = changed(|s| s["plan"]["use"] = json!(["critic", "Critic"]));
    assert_eq!(
        twice,
        [E::DuplicateAgent {
            step: "plan".into(),
            agent: "Critic".into()
        }]
    );
    let combine = changed(|s| s["plan"]["combine"] = json!("findings"));
    assert_eq!(
        combine,
        [E::CombineWithoutFindings {
            step: "plan".into()
        }]
    );
}

#[test]
fn an_outcome_the_step_cannot_have() {
    let typo = changed(|s| s["review"]["on"]["cleen"] = json!("approve"));
    let outcome = "cleen".into();
    assert_eq!(
        typo,
        [E::UnknownOutcome {
            step: "review".into(),
            outcome
        }]
    );
}

#[test]
fn limits_have_a_range() {
    let out = |step: &str, field: &str, value, min| {
        [E::LimitOutOfRange {
            step: step.into(),
            field: field.into(),
            value,
            min,
            max: 10,
        }]
    };
    for value in [0, 11] {
        let rounds = changed(|s| s["incorporate"]["max_rounds"] = json!(value));
        assert_eq!(rounds, out("incorporate", "max_rounds", value, 1));
    }
    let mut def = plan_to_pr();
    def["defaults"]["failed"]["retry"] = json!(11);
    assert_eq!(errors(def), out("defaults", "retry", 11, 0));
}

#[test]
fn a_gate_that_approves_a_commit_says_what_it_rests_on() {
    let step = || "approve".to_string();
    let requires = |value: Value| changed(|s| s["approve"]["requires"] = value);
    assert_eq!(requires(json!([])), [E::EmptyRequires { step: step() }]);
    let unknown = E::UnknownRequirement {
        step: step(),
        requires: "plan".into(),
    };
    assert_eq!(requires(json!(["plan"])), [unknown]);
    let renamed = changed(|s| {
        s["approve"]["on"] = json!({ "ship": "open_pr", "request_changes": "incorporate" });
    });
    assert_eq!(renamed, [E::NoApproveOutcome { step: step() }]);
}

#[test]
fn steps_with_nothing_to_run_and_the_reserved_name() {
    let nothing = |step: &str| [E::NothingToRun { step: step.into() }];
    assert_eq!(
        changed(|s| s["checks"]["run"] = json!([])),
        nothing("checks")
    );
    assert_eq!(
        changed(|s| s["open_pr"]["action"] = json!(" ")),
        nothing("open_pr")
    );
    let reserved = changed(|s| s["ask_owner"] = json!({ "type": "end", "stage": "done" }));
    assert_eq!(
        reserved,
        [E::ReservedName {
            step: "ask_owner".into()
        }]
    );
}

#[test]
fn a_step_needs_approval_unless_it_says_not() {
    let workflow = Workflow::from_value(plan_to_pr()).unwrap();
    let needs = |step: &str| workflow.definition().steps[step].needs_approval();
    assert!(needs("open_pr"));
    assert!(!needs("checks"));
    let left_out = changed(|s| remove(&mut s["checks"], "needs_approval"));
    let refused = E::NeedsApprovalBeforeGate {
        step: "checks".into(),
    };
    assert_eq!(left_out, [refused]);
    let message = left_out[0].to_string();
    assert!(message.contains("`checks`") && message.contains("`needs_approval`"));

    // Only true and false, and only on a command or scm step.
    let malformed = |errors: Vec<E>| matches!(&errors[..], [E::Malformed { .. }]);
    for value in [json!("false"), json!(0), json!(null)] {
        for step in ["checks", "open_pr"] {
            let errors = changed(|s| s[step]["needs_approval"] = value.clone());
            assert!(malformed(errors), "{step} {value}");
        }
    }
    for step in ["implement", "approve", "done"] {
        assert!(malformed(changed(
            |s| s[step]["needs_approval"] = json!(false)
        )));
    }
}

#[test]
fn a_misspelt_field_is_an_error() {
    let malformed = |errors: Vec<E>| matches!(&errors[..], [E::Malformed { .. }]);
    assert!(malformed(changed(
        |s| s["implement"]["acess"] = json!("read")
    )));
    assert!(malformed(changed(
        |s| s["done"]["on"] = json!({ "x": "plan" })
    )));
    assert!(malformed(changed(
        |s| s["plan"]["stage"] = json!("planning")
    )));
    assert!(malformed(errors(json!([]))));
    assert!(malformed(Workflow::parse("{").unwrap_err()));
}

#[test]
fn defaults_retry_once_then_ask_the_owner() {
    let mut def = plan_to_pr();
    remove(&mut def, "defaults");
    let workflow = Workflow::from_value(def).unwrap();
    let failed = &workflow.definition().defaults.failed;
    assert_eq!((failed.retry, failed.then.as_str()), (1, "ask_owner"));
}

/// The review's only way on is the gate, whose `approve` asks for the review
/// again. `merge` follows `request_changes`, after `fix`.
fn merge_only_after_a_fix() -> Value {
    json!({
        "version": 1, "id": "w", "start": "implement",
        "steps": {
            "implement": { "type": "agents", "use": ["a"], "access": "write",
                "stage": "in_flight", "on": { "completed": "review" } },
            "review": { "type": "agents", "use": ["b"], "report": "findings",
                "stage": "in_review", "on": { "clean": "approve", "blocking": "approve" } },
            "approve": { "type": "gate", "stage": "awaiting_approval",
                "on": { "approve": "review", "request_changes": "fix" } },
            "fix": { "type": "agents", "use": ["a"], "access": "write",
                "stage": "in_flight", "on": { "completed": "merge" } },
            "merge": { "type": "scm", "action": "merge", "stage": "awaiting_approval",
                "on": { "merged": "done" } },
            "done": { "type": "end", "stage": "done" }
        }
    })
}

#[test]
fn a_workflow_that_can_never_finish() {
    assert_eq!(errors(merge_only_after_a_fix()), [E::NeverFinishes]);

    // One way to finish is enough, whichever it is.
    let mut answer = merge_only_after_a_fix();
    answer["steps"]["approve"]["on"]["merge"] = json!("merge");
    let mut free = merge_only_after_a_fix();
    free["steps"]["merge"]["needs_approval"] = json!(false);
    let mut stop = merge_only_after_a_fix();
    stop["steps"]["approve"]["on"]["stop"] = json!("done");
    let mut failing = merge_only_after_a_fix();
    failing["defaults"] = json!({ "failed": { "then": "done" } });
    let mut second_gate = merge_only_after_a_fix();
    second_gate["steps"]["fix"]["on"]["blocked"] = json!("check");
    second_gate["steps"]["check"] = json!({ "type": "command", "run": ["make"], "stage": "in_flight",
        "needs_approval": false, "on": { "passed": "confirm" } });
    second_gate["steps"]["confirm"] = json!({ "type": "gate", "stage": "awaiting_approval",
        "requires": ["check"], "on": { "approve": "merge" } });
    let rescued = failures_use_up_a_limit();
    for def in [answer, free, stop, failing, second_gate, rescued] {
        assert_eq!(errors(def.clone()), [], "{def:#}");
    }
}

/// Only failures lead to `rescue`, and only its limit leads to `done`.
fn failures_use_up_a_limit() -> Value {
    let mut def = merge_only_after_a_fix();
    def["defaults"] = json!({ "failed": { "retry": 0, "then": "rescue" } });
    def["steps"]["rescue"] = json!({ "type": "agents", "use": ["a"], "access": "write",
        "stage": "in_flight", "max_rounds": 1, "exhausted": "done",
        "on": { "completed": "review" } });
    def
}

#[test]
fn the_engine_finishes_once_failures_use_up_a_limit() {
    let mut sim = Sim::new(failures_use_up_a_limit());
    sim.fail();
    sim.expect("rescue");
    sim.finish("completed", "c1");
    sim.expect("review");
    sim.fail();
    assert_eq!(
        sim.state.position,
        Position::Ended {
            step: "done".into()
        }
    );
}

/// The run the check refuses, driven past it: it only goes round.
#[test]
fn the_engine_goes_round_in_a_workflow_that_can_never_finish() {
    let mut def = merge_only_after_a_fix();
    def["steps"]["approve"]["on"]["merge"] = json!("merge");
    let mut sim = Sim::new(def);
    sim.finish("completed", "c1");
    for at in ["c2", "c3", "c4"] {
        sim.finish("clean", &sim.state.commit.clone().unwrap());
        sim.answer("request_changes");
        sim.finish("completed", at);
        // Not `merge`: nobody answered for what the fix wrote.
        sim.expect("review");
    }
}
