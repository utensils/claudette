//! "Allow for this workspace": let an untrusted workspace's own scripts, env
//! providers and agent config run (`claudette::code_trust`).

use std::path::Path;

use tauri::{AppHandle, State};

use claudette::db::Database;
use claudette::ops::code_trust;

use crate::ops_hooks::TauriHooks;
use crate::state::AppState;

#[tauri::command]
#[tracing::instrument(
    target = "claudette::workspace",
    skip(app, state),
    fields(workspace_id = %id),
)]
pub async fn allow_workspace_code(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    allow_workspace_code_inner(&id, &app, &state)
}

/// Open the gate. Returns whether the workspace was untrusted.
///
/// A running agent keeps the config it started with. Its next turn sees that
/// the environment changed and restarts it on the same conversation.
pub(crate) fn allow_workspace_code_inner(
    id: &str,
    app: &AppHandle,
    state: &AppState,
) -> Result<bool, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let changed = code_trust::allow(&db, TauriHooks::new(app.clone()).as_ref(), id)
        .map_err(|e| e.to_string())?;
    if let Ok(Some((_, Some(worktree)))) = db.workspace_code_trust(id) {
        state.env_cache.invalidate(Path::new(&worktree), None);
    }
    Ok(changed)
}
