//! The engine: `(workflow, state, event) -> (state, actions)`.
//!
//! Rules worth knowing before changing it:
//!
//! - **One step at a time.** A step with several agents ends when each has a
//!   result or is out of retries. Any without a result makes the step fail;
//!   its outcome is then never read from the others.
//! - **Results belong to a commit.** When the commit moves, or a step that
//!   writes begins, every earlier result and approval is stale for good. A
//!   step that only reads begins again, and so does whatever an open approval
//!   rests on.
//! - **An answer is about one commit.** `begin` starts every step, and there
//!   a step with `needs_approval` goes to a gate instead, unless a person's
//!   answer about the commit still stands. See `undecided`.
//! - **A command or scm action is never issued again by itself** once it ended
//!   with no result: it may have taken effect. The owner is asked, whatever the
//!   failure policy says, because another step could lead back to it.
//! - **Nothing automatic runs forever.** `max_rounds` bounds loops in the
//!   definition (the validator checks that), and [`MAX_RECHECKS`] bounds what
//!   the engine repeats because of a commit. Only a person's answer goes past
//!   either.

use super::error::DefinitionError;
use super::event::{Action, ActionKind, Event, Ignored};
use super::format::{
    APPROVE, ASK_OWNER, AgentsStep, Definition, FailurePolicy, GateStep, RETRY, STOP, Step,
};
use super::graph::is_commit_gate;
use super::state::{Decision, Evidence, Position, Problem, RunState, Why, Work, WorkStatus};
use super::validate::{Workflow, check_roster};

/// How many steps the engine begins again because of the commit before a
/// person has to answer.
pub const MAX_RECHECKS: u32 = 3;

/// What an event did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub state: RunState,
    /// To be saved with `state`, then carried out in order.
    pub actions: Vec<Action>,
    /// Set when the event changed nothing: `state` is the state given, and
    /// there are no actions.
    pub ignored: Option<Ignored>,
}

/// Apply one event. The same arguments always give the same result.
pub fn apply(workflow: &Workflow, state: &RunState, event: &Event) -> Transition {
    let mut run = Run {
        def: workflow.definition(),
        state: state.clone(),
        actions: Vec::new(),
    };
    match run.handle(event) {
        Ok(()) => Transition {
            state: run.state,
            actions: run.actions,
            ignored: None,
        },
        // Whatever `run` changed before it found out is dropped with it.
        Err(ignored) => Transition {
            state: state.clone(),
            actions: Vec::new(),
            ignored: Some(ignored),
        },
    }
}

type Handled<T = ()> = Result<T, Ignored>;

/// Who sent the run to a step.
#[derive(Clone, Copy, PartialEq, Eq)]
enum By {
    Engine,
    Person,
}

/// Whether `step` may begin as the run stands, or a person has to answer about
/// the commit first.
fn may_begin(step: &Step, state: &RunState) -> bool {
    !step.needs_approval() || state.decision.as_ref().is_some_and(|d| state.stands(d))
}

/// Whether a person is certain to be asked about the commit before the run
/// gets to a source control step from where it is. `None` if it cannot get to
/// one, or is over.
///
/// `false` says that it may get there without a question, not that it will.
pub(super) fn asks_before_push(def: &Definition, state: &RunState) -> Option<bool> {
    let now = match &state.position {
        Position::NotStarted => def.start.as_str(),
        _ if state.is_over() => return None,
        _ => state.step()?,
    };
    let pushes = |name: &&str| matches!(def.steps.get(*name), Some(Step::Scm(_)));
    if !def.can_follow(now).iter().any(pushes) {
        return None;
    }
    // It began what it misses too often already, so now it only waits.
    let at_gate = matches!(state.position, Position::Gate { .. });
    if at_gate && def.steps.get(now).is_some_and(is_commit_gate) && state.rechecks >= MAX_RECHECKS {
        return Some(true);
    }
    // At `AskOwner` the step has yet to begin again.
    let begun = matches!(
        state.position,
        Position::Choosing { .. } | Position::Working { .. }
    );
    let approved = state.decision.as_ref().is_some_and(|d| state.stands(d));
    let unasked = def.can_begin_unasked(now, begun, approved);
    Some(!unasked.iter().any(pushes))
}

struct Run<'a> {
    def: &'a Definition,
    state: RunState,
    actions: Vec<Action>,
}

impl<'a> Run<'a> {
    fn handle(&mut self, event: &Event) -> Handled {
        if *event == Event::Unknown {
            return Err(Ignored::UnknownEvent);
        }
        if self.state.is_over() {
            return Err(Ignored::RunOver);
        }
        let started = self.state.position != Position::NotStarted;
        match event {
            Event::Start if started => Err(Ignored::AlreadyStarted),
            Event::Start => self.enter(&self.def.start, By::Engine),
            Event::Stop => {
                self.stop();
                Ok(())
            }
            _ if !started => Err(Ignored::NotStarted),
            Event::CommitChanged { commit } | Event::ChooseAgain { commit, .. }
                if *commit == self.state.commit =>
            {
                Err(Ignored::SameCommit)
            }
            Event::CommitChanged { commit } => self.commit_changed(commit.clone()),
            Event::ChooseAgain { commit, answer } => {
                if let Some(answer) = answer {
                    // Kept by the store. Only a result that could have counted.
                    let (step, _) = self.running(&answer.action)?;
                    self.knows_outcome(&step, &answer.action, &answer.outcome)?;
                }
                self.choose_again(commit.clone())
            }
            Event::AgentsChosen { action, agents, .. } => self.agents_chosen(action, agents),
            Event::Finished {
                action,
                outcome,
                commit,
            } => self.finished(action, outcome, commit),
            Event::Failed { action, reason } => self.failed(action, reason),
            Event::CommitFailed { action, reason } => self.commit_failed(action, reason),
            Event::Answered { action, answer } => self.answered(action, answer),
            Event::Unknown => Err(Ignored::UnknownEvent),
        }
    }

    // ----- moving between steps -----

    /// Go to `target`, spending a round if it has a limit. Past the limit the
    /// engine goes to `exhausted` instead, while a person's choice raises the
    /// limit by the one round it needs.
    fn enter(&mut self, target: &str, by: By) -> Handled {
        let mut target = target;
        while let Some((max, exhausted)) = self.step(target)?.limit() {
            let used = self.rounds(target);
            if used >= self.allowed(target, max) {
                if by == By::Engine {
                    let why = Why::RoundsExhausted { rounds: used };
                    self.set_problem(target, why);
                    if exhausted == ASK_OWNER {
                        return self.ask_owner(target);
                    }
                    // Ends: the validator refuses a cycle of used-up limits.
                    target = exhausted;
                    continue;
                }
                *self.state.extra_rounds.entry(target.into()).or_default() += 1;
            }
            self.state.rounds.insert(target.into(), used + 1);
            break;
        }
        self.begin(target)
    }

    /// Begin `name` without spending a round: [`Self::enter`] did, or the same
    /// round starts over.
    fn begin(&mut self, name: &str) -> Handled {
        if let Some(gate) = self.undecided(name)? {
            return self.open_gate(&gate);
        }
        let step = self.step(name)?;
        self.state.visit += 1;
        if step.writes() {
            // It may change files without committing, so results from before
            // it no longer count even if the commit stays the same.
            self.outdate();
        }
        match step {
            Step::Agents(agents) => match &agents.choose {
                Some(choose) => {
                    let kind = ActionKind::ChooseAgents {
                        choose: choose.clone(),
                    };
                    let action = self.issue(name, "choose", kind);
                    self.state.position = Position::Choosing {
                        step: name.into(),
                        action,
                    };
                }
                None => self.start_agents(name, agents, &agents.agents),
            },
            Step::Command(command) => {
                let run = command.run.clone();
                self.start_single(name, ActionKind::RunCommand { run });
            }
            Step::Scm(scm) => {
                let action = scm.action.clone();
                self.start_single(name, ActionKind::RunScm { action });
            }
            Step::Gate(_) => return self.open_gate(name),
            Step::End(_) => self.state.position = Position::Ended { step: name.into() },
        }
        Ok(())
    }

    /// The gate that has to be answered before `name` may begin, if any.
    ///
    /// A step that needs approval begins only while the latest answer at a
    /// commit gate stands. An answer stops standing for good when the commit
    /// moves, a step that writes begins or a commit gate opens. So a step that
    /// begins while it stands is one that answer led to, and there are no
    /// exceptions: not for a retry, nor for another way to the step.
    fn undecided(&self, name: &str) -> Handled<Option<String>> {
        if may_begin(self.step(name)?, &self.state) {
            return Ok(None);
        }
        let latest = self.state.decision.as_ref();
        // Ask where an answer can start it, the latest answered first.
        let latest = latest.map(|d| d.gate.as_str());
        let gates: Vec<&str> = latest.into_iter().chain(self.def.commit_gates()).collect();
        let covers = |gate: &&&str| self.def.covered(gate, None).contains(&name);
        let gate = gates.iter().find(covers).or(gates.first());
        // The validator refuses a definition with no gate for it.
        let none = || Ignored::NoSuchStep { step: name.into() };
        gate.map(|gate| Some(gate.to_string())).ok_or_else(none)
    }

    fn start_agents(&mut self, name: &str, step: &AgentsStep, agents: &[String]) {
        let work = agents
            .iter()
            .map(|agent| Work {
                agent: Some(agent.clone()),
                action: self.issue(name, &format!("{agent}/1"), agent_action(step, agent)),
                attempt: 1,
                status: WorkStatus::Running,
            })
            .collect();
        self.state.position = Position::Working {
            step: name.into(),
            work,
        };
    }

    fn start_single(&mut self, name: &str, kind: ActionKind) {
        let action = self.issue(name, "run/1", kind);
        self.state.position = Position::Working {
            step: name.into(),
            work: vec![Work {
                agent: None,
                action,
                attempt: 1,
                status: WorkStatus::Running,
            }],
        };
    }

    /// Ask at a gate. If it approves a commit and lacks a result about the
    /// current one, get that result first. That spends a round like any other
    /// way into the step, so a step past its limit is left missing instead.
    fn open_gate(&mut self, name: &str) -> Handled {
        let gate = self.gate(name)?;
        if gate.approves_commit()
            && let Some(decision) = &mut self.state.decision
        {
            // This gate has the say now, even if it first gets a result.
            decision.stale = true;
        }
        let missing = self.missing(name);
        if let Some(next) = missing.iter().find(|step| !self.used_up(step))
            && self.recheck_allowed()
        {
            return self.enter(next, By::Engine);
        }
        self.state.visit += 1;
        let kind = ActionKind::AskOwner {
            answers: gate.on.keys().cloned().collect(),
            missing,
            problem: self.state.problem.clone(),
        };
        let action = self.issue(name, "ask", kind);
        self.state.position = Position::Gate {
            step: name.into(),
            action,
        };
        Ok(())
    }

    /// Ask at the built-in gate about `step`.
    fn ask_owner(&mut self, step: &str) -> Handled {
        self.state.visit += 1;
        let kind = ActionKind::AskOwner {
            answers: vec![RETRY.into(), STOP.into()],
            missing: Vec::new(),
            problem: self.state.problem.clone(),
        };
        let action = self.issue(step, ASK_OWNER, kind);
        self.state.position = Position::AskOwner {
            step: step.into(),
            action,
        };
        Ok(())
    }

    /// `step` cannot continue: follow the failure policy.
    fn give_up(&mut self, step: &str, why: Why) -> Handled {
        self.set_problem(step, why);
        let policy: &'a FailurePolicy = &self.def.defaults.failed;
        if policy.then == ASK_OWNER {
            self.ask_owner(step)
        } else {
            self.enter(&policy.then, By::Engine)
        }
    }

    /// Follow `step`'s `outcome`.
    fn leave(&mut self, step: &str, outcome: &str, by: By) -> Handled {
        match self.step(step)?.on().get(outcome) {
            Some(target) if target == ASK_OWNER => {
                let outcome = outcome.into();
                self.set_problem(step, Why::Asked { outcome });
                self.ask_owner(step)
            }
            Some(target) => self.enter(target, by),
            None => {
                let outcome = outcome.into();
                self.give_up(step, Why::UnhandledOutcome { outcome })
            }
        }
    }

    fn stop(&mut self) {
        self.cancel_open();
        self.state.position = Position::Stopped {
            step: self.state.step().map(str::to_string),
        };
    }

    // ----- events -----

    fn commit_changed(&mut self, commit: Option<String>) -> Handled {
        self.state.commit = commit;
        self.outdate();
        match self.state.position.clone() {
            Position::Choosing { step, .. } => self.begin_again(&step),
            // Its own commits, most likely. The result will name the last.
            Position::Working { step, .. } if self.step(&step)?.writes() => Ok(()),
            Position::Working { step, .. } => self.begin_again(&step),
            // The question was about the old commit.
            Position::Gate { step, .. } if self.gate(&step)?.approves_commit() => {
                self.cancel_open();
                self.open_gate(&step)
            }
            _ => Ok(()),
        }
    }

    fn choose_again(&mut self, commit: Option<String>) -> Handled {
        if let Position::Working { step, .. } = self.state.position.clone()
            && matches!(self.step(&step)?, Step::Agents(agents) if agents.choose.is_some())
        {
            self.state.commit = commit;
            self.outdate();
            return self.begin_again(&step);
        }
        self.commit_changed(commit)
    }

    /// The commit moved under a step that is not the one moving it.
    fn begin_again(&mut self, step: &str) -> Handled {
        self.cancel_open();
        if self.recheck_allowed() {
            self.begin(step)
        } else {
            self.give_up(step, Why::CommitKeptMoving)
        }
    }

    fn agents_chosen(&mut self, action: &str, agents: &[String]) -> Handled {
        let step = match &self.state.position {
            Position::Choosing { step, action: open } if open == action => step.clone(),
            _ => return Err(self.why_not(action)),
        };
        let Step::Agents(spec) = self.step(&step)? else {
            return Err(Ignored::NoSuchStep { step });
        };
        match check_roster(&step, spec, agents) {
            Ok(()) => {
                self.start_agents(&step, spec, agents);
                Ok(())
            }
            Err(error) => self.choice_failed(&step, &error),
        }
    }

    fn choice_failed(&mut self, step: &str, error: &DefinitionError) -> Handled {
        let reason = error.to_string();
        self.give_up(step, Why::ChoiceFailed { reason })
    }

    fn knows_outcome(&self, step: &str, action: &str, outcome: &str) -> Handled {
        match self.step(step)?.outcomes() {
            Some(known) if !known.contains(&outcome) => Err(Ignored::UnknownOutcome {
                action: action.into(),
                outcome: outcome.into(),
            }),
            _ => Ok(()),
        }
    }

    fn finished(&mut self, action: &str, outcome: &str, commit: &Option<String>) -> Handled {
        let (step, index) = self.running(action)?;
        let spec = self.step(&step)?;
        self.knows_outcome(&step, action, outcome)?;
        let only_reads = !spec.writes() && !matches!(spec, Step::Scm(_));
        if only_reads && commit.is_some() && *commit != self.state.commit {
            // The commit moved and nobody said so yet: this result is not
            // about the commit it was asked about.
            return self.commit_changed(commit.clone());
        }
        if commit.is_none() || *commit != self.state.commit {
            // Moved, or nobody knows: nothing before may claim to be about it.
            self.outdate();
            self.state.commit.clone_from(commit);
        }
        self.settle(
            index,
            WorkStatus::Finished {
                outcome: outcome.into(),
                commit: commit.clone(),
            },
        )
    }

    fn failed(&mut self, action: &str, reason: &str) -> Handled {
        if let Position::Choosing { step, action: open } = &self.state.position
            && open == action
        {
            // The same question would get the same answer, so no retry.
            let step = step.clone();
            let reason = reason.into();
            return self.give_up(&step, Why::ChoiceFailed { reason });
        }
        let (step, index) = self.running(action)?;
        let spec = self.step(&step)?;
        let work = self.work()[index].clone();
        let (Step::Agents(agents), Some(agent)) = (spec, &work.agent) else {
            let reason = reason.into();
            self.set_problem(&step, Why::ActionFailed { reason });
            return self.ask_owner(&step);
        };
        if work.attempt > self.def.defaults.failed.retry {
            let reason = reason.into();
            return self.settle(index, WorkStatus::Failed { reason });
        }
        let attempt = work.attempt + 1;
        let kind = agent_action(agents, agent);
        let action = self.issue(&step, &format!("{agent}/{attempt}"), kind);
        let work = &mut self.work()[index];
        work.action = action;
        work.attempt = attempt;
        Ok(())
    }

    fn commit_failed(&mut self, action: &str, reason: &str) -> Handled {
        let (step, _) = self.running(action)?;
        // Such a step has one agent, so nothing of it is left running.
        if !self.step(&step)?.writes() {
            return Err(Ignored::WrongEvent {
                action: action.into(),
            });
        }
        let reason = reason.into();
        self.set_problem(&step, Why::CommitFailed { reason });
        self.ask_owner(&step)
    }

    /// Record one piece of work, and leave the step if it was the last.
    fn settle(&mut self, index: usize, status: WorkStatus) -> Handled {
        self.work()[index].status = status;
        let Position::Working { step, work } = self.state.position.clone() else {
            return Ok(());
        };
        if work.iter().any(|w| w.status == WorkStatus::Running) {
            return Ok(());
        }
        let mut finished = Vec::new();
        let mut failed = Vec::new();
        for w in work {
            match w.status {
                WorkStatus::Finished { outcome, commit } => {
                    finished.push((w.agent, outcome, commit));
                }
                WorkStatus::Failed { reason } => failed.push((w.agent, reason)),
                WorkStatus::Running => {}
            }
        }
        if !failed.is_empty() {
            // Only agents get here: see `failed`.
            let agents = failed
                .into_iter()
                .filter_map(|(agent, reason)| Some((agent?, reason)))
                .collect();
            return self.give_up(&step, Why::AgentsFailed { agents });
        }
        let outcome = self.combined(&step, finished.iter().map(|(_, o, _)| o.as_str()))?;
        // One result about an unknown commit makes the whole step's unknown.
        let commit = finished
            .iter()
            .all(|(_, _, commit)| commit.is_some())
            .then(|| self.state.commit.clone())
            .flatten();
        let evidence = Evidence {
            outcome: outcome.clone(),
            commit,
            visit: self.state.visit,
            agents: finished
                .into_iter()
                .filter_map(|(agent, outcome, _)| Some((agent?, outcome)))
                .collect(),
            stale: false,
        };
        self.state.evidence.insert(step.clone(), evidence);
        self.leave(&step, &outcome, By::Engine)
    }

    /// The worst outcome, by the order the step's type lists them.
    fn combined<'o>(&self, step: &str, outcomes: impl Iterator<Item = &'o str>) -> Handled<String> {
        let known = self.step(step)?.outcomes().unwrap_or(&[]);
        outcomes
            .max_by_key(|o| known.iter().position(|k| k == o))
            .map(str::to_string)
            .ok_or_else(|| Ignored::NoSuchStep { step: step.into() })
    }

    fn answered(&mut self, action: &str, answer: &str) -> Handled {
        let unknown = || Ignored::UnknownOutcome {
            action: action.into(),
            outcome: answer.into(),
        };
        match self.state.position.clone() {
            Position::Gate { step, action: open } if open == action => {
                let gate = self.gate(&step)?;
                if !gate.on.contains_key(answer) {
                    return Err(unknown());
                }
                self.person_answered();
                if gate.approves_commit() && answer == APPROVE {
                    let missing = self.missing(&step);
                    if self.state.commit.is_none() || !missing.is_empty() {
                        // Does not count. Get what is missing, then ask again.
                        return match missing.first() {
                            // Nothing left to run without a person's say,
                            // and this is it: one round, for one step.
                            Some(first) if missing.iter().all(|s| self.used_up(s)) => {
                                self.enter(first, By::Person)
                            }
                            _ => self.open_gate(&step),
                        };
                    }
                }
                if gate.approves_commit() {
                    self.state.decision = Some(Decision {
                        gate: step.clone(),
                        answer: answer.into(),
                        commit: self.state.commit.clone(),
                        stale: false,
                    });
                }
                self.leave(&step, answer, By::Person)
            }
            Position::AskOwner { step, action: open } if open == action => match answer {
                STOP => {
                    self.state.position = Position::Stopped { step: Some(step) };
                    Ok(())
                }
                RETRY => match self.person_answered() {
                    Some(Problem {
                        why: Why::RoundsExhausted { .. },
                        ..
                    }) => self.enter(&step, By::Person),
                    // The round it failed in is already counted.
                    _ => self.begin(&step),
                },
                _ => Err(unknown()),
            },
            _ => Err(self.why_not(action)),
        }
    }

    /// A person has seen the problem, and allows the engine to repeat steps
    /// again. Returns the problem.
    fn person_answered(&mut self) -> Option<Problem> {
        self.state.rechecks = 0;
        self.state.problem.take()
    }

    // ----- helpers -----

    fn step(&self, name: &str) -> Handled<&'a Step> {
        let def: &'a Definition = self.def;
        def.steps
            .get(name)
            .ok_or_else(|| Ignored::NoSuchStep { step: name.into() })
    }

    fn gate(&self, name: &str) -> Handled<&'a GateStep> {
        match self.step(name)? {
            Step::Gate(gate) => Ok(gate),
            _ => Err(Ignored::NoSuchStep { step: name.into() }),
        }
    }

    fn missing(&self, gate: &str) -> Vec<String> {
        let mut needs = self.def.approval_needs(gate);
        needs.retain(|step| self.state.current_evidence(step).is_none());
        needs
    }

    /// Whether only a person can send the run to `step` again.
    fn used_up(&self, step: &str) -> bool {
        let limit = self.def.steps.get(step).and_then(Step::limit);
        limit.is_some_and(|(max, _)| self.rounds(step) >= self.allowed(step, max))
    }

    fn rounds(&self, step: &str) -> u32 {
        self.state.rounds.get(step).copied().unwrap_or(0)
    }

    /// `max_rounds` and what people granted beyond it.
    fn allowed(&self, step: &str, max: u32) -> u32 {
        let extra = self.state.extra_rounds.get(step).copied().unwrap_or(0);
        max.saturating_add(extra)
    }

    /// Take one of the repeats allowed before a person answers.
    fn recheck_allowed(&mut self) -> bool {
        let allowed = self.state.rechecks < MAX_RECHECKS;
        if allowed {
            self.state.rechecks += 1;
        }
        allowed
    }

    fn outdate(&mut self) {
        for evidence in self.state.evidence.values_mut() {
            evidence.stale = true;
        }
        if let Some(decision) = &mut self.state.decision {
            decision.stale = true;
        }
    }

    fn set_problem(&mut self, step: &str, why: Why) {
        self.state.problem = Some(Problem {
            step: step.into(),
            why,
        });
    }

    fn work(&mut self) -> &mut [Work] {
        match &mut self.state.position {
            Position::Working { work, .. } => work,
            _ => &mut [],
        }
    }

    /// The current step and the work `action` is the running attempt of.
    fn running(&self, action: &str) -> Handled<(String, usize)> {
        if let Position::Working { step, work } = &self.state.position
            && let Some(index) = work
                .iter()
                .position(|w| w.action == action && w.status == WorkStatus::Running)
        {
            return Ok((step.clone(), index));
        }
        Err(self.why_not(action))
    }

    /// Why an event cannot be for `action`.
    fn why_not(&self, action: &str) -> Ignored {
        let id = || action.to_string();
        if self.open_actions().contains(&id()) {
            return Ignored::WrongEvent { action: id() };
        }
        let settled = matches!(&self.state.position, Position::Working { work, .. }
            if work.iter().any(|w| w.action == action));
        if settled {
            Ignored::Duplicate { action: id() }
        } else if self.state.issued.contains(action) {
            Ignored::Late { action: id() }
        } else {
            Ignored::UnknownAction { action: id() }
        }
    }

    /// Actions still waiting for a result or an answer.
    fn open_actions(&self) -> Vec<String> {
        match &self.state.position {
            Position::Choosing { action, .. }
            | Position::Gate { action, .. }
            | Position::AskOwner { action, .. } => vec![action.clone()],
            Position::Working { work, .. } => work
                .iter()
                .filter(|w| w.status == WorkStatus::Running)
                .map(|w| w.action.clone())
                .collect(),
            _ => Vec::new(),
        }
    }

    fn cancel_open(&mut self) {
        let step = self.state.step().unwrap_or_default().to_string();
        for target in self.open_actions() {
            self.actions.push(Action {
                id: format!("cancel/{target}"),
                step: step.clone(),
                commit: self.state.commit.clone(),
                kind: ActionKind::Cancel { target },
            });
        }
    }

    /// Add an action. `visit` makes the id new, `what` tells apart the
    /// actions of one visit.
    fn issue(&mut self, step: &str, what: &str, kind: ActionKind) -> String {
        let id = format!("{}/{step}/{what}", self.state.visit);
        self.state.issued.insert(id.clone());
        self.actions.push(Action {
            id: id.clone(),
            step: step.into(),
            commit: self.state.commit.clone(),
            kind,
        });
        id
    }
}

fn agent_action(step: &AgentsStep, agent: &str) -> ActionKind {
    ActionKind::RunAgent {
        agent: agent.into(),
        access: step.access,
        report: step.report(),
        session: step.session.clone(),
    }
}
