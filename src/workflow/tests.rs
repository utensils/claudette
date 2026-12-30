//! Drives runs of `tests/plan_to_pr.json`, the workflow from the design plan,
//! through the engine.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::event::{Action, ActionKind, Event, Ignored};
use super::state::RunState;
use super::{Transition, Workflow, apply};

mod agents;
mod approvals;
mod commits;
mod events;
mod generated;
mod limits;
mod oracle;
mod path;
mod replay;
mod store;
mod text;
mod validation;

const PLAN_TO_PR: &str = include_str!("tests/plan_to_pr.json");

fn plan_to_pr() -> Value {
    serde_json::from_str(PLAN_TO_PR).unwrap()
}

fn commit(sha: &str) -> Option<String> {
    Some(sha.to_string())
}

/// A run, with everything that happened to it.
struct Sim {
    workflow: Workflow,
    state: RunState,
    events: Vec<Event>,
    actions: Vec<Action>,
    /// Actions of the last event.
    last: Vec<Action>,
}

impl Sim {
    fn new(definition: Value) -> Self {
        let mut sim = Self {
            workflow: Workflow::from_value(definition).unwrap(),
            state: RunState::new(commit("c0")),
            events: Vec::new(),
            actions: Vec::new(),
            last: Vec::new(),
        };
        sim.send(Event::Start);
        sim
    }

    /// `plan-to-pr`, just past its first checks on commit `c1`.
    fn at_review() -> Self {
        let mut sim = Self::new(plan_to_pr());
        sim.finish("ready", "c0");
        sim.answer("approve");
        sim.finish("completed", "c1");
        sim.finish("passed", "c1");
        sim.expect("review");
        sim
    }

    /// `plan-to-pr`, asking for approval of `c1`.
    fn at_approval() -> Self {
        let mut sim = Self::at_review();
        sim.review(&["reviewer"], "clean", "c1");
        sim.expect("approve");
        sim
    }

    /// `plan-to-pr`, with all three rounds of `incorporate` used. The checks
    /// failed on `c4`, which nobody reviewed.
    fn at_round_limit() -> Self {
        let mut sim = Self::at_review();
        sim.review(&["reviewer"], "blocking", "c1");
        for round in 2..=4 {
            sim.expect("incorporate");
            sim.finish("completed", &format!("c{round}"));
            sim.finish("failed", &format!("c{round}"));
        }
        sim.expect("ask_rounds");
        sim
    }

    fn apply(&self, event: &Event) -> Transition {
        apply(&self.workflow, &self.state, event)
    }

    fn send(&mut self, event: Event) {
        let t = self.apply(&event);
        assert_eq!(t.ignored, None, "{event:?}");
        self.state = t.state;
        self.last = t.actions.clone();
        self.actions.extend(t.actions);
        self.events.push(event);
    }

    /// `event` must change nothing, for `why`.
    fn refuse(&self, event: Event, why: Ignored) {
        let t = self.apply(&event);
        assert_eq!(t.ignored, Some(why), "{event:?}");
        assert_eq!(t.state, self.state);
        assert_eq!(t.actions, []);
    }

    /// The last event's action that is not a cancellation.
    fn open(&self) -> Action {
        let mut open = self.last.iter().filter(|a| !is_cancel(a));
        let action = open.next().expect("an action").clone();
        assert_eq!(open.next(), None, "more than one action");
        action
    }

    fn finish(&mut self, outcome: &str, at: &str) {
        self.send(finished(&self.open().id, outcome, at));
    }

    fn fail(&mut self) {
        self.send(failed(&self.open().id));
    }

    fn answer(&mut self, answer: &str) {
        self.send(answered(&self.open().id, answer));
    }

    fn choose(&mut self, agents: &[&str]) {
        self.send(chosen(&self.open().id, agents));
    }

    /// Choose `agents`, and have each give `outcome`.
    fn review(&mut self, agents: &[&str], outcome: &str, at: &str) {
        self.choose(agents);
        for action in self.last.clone() {
            self.send(finished(&action.id, outcome, at));
        }
    }

    #[track_caller]
    fn expect(&self, step: &str) {
        assert_eq!(self.state.step(), Some(step));
    }

    fn cancelled(&self) -> Vec<String> {
        let target = |a: &Action| match &a.kind {
            ActionKind::Cancel { target } => Some(target.clone()),
            _ => None,
        };
        self.last.iter().filter_map(target).collect()
    }

    fn missing(&self) -> Vec<String> {
        match self.open().kind {
            ActionKind::AskOwner { missing, .. } => missing,
            other => panic!("not a question: {other:?}"),
        }
    }

    fn assert_ids_unique(&self) {
        let ids: BTreeSet<&str> = self.actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids.len(), self.actions.len(), "{:#?}", self.actions);
    }
}

fn is_cancel(action: &Action) -> bool {
    matches!(action.kind, ActionKind::Cancel { .. })
}

fn finished(action: &str, outcome: &str, at: &str) -> Event {
    Event::Finished {
        action: action.into(),
        outcome: outcome.into(),
        commit: commit(at),
    }
}

fn failed(action: &str) -> Event {
    Event::Failed {
        action: action.into(),
        reason: "timed out".into(),
    }
}

fn answered(action: &str, answer: &str) -> Event {
    Event::Answered {
        action: action.into(),
        answer: answer.into(),
    }
}

fn chosen(action: &str, agents: &[&str]) -> Event {
    Event::AgentsChosen {
        action: action.into(),
        agents: agents.iter().map(|a| a.to_string()).collect(),
        reason: "ordinary change".into(),
    }
}

fn moved(to: &str) -> Event {
    Event::CommitChanged { commit: commit(to) }
}

/// One agents step, `work`, that ends the run on every outcome it can have.
fn one_step(fields: Value) -> Value {
    let mut work = json!({ "type": "agents", "stage": "in_flight" });
    work.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    json!({
        "version": 1, "id": "one", "start": "work",
        "steps": { "work": work, "done": { "type": "end", "stage": "done" } }
    })
}
