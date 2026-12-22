//! Judges what a run does after an approval gate, twice, without calling the
//! engine's or `graph`'s helpers:
//! - `judge_history` uses what happened in the walk and no rule about paths, so
//!   it can show that the rule itself is wrong;
//! - `judge_rule` works the rule out again from the definition. That finds slips
//!   in the code, and steps that start wrongly the first time.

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
    /// What gates say they require. Others rest on every check before them.
    requires: BTreeMap<String, Vec<String>>,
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
            requires: BTreeMap::new(),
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
            if let Some(requires) = step["requires"].as_array() {
                let requires = requires.iter().map(text).collect();
                graph.requires.insert(name.clone(), requires);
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

    /// Approving at `gate` rests on `command`'s result.
    fn rests_on(&self, gate: &str, command: &str) -> bool {
        let before = |at: &str| at != gate;
        match self.requires.get(gate) {
            Some(requires) => requires.iter().any(|r| r == command),
            None => {
                self.kinds[command] == "command"
                    && self.path(&self.start, command, before)
                    && self.path(command, gate, before)
            }
        }
    }

    /// Approving at some gate is what starts `step`.
    fn guarded(&self, step: &str) -> bool {
        self.gates
            .iter()
            .any(|g| self.answer_covers(g, "approve", step) && !self.rests_on(g, step))
    }

    /// Whether a command or scm step runs both after an approval and on a way
    /// from the start that asks nobody.
    pub(super) fn has_two_ways(&self) -> bool {
        let acts = |step: &&String| matches!(self.kinds[*step].as_str(), "command" | "scm");
        let mut steps = self.kinds.keys().filter(acts);
        steps.any(|s| self.guarded(s) && self.runs_unapproved(s))
    }

    /// Where `event` sends the run, as the definition has it. A step that
    /// starts and is not here was started by a gate that lacks its result.
    fn leads(&self, event: &Event, open: &[Action], start: bool) -> BTreeSet<String> {
        let step_of = |id: &str| open.iter().find(|a| a.id == id).map(|a| a.step.clone());
        let on = |step: &str, outcome: &str| {
            let moves = self.moves[step].iter();
            moves
                .filter(|(o, _)| o == outcome)
                .map(|(_, target)| target.clone())
                .collect::<Vec<_>>()
        };
        let mut to = match event {
            _ if start => vec![self.start.clone()],
            // Its own step again, if it tells of a move.
            Event::Finished {
                action, outcome, ..
            } => {
                let step = step_of(action).unwrap();
                [on(&step, outcome), vec![step]].concat()
            }
            Event::Failed { action, .. } => {
                let step = step_of(action).unwrap();
                [on(&step, "!"), vec![step]].concat()
            }
            Event::Answered { action, answer } if answer == "retry" => {
                step_of(action).into_iter().collect()
            }
            Event::Answered { action, answer } => on(&step_of(action).unwrap(), answer),
            _ => open.iter().map(|a| a.step.clone()).collect(),
        };
        let mut all = BTreeSet::new();
        while let Some(step) = to.pop() {
            if all.insert(step.clone()) && self.moves.contains_key(&step) {
                to.extend(on(&step, ">"));
            }
        }
        all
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
    /// The run is still on the way an `approve` sent it: nothing written, and
    /// no gate reached, since.
    approved_way: bool,
    /// Steps that ever started on such a way, and the gates that sent them.
    approved: BTreeMap<String, BTreeSet<String>>,
    /// Commands that gave a result, and those that had when each gate was first
    /// approved.
    ran: BTreeSet<String>,
    ran_before: BTreeMap<String, BTreeSet<String>>,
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
            approved_way: false,
            approved: BTreeMap::new(),
            ran: BTreeSet::new(),
            ran_before: BTreeMap::new(),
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
        let leads = graph.leads(&event, &self.open, self.trail.is_empty());
        if let Event::Finished { action, .. } = &event {
            let done = self.open.iter().find(|a| a.id == *action).unwrap();
            if graph.kinds[&done.step] == "command" {
                self.ran.insert(done.step.clone());
            }
        }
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
                    self.approved_way = answer == "approve";
                    if self.approved_way {
                        let ran = self.ran_before.entry(gate.clone());
                        ran.or_insert_with(|| self.ran.clone());
                    }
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
            let asks = matches!(action.kind, ActionKind::AskOwner { .. });
            let cancels = matches!(action.kind, ActionKind::Cancel { .. });
            if (asks && !action.id.ends_with("ask_owner"))
                || (!asks && !cancels && !leads.contains(&action.step))
            {
                self.approved_way = false;
            }
            match &action.kind {
                ActionKind::Cancel { target } => {
                    self.open.retain(|a| a.id != *target);
                    continue;
                }
                ActionKind::RunAgent { .. } if graph.writes.contains(&action.step) => {
                    self.approved_way = false;
                    self.breaks(Broken::Written);
                }
                ActionKind::RunCommand { .. } | ActionKind::RunScm { .. } => {
                    self.judged += 1;
                    self.judge_history(graph, &action)?;
                    self.judge_rule(graph, &action)?;
                }
                _ => {}
            }
            self.open.push(action);
        }
        Ok(())
    }

    /// A step that once started because a person approved starts again only on
    /// a commit a person answered for, with nothing written or moved since. The
    /// exception is a result that gate itself is waiting for.
    fn judge_history(&mut self, graph: &Graph, action: &Action) -> Result<(), String> {
        let step = &action.step;
        let latest = self.decided.last();
        let answered = latest
            .is_some_and(|d| d.broken.is_none() && d.commit.is_some() && d.commit == action.commit);
        let waits_for = |gate: &String| match graph.requires.get(gate) {
            Some(requires) => requires.contains(step),
            None => self.ran_before[gate].contains(step),
        };
        let gates = self.approved.get(step);
        if !answered && !gates.into_iter().flatten().all(waits_for) {
            return Err(format!(
                "history: {} {step} was approved before, not now",
                graph.kinds[step]
            ));
        }
        if let Some(latest) = latest.filter(|_| self.approved_way) {
            let gates = self.approved.entry(step.clone()).or_default();
            gates.insert(latest.gate.clone());
        }
        Ok(())
    }

    fn judge_rule(&self, graph: &Graph, action: &Action) -> Result<(), String> {
        let step = &action.step;
        if action.commit != self.head {
            return Err(format!("{step}: not on the head"));
        }
        // A check the definition runs before any gate. One that no gate
        // follows is no check, and neither is one that an approval starts:
        // those are free only until somebody decides.
        let through = |_: &str| true;
        let precedes = graph.gates.iter().any(|g| graph.path(step, g, through));
        if graph.runs_unapproved(step)
            && (self.decided.is_empty() || (precedes && !graph.guarded(step)))
        {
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
        for d in self.decided.iter().rev().filter(|_| !graph.guarded(step)) {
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
            "rule: {} {step}: latest answer {:?}, {:?}",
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
        if self.head.is_some() {
            events.push(Event::CommitChanged { commit: None });
        }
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
