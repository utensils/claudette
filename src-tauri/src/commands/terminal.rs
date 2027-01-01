use crate::state::AppState;
use claudette::agent::background::AgentBackgroundTaskEvent;
use claudette::db::Database;
use claudette::model::TerminalTab;
use tauri::{AppHandle, Emitter, State};

#[tauri::command]
pub async fn create_terminal_tab(
    workspace_id: String,
    state: State<'_, AppState>,
) -> Result<TerminalTab, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;

    let max_id = db.max_terminal_tab_id().map_err(|e| e.to_string())?;
    let new_id = max_id + 1;

    let existing = db
        .list_terminal_tabs_by_workspace(&workspace_id)
        .map_err(|e| e.to_string())?;
    let sort_order = existing.len() as i32;

    // Find the lowest unused terminal number to avoid title collisions.
    let mut n = 1;
    let used_titles: Vec<_> = existing.iter().map(|t| t.title.as_str()).collect();
    while used_titles.contains(&format!("Terminal {n}").as_str()) {
        n += 1;
    }

    let tab = TerminalTab {
        id: new_id,
        workspace_id,
        title: format!("Terminal {n}"),
        kind: Default::default(),
        is_script_output: false,
        sort_order,
        created_at: now_iso(),
    };

    db.insert_terminal_tab(&tab).map_err(|e| e.to_string())?;

    Ok(tab)
}

#[tauri::command]
pub async fn delete_terminal_tab(id: i64, state: State<'_, AppState>) -> Result<(), String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.delete_terminal_tab(id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_terminal_tabs(
    workspace_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<TerminalTab>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.list_terminal_tabs_by_workspace(&workspace_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_terminal_tab_order(
    workspace_id: String,
    tab_ids: Vec<i64>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.update_terminal_tab_sort_order(&workspace_id, &tab_ids)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn stop_agent_background_task(
    chat_session_id: String,
    task_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let ps = {
        let agents = state.agents.read().await;
        agents
            .get(&chat_session_id)
            .and_then(|session| session.persistent_session.clone())
    };
    let Some(ps) = ps else {
        return Err("Agent session is not running".to_string());
    };
    ps.send_task_stop(&task_id).await?;
    {
        let mut agents = state.agents.write().await;
        if let Some(session) = agents.get_mut(&chat_session_id) {
            session.running_background_tasks.remove(&task_id);
            session.background_task_output_paths.remove(&task_id);
            let _ = app.emit(
                "agent-background-task-status",
                AgentBackgroundTaskEvent::stopped(
                    &session.workspace_id,
                    &chat_session_id,
                    &task_id,
                ),
            );
        }
    }

    Ok(())
}

fn now_iso() -> String {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}", dur.as_secs())
}
