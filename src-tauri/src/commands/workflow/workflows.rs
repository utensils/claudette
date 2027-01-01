//! The commands the window calls to start a workflow and to list those at
//! work. Like `start_bot_run`, only the window starts one: no agent tool, CLI,
//! IPC method or paired client reaches [`start_workflow_run`].

use claudette::db::Database;
use claudette::workflow::executor::StartWorkflowError;
use claudette::workflow::executor::detail::active::{self, ActiveRun, Ending};
use claudette::workflow::executor::preflight::{Preflight, StartWorkflow};
use serde::Serialize;
use tauri::{AppHandle, State};

use super::{executor, internal};
use crate::commands::factory::manage::{CmdResult, CommandError};
use crate::state::AppState;

/// The answer of [`start_workflow_run`].
#[derive(Debug, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum StartedWorkflow {
    Started {
        run_id: String,
    },
    /// Nothing was saved.
    Refused {
        #[serde(flatten)]
        preflight: Box<Preflight>,
    },
}

/// Everything that speaks against the start, and the commands to approve or
/// replace. Changes nothing.
#[tauri::command]
pub async fn preflight_workflow_run(input: StartWorkflow, app: AppHandle) -> CmdResult<Preflight> {
    let found = executor(&app).preflight(&input).await;
    found.map_err(|e| CommandError::new(e.code(), e.to_string()))
}

/// Start a workflow. Returns once the run is saved; its first step begins in
/// the background. Nothing after the save may fail: a caller that tries again
/// would be told that a workflow is running. `get_workflow_run` reads the rest.
#[tauri::command]
pub async fn start_workflow_run(
    input: StartWorkflow,
    app: AppHandle,
) -> CmdResult<StartedWorkflow> {
    let executor = executor(&app);
    let run_id = match executor.start_workflow(input).await {
        Ok(run_id) => run_id,
        Err(StartWorkflowError::Refused(preflight)) => {
            return Ok(StartedWorkflow::Refused { preflight });
        }
        Err(e) => return Err(CommandError::new(e.code(), e.to_string())),
    };
    let run = run_id.clone();
    tauri::async_runtime::spawn(async move { executor.drive(Some(&run)).await });
    Ok(StartedWorkflow::Started { run_id })
}

/// Every workflow that is not over, in any workspace, oldest first.
#[tauri::command]
pub async fn list_active_workflow_runs(state: State<'_, AppState>) -> CmdResult<Vec<ActiveRun>> {
    let db = Database::open(&state.db_path).map_err(internal)?;
    active::active_runs(&db).map_err(|e| CommandError::new(e.code(), e.to_string()))
}

/// The workflows that sleep, archiving or closing a chat would stop, to ask the
/// owner first.
#[tauri::command]
pub async fn list_workflow_runs_ended_by(
    ending: Ending,
    state: State<'_, AppState>,
) -> CmdResult<Vec<ActiveRun>> {
    let db = Database::open(&state.db_path).map_err(internal)?;
    active::runs_ended_by(&db, &ending).map_err(|e| CommandError::new(e.code(), e.to_string()))
}
