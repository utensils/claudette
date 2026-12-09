//! Settings → Agents → Documents. Thin wrappers over
//! `claudette::documents::settings`, which validates every value.

use tauri::State;

use claudette::db::Database;
use claudette::documents::settings as docs;
use claudette::model::ClaudeArtifactsMode;

use crate::state::AppState;

#[tauri::command]
pub async fn documents_settings_get(
    state: State<'_, AppState>,
) -> Result<docs::DocumentsSettingsView, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    Ok(docs::settings_view(&db))
}

#[tauri::command]
pub async fn documents_set_enabled(
    enabled: bool,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    docs::set_documents_enabled(&db, enabled).map_err(|e| e.to_string())
}

/// Returns the list as stored (trimmed, lowercased, deduplicated). An invalid
/// host rejects the whole list and nothing is saved.
#[tauri::command]
pub async fn documents_set_cdn_allowlist(
    hosts: Vec<String>,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    docs::set_cdn_allowlist(&db, &hosts).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn documents_set_claude_artifacts_mode(
    mode: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mode = ClaudeArtifactsMode::parse(&mode)
        .ok_or_else(|| format!("unknown Claude artifacts mode: {mode}"))?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    docs::set_claude_artifacts_mode(&db, mode).map_err(|e| e.to_string())
}
