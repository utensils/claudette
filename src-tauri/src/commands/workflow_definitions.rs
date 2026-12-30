//! Tauri commands for viewing, validating, creating, updating, and deleting
//! workflow definitions (app, built-in, and repository), plus inspecting a
//! repository's Lua factory workflow policy.
//!
//! Thin wrappers over `claudette::workflow::catalog`.

use tauri::State;

use claudette::db::Database;
use claudette::workflow::catalog::{
    self, Expected, ListedWorkflow, WorkflowCatalogError, WorkflowList,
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

#[tauri::command]
pub async fn create_workflow_definition(
    definition: Definition,
    state: State<'_, AppState>,
) -> CmdResult<Definition> {
    catalog::create(&open_db(&state)?, definition).map_err(command_error)
}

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
    catalog::save(&open_db(&state)?, &original_id, expected, &definition).map_err(command_error)?;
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
