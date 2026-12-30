//! Factory board commands. The reads below are thin wrappers over
//! `claudette::db::factory`; [`manage`] holds the management commands.
//! Policy lives in `claudette::factory`.

pub(crate) mod agent_tools;
mod done_workers;
pub(crate) mod host;
#[cfg(test)]
pub(crate) use host::{Host as TestRunHost, fake::FakeHost};
pub mod insights;
pub mod ipc;
mod lead_ceiling;
pub mod lead_ops;
pub mod lua_workflow;
pub mod manage;
pub(crate) mod notifications;
pub mod orchestrator;
mod prompt_escalation;
pub mod proposals;
pub mod recipes;
pub mod review;
pub mod review_loop;
mod run_identity;
pub mod stall;
pub mod start;
pub(crate) mod started_by;
pub(crate) mod state_machine;
pub(crate) mod subagent_prompts;
pub mod supervisor;
pub(crate) mod task_restart;
mod waiting_sends;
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
    task_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<FactoryEvent>, String> {
    list_factory_events_in(&open(&state)?, &factory_id, task_id.as_deref())
}

/// The factory's newest events, or with `task_id` that task's newest: the
/// task filter applies before the limit, so the task drawer still finds an
/// old task's decisions and review notes in a long log.
fn list_factory_events_in(
    db: &Database,
    factory_id: &str,
    task_id: Option<&str>,
) -> Result<Vec<FactoryEvent>, String> {
    match task_id {
        Some(task) => manage::list_factory_task_events_page_in(
            db,
            factory_id,
            task,
            None,
            Some(manage::EVENTS_PAGE_MAX),
        )
        .map_err(|e| e.to_string()),
        None => db
            .list_factory_events(factory_id)
            .map_err(|e| e.to_string()),
    }
}
