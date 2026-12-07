//! Thin Tauri command wrappers for per-session additional directories
//! (`/add-dir` / `@add-dir`). All validation and persistence live in
//! [`claudette::session_dirs`].

use std::path::PathBuf;

use tauri::State;

use claudette::db::Database;
use claudette::session_dirs::{self, AddSessionDirResult, RemoveSessionDirResult};

use crate::state::AppState;

/// Resolve the worktree path owning `session_id`, if the session exists and
/// its workspace has a worktree on disk.
pub(crate) fn worktree_path_for_session(db: &Database, session_id: &str) -> Option<PathBuf> {
    let chat_session = db.get_chat_session(session_id).ok().flatten()?;
    let workspaces = db.list_workspaces().ok()?;
    let ws = workspaces
        .into_iter()
        .find(|w| w.id == chat_session.workspace_id)?;
    ws.worktree_path.map(PathBuf::from)
}

#[tauri::command]
pub async fn list_session_additional_dirs(
    session_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    session_dirs::list_session_dirs(&db, &session_id)
}

#[tauri::command]
pub async fn add_session_additional_dir(
    session_id: String,
    path: String,
    state: State<'_, AppState>,
) -> Result<AddSessionDirResult, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let worktree = worktree_path_for_session(&db, &session_id);
    session_dirs::add_session_dir(&db, &session_id, &path, worktree.as_deref())
}

#[tauri::command]
pub async fn remove_session_additional_dir(
    session_id: String,
    path: String,
    state: State<'_, AppState>,
) -> Result<RemoveSessionDirResult, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let worktree = worktree_path_for_session(&db, &session_id);
    session_dirs::remove_session_dir(&db, &session_id, &path, worktree.as_deref())
}

#[tauri::command]
pub async fn clear_session_additional_dirs(
    session_id: String,
    state: State<'_, AppState>,
) -> Result<usize, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    session_dirs::clear_session_dirs(&db, &session_id)
}
