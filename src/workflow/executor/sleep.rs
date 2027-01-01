//! What sleep does to a run, and how an answer wakes its workspace.
//!
//! A run of a workflow that waits for the owner, with nothing at work, sleeps
//! with its workspace. Everything else that is not over ends, as bots called
//! from a chat always do. `Database::workflow_runs_sleep_ends` and
//! `Database::abandoned_workflow_runs` share the one condition.

use super::super::event::ActionKind;
use super::super::store::{self, Applied};
use super::{AnswerError, Done, Executor};

impl Executor {
    /// Stop the runs of a workspace that is being put to sleep, except those
    /// that only wait for the owner.
    pub async fn sleep_workspace_runs(&self, workspace_id: &str) {
        self.stop_all(|db| db.workflow_runs_sleep_ends(workspace_id))
            .await;
    }

    /// [`Self::answer_run_question_with`], and first wake the workspace if it
    /// sleeps: the next step could not begin there. An answer that does not
    /// count wakes nothing. Follow it with [`Self::drive`].
    ///
    /// Only the owner, in the app, like [`Self::start_workflow`].
    pub async fn answer_and_wake(
        &self,
        run_id: &str,
        action: &str,
        answer: &str,
        comment: Option<&str>,
    ) -> Result<Applied, AnswerError> {
        super::answer::checked(comment)?;
        if let Some(workspace_id) = self.asks(run_id, action, answer)? {
            let woken = self.env.wake(&workspace_id).await;
            woken.map_err(AnswerError::StillAsleep)?;
        }
        self.answer_run_question_with(run_id, action, answer, comment)
    }

    /// The workspace of the run, if `action` is its open question and can be
    /// answered like this.
    fn asks(&self, run_id: &str, action: &str, answer: &str) -> Done<Option<String>> {
        let db = self.open()?;
        let open = store::open_actions(&db)?.into_iter();
        let mut open = open.filter(|a| a.run_id == run_id && a.action_id == action);
        let takes = open.next().and_then(|a| a.action.ok()).is_some_and(|a| {
            matches!(a.kind, ActionKind::AskOwner { answers, .. }
                     if answers.iter().any(|known| known == answer))
        });
        if !takes {
            return Ok(None);
        }
        let run = db.get_workflow_run(run_id)?;
        Ok(run.filter(|r| r.ended_at.is_none()).map(|r| r.workspace_id))
    }
}
