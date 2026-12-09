use std::path::PathBuf;

use tauri::State;

use claudette::db::Database;
use claudette::slash_commands::{self, SlashCommand};

use crate::state::AppState;

#[tauri::command]
pub async fn list_slash_commands(
    project_path: Option<String>,
    workspace_id: Option<String>,
    session_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<SlashCommand>, String> {
    let path = project_path.map(PathBuf::from);
    let mut commands = slash_commands::discover_slash_commands(path.as_deref());

    if let Some(ref sid) = session_id {
        let persistent = {
            let agents = state.agents.read().await;
            agents.get(sid).and_then(|s| s.persistent_session.clone())
        };
        if let Some(ps) = persistent {
            let acp_cmds = ps.acp_available_commands().await;
            if !acp_cmds.is_empty() {
                let source = match ps.kind() {
                    claudette::agent::AgentHarnessKind::AntigravityAcp => "antigravity",
                    _ => "acp",
                };
                slash_commands::merge_acp_slash_commands(&mut commands, &acp_cmds, source);
            } else if ps.kind() == claudette::agent::AgentHarnessKind::AntigravityAcp {
                slash_commands::merge_acp_slash_commands(
                    &mut commands,
                    &slash_commands::antigravity_builtin_slash_commands(),
                    "antigravity",
                );
            }
        } else if let Ok(db) = Database::open(&state.db_path) {
            let provider = db
                .get_app_setting(&format!("model_provider:{sid}"))
                .ok()
                .flatten()
                .or_else(|| db.get_app_setting("default_agent_backend").ok().flatten());
            if provider.as_deref() == Some("antigravity") {
                slash_commands::merge_acp_slash_commands(
                    &mut commands,
                    &slash_commands::antigravity_builtin_slash_commands(),
                    "antigravity",
                );
            }
        }
    }

    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    if let Some(ws_id) = workspace_id {
        let usage = db
            .get_slash_command_usage(&ws_id)
            .map_err(|e| e.to_string())?;
        slash_commands::sort_commands_by_usage(&mut commands, &usage);
    }

    Ok(commands)
}

#[tauri::command]
pub async fn record_slash_command_usage(
    workspace_id: String,
    command_name: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.record_slash_command_usage(&workspace_id, &command_name)
        .map_err(|e| e.to_string())
}
