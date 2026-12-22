//! Random small definitions, and random orders of events through them, judged
//! by `oracle`. The seed is fixed, so every run tries the same ones.

use super::oracle::{Marks, Walk};
use super::*;

/// xorshift64*: small, and the same everywhere.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.below(from.len())]
    }
}

/// A start, one or two gates about a commit, a step that writes, one that
/// reads, two commands, an scm step and an end, with every target
/// random, and which commands and scm steps need approval.
fn definition(random: &mut Random) -> Value {
    let two_gates = random.below(3) > 0;
    let mut names = vec!["gate1", "write", "read", "cmd1", "cmd2", "scm", "end"];
    if two_gates {
        names.push("gate2");
    }
    let to = |random: &mut Random| match random.below(20) {
        0 => json!("ask_owner"),
        _ => json!(random.pick(&names)),
    };
    let mut steps = json!({
        "start": { "type": "agents", "use": ["a"], "access": *random.pick(&["read", "write"]),
            "report": "worker", "stage": "in_flight", "on": { "completed": to(random) } },
        "write": { "type": "agents", "use": ["a"], "access": "write", "stage": "in_flight",
            "max_rounds": 2, "on": { "completed": to(random) } },
        "read": { "type": "agents", "use": ["a"], "stage": "in_flight",
            "on": { "answered": to(random) } },
        "scm": { "type": "scm", "action": "push", "stage": "in_flight",
            "on": { "passed": to(random), "conflict": to(random) } },
        "end": { "type": "end", "stage": "done" }
    });
    for name in ["cmd1", "cmd2"] {
        steps[name] = json!({ "type": "command", "run": ["make"], "stage": "in_flight",
            "on": { "passed": to(random), "failed": to(random) } });
    }
    for name in ["gate1", "gate2"]
        .into_iter()
        .take(1 + usize::from(two_gates))
    {
        steps[name] = json!({ "type": "gate", "stage": "awaiting_approval",
            "on": { "approve": to(random), "reject": to(random) } });
        match random.below(4) {
            0 => steps[name]["requires"] = json!(["cmd1"]),
            1 => steps[name]["requires"] = json!(["cmd2"]),
            _ => {}
        }
    }
    for name in ["cmd1", "cmd2", "scm"] {
        if random.below(2) == 0 {
            steps[name]["needs_approval"] = json!(false);
        }
    }
    if random.below(3) > 0 {
        // A step after a gate and on a way back to it, which random targets
        // seldom give. One that needs no approval is on a way around it, too.
        let step = *random.pick(&["cmd1", "cmd2", "scm"]);
        let free = steps[step]["needs_approval"] == false;
        let first = if free { step } else { "gate1" };
        if random.below(2) == 0 {
            steps["start"]["on"]["completed"] = json!(first);
        } else {
            steps["start"]["on"]["completed"] = json!("read");
            steps["read"]["on"]["answered"] = json!(first);
        }
        steps["gate1"]["on"]["approve"] = json!(step);
        let back = if step == "scm" { "conflict" } else { "failed" };
        steps[step]["on"][back] = json!(*random.pick(&["gate1", "write", "read"]));
    }
    let then = if random.below(4) == 0 {
        to(random)
    } else {
        json!("ask_owner")
    };
    json!({
        "version": 1, "id": "generated", "start": "start",
        "defaults": { "failed": { "retry": random.below(2), "then": then } },
        "steps": steps
    })
}

/// How many valid definitions to try, the walks through each, and the events
/// in a walk. About three seconds in a debug build.
const DEFINITIONS: usize = 400;
const WALKS: usize = 10;
const EVENTS: usize = 14;

fn describe(def: &Value, walk: &Walk) -> String {
    format!("{def:#}\nafter {:#?}", walk.trail)
}

/// Give results, in any order, until the run waits for a person or is over.
fn settle(
    random: &mut Random,
    workflow: &Workflow,
    marks: &Marks,
    walk: &mut Walk,
) -> Result<(), String> {
    for _ in 0..60 {
        let asks = |a: &Action| matches!(a.kind, ActionKind::AskOwner { .. });
        if walk.state.is_over() || walk.open.iter().all(asks) {
            return Ok(());
        }
        let action = random.pick(&walk.open).clone();
        let step = &workflow.definition().steps[&action.step];
        let outcomes: Vec<&str> = step.on().keys().map(String::as_str).collect();
        let event = match random.below(4) {
            0 => failed(&action.id),
            _ => finished(
                &action.id,
                outcomes[random.below(outcomes.len())],
                "settled",
            ),
        };
        walk.step(workflow, marks, event)?;
    }
    Err("never waits for a person".into())
}

#[test]
fn no_generated_workflow_gets_around_a_gate() {
    let mut random = Random(0x5EED);
    let (mut valid, mut judged) = (0, 0);
    while valid < DEFINITIONS {
        let def = definition(&mut random);
        let Ok(workflow) = Workflow::from_value(def.clone()) else {
            continue;
        };
        valid += 1;
        let marks = Marks::new(&def);
        for _ in 0..WALKS {
            let mut walk = Walk::start(&workflow, &marks).unwrap();
            for n in 0..EVENTS {
                if walk.state.is_over() {
                    break;
                }
                let mut events = walk.next_events(&workflow, n);
                if random.below(3) > 0 {
                    // Mostly get on with it, or few walks get past a gate.
                    let goes_on = |e: &Event| match e {
                        Event::Finished { commit, .. } => commit.is_some(),
                        event => matches!(event, Event::Answered { .. }),
                    };
                    events.retain(goes_on);
                }
                let event = random.pick(&events).clone();
                if let Err(why) = walk.step(&workflow, &marks, event) {
                    panic!("{why}: {}", describe(&def, &walk));
                }
            }
            if let Err(why) = settle(&mut random, &workflow, &marks, &mut walk) {
                panic!("{why}: {}", describe(&def, &walk));
            }
            judged += walk.judged;
        }
    }
    // Enough steps that need approval started for this to mean something.
    assert!(judged > 1_500, "{judged}");
}
