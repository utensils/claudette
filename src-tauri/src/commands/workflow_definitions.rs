//! Tauri commands for viewing, validating, creating, updating, and deleting
//! workflow definitions (app, built-in, and repository), plus inspecting a
//! repository's Lua factory workflow policy.
//!
//! Thin wrappers over `claudette::workflow::catalog`.

use tauri::State;

use claudette::db::Database;
use claudette::workflow::approval::{self, CommandApproval};
use claudette::workflow::catalog::owner::{self, StartedFrom};
use claudette::workflow::catalog::{
    self, Expected, ListedWorkflow, WorkflowCatalogError, WorkflowList, WorkflowSource,
};
use claudette::workflow::error::DefinitionError;
use claudette::workflow::format::Definition;

use super::factory::manage::{CmdResult, CommandError};
use crate::state::AppState;

fn command_error(e: WorkflowCatalogError) -> CommandError {
    CommandError::new(e.code(), e.to_string())
}

fn open_db(state: &AppState) -> CmdResult<Database> {
    Database::open(&state.db_path)
        .map_err(|e| command_error(WorkflowCatalogError::Settings(e.to_string())))
}

#[tauri::command]
pub async fn list_workflow_definitions(
    repository_id: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<WorkflowList> {
    catalog::list(&open_db(&state)?, repository_id.as_deref()).map_err(command_error)
}

#[tauri::command]
pub async fn get_workflow_definition(
    id: String,
    repository_id: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<ListedWorkflow> {
    catalog::get(&open_db(&state)?, repository_id.as_deref(), &id).map_err(command_error)
}

#[tauri::command]
pub async fn validate_workflow_definition(
    definition: Definition,
) -> CmdResult<Vec<DefinitionError>> {
    Ok(catalog::validate_definition(&definition))
}

/// Save what the owner typed in the editor as a new workflow. `started_from`
/// says what it began as; its commands are approved only if that allows it
/// (`owner::create_typed`).
#[tauri::command]
pub async fn create_workflow_definition(
    definition: Definition,
    started_from: Option<StartedFrom>,
    state: State<'_, AppState>,
) -> CmdResult<Definition> {
    owner::create_typed(&open_db(&state)?, definition, started_from.as_ref()).map_err(command_error)
}

/// Save what the owner typed in the editor over a workflow.
///
/// `base_revision` is the `revision` listed with the version that was edited.
/// Unless it is still the one stored, only `overwrite` saves.
#[tauri::command]
pub async fn update_workflow_definition(
    original_id: String,
    definition: Definition,
    base_revision: Option<String>,
    overwrite: Option<bool>,
    state: State<'_, AppState>,
) -> CmdResult<Definition> {
    let expected = match overwrite {
        Some(true) => Expected::Anything,
        // An empty revision is no stored one's, so it is refused.
        _ => Expected::Revision(base_revision.as_deref().unwrap_or_default()),
    };
    owner::save_typed(&open_db(&state)?, &original_id, expected, &definition)
        .map_err(command_error)?;
    Ok(definition)
}

/// `base_revision` is the `revision` listed with the version to delete.
/// Unless it is still the one stored, nothing is deleted.
#[tauri::command]
pub async fn delete_workflow_definition(
    id: String,
    base_revision: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let read = Expected::Revision(base_revision.as_deref().unwrap_or_default());
    catalog::delete(&open_db(&state)?, &id, read).map_err(command_error)
}

/// The commands a workflow runs, as they are now, and whether they may run.
#[tauri::command]
pub async fn get_workflow_commands(
    source: WorkflowSource,
    id: String,
    repository_id: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<CommandApproval> {
    approval::shown(&open_db(&state)?, source, repository_id.as_deref(), &id).map_err(command_error)
}

/// Approve a workflow's commands. `fingerprint` is the one they were shown
/// with; refused with `commands_changed` if they are others now.
#[tauri::command]
pub async fn approve_workflow_commands(
    source: WorkflowSource,
    id: String,
    repository_id: Option<String>,
    fingerprint: String,
    state: State<'_, AppState>,
) -> CmdResult<CommandApproval> {
    let db = open_db(&state)?;
    approval::approve(&db, source, repository_id.as_deref(), &id, &fingerprint)
        .map_err(command_error)
}

/// Withdraw the approval of a workflow's commands. Does nothing when there is
/// none. A run that has begun goes on.
#[tauri::command]
pub async fn revoke_workflow_commands_approval(
    source: WorkflowSource,
    id: String,
    repository_id: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    approval::revoke(&open_db(&state)?, source, repository_id.as_deref(), &id)
        .map_err(command_error)
}
