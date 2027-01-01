//! The pull request of a step, as the run's page shows it.

use serde::Serialize;

use super::super::super::pull_request::{Ending, OpenedPullRequest, Progress, Reason, Step, code};
use super::super::super::store::StoreError;
use super::super::{Done, warn};
use crate::db::Database;

/// How far a pull request is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestPhase {
    /// Looking at the branch and the remote. Nothing has left this machine.
    Preparing,
    /// The commit may be on the remote.
    Pushing,
    /// It is, and the provider is asked what is there.
    Pushed,
    /// A pull request may be open. With its number it is, and which commit it
    /// is at is yet to be read.
    Creating,
    Created,
}

/// Why there is no pull request as the owner approved it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PullRequestProblem {
    /// One of [`code`](crate::workflow::pull_request::code).
    pub code: String,
    /// The words of git or the provider, in English and without credentials.
    pub text: String,
    /// One may be open all the same, so the owner should look.
    pub may_be_open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PullRequestShown {
    /// How far it is, or how far it got.
    pub phase: PullRequestPhase,
    /// Where the commit goes. `None` before that is known.
    pub branch: Option<String>,
    pub pull_request: Option<OpenedPullRequest>,
    pub problem: Option<PullRequestProblem>,
}

/// Of a source control action that somebody began, also while it is at work
/// and when the run was stopped meanwhile.
pub(super) fn of_action(
    db: &Database,
    run_id: &str,
    action: &str,
) -> Done<Option<PullRequestShown>> {
    let Some(progress) = db.workflow_pull_request_noted(run_id, action)? else {
        return Ok(None);
    };
    let read = |text: &str| {
        let read = serde_json::from_str::<Progress>(text);
        read.map_err(|e| {
            let message = e.to_string();
            let error = StoreError::Inconsistent { message };
            warn(run_id, "could not read how far a pull request is", &error);
        })
    };
    let progress = progress.as_deref().and_then(|text| read(text).ok());
    let result = db.workflow_action_result(run_id, action)?;
    let ending = result.and_then(|text| serde_json::from_str::<Ending>(&text).ok());
    let phase = match progress.as_ref().map(|p| &p.step) {
        None => PullRequestPhase::Preparing,
        Some(Step::Pushing { .. }) => PullRequestPhase::Pushing,
        Some(Step::Pushed) => PullRequestPhase::Pushed,
        Some(Step::Creating | Step::Opened { .. }) => PullRequestPhase::Creating,
        Some(Step::Created { .. }) => PullRequestPhase::Created,
    };
    let mut shown = PullRequestShown {
        phase,
        branch: progress.as_ref().map(|p| p.branch.clone()),
        pull_request: None,
        problem: None,
    };
    let unseen = matches!(progress.as_ref().map(|p| &p.step), Some(Step::Creating));
    if let Some(Step::Opened { pull_request } | Step::Created { pull_request }) =
        progress.map(|p| p.step)
    {
        shown.pull_request = Some(pull_request);
    }
    let problem = |reason: Reason, may_be_open| {
        Some(PullRequestProblem {
            code: reason.code,
            text: reason.text,
            may_be_open,
        })
    };
    match ending {
        Some(Ending::Done { pull_request }) => {
            shown.phase = PullRequestPhase::Created;
            shown.pull_request = Some(pull_request);
        }
        Some(Ending::Refused { reason }) => shown.problem = problem(reason, false),
        Some(Ending::Unknown { reason }) => shown.problem = problem(reason, true),
        // It was cut off, and nobody is about to find out.
        Some(Ending::Stopped) | None => {
            if unseen && db.workflow_pull_request_rests(run_id, action)? {
                let text = "it was cut off while the provider was asked to open one";
                shown.problem = problem(Reason::new(code::MAY_BE_OPEN, text), true);
            }
        }
    }
    Ok(Some(shown))
}
