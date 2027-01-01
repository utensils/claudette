//! The commands the window calls to start a workflow and to list those at
//! work. Like `start_bot_run`, only the window starts one: no agent tool, CLI,
//! IPC method or paired client reaches [`start_workflow_run`].

use claudette::db::Database;
use claudette::workflow::executor::StartWorkflowError;
use claudette::workflow::executor::detail::active::{self, ActiveRun, Ending};
use claudette::workflow::executor::preflight::{Preflight, PreflightWorkflow, StartWorkflow};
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
/// replace. Changes nothing. Takes a workspace, or the repository of one that is
/// yet to be made.
#[tauri::command]
pub async fn preflight_workflow_run(
    input: PreflightWorkflow,
    app: AppHandle,
) -> CmdResult<Preflight> {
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

#[cfg(test)]
mod tests {
    use claudette::workflow::executor::preflight::{StartProblem, code};
    use serde_json::{json, to_value};

    use super::*;

    /// The shapes in `src/ui/src/types/workflowRuns.ts`.
    #[test]
    fn a_start_is_sent_and_answered_as_the_window_expects() {
        let input: StartWorkflow = serde_json::from_value(json!({
            "workspace_id": "w1", "chat_session_id": null, "chat_message_id": null,
            "source": "app", "workflow_id": "ship", "shown_revision": "r",
            "request": "Add a dark mode", "quote": null,
        }))
        .unwrap();
        assert!(input.commands.is_empty() && input.chat_session_id.is_none());

        let input: PreflightWorkflow = serde_json::from_value(json!({
            "repository_id": "r1", "source": "builtin",
            "workflow_id": "quick-review", "shown_revision": "r",
        }))
        .unwrap();
        assert_eq!(input.repository_id.as_deref(), Some("r1"));
        assert!(input.workspace_id.is_none() && input.chat_session_id.is_none());

        let run_id = "run".to_string();
        assert_eq!(
            to_value(StartedWorkflow::Started { run_id }).unwrap(),
            json!({"result": "started", "run_id": "run"})
        );
        let mut preflight = Box::new(Preflight::default());
        preflight.problems.push(StartProblem {
            code: code::BOT_UNKNOWN,
            message: "no such bot".into(),
            step: Some("plan".into()),
            bot: None,
            run: None,
        });
        assert_eq!(
            to_value(StartedWorkflow::Refused { preflight }).unwrap(),
            json!({
                "result": "refused",
                "problems": [{"code": "bot_unknown", "message": "no such bot",
                              "step": "plan", "bot": null, "run": null}],
                "approval": null,
                "check_commands": [],
            })
        );
        let ending = json!({"kind": "close_chat", "chat_session_id": "c"});
        assert!(matches!(
            serde_json::from_value(ending),
            Ok(Ending::CloseChat { .. })
        ));
    }
}
