//! What auto-approval rests on (#1348). Under
//! `FactoryPermissions::auto_approve_tasks` nobody clicks Approve, so a task
//! finishes only on evidence read from its runs and review rounds, never on
//! the order of notes: its newest review round passed, no implement or fix
//! run and no owner change request came after that round, and the branch is still at the commit the
//! round reviewed.
//!
//! One definition, read by the planner, by the desktop executor, and by the
//! agent's move to `done` inside its write transaction. Whatever cannot be
//! shown (no review role, a commit nobody could read) counts as missing, and
//! the task then waits for the owner's approval like any other.

use crate::db::Database;
use crate::model::factory_review_loop::LoopStep;
use crate::model::{Factory, FactoryRun, FactoryTask, ReviewVerdict, RoleKind, RunStatus};

use super::Result;
use super::review_rounds::{self as rounds, LoopAnswer, RoundView, TaskLoop};
use super::state_machine::{current_epoch_runs, reviewer_report};

/// A review that passed with no worker run after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassedReview {
    /// The key the planner advances the task under, stable per round.
    pub round_key: String,
    /// The branch's head when the reviewers started, if it could be read.
    pub head_sha: Option<String>,
    pub summary: String,
}

/// Why a task may not be auto-approved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewGap {
    /// No review round ran in the task's current workspace.
    NotReviewed,
    /// The newest review round did not pass (or has not finished).
    NotPassed,
    /// The owner asked for changes, and no finished implement or fix run
    /// started since and was then reviewed.
    ChangesRequested,
    /// An implement or fix run came after the review.
    WorkSinceReview { run_id: String },
    /// The branch moved on from the reviewed commit.
    CommitMoved { reviewed: String, current: String },
    /// The reviewed or the current commit could not be read.
    CommitUnknown,
}

impl ReviewGap {
    /// The gap in words, to follow "because" or a colon.
    pub fn reason(&self) -> String {
        let short = |sha: &str| sha.chars().take(10).collect::<String>();
        match self {
            Self::NotReviewed => "no review of its work has run".into(),
            Self::NotPassed => "its latest review did not pass".into(),
            Self::ChangesRequested => {
                "the owner asked for changes that no reviewed fix has followed".into()
            }
            Self::WorkSinceReview { .. } => "it was worked on after its latest review".into(),
            Self::CommitMoved { reviewed, current } => format!(
                "its branch moved from the reviewed commit {} to {}",
                short(reviewed),
                short(current)
            ),
            Self::CommitUnknown => {
                "the reviewed commit could not be compared with its branch".into()
            }
        }
    }

    /// What an agent is told when it moves `task_id` to `done`.
    pub fn refusal(&self, task_id: &str) -> String {
        format!(
            "task {task_id} cannot be auto-approved: {}. Either move it back to in_flight and \
             start a review with review_spawn (if its review loop has a round left), or, with the task in awaiting_approval, ask the \
             owner with owner_action_add and task_id {task_id}, end your turn, and move the task \
             to done after the owner completes it",
            self.reason()
        )
    }
}

impl PassedReview {
    /// The review still stands at `current`, the branch's head now (`None`
    /// when it could not be read).
    pub fn at_head(&self, current: Option<&str>) -> std::result::Result<(), ReviewGap> {
        match (self.head_sha.as_deref(), current) {
            (Some(reviewed), Some(current)) if reviewed == current => Ok(()),
            (Some(reviewed), Some(current)) => Err(ReviewGap::CommitMoved {
                reviewed: reviewed.to_string(),
                current: current.to_string(),
            }),
            _ => Err(ReviewGap::CommitUnknown),
        }
    }
}

/// `task`'s evidence, read through `db`'s connection (inside its open
/// transaction, if any). Does not look at git: see [`PassedReview::at_head`].
pub fn for_task(
    db: &Database,
    factory: &Factory,
    task: &FactoryTask,
) -> Result<std::result::Result<PassedReview, ReviewGap>> {
    let runs = db.list_factory_runs_for_task(&task.id)?;
    let runs: Vec<&FactoryRun> = runs.iter().collect();
    let state = rounds::task_loop(db, &factory.recipe, task, None)?;
    Ok(evidence(&current_epoch_runs(task, &runs), &state))
}

/// The evidence in a task's current runs (oldest first) and rounds.
pub(super) fn evidence(
    epoch_runs: &[&FactoryRun],
    state: &TaskLoop,
) -> std::result::Result<PassedReview, ReviewGap> {
    // A round that never got a reviewer started says nothing.
    let round = state
        .rounds
        .iter()
        .rev()
        .find(|r| !r.resolved.as_ref().is_some_and(|r| r.abandoned))
        .ok_or(ReviewGap::NotReviewed)?;
    let last_reviewer = epoch_runs
        .iter()
        .rposition(|r| round.opened.members.contains(&r.id))
        .ok_or(ReviewGap::NotReviewed)?;
    if let Some(worker) = epoch_runs[last_reviewer + 1..]
        .iter()
        .find(|r| matches!(r.role_kind, RoleKind::Implement | RoleKind::Fix))
    {
        return Err(ReviewGap::WorkSinceReview {
            run_id: worker.id.clone(),
        });
    }
    // Reviewing the same work again does not answer the owner's request.
    if state.changes_requested_at.is_some()
        && !epoch_runs[..last_reviewer].iter().any(|r| {
            matches!(r.role_kind, RoleKind::Implement | RoleKind::Fix)
                && r.status == RunStatus::Completed
                && !state.change_request_after(r)
        })
    {
        return Err(ReviewGap::ChangesRequested);
    }
    let (round_key, summary) = if state.is_on() {
        loop_result(epoch_runs, round)
    } else {
        single_result(epoch_runs, round)
    }
    .ok_or(ReviewGap::NotPassed)?;
    Ok(PassedReview {
        round_key,
        head_sha: round.opened.head_sha.clone(),
        summary,
    })
}

/// A loop's round passed when it converged, or when its findings were
/// accepted: by the owner's answer, or by the loop's `then: continue`.
fn loop_result(epoch_runs: &[&FactoryRun], round: &RoundView) -> Option<(String, String)> {
    let resolved = round.resolved.as_ref()?;
    let passed = round.answer == Some(LoopAnswer::Accept)
        || matches!(
            resolved.record.step,
            Some(LoopStep::Converged | LoopStep::AcceptOpen)
        );
    let summary = resolved
        .result_run_id
        .as_deref()
        .and_then(|id| epoch_runs.iter().find(|r| r.id == id))
        .and_then(|r| reviewer_report(r))
        .map(|r| r.summary)
        .unwrap_or_default();
    passed.then(|| (round.key.clone(), summary))
}

/// Without a loop, the round passed when it left nothing blocking and
/// everyone who reported approved: the merge run for a merged panel, else
/// each reviewer. One approval never speaks for a panel nobody merged.
fn single_result(epoch_runs: &[&FactoryRun], round: &RoundView) -> Option<(String, String)> {
    let resolved = round.resolved.as_ref()?;
    let result_id = resolved.result_run_id.as_deref()?;
    let result = epoch_runs.iter().find(|r| r.id == result_id)?;
    let report = reviewer_report(result)?;
    let approved = if result.role_kind == RoleKind::MergeReview {
        report.verdict == ReviewVerdict::Approve
    } else {
        let mut verdicts = resolved.record.reviewers.iter().filter_map(|r| r.verdict);
        verdicts.all(|v| v == ReviewVerdict::Approve)
    };
    (approved && resolved.record.counts && resolved.record.merged.blocking == 0)
        .then(|| (format!("review:{result_id}"), report.summary))
}

#[cfg(test)]
mod tests;
