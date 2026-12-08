//! Thin wrapper over [`claudette::agent::subagent_model`]: which model a
//! Claude subagent runs on, and which rule chose it.

use tauri::State;

use claudette::agent::subagent_model::{self, ResolvedSubagentModel};
use claudette::db::Database;

use crate::commands::session_dirs::worktree_path_for_session;
use crate::state::AppState;

#[tauri::command]
pub async fn resolve_subagent_model(
    chat_session_id: String,
    subagent_type: Option<String>,
    input_model: Option<String>,
    parent_model: Option<String>,
    state: State<'_, AppState>,
) -> Result<Option<ResolvedSubagentModel>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let worktree = worktree_path_for_session(&db, &chat_session_id);
    Ok(subagent_model::resolve_for_worktree(
        worktree.as_deref(),
        subagent_type.as_deref(),
        input_model.as_deref(),
        parent_model.as_deref(),
    ))
}
