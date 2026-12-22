//! Judges what a run does after an approval gate, from the definition as
//! written and the walk's own history. It must not use the engine's or
//! `graph`'s idea of either, or it would repeat their mistakes.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

/// Moves out of a step: the outcome, or `!` for failing and `>` for a used-up
/// limit, and the target.
type Moves = Vec<(String, String)>;

pub(super) struct Graph {
    start: String,
    kinds: BTreeMap<String, String>,
    writes: BTreeSet<String>,
    /// Gates whose answers are about a commit.
    gates: BTreeSet<String>,
    moves: BTreeMap<String, Moves>,
}

impl Graph {
    pub(super) fn new(def: &Value) -> Self {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let then = def["defaults"]["failed"]["then"]
            .as_str()
            .unwrap_or("ask_owner");
        let mut graph = Self {
            start: text(&def["start"]),
            kinds: BTreeMap::new(),
            writes: BTreeSet::new(),
            gates: BTreeSet::new(),
            moves: BTreeMap::new(),
        };
        for (name, step) in def["steps"].as_object().unwrap() {
            let kind = text(&step["type"]);
            if step["access"] == "write" {
                graph.writes.insert(name.clone());
            }
            if kind == "gate"
                && (step["stage"] == "awaiting_approval" || !step["requires"].is_null())
            {
                graph.gates.insert(name.clone());
            }
            let mut moves: Moves = Vec::new();
            if let Some(on) = step["on"].as_object() {
                moves.extend(on.iter().map(|(o, t)| (o.clone(), text(t))));
            }
            if !step["max_rounds"].is_null() {
                let exhausted = step["exhausted"].as_str().unwrap_or("ask_owner");
                moves.push((">".into(), exhausted.into()));
            }
            if kind != "gate" && kind != "end" {
                moves.push(("!".into(), then.into()));
            }
            graph.kinds.insert(name.clone(), kind);
            graph.moves.insert(name.clone(), moves);
        }
        graph
    }

    /// Whether `to` can be reached from `from` (itself included), going past
    /// only the steps `through` accepts.
    fn path(&self, from: &str, to: &str, through: impl Fn(&str) -> bool) -> bool {
        let mut seen = BTreeSet::from([from.to_string()]);
        let mut todo = vec![from.to_string()];
        while let Some(at) = todo.pop() {
            if at == to {
                return true;
            }
            if through(&at) {
                for (_, target) in self.moves.get(&at).into_iter().flatten() {
                    if seen.insert(target.clone()) {
                        todo.push(target.clone());
                    }
                }
            }
        }
        false
    }

    fn answers<'a>(&'a self, gate: &str) -> impl Iterator<Item = &'a (String, String)> {
        self.moves[gate].iter()
    }

    /// `answer` at `gate` leads to `step` with nothing written and nobody
    /// asked about the commit again on the way.
    fn answer_covers(&self, gate: &str, answer: &str, step: &str) -> bool {
        let through = |at: &str| !self.gates.contains(at) && !self.writes.contains(at);
        self.answers(gate)
            .any(|(a, target)| a == answer && self.path(target, step, through))
    }

    /// The definition runs `step` before anyone is asked about a commit.
    fn runs_unapproved(&self, step: &str) -> bool {
        self.path(&self.start, step, |at| !self.gates.contains(at))
    }

    /// `command` may check what was written after `gate` answered: only
    /// writing leads there, and passing it leads to another gate.
    fn checks_after(&self, gate: &str, command: &str) -> bool {
        let leg = |at: &str| !self.gates.contains(at);
        let reached = self
            .answers(gate)
            .any(|(_, target)| self.path(target, command, leg));
        let covered = self
            .answers(gate)
            .any(|(answer, _)| self.answer_covers(gate, answer, command));
        let passed = self.moves[command].iter().find(|(o, _)| o == "passed");
        let asks_again = passed.is_some_and(|(_, target)| {
            let others = self.gates.iter().filter(|g| *g != gate);
            others
                .into_iter()
                .any(|other| self.path(target, other, |at| at != gate))
        });
        self.kinds[command] == "command" && reached && !covered && asks_again
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Broken {
    Moved,
    Written,
}

/// A person's answer about a commit, and what first happened to it since.
#[derive(Debug, Clone)]
struct Decided {
    gate: String,
    answer: String,
    commit: Option<String>,
    broken: Option<Broken>,
}

/// One order of events through a run.
#[derive(Clone)]
pub(super) struct Walk {
    pub(super) state: RunState,
    /// Actions waiting for a result or an answer.
    pub(super) open: Vec<Action>,
    head: Option<String>,
    decided: Vec<Decided>,
    pub(super) trail: Vec<Event>,
    /// Command and scm actions judged.
    pub(super) judged: usize,
}

impl Walk {
    pub(super) fn start(workflow: &Workflow, graph: &Graph) -> Result<Self, String> {
        let mut walk = Self {
            state: RunState::new(commit("c0")),
            open: Vec::new(),
            head: commit("c0"),
            decided: Vec::new(),
            trail: Vec::new(),
            judged: 0,
        };
        walk.step(workflow, graph, Event::Start)?;
        Ok(walk)
    }

    fn head_is(&mut self, head: &Option<String>) {
        if self.head != *head || head.is_none() {
            self.head.clone_from(head);
            self.breaks(Broken::Moved);
        }
    }

    fn breaks(&mut self, why: Broken) {
        for decided in &mut self.decided {
            decided.broken.get_or_insert(why);
        }
    }

    /// Apply `event`, and judge what it starts. The error says what was wrong.
    pub(super) fn step(
        &mut self,
        workflow: &Workflow,
        graph: &Graph,
        event: Event,
    ) -> Result<(), String> {
        match &event {
            Event::CommitChanged { commit } | Event::Finished { commit, .. } => {
                self.head_is(commit);
            }
            Event::Answered { action, answer } => {
                let asked = self.open.iter().find(|a| a.id == *action).unwrap();
                let ActionKind::AskOwner { missing, .. } = &asked.kind else {
                    panic!("answered {asked:?}");
                };
                let counts = answer != "approve" || (missing.is_empty() && self.head.is_some());
                let gate = asked.step.clone();
                if graph.gates.contains(&gate) && !action.ends_with("ask_owner") && counts {
                    self.decided.retain(|d| d.gate != gate);
                    self.decided.push(Decided {
                        gate,
                        answer: answer.clone(),
                        commit: self.head.clone(),
                        broken: None,
                    });
                }
            }
            _ => {}
        }
        let t = apply(workflow, &self.state, &event);
        self.trail.push(event.clone());
        assert_eq!(t.ignored, None, "{:#?}", self.trail);
        self.state = t.state;
        if let Event::Finished { action, .. } | Event::Answered { action, .. } = &event {
            self.open.retain(|a| a.id != *action);
        }
        if let Event::Failed { action, .. } = &event {
            self.open.retain(|a| a.id != *action);
        }
        for action in t.actions {
            match &action.kind {
                ActionKind::Cancel { target } => {
                    self.open.retain(|a| a.id != *target);
                    continue;
                }
                ActionKind::RunAgent { .. } if graph.writes.contains(&action.step) => {
                    self.breaks(Broken::Written);
                }
                ActionKind::RunCommand { .. } | ActionKind::RunScm { .. } => {
                    self.judged += 1;
                    self.judge(graph, &action)?;
                }
                _ => {}
            }
            self.open.push(action);
        }
        Ok(())
    }

    fn judge(&self, graph: &Graph, action: &Action) -> Result<(), String> {
        let step = &action.step;
        if action.commit != self.head {
            return Err(format!("{step}: not on the head"));
        }
        // A check the definition runs before any gate. One that no gate
        // follows is no check, and is free only until somebody decides.
        let through = |_: &str| true;
        let precedes = graph.gates.iter().any(|g| graph.path(step, g, through));
        if graph.runs_unapproved(step) && (precedes || self.decided.is_empty()) {
            return Ok(());
        }
        let covered = |d: &Decided| {
            d.broken.is_none()
                && d.commit.is_some()
                && d.commit == action.commit
                && graph.answer_covers(&d.gate, &d.answer, step)
        };
        if self.decided.iter().any(covered) {
            return Ok(());
        }
        // The latest answer that led, or could have led, straight to it wins.
        for d in self.decided.iter().rev() {
            if d.broken == Some(Broken::Written) && graph.checks_after(&d.gate, step) {
                return Ok(());
            }
            let straight =
                |(answer, _): &(String, String)| graph.answer_covers(&d.gate, answer, step);
            if graph.answers(&d.gate).any(straight) {
                break;
            }
        }
        let latest = self.decided.last();
        Err(format!(
            "{} {step}: latest answer {:?}, {:?}",
            graph.kinds[step],
            latest.map(|d| if d.answer == "approve" {
                "approve"
            } else {
                "other"
            }),
            latest.map(|d| d.broken),
        ))
    }

    /// Every event that can come next. New commits are named after `n`.
    pub(super) fn next_events(&self, workflow: &Workflow, n: usize) -> Vec<Event> {
        let new = format!("n{n}");
        let mut events = vec![moved(&new)];
        for action in &self.open {
            let step = &workflow.definition().steps[&action.step];
            if let ActionKind::AskOwner { answers, .. } = &action.kind {
                events.extend(answers.iter().map(|a| answered(&action.id, a)));
                continue;
            }
            for outcome in step.on().keys() {
                let at = match step.writes() {
                    true => Some(new.clone()),
                    false => self.head.clone(),
                };
                events.push(Event::Finished {
                    action: action.id.clone(),
                    outcome: outcome.clone(),
                    commit: at,
                });
            }
            // A result may also lose the head, or report a move first.
            if let Some(outcome) = step.on().keys().next() {
                for at in [None, Some(new.clone())] {
                    events.push(Event::Finished {
                        action: action.id.clone(),
                        outcome: outcome.clone(),
                        commit: at,
                    });
                }
            }
            events.push(failed(&action.id));
        }
        events
    }
}
