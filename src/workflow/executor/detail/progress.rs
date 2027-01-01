//! Where a run of a workflow has been, step by step.
//!
//! The engine gives the same states whenever the same events are replayed, so
//! that is how the way a run took is found. Nothing else stores it, and no
//! screen has to guess it from agents and commits.

use std::collections::BTreeMap;

use serde::Serialize;

use super::super::super::combine::CombinedReview;
use super::super::super::command::CommandResult;
use super::super::super::engine::apply;
use super::super::super::event::{Action, ActionKind, Event};
use super::super::super::format::{APPROVE, ASK_OWNER, Definition, Step, outcome};
use super::super::super::state::{Position, Problem, RunState, Why, WorkStatus};
use super::super::super::store::LoadedRun;
use super::super::super::validate::check_roster;
use super::super::{Done, context, output};
use super::combined_review;
use super::pull_request::{self, PullRequestShown};
use crate::db::Database;
use crate::model::workflow::{WorkflowRun, WorkflowRunAgent};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    NotReached,
    Running,
    /// It waits for the owner's answer.
    NeedsOwner,
    Done,
    /// It failed, or found problems.
    Problem,
    /// The commit moved while it was at work, so it began again.
    Replaced,
    /// The run ended before the step did.
    Stopped,
}

/// A step of the definition as it stands now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepState {
    pub step: String,
    pub status: StepStatus,
    /// How often it began. 0 when it was not reached.
    pub round: u32,
    /// For a step with `max_rounds`. `round` can be higher: one that begins
    /// again because the commit moved spends none.
    pub rounds: Option<Rounds>,
    /// Its last result, or the owner's last answer at a gate.
    pub outcome: Option<String>,
    pub commit: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

/// As the engine counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Rounds {
    pub used: u32,
    /// `max_rounds`, and what the owner allowed beyond it.
    pub limit: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VisitKind {
    /// The step itself: its agents, its command, or a gate's question.
    Step,
    /// The run asked the owner how to go on with the step.
    AskOwner,
}

/// One time the run was at a step.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StepVisit {
    /// Matches `WorkflowRunAgent::visit`, and the start of an action's id.
    /// Grows, with gaps.
    pub visit: u32,
    pub step: String,
    pub kind: VisitKind,
    /// 1 the first time the step began.
    pub round: u32,
    pub status: StepStatus,
    /// The result or the owner's answer.
    pub outcome: Option<String>,
    /// Where the run went from here: a step, or `ask_owner`. `None` while it
    /// is here, and when it stopped here. Not always where the definition
    /// sends the outcome: a step that needs an approval first leads to its
    /// gate, and one out of rounds to its `exhausted`.
    pub next: Option<String>,
    /// `false` for an approval that did not count, because a result was
    /// missing or nobody knew the commit. The run took the outcome's line only
    /// if it counted and `next` is where the line goes.
    pub counted: bool,
    /// Where the branch was when the visit ended, or is now.
    pub commit: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
    /// What went wrong, or why the owner was asked.
    pub problem: Option<Problem>,
    /// For a gate: what the owner was shown.
    pub shown: Option<Shown>,
    /// What its reviewers found, as `RunDetail::combined` but for this visit.
    pub combined: Option<CombinedReview>,
    /// For a command step that ended.
    pub command: Option<CommandShown>,
    /// For a step that opens a pull request, from its beginning.
    pub pull_request: Option<PullRequestShown>,
}

/// How much of a command's output is in a [`StepVisit`].
pub const SHOWN_OUTPUT_BYTES: usize = 16 * 1024;

/// A command's result, with the end of what it printed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandShown {
    /// Its `output.dropped_bytes` counts all that is not in `output.text`.
    #[serde(flatten)]
    pub result: CommandResult,
    /// More of the output is kept: [`super::command_output`] has it.
    pub more_output: bool,
    /// What to ask for it with.
    pub action_id: String,
}

impl CommandShown {
    fn new(result: CommandResult, action_id: String) -> Self {
        let more_output = result.output.text.len() > SHOWN_OUTPUT_BYTES;
        Self {
            result: CommandResult {
                output: result.output.end(SHOWN_OUTPUT_BYTES),
                ..result
            },
            more_output,
            action_id,
        }
    }
}

/// What a gate lays before the owner.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Shown {
    /// The plan nobody worked by yet.
    pub plan: Option<String>,
    /// Every result about the commit of the question.
    pub results: Vec<StepResult>,
    /// The steps whose result about it is missing. While there are any,
    /// `approve` runs them again rather than approving.
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepResult {
    pub step: String,
    pub outcome: String,
    pub commit: Option<String>,
    /// The visit it came from.
    pub visit: u32,
}

/// Every visit of the run, oldest first. `None` if the events do not lead to
/// the state the run has: a way it did not take is worse than none.
pub(super) fn history(
    db: &Database,
    run: &WorkflowRun,
    loaded: &LoadedRun,
    agents: &[WorkflowRunAgent],
) -> Done<Option<Vec<StepVisit>>> {
    // The commit the run began at is kept nowhere but here. Without an action
    // it never moved.
    let first = db.first_workflow_action(&run.id)?.and_then(Result::ok);
    let first = first.and_then(|text| serde_json::from_str::<Action>(&text).ok());
    let began = first.map_or_else(|| loaded.state.commit.clone(), |action| action.commit);
    let mut events = Vec::new();
    for (event, at) in db.workflow_events_with_time(&run.id)? {
        let event = event.ok().and_then(|text| serde_json::from_str(&text).ok());
        let Some(event) = event else { return Ok(None) };
        events.push((event, at));
    }
    let Some(mut visits) = replay(loaded, agents, began, &events) else {
        return Ok(None);
    };
    if let (Some(ended), Some(last)) = (&run.ended_at, visits.last_mut())
        && last.finished_at.is_none()
    {
        // Something other than the workflow ended the run.
        last.finished_at = Some(ended.clone());
        last.status = StepStatus::Stopped;
    }
    let steps = &loaded.workflow.definition().steps;
    for visit in &mut visits {
        visit.combined = combined_review(agents, visit.visit);
        if visit.kind != VisitKind::Step {
            continue;
        }
        let action = || format!("{}/{}/run/1", visit.visit, visit.step);
        match steps.get(&visit.step) {
            Some(Step::Command(_)) => {
                let action = action();
                let result = output::of_action(db, &run.id, &action)?;
                visit.command = result.map(|result| CommandShown::new(result, action));
            }
            Some(Step::Scm(_)) => {
                visit.pull_request = pull_request::of_action(db, &run.id, &action())?;
            }
            _ => {}
        }
    }
    Ok(Some(visits))
}

fn replay(
    loaded: &LoadedRun,
    agents: &[WorkflowRunAgent],
    began: Option<String>,
    events: &[(Event, String)],
) -> Option<Vec<StepVisit>> {
    let mut walk = Walk {
        loaded,
        agents,
        state: RunState::new(began),
        visits: Vec::new(),
    };
    for (event, at) in events {
        walk.take(event, at);
    }
    (walk.state == loaded.state).then_some(walk.visits)
}

struct Walk<'a> {
    loaded: &'a LoadedRun,
    agents: &'a [WorkflowRunAgent],
    state: RunState,
    visits: Vec<StepVisit>,
}

impl Walk<'_> {
    fn take(&mut self, event: &Event, at: &str) {
        let next = apply(&self.loaded.workflow, &self.state, event);
        if next.ignored.is_some() {
            return;
        }
        let before = std::mem::replace(&mut self.state, next.state);
        let moved = self.state.visit != before.visit;
        let commit = self.state.commit.clone();
        if let Some(open) = self.visits.last_mut()
            && open.finished_at.is_none()
        {
            open.commit = commit;
            if moved || self.state.is_over() {
                close(
                    self.loaded.workflow.definition(),
                    open,
                    event,
                    &before,
                    &self.state,
                );
                open.finished_at = Some(at.into());
            }
        }
        if moved {
            self.open(&next.actions, at);
        }
    }

    /// Begin the visit the state is at.
    fn open(&mut self, actions: &[Action], at: &str) {
        let Some(step) = self.state.step().map(str::to_string) else {
            return;
        };
        let (kind, status) = match &self.state.position {
            Position::AskOwner { .. } => (VisitKind::AskOwner, StepStatus::NeedsOwner),
            Position::Gate { .. } => (VisitKind::Step, StepStatus::NeedsOwner),
            Position::Ended { .. } => (VisitKind::Step, StepStatus::Done),
            _ => (VisitKind::Step, StepStatus::Running),
        };
        let asked = actions.iter().find_map(|a| match &a.kind {
            ActionKind::AskOwner {
                missing, problem, ..
            } => Some((missing.clone(), problem.clone())),
            _ => None,
        });
        let (missing, problem) = asked.unwrap_or_default();
        let gate = matches!(self.state.position, Position::Gate { .. });
        let shown = gate.then(|| self.shown(missing));
        let same = |v: &&StepVisit| v.kind == VisitKind::Step && v.step == step;
        let earlier = self.visits.iter().filter(same).count();
        let round = match kind {
            VisitKind::Step => earlier + 1,
            VisitKind::AskOwner => earlier,
        };
        self.visits.push(StepVisit {
            visit: self.state.visit,
            step,
            kind,
            round: u32::try_from(round).unwrap_or(u32::MAX),
            status,
            outcome: None,
            next: None,
            counted: true,
            commit: self.state.commit.clone(),
            started_at: at.into(),
            finished_at: self.state.is_over().then(|| at.into()),
            problem,
            shown,
            combined: None,
            command: None,
            pull_request: None,
        });
    }

    fn shown(&self, missing: Vec<String>) -> Shown {
        let current = |step: &String| {
            let evidence = self.state.current_evidence(step)?;
            Some(StepResult {
                step: step.clone(),
                outcome: evidence.outcome.clone(),
                commit: evidence.commit.clone(),
                visit: evidence.visit,
            })
        };
        let plan = context::plan_asked_about(
            self.loaded.workflow.definition(),
            self.agents,
            self.state.visit,
        );
        // In the order they ran, not by the steps' ids.
        let mut results: Vec<_> = self.state.evidence.keys().filter_map(current).collect();
        results.sort_by_key(|result| result.visit);
        Shown {
            plan: plan.map(str::to_string),
            results,
            missing,
        }
    }
}

/// How `visit` ended with `event`, which took the run from `before` to `after`.
/// Read from the event: `after.problem` may already be about the next step.
fn close(
    def: &Definition,
    visit: &mut StepVisit,
    event: &Event,
    before: &RunState,
    after: &RunState,
) {
    visit.next = match &after.position {
        Position::AskOwner { .. } => Some(ASK_OWNER.into()),
        Position::Stopped { .. } => None,
        _ => after.step().map(str::to_string),
    };
    let why = match event {
        Event::Answered { answer, .. } => {
            visit.status = StepStatus::Done;
            visit.outcome = Some(answer.clone());
            visit.counted = counts(def, &visit.step, answer, before);
            return;
        }
        Event::Stop => {
            visit.status = StepStatus::Stopped;
            return;
        }
        Event::Finished { commit, .. } => {
            let result = after.evidence.get(&visit.step);
            if let Some(result) = result.filter(|e| e.visit == visit.visit) {
                visit.status = of_outcome(&result.outcome);
                visit.outcome = Some(result.outcome.clone());
                return;
            }
            if commit.is_some() && *commit != before.commit {
                visit.status = StepStatus::Replaced;
                return;
            }
            // The last one to finish, after another gave nothing.
            Why::AgentsFailed {
                agents: failed(before, None),
            }
        }
        Event::Failed { action, reason } => why_failed(before, action, reason),
        Event::CommitFailed { reason, .. } => Why::CommitFailed {
            reason: reason.clone(),
        },
        Event::AgentsChosen { agents, .. } => {
            let Some(Step::Agents(step)) = def.steps.get(&visit.step) else {
                return;
            };
            match check_roster(&visit.step, step, agents) {
                Ok(()) => return,
                Err(e) => Why::ChoiceFailed {
                    reason: e.to_string(),
                },
            }
        }
        Event::CommitChanged { .. } | Event::ChooseAgain { .. } => {
            visit.status = StepStatus::Replaced;
            return;
        }
        Event::Start | Event::Unknown => return,
    };
    visit.status = StepStatus::Problem;
    visit.problem = Some(Problem {
        step: visit.step.clone(),
        why,
    });
}

fn of_outcome(result: &str) -> StepStatus {
    match result {
        outcome::BLOCKING | outcome::FAILED | outcome::BLOCKED | outcome::NEEDS_DECISION => {
            StepStatus::Problem
        }
        _ => StepStatus::Done,
    }
}

/// Whether the engine took `answer` at `gate` for what it says. An approval of
/// a commit does not count while the commit is unknown or a result is missing.
fn counts(def: &Definition, gate: &str, answer: &str, before: &RunState) -> bool {
    let approves = matches!(before.position, Position::Gate { .. })
        && answer == APPROVE
        && matches!(def.steps.get(gate), Some(Step::Gate(gate)) if gate.approves_commit());
    let has = |step: &String| before.current_evidence(step).is_some();
    !approves || (before.commit.is_some() && def.approval_needs(gate).iter().all(has))
}

fn why_failed(before: &RunState, action: &str, reason: &str) -> Why {
    let reason = reason.to_string();
    let Position::Working { work, .. } = &before.position else {
        return Why::ChoiceFailed { reason };
    };
    let agent = work.iter().find(|w| w.action == action);
    match agent.and_then(|w| w.agent.clone()) {
        Some(agent) => Why::AgentsFailed {
            agents: failed(before, Some((agent, reason))),
        },
        None => Why::ActionFailed { reason },
    }
}

/// The agents of the step that gave nothing, each with its reason.
fn failed(before: &RunState, last: Option<(String, String)>) -> BTreeMap<String, String> {
    let Position::Working { work, .. } = &before.position else {
        return last.into_iter().collect();
    };
    let earlier = work.iter().filter_map(|w| match &w.status {
        WorkStatus::Failed { reason } => Some((w.agent.clone()?, reason.clone())),
        _ => None,
    });
    earlier.chain(last).collect()
}

/// How each step of the definition stands after `history`.
pub(super) fn steps(
    definition: &Definition,
    state: &RunState,
    history: &[StepVisit],
) -> Vec<StepState> {
    let count = |of: &BTreeMap<String, u32>, step: &str| of.get(step).copied().unwrap_or(0);
    let rounds = |step: &String| {
        let (max, _) = definition.steps.get(step)?.limit()?;
        Some(Rounds {
            used: count(&state.rounds, step),
            limit: max.saturating_add(count(&state.extra_rounds, step)),
        })
    };
    let of_step = |step: &String| {
        let mut visits = history.iter().rev().filter(|v| v.step == *step);
        let asking = visits.clone().next().filter(|v| {
            // The step is what the owner is asked about.
            v.kind == VisitKind::AskOwner && v.finished_at.is_none()
        });
        let last = visits.find(|v| v.kind == VisitKind::Step);
        StepState {
            step: step.clone(),
            status: match (asking, last) {
                (Some(_), _) => StepStatus::NeedsOwner,
                (None, Some(last)) => last.status,
                (None, None) => StepStatus::NotReached,
            },
            round: last.map_or(0, |v| v.round),
            rounds: rounds(step),
            outcome: last.and_then(|v| v.outcome.clone()),
            commit: last.and_then(|v| v.commit.clone()),
            started_at: last.map(|v| v.started_at.clone()),
            finished_at: last.and_then(|v| v.finished_at.clone()),
        }
    };
    definition.steps.keys().map(of_step).collect()
}

#[cfg(test)]
mod tests;
