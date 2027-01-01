//! A run as a screen shows it: what is stored, and what follows from it.

use serde::{Deserialize, Serialize};

use super::super::catalog::WorkflowSource;
use super::super::combine::{CombineOptions, CombinedReview, ReviewerResult, combine};
use super::super::command::CommandOutput;
use super::super::engine;
use super::super::format::{Definition, RETRY, STOP, Step};
use super::super::pull_request::OpenedPullRequest;
use super::super::routing::Choice;
use super::super::state::{Position, Problem};
use super::super::store;
use super::bot::BotCopy;
use super::{Done, output, warn};
use crate::bots::AnswerFormat;
use crate::db::Database;
use crate::model::ReviewerReport;
use crate::model::workflow::{
    OwnerAnswer, WorkflowAgentStatus, WorkflowRun, WorkflowRunAgent, WorkflowRunStatus,
};

pub mod active;
pub mod progress;
pub mod pull_request;

use progress::{StepState, StepVisit};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunDetail {
    #[serde(flatten)]
    pub run: WorkflowRun,
    /// Every try of every agent, in the order they were asked for.
    pub agents: Vec<WorkflowRunAgent>,
    /// What the run asks the owner.
    pub question: Option<Question>,
    /// The findings of a step with several reviewers, once every one of them
    /// answered about the same commit.
    pub combined: Option<CombinedReview>,
    /// The plugin's choice the newest agents come from. `None` for a run whose
    /// workflow names its bots, and while there is no choice for the present
    /// commit.
    pub choice: Option<Choice>,
    /// What the owner answered so far, with what they wrote.
    pub answers: Vec<OwnerAnswer>,
    /// `None` for bots called from a chat, which then also have no steps.
    pub workflow: Option<RunWorkflow>,
    /// Where the run is now: the step at work, the gate, or the step the run
    /// asks about. `None` once it is over.
    pub current_step: Option<String>,
    /// Whether the owner is certain to be asked before the run gets to a source
    /// control step, from where it is now. `false` when it may get there
    /// without asking, such as while an approval stands for the commit. `None`
    /// when it cannot get to one, or is over.
    pub asks_before_push: Option<bool>,
    /// Every step of the definition, also those not reached. Empty, as is
    /// `history`, if the events of the run do not add up.
    pub steps: Vec<StepState>,
    /// Every time the run was at a step, oldest first.
    pub history: Vec<StepVisit>,
    /// The last pull request the run opened, or found open at its commit. How
    /// far one is on its way is in the step's visit.
    pub pull_request: Option<OpenedPullRequest>,
}

/// The workflow as it was when the run began, whatever became of it since.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunWorkflow {
    pub source: WorkflowSource,
    pub id: String,
    pub title: Option<String>,
    /// With the commands the owner gave at the start.
    pub definition: Definition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    /// Goes back with the answer, so that it cannot answer a later question.
    pub action_id: String,
    pub answers: Vec<String>,
    /// Names the agents that gave no answer, with each one's reason.
    pub problem: Option<Problem>,
}

pub fn run_detail(db: &Database, run: WorkflowRun) -> Done<RunDetail> {
    let agents = db.list_workflow_run_agents(&run.id)?;
    let question = match run.status {
        WorkflowRunStatus::NeedsOwner => question(db, &run.id),
        _ => None,
    };
    let mut detail = RunDetail {
        question,
        combined: newest_combined(&agents),
        choice: choice(db, &run.id)?,
        answers: db.list_workflow_answers(&run.id)?,
        agents,
        run,
        workflow: None,
        current_step: None,
        asks_before_push: None,
        steps: Vec::new(),
        history: Vec::new(),
        pull_request: None,
    };
    add_workflow(db, &mut detail)?;
    Ok(detail)
}

/// Everything kept of what a command printed. `action_id` is the one of its
/// [`progress::CommandShown`]. `None` when there is no such command, or nothing
/// of it is kept.
pub fn command_output(db: &Database, run_id: &str, action_id: &str) -> Done<Option<CommandOutput>> {
    let result = output::of_action(db, run_id, action_id)?;
    Ok(result.map(|result| result.output))
}

/// Nothing is added to a run that cannot be read: its agents, and why it ended,
/// are still worth showing.
fn add_workflow(db: &Database, detail: &mut RunDetail) -> Done {
    let mut loaded = match store::load(db, &detail.run.id) {
        Ok(loaded) => loaded,
        Err(e) => {
            warn(&detail.run.id, "could not read a run's workflow", &e);
            // That may just have ended it.
            if let Some(now) = db.get_workflow_run(&detail.run.id)? {
                detail.question = detail.question.take().filter(|_| now.ended_at.is_none());
                detail.agents = db.list_workflow_run_agents(&now.id)?;
                detail.run = now;
            }
            return Ok(());
        }
    };
    let Some(source) = loaded.origin.as_ref().map(|o| o.source) else {
        return Ok(());
    };
    let mut history = progress::history(db, &detail.run, &loaded, &detail.agents)?;
    if history.is_none() {
        // It may have gone on between the two reads.
        loaded = store::load(db, &detail.run.id)?;
        history = progress::history(db, &detail.run, &loaded, &detail.agents)?;
    }
    let definition = loaded.workflow.definition();
    if let Some(history) = history {
        detail.steps = progress::steps(definition, &loaded.state, &history);
        let mut opened = history.iter().rev().filter_map(|v| v.pull_request.as_ref());
        detail.pull_request = opened.find_map(|p| p.pull_request.clone());
        detail.history = history;
    } else {
        let message = "its events do not lead to its state".into();
        let error = store::StoreError::Inconsistent { message };
        warn(&detail.run.id, "a run has no history to show", &error);
    }
    if detail.run.ended_at.is_none() {
        detail.asks_before_push = engine::asks_before_push(definition, &loaded.state);
        detail.current_step = loaded.state.step().map(str::to_string);
    }
    detail.workflow = Some(RunWorkflow {
        source,
        id: definition.id.clone(),
        title: definition.title.clone(),
        definition: definition.clone(),
    });
    Ok(())
}

fn choice(db: &Database, run_id: &str) -> Done<Option<Choice>> {
    let stored = db.last_workflow_choice(run_id)?;
    // A failure keeps only the plugin, which is no choice.
    Ok(stored.and_then(|json| serde_json::from_str(&json).ok()))
}

/// `None` as well when it cannot be read: the run's agents are still worth
/// showing.
fn question(db: &Database, run_id: &str) -> Option<Question> {
    let run = match store::load(db, run_id) {
        Ok(run) => run,
        Err(e) => {
            warn(run_id, "could not read a run's question", &e);
            return None;
        }
    };
    // The same answers the engine offers and takes.
    let (action_id, answers) = match run.state.position {
        Position::AskOwner { action, .. } => (action, vec![RETRY.into(), STOP.into()]),
        Position::Gate { step, action } => match run.workflow.definition().steps.get(&step)? {
            Step::Gate(gate) => (action, gate.on.keys().cloned().collect()),
            _ => return None,
        },
        _ => return None,
    };
    Some(Question {
        action_id,
        answers,
        problem: run.state.problem,
    })
}

/// The combined findings of the step the run is at or ended with.
fn newest_combined(agents: &[WorkflowRunAgent]) -> Option<CombinedReview> {
    combined_review(agents, agents.iter().map(|a| a.visit).max()?)
}

/// The combined findings of the agents of one visit.
///
/// Only when there are several reviewers and every one of them answered, all
/// about one commit that had not moved when they did. A missing review could be
/// the one with the finding, and an answer about an earlier commit says nothing
/// about this one.
fn combined_review(agents: &[WorkflowRunAgent], visit: u32) -> Option<CombinedReview> {
    let mut newest: Vec<&WorkflowRunAgent> = Vec::new();
    for agent in agents.iter().filter(|a| a.visit == visit) {
        match newest.iter_mut().find(|a| a.bot == agent.bot) {
            Some(known) if known.attempt > agent.attempt => {}
            Some(known) => *known = agent,
            None => newest.push(agent),
        }
    }
    if newest.len() < 2 {
        return None;
    }
    // One that could not be read is not the same as another.
    let commit = Some(newest[0].commit.as_ref()?);
    let results = newest.iter().map(|agent| {
        let current = agent.commit.as_ref() == commit && agent.result_commit.as_ref() == commit;
        if agent.status != WorkflowAgentStatus::Finished || !current {
            return None;
        }
        let copy = BotCopy::read(&agent.bot_config).ok()?;
        if copy.bot.answer_format != AnswerFormat::Findings {
            return None;
        }
        let report = ReviewerReport::deserialize(agent.report.as_ref()?).ok()?;
        Some(ReviewerResult {
            // Unique within a run: the run's bots are kept by it.
            reviewer: agent.bot.clone(),
            report: Some(report),
        })
    });
    let results: Vec<ReviewerResult> = results.collect::<Option<_>>()?;
    let options = CombineOptions {
        round: newest[0].round,
        blocking: None,
        // Earlier rounds were about another commit, or lacked a review.
        previous: &[],
    };
    Some(combine(&results, &options))
}
