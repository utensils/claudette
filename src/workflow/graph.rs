//! Which steps a definition can lead to, and what an approval gate rests on.

use std::collections::BTreeSet;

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

/// Whether a person's answer here is about a commit.
pub(super) fn is_commit_gate(step: &Step) -> bool {
    matches!(step, Step::Gate(gate) if gate.approves_commit())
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

    /// What an answer at gate `name` covers: the steps it leads to with nothing
    /// written, and nobody asked about the commit again, on the way. With no
    /// `answer`, what any of the gate's answers covers.
    pub(super) fn covered(&self, name: &str, answer: Option<&str>) -> Vec<&str> {
        let same_code = |_: &str, step: &Step| !is_commit_gate(step) && !step.writes();
        self.reach(self.answers(name, answer), Moves::All, same_code)
    }

    /// The steps that can run before anyone is asked about a commit.
    pub(super) fn unasked(&self) -> Vec<&str> {
        let not_asked = |_: &str, step: &Step| !is_commit_gate(step);
        self.reach(vec![&self.start], Moves::All, not_asked)
    }

    /// `name`, and every step that can run after it, also where the engine
    /// leaves the definition's own lines: a step that needs an approval can lead
    /// to any commit gate, and a commit gate begins what it misses before it
    /// asks.
    pub(super) fn can_follow<'a>(&'a self, name: &'a str) -> BTreeSet<&'a str> {
        let mut found = BTreeSet::from([name]);
        let mut open = vec![name];
        while let Some(name) = open.pop() {
            let mut next = self.targets(name, Moves::All);
            if self.steps.get(name).is_some_and(Step::needs_approval) {
                next.extend(self.commit_gates());
            }
            next.extend(self.begun_by_gate(name));
            open.extend(next.into_iter().filter(|step| found.insert(step)));
        }
        found
    }

    /// The steps that can begin before a person answers about a commit, when
    /// the run is sent to `now`, or is at work there if `begun`. `approved` is
    /// whether the latest answer stands. It no longer does once a step that
    /// writes begins, and without it no step that needs an approval begins.
    pub(super) fn can_begin_unasked<'a>(
        &'a self,
        now: &'a str,
        mut begun: bool,
        approved: bool,
    ) -> BTreeSet<&'a str> {
        let mut can_begin = BTreeSet::new();
        let mut seen = BTreeSet::from([(now, approved)]);
        let mut open = vec![(now, approved)];
        while let Some((name, approved)) = open.pop() {
            let Some(step) = self.steps.get(name) else {
                continue;
            };
            let begun = std::mem::take(&mut begun);
            let mut next = Vec::new();
            // Out of rounds, it leads there without beginning.
            next.extend(step.limit().map(|(_, exhausted)| (exhausted, approved)));
            if step.needs_approval() {
                // Also after it began: the commit can move under it.
                next.extend(self.commit_gates().map(|gate| (gate, false)));
            }
            if is_commit_gate(step) {
                next.extend(self.begun_by_gate(name).map(|need| (need, false)));
            } else if begun || approved || !step.needs_approval() {
                can_begin.insert(name);
                let approved = approved && !step.writes();
                let targets = self.targets(name, Moves::All).into_iter();
                next.extend(targets.map(|target| (target, approved)));
            }
            open.extend(next.into_iter().filter(|entry| seen.insert(*entry)));
        }
        can_begin
    }

    /// What commit gate `name` begins before it asks, if that is missing.
    fn begun_by_gate(&self, name: &str) -> impl Iterator<Item = &str> {
        let needs = self.approval_needs(name).into_iter();
        needs.filter_map(|need| Some(self.steps.get_key_value(&need)?.0.as_str()))
    }

    pub(super) fn commit_gates(&self) -> impl Iterator<Item = &str> {
        let gates = self.steps.iter().filter(|(_, step)| is_commit_gate(step));
        gates.map(|(name, _)| name.as_str())
    }

    /// The steps that need approval and follow it at gate `name`, but never with
    /// that approval still standing: a step that writes always comes between,
    /// and no other gate approves what it wrote.
    pub(super) fn never_approved_after(&self, name: &str) -> Vec<&str> {
        let same_approval = |_: &str, step: &Step| !is_commit_gate(step);
        let approved = self.covered(name, Some(APPROVE));
        let from = self.answers(name, Some(APPROVE));
        let mut after = self.reach(from, Moves::Results, same_approval);
        after.retain(|name| self.steps[*name].needs_approval() && !approved.contains(name));
        after
    }

    /// Where gate `name`'s `answer` leads, or any of its answers.
    fn answers(&self, name: &str, answer: Option<&str>) -> Vec<&str> {
        let on = self.steps.get(name).into_iter().flat_map(Step::on);
        on.filter(|(given, _)| answer.is_none_or(|a| a == *given))
            .map(|(_, target)| target.as_str())
            .filter(|target| self.steps.contains_key(*target))
            .collect()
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
