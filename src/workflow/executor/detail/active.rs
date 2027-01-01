//! The workflows at work now, and those that something the owner is about to
//! do would end. Bots called from a chat are not listed.

use serde::{Deserialize, Serialize};

use super::super::super::catalog::WorkflowSource;
use super::super::super::store;
use super::super::{Done, warn};
use crate::db::Database;
use crate::model::Workspace;
use crate::model::workflow::WorkflowRunStatus;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActiveRun {
    pub id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub repository_id: String,
    /// The workspace sleeps, and the run with it until it is answered.
    pub sleeping: bool,
    pub chat_session_id: Option<String>,
    pub source: WorkflowSource,
    pub workflow_id: String,
    pub title: Option<String>,
    /// `needs_owner` when it waits for an answer.
    pub status: WorkflowRunStatus,
    /// As `WorkflowRun::waiting_for`.
    pub waiting_for: Option<String>,
    pub current_step: Option<String>,
    pub current_step_title: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// What the owner is about to do.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Ending {
    /// Ends only a run that is at work.
    Sleep {
        workspace_id: String,
    },
    Archive {
        workspace_id: String,
    },
    CloseChat {
        chat_session_id: String,
    },
}

/// Every workflow that is not over, oldest first.
pub fn active_runs(db: &Database) -> Done<Vec<ActiveRun>> {
    listed(db, db.active_workflow_run_ids()?)
}

/// The workflows that would be stopped, so that the owner can be asked first.
pub fn runs_ended_by(db: &Database, ending: &Ending) -> Done<Vec<ActiveRun>> {
    let ids = match ending {
        Ending::Sleep { workspace_id } => db.workflow_runs_sleep_ends(workspace_id)?,
        Ending::Archive { workspace_id } => db.active_workflow_runs_of_workspace(workspace_id)?,
        Ending::CloseChat { chat_session_id } => {
            db.active_workflow_runs_of_session(chat_session_id)?
        }
    };
    listed(db, ids)
}

/// One that cannot be read does not hide the others.
fn listed(db: &Database, ids: Vec<String>) -> Done<Vec<ActiveRun>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let workspaces = db.list_workspaces()?;
    let mut found = Vec::new();
    for id in ids {
        match read(db, &workspaces, &id) {
            Ok(run) => found.extend(run),
            Err(e) => warn(&id, "could not list an active run", &e),
        }
    }
    Ok(found)
}

fn read(db: &Database, workspaces: &[Workspace], id: &str) -> Done<Option<ActiveRun>> {
    let loaded = store::load(db, id)?;
    let (Some(origin), Some(run)) = (loaded.origin, db.get_workflow_run(id)?) else {
        return Ok(None);
    };
    let workspace = workspaces.iter().find(|w| w.id == run.workspace_id);
    let Some(workspace) = workspace.filter(|_| run.ended_at.is_none()) else {
        return Ok(None);
    };
    let definition = loaded.workflow.definition();
    let step = loaded.state.step();
    let title = step.and_then(|name| definition.steps.get(name)?.title());
    Ok(Some(ActiveRun {
        workspace_name: workspace.name.clone(),
        repository_id: workspace.repository_id.clone(),
        sleeping: workspace.sleeping,
        source: origin.source,
        workflow_id: definition.id.clone(),
        title: definition.title.clone(),
        current_step: step.map(str::to_string),
        current_step_title: title.map(str::to_string),
        id: run.id,
        workspace_id: run.workspace_id,
        chat_session_id: run.origin_session_id,
        status: run.status,
        waiting_for: run.waiting_for,
        created_at: run.created_at,
        updated_at: run.updated_at,
    }))
}
