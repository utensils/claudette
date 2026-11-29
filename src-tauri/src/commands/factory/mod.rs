//! Factory board commands. The reads below are thin wrappers over
//! `claudette::db::factory`; [`manage`] holds the management commands.
//! Policy lives in `claudette::factory`.

pub(crate) mod agent_tools;
mod host;
pub mod insights;
pub mod ipc;
pub mod lead_ops;
pub mod manage;
pub mod orchestrator;
pub mod recipes;
pub mod review;
pub mod supervisor;
pub mod wake;

use claudette::db::Database;
use claudette::model::{Factory, FactoryEvent, FactoryRun, FactoryTask};
use tauri::State;

use crate::state::AppState;

/// Emitted with [`FactoryUpdatedPayload`] whenever a factory's tasks, runs or
/// events change, so the board can reload that factory.
pub const FACTORY_UPDATED_EVENT: &str = "factory-updated";

#[derive(Debug, Clone, serde::Serialize)]
pub struct FactoryUpdatedPayload {
    pub factory_id: String,
}

fn open(state: &AppState) -> Result<Database, String> {
    Database::open(&state.db_path).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_factories(state: State<'_, AppState>) -> Result<Vec<Factory>, String> {
    let db = open(&state)?;
    // The UI lists factories on load and reload: a cheap moment to pick up
    // factories another process wrote (best effort).
    if let Err(e) = host::app_runtime().membership.refresh(&db) {
        tracing::warn!(target: "claudette::factory", error = %e, "could not refresh the factory membership");
    }
    db.list_factories().map_err(|e| e.to_string())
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
