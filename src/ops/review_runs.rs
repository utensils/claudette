//! What became of the last review started in each review workspace, for the
//! project page: running since when, finished, or ended before it was done.
//!
//! In memory, like the review turns themselves. After a restart the link
//! still tells an unfinished review from a finished one: its
//! `review_head_sha` moves when a review starts, `reviewed_sha` when one
//! finishes.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::db::WorkspaceScmLinkRow;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewRunState {
    /// From the launch until the review is over, pauses for a question or an
    /// approval and the wait for child agents included.
    Running,
    /// The commit was recorded as reviewed.
    Finished,
    /// Its turn ended on a question or a plan. The next turn carries it on.
    Waiting,
    /// The user stopped it.
    Stopped,
    /// It ended any other way before it was done: it never launched, reported
    /// an error, or its process or a child agent died.
    Failed,
}

impl ReviewRunState {
    fn is_over(self) -> bool {
        !matches!(self, Self::Running | Self::Waiting)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRun {
    pub chat_session_id: String,
    pub state: ReviewRunState,
    /// The commit under review.
    pub head_sha: String,
    /// RFC 3339.
    pub started_at: String,
    pub ended_at: Option<String>,
}

/// A workspace's link as the frontend gets it. A client that predates
/// `review_run` reads it as the plain row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewLinkView {
    #[serde(flatten)]
    pub link: WorkspaceScmLinkRow,
    /// `None` when no review was started since the app was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_run: Option<ReviewRun>,
}

impl std::ops::Deref for ReviewLinkView {
    type Target = WorkspaceScmLinkRow;

    fn deref(&self) -> &Self::Target {
        &self.link
    }
}

type Listener = Box<dyn Fn(&str) + Send + Sync>;

#[derive(Default)]
struct Runs {
    last_id: u64,
    by_workspace: HashMap<String, (u64, ReviewRun)>,
}

/// The last run of each review workspace. An ended run never changes; the
/// next review replaces it.
#[derive(Default)]
pub(super) struct ReviewRuns {
    runs: Mutex<Runs>,
    listener: OnceLock<Listener>,
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl ReviewRuns {
    fn runs(&self) -> MutexGuard<'_, Runs> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Call `listener` with the workspace id after each change, with no lock
    /// held. Only the first listener is kept.
    pub(super) fn on_change(&self, listener: Listener) {
        let _ = self.listener.set(listener);
    }

    fn changed(&self, workspace_id: &str) {
        if let Some(listener) = self.listener.get() {
            listener(workspace_id);
        }
    }

    /// Start a run and return its id. Keeps the one that already runs for the
    /// same session and commit, and so its start time.
    pub(super) fn start(&self, session_id: &str, workspace_id: &str, head_sha: &str) -> u64 {
        let id = {
            let mut runs = self.runs();
            if let Some((id, run)) = runs.by_workspace.get(workspace_id)
                && run.state == ReviewRunState::Running
                && run.chat_session_id == session_id
                && run.head_sha == head_sha
            {
                return *id;
            }
            runs.last_id += 1;
            let id = runs.last_id;
            let run = ReviewRun {
                chat_session_id: session_id.to_string(),
                state: ReviewRunState::Running,
                head_sha: head_sha.to_string(),
                started_at: now(),
                ended_at: None,
            };
            runs.by_workspace
                .insert(workspace_id.to_string(), (id, run));
            id
        };
        self.changed(workspace_id);
        id
    }

    /// Move run `id` to `state`, unless it has ended or was replaced.
    pub(super) fn set(&self, id: u64, state: ReviewRunState) {
        self.set_where(state, |run_id, _| run_id == id);
    }

    /// End whatever review runs in this session.
    pub(super) fn end_in_session(&self, session_id: &str, state: ReviewRunState) {
        self.set_where(state, |_, run| run.chat_session_id == session_id);
    }

    fn set_where(&self, state: ReviewRunState, matches: impl Fn(u64, &ReviewRun) -> bool) {
        let changed = self
            .runs()
            .by_workspace
            .iter_mut()
            .find(|(_, (id, run))| !run.state.is_over() && run.state != state && matches(*id, run))
            .map(|(workspace_id, (_, run))| {
                run.state = state;
                run.ended_at = state.is_over().then(now);
                workspace_id.clone()
            });
        if let Some(workspace_id) = changed {
            self.changed(&workspace_id);
        }
    }

    pub(super) fn view(&self, link: WorkspaceScmLinkRow) -> ReviewLinkView {
        let review_run = self
            .runs()
            .by_workspace
            .get(&link.workspace_id)
            .map(|(_, run)| run.clone());
        ReviewLinkView { link, review_run }
    }
}

#[cfg(test)]
#[path = "review_runs_tests.rs"]
mod tests;
