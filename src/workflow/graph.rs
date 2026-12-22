//! Which steps a definition can lead to, and what an approval gate rests on.

use std::collections::BTreeSet;

use super::format::outcome::PASSED;
use super::format::{APPROVE, Definition, GateStep, Step};
use crate::model::TaskStage;

/// Which moves between steps to follow.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Moves {
    /// `on` and `exhausted`.
    Results,
    /// Those, and the failure policy's target.
    All,
}

impl GateStep {
    /// Whether [`APPROVE`] here approves a commit, rather than a plan, say.
    pub fn approves_commit(&self) -> bool {
        self.requires.is_some() || self.stage == TaskStage::AwaitingApproval
    }
}

impl Definition {
    /// The steps [`APPROVE`] at gate `name` rests on: what it requires, or
    /// else every check and review that can run on the way there, earliest
    /// first. Empty when it approves no commit.
    pub fn approval_needs(&self, name: &str) -> Vec<String> {
        match self.steps.get(name) {
            Some(Step::Gate(gate)) if gate.approves_commit() => {
                gate.requires.clone().unwrap_or_else(|| {
                    self.before(name)
                        .into_iter()
                        .filter(|step| self.steps[*step].is_evidence())
                        .map(str::to_string)
                        .collect()
                })
            }
            _ => Vec::new(),
        }
    }

    /// The steps that can run on the way from the start to `gate`, earliest
    /// first. A step that can only follow the gate is not among them, and
    /// neither is one that never leads to it.
    pub(super) fn before(&self, gate: &str) -> Vec<&str> {
        let not_gate = |name: &str, _: &Step| name != gate;
        let mut steps = self.reach(vec![&self.start], Moves::All, not_gate);
        steps.retain(|step| {
            *step != gate
                && self
                    .reach(self.targets(step, Moves::All), Moves::All, not_gate)
                    .contains(&gate)
        });
        steps
    }

    /// Whether the run can get from `step`'s result to `gate` without a step
    /// that writes, which would make the result stale.
    pub(super) fn result_reaches(&self, step: &str, gate: &str) -> bool {
        let keeps = |name: &str, step: &Step| name != gate && !step.writes();
        // Failing gives no result, so the first move is never that one.
        self.reach(self.targets(step, Moves::Results), Moves::All, keeps)
            .contains(&gate)
    }

    /// Whether passing `command` leads to an approval gate other than `gate`,
    /// without going through `gate` first.
    pub(super) fn leads_to_new_approval(&self, command: &str, gate: &str) -> bool {
        let passed = self.steps.get(command).and_then(|s| s.on().get(PASSED));
        let from = passed.filter(|target| self.steps.contains_key(*target));
        let from = from.map(String::as_str).into_iter().collect();
        self.reach(from, Moves::Results, |name, _| name != gate)
            .into_iter()
            .filter(|name| *name != gate)
            .any(|name| matches!(&self.steps[name], Step::Gate(g) if g.approves_commit()))
    }

    /// The scm steps that follow approval at `gate`, but never with that
    /// approval still standing: a step that writes always comes between, and
    /// no other gate approves what it wrote.
    pub(super) fn scm_without_approval<'a>(&'a self, gate: &'a GateStep) -> Vec<&'a str> {
        let Some(target) = gate.on.get(APPROVE) else {
            return Vec::new();
        };
        let same_approval =
            |_: &str, step: &Step| !matches!(step, Step::Gate(gate) if gate.approves_commit());
        let from = || match self.steps.contains_key(target) {
            true => vec![target.as_str()],
            false => Vec::new(),
        };
        let approved = self.reach(from(), Moves::All, |name, step| {
            same_approval(name, step) && !step.writes()
        });
        let mut after = self.reach(from(), Moves::Results, same_approval);
        after.retain(|name| {
            matches!(self.steps.get(*name), Some(Step::Scm(_))) && !approved.contains(name)
        });
        after
    }

    /// The steps `name` can lead to. Leaves out targets that are no step.
    fn targets(&self, name: &str, moves: Moves) -> Vec<&str> {
        let Some(step) = self.steps.get(name) else {
            return Vec::new();
        };
        let failed = match step {
            Step::Gate(_) | Step::End(_) => None,
            _ if moves == Moves::Results => None,
            _ => Some(self.defaults.failed.then.as_str()),
        };
        step.on()
            .values()
            .map(String::as_str)
            .chain(step.limit().map(|(_, exhausted)| exhausted))
            .chain(failed)
            .filter(|target| self.steps.contains_key(*target))
            .collect()
    }

    /// `from` and every step reachable from it, nearest first, going on only
    /// from steps that `pass`.
    fn reach<'a>(
        &'a self,
        from: Vec<&'a str>,
        moves: Moves,
        pass: impl Fn(&str, &Step) -> bool,
    ) -> Vec<&'a str> {
        let mut seen = BTreeSet::new();
        let mut found: Vec<&str> = from.into_iter().filter(|name| seen.insert(*name)).collect();
        let mut next = 0;
        while let Some(&name) = found.get(next) {
            next += 1;
            if self.steps.get(name).is_some_and(|step| pass(name, step)) {
                let targets = self.targets(name, moves).into_iter();
                found.extend(targets.filter(|target| seen.insert(*target)));
            }
        }
        found
    }
}
