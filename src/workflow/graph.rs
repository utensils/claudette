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

/// Whether a person's answer here is about a commit.
fn is_commit_gate(step: &Step) -> bool {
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

    /// Whether approving at some commit gate is what starts `step`. A result
    /// that gate itself rests on does not count: it has to come first.
    pub(super) fn starts_on_approval(&self, step: &str) -> bool {
        self.commit_gates().any(|gate| {
            self.covered(gate, Some(APPROVE)).contains(&step)
                && !self.approval_needs(gate).iter().any(|n| n == step)
        })
    }

    /// The steps that can follow gate `name` before the next commit gate.
    pub(super) fn after(&self, name: &str) -> Vec<&str> {
        let same_answer = |_: &str, step: &Step| !is_commit_gate(step);
        self.reach(self.answers(name, None), Moves::All, same_answer)
    }

    /// Whether `command` checks what was written after gate `name` was
    /// answered: only a step that writes leads there, and passing leads on to
    /// another commit gate.
    pub(super) fn checks_after(&self, name: &str, command: &str) -> bool {
        let passed = match self.steps.get(command) {
            Some(Step::Command(step)) => step.on.get(PASSED),
            _ => None,
        };
        let from = passed.filter(|target| self.steps.contains_key(*target));
        let next = self.reach(
            from.map(String::as_str).into_iter().collect(),
            Moves::Results,
            |step, _| step != name,
        );
        next.iter()
            .any(|step| *step != name && is_commit_gate(&self.steps[*step]))
            && self.after(name).contains(&command)
            && !self.covered(name, None).contains(&command)
    }

    /// Whether `step` can run before anyone is asked about a commit.
    pub(super) fn runs_unasked(&self, step: &str) -> bool {
        let unasked = |_: &str, step: &Step| !is_commit_gate(step);
        self.reach(vec![&self.start], Moves::All, unasked)
            .contains(&step)
    }

    pub(super) fn leads_to_commit_gate(&self, step: &str) -> bool {
        self.reach(self.targets(step, Moves::All), Moves::All, |_, _| true)
            .into_iter()
            .any(|name| is_commit_gate(&self.steps[name]))
    }

    pub(super) fn commit_gates(&self) -> impl Iterator<Item = &str> {
        let gates = self.steps.iter().filter(|(_, step)| is_commit_gate(step));
        gates.map(|(name, _)| name.as_str())
    }

    /// The scm steps that follow approval at gate `name`, but never with that
    /// approval still standing: a step that writes always comes between, and
    /// no other gate approves what it wrote.
    pub(super) fn scm_without_approval(&self, name: &str) -> Vec<&str> {
        let same_approval = |_: &str, step: &Step| !is_commit_gate(step);
        let approved = self.covered(name, Some(APPROVE));
        let from = self.answers(name, Some(APPROVE));
        let mut after = self.reach(from, Moves::Results, same_approval);
        after.retain(|name| matches!(self.steps[*name], Step::Scm(_)) && !approved.contains(name));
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
