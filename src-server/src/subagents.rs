use crate::ws::ServerState;
use claudette::agent::{AgentEvent, subagent_model, subagent_tracking::SubagentTracker};
use claudette::db::Database;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast::{Receiver, error::RecvError};

fn opt_str<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(|v| v.as_str())
}

fn worktree_path_for_session(db: &Database, session_id: &str) -> Option<PathBuf> {
    let session = db.get_chat_session(session_id).ok().flatten()?;
    let workspaces = db.list_workspaces().ok()?;
    workspaces
        .into_iter()
        .find(|w| w.id == session.workspace_id)
        .and_then(|w| w.worktree_path)
        .map(PathBuf::from)
}

/// Resolve which model a Claude subagent runs on for a remote session, using
/// the remote host's worktree, user config and installed plugins.
pub(crate) fn resolve_subagent_model(
    state: &ServerState,
    chat_session_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let worktree = worktree_path_for_session(&db, chat_session_id);
    let resolved = subagent_model::resolve_for_worktree(
        worktree.as_deref(),
        opt_str(params, "subagent_type"),
        opt_str(params, "input_model"),
        opt_str(params, "parent_model"),
    );
    serde_json::to_value(resolved).map_err(|e| e.to_string())
}

/// Stop a running background task (subagent or command) in a remote session's
/// persistent CLI process. Mirrors `commands::terminal::stop_agent_background_task`.
pub(crate) async fn stop_agent_background_task(
    state: &ServerState,
    chat_session_id: &str,
    task_id: &str,
) -> Result<Value, String> {
    let ps = {
        let agents = state.agents.read().await;
        agents
            .get(chat_session_id)
            .and_then(|session| session.persistent_session.clone())
    };
    let Some(ps) = ps else {
        return Err("Agent session is not running".to_string());
    };
    ps.send_task_stop(task_id).await?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let _ = db.update_agent_task_terminal_tab_status(
        chat_session_id,
        task_id,
        "stopped",
        Some("Stopped by user"),
        None,
    );
    if let Ok(Some(tab)) = db.get_terminal_tab_by_agent_task(chat_session_id, task_id) {
        let event = claudette::agent::background::AgentBackgroundTaskEvent {
            kind: claudette::agent::background::AgentBackgroundTaskEventKind::Status,
            workspace_id: tab.workspace_id.clone(),
            chat_session_id: chat_session_id.to_string(),
            tab,
        };
        state.emit(json!({"event": "agent-background-task", "payload": event}));
    }
    Ok(Value::Null)
}

pub(crate) fn observe_process(
    state: Arc<ServerState>,
    session: String,
    pid: u32,
    generation: i64,
    mut rx: Receiver<AgentEvent>,
) {
    tokio::spawn(async move {
        let mut tracker = SubagentTracker::default();
        let persist =
            |update: &claudette::agent::SubagentRunUpdate| match Database::open(&state.db_path)
                .and_then(|db| db.observe_subagent(&session, generation, update))
            {
                Ok(Some(row)) => {
                    state.emit(serde_json::json!({"event":"subagent-run-updated","payload":row}))
                }
                Ok(None) => {}
                Err(error) => tracing::warn!(%error,"failed to save subagent update"),
            };
        loop {
            match rx.recv().await {
                Ok(AgentEvent::ProcessExited(_)) | Err(RecvError::Closed) => break,
                Err(RecvError::Lagged(count)) => {
                    tracing::warn!(count, "subagent observer missed process events");
                    disconnect(&state, &session, pid, generation).await;
                }
                Ok(event) => {
                    if let Some(update) = tracker.observe(&event) {
                        persist(&update);
                    }
                }
            }
        }
        disconnect(&state, &session, pid, generation).await;
    });
}

async fn disconnect(state: &ServerState, session: &str, pid: u32, generation: i64) {
    let agents = state.agents.read().await;
    if agents
        .get(session)
        .and_then(|s| s.persistent_session.as_ref())
        .is_some_and(|ps| ps.pid() != pid)
    {
        return;
    }
    match Database::open(&state.db_path)
        .and_then(|db| db.disconnect_subagent_process(session, generation))
    {
        Ok(rows) => {
            for row in rows {
                state.emit(serde_json::json!({"event":"subagent-run-updated","payload":row}));
            }
        }
        Err(error) => tracing::warn!(%error,"failed to disconnect child observations"),
    }
}
