//! What an agent of a workflow needs to know from the steps before it.
//!
//! **Only what is open.** A review's findings, a failed command and the
//! owner's words are for the step that deals with them. They are dealt with,
//! and not told again, once one of these gave its result after them:
//!
//! - a step that writes, unless its bot was blocked or needs a decision;
//! - a step that makes a plan, because the plan takes them up;
//! - the step that is told.
//!
//! An agent that only committed what a bot did earlier counts from that bot's
//! visit, so what the owner wrote with a `retry` reaches the next bot.
//!
//! **A review is told no findings**, neither another's nor its own from before.
//! It gets the whole change and judges for itself, so that its verdict does not
//! follow from the last one. A failed command is no verdict, and it is told.
//!
//! A result only counts with the run's present state in hand: a review that
//! was repeated has its newest result there, so an older one is never seen.
//! [`Evidence::stale`](super::super::state::Evidence) says something else (the
//! commit moved, or a step that writes began), and is true of the very
//! findings that step is about to fix.

use std::collections::HashMap;

use super::super::combine::{CombineOptions, CombinedFinding, ReviewerResult, combine};
use super::super::command::CommandResult;
use super::super::format::{APPROVE, Definition, Report, Step, outcome};
use super::super::pull_request::text::Planned;
use super::super::store::LoadedRun;
use super::Done;
use super::output;
use crate::db::Database;
use crate::model::ReviewerReport;
use crate::model::workflow::{OwnerAnswer, WorkflowAgentStatus, WorkflowRunAgent};
use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Told {
    pub plan: Option<Plan>,
    pub findings: Vec<Findings>,
    pub commands: Vec<FailedCommand>,
    /// What the owner wrote, oldest first.
    pub comments: Vec<OwnerAnswer>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Plan {
    pub text: String,
    pub stands: PlanStands,
    /// The visit it was written at, or approved at.
    pub since: u32,
    /// What the owner wrote when they approved it.
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlanStands {
    Approved,
    /// No gate asked about it.
    NotAsked,
    /// Only a step that makes plans is told one of these.
    SentBack,
}

/// The findings that block, of one review step, joined from its reviewers.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Findings {
    pub step: String,
    pub commit: Option<String>,
    pub findings: Vec<CombinedFinding>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct FailedCommand {
    pub step: String,
    pub run: Vec<String>,
    /// `None` when nothing is kept.
    pub result: Option<CommandResult>,
}

/// The visit an action belongs to: its id starts with it.
fn visit_of(action: &str) -> u32 {
    let visit = action.split_once('/').and_then(|(v, _)| v.parse().ok());
    visit.unwrap_or(0)
}

/// Everything open for `row`'s agent. `rows` are all of the run's.
pub(super) fn told(
    db: &Database,
    run: &LoadedRun,
    rows: &[WorkflowRunAgent],
    row: &WorkflowRunAgent,
) -> Done<Told> {
    let answers = db.list_workflow_answers(&row.run_id)?;
    let gathering = Gathering {
        run,
        rows,
        row,
        worked: db.workflow_work_visits(&row.run_id)?,
    };
    let plan = gathering.plan(&answers);
    let with_plan = |a: &OwnerAnswer| {
        let known = plan.as_ref();
        known.is_some_and(|p| p.comment.is_some() && p.since == visit_of(&a.action_id))
    };
    let mut comments = answers.clone();
    comments.retain(|a| {
        a.comment.is_some() && !with_plan(a) && gathering.is_open(visit_of(&a.action_id))
    });
    Ok(Told {
        findings: gathering.findings(),
        commands: gathering.commands(db)?,
        comments,
        plan,
    })
}

fn newest_plan_before<'a>(
    definition: &Definition,
    rows: &'a [WorkflowRunAgent],
    visit: u32,
) -> Option<&'a WorkflowRunAgent> {
    rows.iter().rev().filter(|r| r.visit < visit).find(|r| {
        let step = definition.steps.get(&r.step);
        matches!(step, Some(Step::Agents(step)) if step.report() == Report::Plan)
            && r.status == WorkflowAgentStatus::Finished
    })
}

/// The plan a gate at `visit` asks about: the newest one, unless somebody
/// worked by it already and the gate asks about that work.
pub(super) fn plan_asked_about<'a>(
    definition: &Definition,
    rows: &'a [WorkflowRunAgent],
    visit: u32,
) -> Option<&'a str> {
    let newest = newest_plan_before(definition, rows, visit)?;
    let mut since = (rows.iter()).filter(|r| newest.visit < r.visit && r.visit < visit);
    match since.any(|r| definition.steps.get(&r.step).is_some_and(Step::writes)) {
        true => None,
        false => plan_text(newest),
    }
}

/// The last plan somebody made, whether it was worked by or not, and what the
/// owner wrote after it when they sent the work back. Not what came with an
/// approval or with a `retry`.
pub(super) fn planned(
    definition: &Definition,
    rows: &[WorkflowRunAgent],
    answers: Vec<OwnerAnswer>,
) -> Planned {
    // One the owner sent back is followed by another before the run goes on.
    let newest = newest_plan_before(definition, rows, u32::MAX);
    let since = newest.map_or(0, |row| row.visit);
    let sent_back = |a: &OwnerAnswer| {
        let Some(Step::Gate(gate)) = definition.steps.get(&a.step) else {
            return false;
        };
        let to = gate.on.get(&a.answer);
        let to = to.and_then(|to| definition.steps.get(to));
        a.answer != APPROVE && to.is_some_and(Step::writes) && visit_of(&a.action_id) > since
    };
    let notes = answers.into_iter().filter(|a| sent_back(a));
    Planned {
        plan: newest.and_then(plan_text).map(str::to_string),
        notes: notes.filter_map(|a| a.comment).collect(),
    }
}

fn plan_text(row: &WorkflowRunAgent) -> Option<&str> {
    row.report.as_ref()?.get("plan")?.as_str()
}

struct Gathering<'a> {
    run: &'a LoadedRun,
    rows: &'a [WorkflowRunAgent],
    row: &'a WorkflowRunAgent,
    /// The visit an agent's work is from, if it is an earlier one.
    worked: HashMap<String, u32>,
}

impl Gathering<'_> {
    fn step(&self, name: &str) -> Option<&Step> {
        self.run.workflow.definition().steps.get(name)
    }

    fn report_of(&self, step: &str) -> Option<Report> {
        match self.step(step)? {
            Step::Agents(step) => Some(step.report()),
            _ => None,
        }
    }

    /// Whether what came at `visit` was not dealt with before this agent.
    fn is_open(&self, visit: u32) -> bool {
        let after = |r: &WorkflowRunAgent| {
            let worked = self.worked.get(&r.action_id).copied();
            visit < worked.unwrap_or(r.visit) && r.visit < self.row.visit
        };
        let mut later = self.rows.iter().filter(|r| after(r));
        visit < self.row.visit && !later.any(|r| self.deals_with_it(r))
    }

    fn deals_with_it(&self, r: &WorkflowRunAgent) -> bool {
        if !self.gave_result(r.visit) {
            return false;
        }
        if self.step(&r.step).is_some_and(Step::writes) {
            let not_done = [outcome::BLOCKED, outcome::NEEDS_DECISION];
            return r.outcome.as_deref().is_some_and(|o| !not_done.contains(&o));
        }
        r.step == self.row.step || self.report_of(&r.step) == Some(Report::Plan)
    }

    /// Whether every bot of the visit answered, at its last try.
    fn gave_result(&self, visit: u32) -> bool {
        let here = || self.rows.iter().filter(|r| r.visit == visit);
        let finished = |r: &WorkflowRunAgent| r.status == WorkflowAgentStatus::Finished;
        here().all(|r| here().any(|t| t.bot == r.bot && finished(t)))
    }

    fn findings(&self) -> Vec<Findings> {
        if self.report_of(&self.row.step) == Some(Report::Findings) {
            return Vec::new();
        }
        let evidence = self.run.state.evidence.iter().filter(|(step, e)| {
            self.report_of(step) == Some(Report::Findings)
                && e.outcome == outcome::BLOCKING
                && self.is_open(e.visit)
        });
        let of_step = evidence.map(|(step, e)| {
            let there = self.rows.iter().filter(|r| r.visit == e.visit);
            let results: Vec<ReviewerResult> = there
                .filter(|r| r.status == WorkflowAgentStatus::Finished)
                .filter_map(|r| {
                    Some(ReviewerResult {
                        reviewer: r.bot.clone(),
                        report: Some(ReviewerReport::deserialize(r.report.as_ref()?).ok()?),
                    })
                })
                .collect();
            let options = CombineOptions {
                round: 1,
                blocking: None,
                previous: &[],
            };
            let mut findings = combine(&results, &options).findings;
            findings.retain(|f| f.blocking);
            Findings {
                step: step.clone(),
                commit: e.commit.clone(),
                findings,
            }
        });
        of_step.filter(|f| !f.findings.is_empty()).collect()
    }

    fn commands(&self, db: &Database) -> Done<Vec<FailedCommand>> {
        let mut failed = Vec::new();
        for (name, e) in &self.run.state.evidence {
            let Some(Step::Command(step)) = self.step(name) else {
                continue;
            };
            if e.outcome != outcome::FAILED || !self.is_open(e.visit) {
                continue;
            }
            let action = format!("{}/{name}/run/1", e.visit);
            failed.push(FailedCommand {
                step: name.clone(),
                run: step.run.clone(),
                result: output::of_action(db, &self.row.run_id, &action)?,
            });
        }
        Ok(failed)
    }

    /// The newest plan the owner approved, or was never asked about. For a step
    /// that makes plans, the newest one.
    fn plan(&self, answers: &[OwnerAnswer]) -> Option<Plan> {
        let plans = self.report_of(&self.row.step) == Some(Report::Plan);
        let earlier = self.rows.iter().rev().filter(|r| {
            r.visit < self.row.visit
                && r.status == WorkflowAgentStatus::Finished
                && self.report_of(&r.step) == Some(Report::Plan)
        });
        let mut earlier = earlier.filter_map(|r| {
            let text = plan_text(r)?.to_string();
            let answer = answers.iter().find(|a| {
                visit_of(&a.action_id) > r.visit
                    && matches!(self.step(&a.step), Some(Step::Gate(_)))
            });
            // Once somebody worked by it, a gate asks about that work.
            let answer = answer.filter(|a| {
                let until = visit_of(&a.action_id);
                let between = |w: &&WorkflowRunAgent| r.visit < w.visit && w.visit < until;
                let mut worked = self.rows.iter().filter(between);
                !worked.any(|w| self.step(&w.step).is_some_and(Step::writes))
            });
            let (stands, since, comment) = match answer {
                None => (PlanStands::NotAsked, r.visit, None),
                Some(a) if self.lets_go_on(a) => (
                    PlanStands::Approved,
                    visit_of(&a.action_id),
                    a.comment.clone(),
                ),
                Some(_) => (PlanStands::SentBack, r.visit, None),
            };
            Some(Plan {
                text,
                stands,
                since,
                comment,
            })
        });
        earlier.find(|plan| plans || plan.stands != PlanStands::SentBack)
    }

    /// Whether an answer at the gate after a plan accepts it.
    fn lets_go_on(&self, answer: &OwnerAnswer) -> bool {
        let Some(Step::Gate(gate)) = self.step(&answer.step) else {
            return false;
        };
        if gate.on.contains_key(APPROVE) {
            return answer.answer == APPROVE;
        }
        let next = gate.on.get(&answer.answer);
        next.is_some_and(|next| self.report_of(next) != Some(Report::Plan))
    }
}
