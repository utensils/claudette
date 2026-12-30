//! Tauri wrappers for multiple Claude accounts. Logic lives in
//! `claudette::claude_accounts`.

use serde::Serialize;
use tauri::State;

use claudette::db::Database;
use claudette::model::{ClaudeAccount, RepositoryClaudeAccounts, WorkspaceClaudeAccountChoice};
use claudette::usage::claude_model_access::{self, AccessRefresh, ClaudeModelAccess};

use crate::state::AppState;

fn open(state: &AppState) -> Result<Database, String> {
    Database::open(&state.db_path).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_claude_accounts(
    state: State<'_, AppState>,
) -> Result<Vec<ClaudeAccount>, String> {
    open(&state)?
        .list_claude_accounts()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_claude_account(
    label: String,
    state: State<'_, AppState>,
) -> Result<ClaudeAccount, String> {
    claudette::claude_accounts::create_account(&open(&state)?, &label)
}

#[tauri::command]
pub async fn rename_claude_account(
    id: String,
    label: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    claudette::claude_accounts::rename_account(&open(&state)?, &id, &label)
}

#[tauri::command]
pub async fn delete_claude_account(id: String, state: State<'_, AppState>) -> Result<(), String> {
    claudette::claude_accounts::delete_account(&state.db_path, &id).await
}

#[tauri::command]
pub async fn get_repository_claude_accounts(
    repository_id: String,
    state: State<'_, AppState>,
) -> Result<RepositoryClaudeAccounts, String> {
    open(&state)?
        .get_repository_claude_accounts(&repository_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_repository_claude_accounts(
    repository_id: String,
    account_ids: Vec<String>,
    default_account_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    open(&state)?
        .set_repository_claude_accounts(
            &repository_id,
            &RepositoryClaudeAccounts {
                account_ids,
                default_account_id,
            },
        )
        .map_err(|e| e.to_string())
}

/// A workspace's stored choice plus the account its next turn will use.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceClaudeAccount {
    pub choice: WorkspaceClaudeAccountChoice,
    /// `None` is the system login.
    pub effective_account_id: Option<String>,
}

#[tauri::command]
pub async fn get_workspace_claude_account(
    workspace_id: String,
    state: State<'_, AppState>,
) -> Result<WorkspaceClaudeAccount, String> {
    let db = open(&state)?;
    let choice = db
        .get_workspace_claude_account(&workspace_id)
        .map_err(|e| e.to_string())?;
    let effective = claudette::claude_accounts::resolve_workspace_account(&db, &workspace_id)
        .map_err(|e| e.to_string())?;
    Ok(WorkspaceClaudeAccount {
        choice,
        effective_account_id: effective.map(|a| a.id),
    })
}

/// Takes effect on the workspace's next turn: the session restarts and
/// resumes under the new account.
#[tauri::command]
pub async fn set_workspace_claude_account(
    workspace_id: String,
    choice: WorkspaceClaudeAccountChoice,
    state: State<'_, AppState>,
) -> Result<(), String> {
    open(&state)?
        .set_workspace_claude_account(&workspace_id, &choice)
        .map_err(|e| e.to_string())
}

/// Anthropic's access-program badges for an account's models (`None`: the
/// system login). `refresh` other than `never` may read the Claude login from
/// the keychain, so callers pass it only on a user action.
#[tauri::command]
pub async fn get_claude_model_access(
    account_id: Option<String>,
    refresh: AccessRefresh,
    state: State<'_, AppState>,
) -> Result<ClaudeModelAccess, String> {
    claude_model_access::get_model_access(&state.db_path, account_id.as_deref(), refresh).await
}
