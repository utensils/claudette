//! Starting a workflow. [`super::preflight`] decides whether it may.

use super::super::store::{self, NewRun, StoreError, WorkflowOrigin};
use super::super::{approval, check_commands};
use super::Executor;
use super::preflight::{Preflight, Ready, StartWorkflow, code};
use crate::db::Database;

/// Why a workflow was not started. Nothing was saved.
#[derive(Debug)]
pub enum StartWorkflowError {
    /// It has at least one problem.
    Refused(Box<Preflight>),
    /// The workspace could not be woken.
    StillAsleep(String),
    Store(StoreError),
}

impl StartWorkflowError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Refused(_) => "refused",
            Self::StillAsleep(_) => code::WORKSPACE_UNAVAILABLE,
            Self::Store(e) => e.code(),
        }
    }
}

impl std::fmt::Display for StartWorkflowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(found) => {
                let all = found.problems.iter().map(|p| p.message.as_str());
                write!(f, "{}", all.collect::<Vec<_>>().join("; "))
            }
            Self::StillAsleep(e) => write!(f, "the workspace could not be woken: {e}"),
            Self::Store(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for StartWorkflowError {}

impl From<StoreError> for StartWorkflowError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<rusqlite::Error> for StartWorkflowError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(e.into())
    }
}

impl Executor {
    /// Check and save a run of a workflow, and return its id. It begins with
    /// [`Executor::drive`].
    ///
    /// Only the owner starts workflows, in the app. No agent tool, CLI, IPC
    /// method or paired client may call this; a test checks who does.
    pub async fn start_workflow(&self, start: StartWorkflow) -> Result<String, StartWorkflowError> {
        let (mut found, ready) = self.check_workflow(&start).await?;
        if start.chat_session_id.is_none() {
            found.add(code::CHAT_NOT_FOUND, "a run belongs to a chat");
        }
        match ready {
            Some(ready) if found.problems.is_empty() => self.save_workflow(&start, ready).await,
            _ => Err(StartWorkflowError::Refused(Box::new(found))),
        }
    }

    /// Save a run [`Executor::check_workflow`] had nothing against.
    pub(super) async fn save_workflow(
        &self,
        start: &StartWorkflow,
        ready: Ready,
    ) -> Result<String, StartWorkflowError> {
        let Ready {
            place,
            workflow,
            approval,
            bots,
        } = ready;
        let chat = start.chat_session_id.as_deref().unwrap_or_default();
        let base = place.base_branch().await;
        // Read last, so the run starts at the commit the branch has now.
        let (commit, _) = self.host.branch_shas(&place.worktree, &base).await;
        // Before the run is saved: one at work in a sleeping workspace stops.
        let woken = self.env.wake(&start.workspace_id).await;
        woken.map_err(StartWorkflowError::StillAsleep)?;
        self.runtime.add_origin(chat);
        let run = NewRun {
            workspace_id: &start.workspace_id,
            chat_session_id: chat,
            chat_message_id: start.chat_message_id.as_deref(),
            message: start.request.as_deref(),
            quote: start.quote.as_deref(),
            workflow: &workflow,
            bots: &bots,
            commit: commit.as_deref(),
        };
        let origin = WorkflowOrigin {
            source: start.source,
        };
        let repository = &place.workspace.repository_id;
        let id = &workflow.definition().id;
        let also = |db: &Database| {
            // The owner may have withdrawn it since, as waking takes a while.
            if let Some(approval) = &approval
                && !approval::stands(db, start.source, Some(repository), id, approval)?
            {
                return Err(StoreError::CommandsNotApproved);
            }
            check_commands::remember(db, repository, start.source, id, &start.commands)?;
            Ok(())
        };
        let started = store::start_workflow_run_with(&self.open()?, &run, &origin, also);
        let run = started.map_err(|e| match e {
            // Another one was faster.
            StoreError::RunActive { run } => {
                let mut found = Preflight::default();
                found.add_active(run);
                StartWorkflowError::Refused(Box::new(found))
            }
            StoreError::CommandsNotApproved => {
                let mut found = Preflight::default();
                found.add(code::COMMANDS_NEED_APPROVAL, e.to_string());
                StartWorkflowError::Refused(Box::new(found))
            }
            e => e.into(),
        })?;
        self.env.run_updated(&run);
        Ok(run)
    }
}
