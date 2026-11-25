//! Factory board commands. Thin read wrappers over `claudette::db::factory`;
//! policy lives in `claudette::factory`.

pub mod orchestrator;
pub mod review;
pub mod wake;

use claudette::db::Database;
use claudette::model::{Factory, FactoryEvent, FactoryRun, FactoryTask};
use tauri::State;

use crate::state::AppState;

/// Emitted with [`FactoryUpdatedPayload`] whenever a factory's tasks, runs or
/// events change, so the board can reload that factory.
// No emitter yet: the orchestrator and wake modules add them.
#[allow(dead_code)]
pub const FACTORY_UPDATED_EVENT: &str = "factory-updated";

#[allow(dead_code)]
#[derive(Debug, Clone, serde::Serialize)]
pub struct FactoryUpdatedPayload {
    pub factory_id: String,
}

fn open(state: &AppState) -> Result<Database, String> {
    Database::open(&state.db_path).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_factories(state: State<'_, AppState>) -> Result<Vec<Factory>, String> {
    open(&state)?.list_factories().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_factory(
    id: String,
    state: State<'_, AppState>,
) -> Result<Option<Factory>, String> {
    open(&state)?.get_factory(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_factory_tasks(
    factory_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<FactoryTask>, String> {
    open(&state)?
        .list_factory_tasks(&factory_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_factory_runs(
    factory_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<FactoryRun>, String> {
    open(&state)?
        .list_factory_runs(&factory_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_factory_events(
    factory_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<FactoryEvent>, String> {
    open(&state)?
        .list_factory_events(&factory_id)
        .map_err(|e| e.to_string())
}
