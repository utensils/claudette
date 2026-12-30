//! Today's factory pipeline as a built-in definition, and the replay of one
//! task's history through it.
//!
//! [`Pipeline`] is what a factory's settings and a task's risk decide about
//! the definition. [`replay`] turns what is known to have happened
//! ([`Happened`]) into engine events and says where the run stands. Nothing
//! here reads a database or drives a factory: see [`shadow`](super::shadow).
//!
//! What the format has no word for:
//!
//! - **The lead.** What the pipeline leaves to the lead goes to the built-in
//!   gate, and the lead's next run on the task is its answer.
//! - **Auto-approval.** The run asks at `approve` either way: with
//!   auto-approval the factory answers for the owner, by a standing
//!   permission, which no step can state.
//! - **A review's reviewers and merge** are one agent, `reviewer`.
//! - **A loop's growth stops**, which ask the owner before the round limit.

use std::collections::BTreeMap;

use super::engine::apply;
use super::error::DefinitionError;
use super::event::Event;
use super::format::{
    APPROVE, ASK_OWNER, Access, AgentsStep, Defaults, Definition, EndStep, FORMAT_VERSION,
    FailurePolicy, GateStep, Outcomes, RETRY, Report, ScmStep, Step, Wait, outcome,
};
use super::state::{Position, RunState};
use super::validate::{MAX_ROUNDS, Workflow};
use crate::factory::review_rounds::LoopAnswer;
use crate::model::TaskStage;

const IMPLEMENT: &str = "implement";
const REVIEW: &str = "review";
const FIX: &str = "fix";
const ASK_ROUNDS: &str = "ask_rounds";
/// The gate where the task is approved.
const APPROVAL: &str = "approval";
const MERGE: &str = "merge";
const DONE: &str = "done";
const TAKEN_OVER: &str = "taken_over";
const REQUEST_CHANGES: &str = "request_changes";

/// The parts of the pipeline that differ between tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Pipeline {
    /// The review loop in force, if any.
    pub review_loop: Option<Loop>,
    /// Without a loop, whether a fix is reviewed again. When not, it goes to
    /// the owner as it is, as far as the definition says.
    pub review_fixes: bool,
    /// The lead merges once the task is approved, and finishes it.
    pub lead_merges: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Loop {
    /// Review rounds, not fixes, that run with nobody asked.
    pub auto_rounds: u32,
    /// Go on with the findings open after those, instead of asking.
    pub then_continue: bool,
}

impl Pipeline {
    pub fn workflow(&self) -> Result<Workflow, Vec<DefinitionError>> {
        Workflow::new(self.definition())
    }

    fn definition(&self) -> Definition {
        let after_last = match self.review_loop {
            None => ASK_OWNER,
            Some(Loop {
                then_continue: true,
                ..
            }) => APPROVAL,
            Some(_) => ASK_ROUNDS,
        };
        // The last review round has no fix after it, unless a person says so.
        let fixes = match self.review_loop {
            None => 1,
            Some(review_loop) => review_loop.auto_rounds.saturating_sub(1).min(MAX_ROUNDS),
        };
        let reviewed_again = self.review_loop.is_some() || self.review_fixes;
        let blocking = if fixes == 0 { after_last } else { FIX };
        let fixed = if reviewed_again { REVIEW } else { APPROVAL };
        let approved = if self.lead_merges { MERGE } else { DONE };

        let mut fix = worker(fixed);
        fix.session = Some(IMPLEMENT.into());
        if fixes > 0 {
            fix.max_rounds = Some(fixes);
            fix.exhausted = Some(after_last.into());
        }
        let review = AgentsStep {
            stage: TaskStage::InReview,
            access: Access::Read,
            report: Some(Report::Findings),
            ..agents(
                "reviewer",
                &[(outcome::CLEAN, APPROVAL), (outcome::BLOCKING, blocking)],
            )
        };
        let mut steps = vec![
            (IMPLEMENT, Step::Agents(worker(REVIEW))),
            (REVIEW, Step::Agents(review)),
            (FIX, Step::Agents(fix)),
            (
                APPROVAL,
                gate(
                    TaskStage::AwaitingApproval,
                    &[(APPROVE, approved), (REQUEST_CHANGES, FIX)],
                ),
            ),
            (DONE, end(TaskStage::Done)),
        ];
        if after_last == ASK_ROUNDS {
            let answers = [
                (LoopAnswer::RunRound.as_str(), FIX),
                (LoopAnswer::Accept.as_str(), APPROVAL),
                (LoopAnswer::TakeOver.as_str(), TAKEN_OVER),
            ];
            steps.push((ASK_ROUNDS, gate(TaskStage::InReview, &answers)));
            steps.push((TAKEN_OVER, end(TaskStage::InReview)));
        }
        if self.lead_merges {
            let merge = ScmStep {
                title: None,
                stage: TaskStage::AwaitingApproval,
                action: "merge".into(),
                needs_approval: true,
                on: on(&[("merged", DONE), ("conflict", ASK_OWNER)]),
            };
            steps.push((MERGE, Step::Scm(merge)));
        }
        Definition {
            version: FORMAT_VERSION,
            id: "factory-pipeline".into(),
            title: None,
            description: None,
            start: IMPLEMENT.into(),
            defaults: Defaults {
                // A run with no result is the lead's to look at.
                failed: FailurePolicy {
                    retry: 0,
                    then: ASK_OWNER.into(),
                },
            },
            steps: steps
                .into_iter()
                .map(|(name, step)| (name.to_string(), step))
                .collect(),
        }
    }
}

fn on(outcomes: &[(&str, &str)]) -> Outcomes {
    let pair = |(outcome, target): &(&str, &str)| (outcome.to_string(), target.to_string());
    outcomes.iter().map(pair).collect::<BTreeMap<_, _>>()
}

fn agents(agent: &str, outcomes: &[(&str, &str)]) -> AgentsStep {
    AgentsStep {
        title: None,
        stage: TaskStage::InFlight,
        agents: vec![agent.into()],
        choose: None,
        access: Access::Write,
        report: None,
        wait: Wait::All,
        combine: None,
        session: None,
        max_rounds: None,
        exhausted: None,
        on: on(outcomes),
    }
}

fn worker(completed: &str) -> AgentsStep {
    agents(
        "worker",
        &[
            (outcome::COMPLETED, completed),
            (outcome::BLOCKED, ASK_OWNER),
            (outcome::NEEDS_DECISION, ASK_OWNER),
        ],
    )
}

fn gate(stage: TaskStage, answers: &[(&str, &str)]) -> Step {
    Step::Gate(GateStep {
        title: None,
        stage,
        requires: None,
        on: on(answers),
    })
}

fn end(stage: TaskStage) -> Step {
    Step::End(EndStep { title: None, stage })
}

/// Something that happened to a task, oldest first. Settled work only: a task
/// with a run or a review round still out has nothing to compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Happened {
    /// An implement or fix run ended, with one of a worker's outcomes, or
    /// `None` when it gave no usable report.
    Worked {
        outcome: Option<&'static str>,
        /// The commit it left, or a name of its own when nobody recorded one.
        commit: String,
    },
    Reviewed(Review),
    /// The owner sent the task back with a note.
    ChangesRequested,
    /// The owner approved the task as it is now.
    Approved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Review {
    pub head: Head,
    /// `clean`, `blocking`, or `None` when the round gave neither.
    pub outcome: Option<&'static str>,
    /// The loop asked the owner because of a growth stop.
    pub growth_stop: bool,
    /// Several reviewers disagreed and no merge settled it.
    pub split: bool,
    /// The owner's answer to the loop's question.
    pub answer: Option<LoopAnswer>,
}

/// The commit a review was about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Head {
    At(String),
    /// Read, and git could not say.
    Unreadable,
    /// Older reviews have no record of it.
    NotRecorded,
}

/// Why the engine may stand somewhere else than the factory. Fixed words
/// only: these are logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Reason {
    /// The engine lets nobody approve work that no review covered. Today a
    /// fix that is not reviewed again goes to the owner as it is.
    NotReviewed,
    /// The format has no growth stops, so the engine goes on fixing.
    GrowthStop,
    /// Today the lead reads the owner's note and starts the fix.
    ChangeRequest,
    /// The engine takes the worst of a round's reviews. Today, without a
    /// merge, the newest one decides.
    SplitPanel,
    /// The engine does not count a review of a commit nobody could read.
    /// Today the owner is asked instead, after the plan.
    CommitUnknown,
    /// Today every fix run uses up the one fix round of a task without a
    /// loop, even one that finished a blocked implement run.
    FixAlreadyUsed,
    /// The lead or the owner did something the definition has no move for.
    OutsidePipeline,
    /// None of the above: look into it.
    Unexplained,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotReviewed => "no review covers the work",
            Self::GrowthStop => "the review loop stopped early because the change grew",
            Self::ChangeRequest => "the lead starts the fix the owner asked for",
            Self::SplitPanel => "the reviewers disagreed and nothing merged their reports",
            Self::CommitUnknown => "the reviewed commit could not be read",
            Self::FixAlreadyUsed => "an earlier fix run used up the only fix round",
            Self::OutsidePipeline => "the lead or the owner went around the pipeline",
            Self::Unexplained => "unexplained",
        }
    }
}

/// What the run waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Waits {
    ForReview,
    ForFix,
    /// For the task to be approved.
    ForApproval,
    /// Approved, and nothing left to do.
    Finished,
    /// For the lead, the owner or the first run: no move of the pipeline's.
    ForSomeone,
}

/// Where a replayed run stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Standing {
    pub waits: Waits,
    /// Why the factory may see it differently, when the history shows it.
    pub doubt: Option<Reason>,
}

/// The engine refused an event the replay built from its own state. That is a
/// bug here, not a difference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Refused;

/// Replay `history` through `workflow`, which a [`Pipeline`] made. Every item
/// becomes at most a few events, so this always ends.
pub(super) fn replay(workflow: &Workflow, history: &[Happened]) -> Result<Standing, Refused> {
    let mut run = Replay {
        workflow,
        state: RunState::new(Some("start".into())),
        doubt: None,
    };
    run.send(Event::Start)?;
    for item in history {
        match item {
            Happened::Worked { outcome, commit } => run.worked(*outcome, commit)?,
            Happened::Reviewed(review) => run.reviewed(review)?,
            Happened::ChangesRequested => {
                run.answer_at(APPROVAL, REQUEST_CHANGES)?;
                run.doubt = Some(Reason::ChangeRequest);
            }
            Happened::Approved => {
                if !run.answer_at(APPROVAL, APPROVE)? && run.working_on() != Some(REVIEW) {
                    run.doubt.get_or_insert(Reason::OutsidePipeline);
                }
            }
        }
    }
    Ok(Standing {
        waits: run.waits(),
        doubt: run.doubt,
    })
}

struct Replay<'a> {
    workflow: &'a Workflow,
    state: RunState,
    doubt: Option<Reason>,
}

impl Replay<'_> {
    fn send(&mut self, event: Event) -> Result<(), Refused> {
        let transition = apply(self.workflow, &self.state, &event);
        if transition.ignored.is_some() {
            return Err(Refused);
        }
        self.state = transition.state;
        Ok(())
    }

    /// The step whose agent the run waits for.
    fn working_on(&self) -> Option<&str> {
        match &self.state.position {
            Position::Working { step, .. } => Some(step),
            _ => None,
        }
    }

    /// The step the run asked the lead about.
    fn asked_about(&self) -> Option<&str> {
        match &self.state.position {
            Position::AskOwner { step, .. } => Some(step),
            _ => None,
        }
    }

    fn waits(&self) -> Waits {
        match &self.state.position {
            Position::Working { step, .. } if step == REVIEW => Waits::ForReview,
            Position::Working { step, .. } if step == FIX => Waits::ForFix,
            Position::Gate { step, .. } if step == APPROVAL => Waits::ForApproval,
            Position::Ended { step } if step == DONE => Waits::Finished,
            _ => Waits::ForSomeone,
        }
    }

    fn move_to(&mut self, commit: &str) -> Result<(), Refused> {
        if self.state.is_over() || self.state.commit.as_deref() == Some(commit) {
            return Ok(());
        }
        self.send(Event::CommitChanged {
            commit: Some(commit.into()),
        })
    }

    /// The lead's go-ahead, when it is about one of `steps`.
    fn retry(&mut self, steps: &[&str]) -> Result<(), Refused> {
        let Position::AskOwner { step, action } = &self.state.position else {
            return Ok(());
        };
        if !steps.contains(&step.as_str()) {
            return Ok(());
        }
        let action = action.clone();
        self.send(Event::Answered {
            action,
            answer: RETRY.into(),
        })
    }

    /// Answer gate `name`, if the run is there. Says whether it was.
    fn answer_at(&mut self, name: &str, answer: &str) -> Result<bool, Refused> {
        let Position::Gate { step, action } = &self.state.position else {
            return Ok(false);
        };
        if step != name {
            return Ok(false);
        }
        let action = action.clone();
        self.send(Event::Answered {
            action,
            answer: answer.into(),
        })?;
        Ok(true)
    }

    /// Give the current step's agent its result.
    fn settle(&mut self, outcome: Option<&str>, commit: Option<String>) -> Result<(), Refused> {
        let Position::Working { work, .. } = &self.state.position else {
            return Err(Refused);
        };
        let action = work.first().ok_or(Refused)?.action.clone();
        self.doubt = None;
        self.send(match outcome {
            Some(outcome) => Event::Finished {
                action,
                outcome: outcome.into(),
                commit,
            },
            None => Event::Failed {
                action,
                reason: "no usable report".into(),
            },
        })
    }

    fn worked(&mut self, outcome: Option<&'static str>, commit: &str) -> Result<(), Refused> {
        self.retry(&[IMPLEMENT, FIX])?;
        if matches!(self.working_on(), Some(IMPLEMENT | FIX)) {
            return self.settle(outcome, Some(commit.into()));
        }
        // Nobody was asked to work now, so all the engine sees is a commit.
        self.doubt = Some(Reason::OutsidePipeline);
        if outcome == Some(self::outcome::COMPLETED) {
            self.move_to(commit)?;
            // The lead worked on it instead of repeating a failed review.
            self.retry(&[REVIEW])?;
        }
        Ok(())
    }

    fn reviewed(&mut self, review: &Review) -> Result<(), Refused> {
        if let Head::At(head) = &review.head {
            self.move_to(head)?;
        }
        if self.asked_about() == Some(REVIEW) {
            self.retry(&[REVIEW])?;
        }
        if self.working_on() != Some(REVIEW) {
            self.doubt.get_or_insert(Reason::OutsidePipeline);
            return Ok(());
        }
        let commit = match &review.head {
            Head::At(head) => Some(head.clone()),
            Head::Unreadable => None,
            Head::NotRecorded => self.state.commit.clone(),
        };
        self.settle(review.outcome, commit)?;
        match self.working_on() {
            Some(REVIEW) => self.doubt = Some(Reason::CommitUnknown),
            Some(FIX) if review.growth_stop => self.doubt = Some(Reason::GrowthStop),
            Some(FIX) if review.split => self.doubt = Some(Reason::SplitPanel),
            _ => {}
        }
        let Some(answer) = review.answer else {
            return Ok(());
        };
        if !self.answer_at(ASK_ROUNDS, answer.as_str())?
            && answer == LoopAnswer::RunRound
            && self.working_on() == Some(FIX)
        {
            // Asked early, and told to do what the engine does anyway.
            self.doubt = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
