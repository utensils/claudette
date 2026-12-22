//! Thin wrappers over [`claudette::pr_review::settings`]: a repository's
//! pull request review prompt and model.

use claudette::db::Database;
use claudette::ops::OpsError;
use claudette::pr_review::model::ReviewModelIssue;
use claudette::pr_review::settings::{self as core, ReviewSettings};
use serde::Serialize;
use tauri::State;

use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct ReviewSettingsInfo {
    #[serde(flatten)]
    settings: ReviewSettings,
    /// Set when a review can't run on the resolved model.
    model_issue: Option<ReviewModelIssue>,
}

/// The settings a review starts with.
pub(crate) async fn load(state: &AppState, repo_id: String) -> Result<ReviewSettings, String> {
    let info = change_and_read(state, repo_id, |_, _| Ok(())).await?;
    Ok(info.settings)
}

/// Apply `change`, then answer with the settings as they are now. Off the
/// async runtime, because resolving them reads `.claudette.json`.
async fn change_and_read(
    state: &AppState,
    repo_id: String,
    change: impl FnOnce(&Database, &str) -> Result<(), OpsError> + Send + 'static,
) -> Result<ReviewSettingsInfo, String> {
    let db_path = state.db_path.clone();
    tokio::task::spawn_blocking(move || {
        let db = Database::open(&db_path).map_err(|e| e.to_string())?;
        change(&db, &repo_id).map_err(|e| e.to_string())?;
        let settings = core::review_settings(&db, &repo_id).map_err(|e| e.to_string())?;
        let model_issue = super::agent_backends::review_model_issue(
            &db,
            settings.model.backend_id.as_deref(),
            settings.model.model.as_deref(),
        );
        Ok(ReviewSettingsInfo {
            settings,
            model_issue,
        })
    })
    .await
    .map_err(|e| format!("Review settings task failed: {e}"))?
}

/// The resolved prompt template and model, and where each came from.
#[tauri::command]
pub async fn get_review_settings(
    repo_id: String,
    state: State<'_, AppState>,
) -> Result<ReviewSettingsInfo, String> {
    change_and_read(&state, repo_id, |_, _| Ok(())).await
}

/// Set the user's own review prompt. `null` or blank resets it.
#[tauri::command]
pub async fn set_review_prompt(
    repo_id: String,
    prompt: Option<String>,
    state: State<'_, AppState>,
) -> Result<ReviewSettingsInfo, String> {
    change_and_read(&state, repo_id, move |db, id| {
        core::set_review_prompt(db, id, prompt.as_deref())
    })
    .await
}

/// Set the user's own review model and its backend. A `null` or blank `model`
/// resets both.
#[tauri::command]
pub async fn set_review_model(
    repo_id: String,
    model: Option<String>,
    backend_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<ReviewSettingsInfo, String> {
    change_and_read(&state, repo_id, move |db, id| {
        core::set_review_model(db, id, model.as_deref(), backend_id.as_deref())
    })
    .await
}

/// Forget the user's own prompt and model.
#[tauri::command]
pub async fn reset_review_settings(
    repo_id: String,
    state: State<'_, AppState>,
) -> Result<ReviewSettingsInfo, String> {
    change_and_read(&state, repo_id, core::reset_review_settings).await
}
