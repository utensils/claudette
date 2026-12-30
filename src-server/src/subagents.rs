use crate::ws::{PendingPermission, ServerState};
use claudette::agent::{
    AgentEvent, ChildControlReplay, ControlRequestInner, StreamEvent, is_codex_approval_tool_name,
    strip_subagent_run_id, subagent_model, subagent_tracking::SubagentTracker,
};
use claudette::db::Database;
use claudette::tool_requests::{self, ToolRequestContext, ToolRequestDecision};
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

/// Route a `ControlRequest` from either an active turn (`owner_pid = None`) or
/// the process-lifetime subagent observer (`owner_pid = Some(pid)`).
/// Interactive prompts (`AskUserQuestion`, `ExitPlanMode`, Codex approvals, and
/// the tool requests [`tool_requests::decide`] puts to the user) are queued in
/// `pending_permissions` and emitted via `agent-permission-prompt`; every other
/// tool request is answered immediately.
pub async fn route_control_request(
    state: &ServerState,
    workspace_id: &str,
    chat_session_id: &str,
    event: &AgentEvent,
    owner_pid: Option<u32>,
) -> bool {
    let AgentEvent::Stream(StreamEvent::ControlRequest {
        request_id,
        request,
    }) = event
    else {
        return false;
    };
    let ControlRequestInner::CanUseTool {
        tool_name,
        tool_use_id,
        input,
        ..
    } = request
    else {
        tracing::warn!(
            target: "claudette::ws",
            chat_session_id = %chat_session_id,
            request_id = %request_id,
            "ignoring unhandled control_request subtype"
        );
        return false;
    };

    let child_owned = owner_pid.is_some();
    let is_interactive = matches!(tool_name.as_str(), "AskUserQuestion" | "ExitPlanMode")
        || is_codex_approval_tool_name(tool_name);

    // Before the lock: no SQLite under the `agents` write lock.
    let can_ask = !is_interactive && tool_requests::can_ask(&state.db_path, chat_session_id);
    let mut permission_response = None;
    let mut emit_prompt = false;
    {
        let mut agents = state.agents.write().await;
        if let Some(owner) = owner_pid
            && agents
                .get(chat_session_id)
                .and_then(|s| s.persistent_session.as_ref())
                .is_none_or(|ps| ps.pid() != owner)
        {
            tracing::warn!(
                target: "claudette::ws",
                chat_session_id = %chat_session_id,
                request_id = %request_id,
                tool_name = %tool_name,
                owner_pid = owner,
                "dropping control_request from inactive or replaced process"
            );
            return false;
        }
        if let Some(session) = agents.get_mut(chat_session_id) {
            let cleaned_input = child_owned.then(|| strip_subagent_run_id(input));
            let decision = if is_interactive {
                ToolRequestDecision::AskUser
            } else {
                tool_requests::decide(
                    ToolRequestContext {
                        allowed_tools: &session.session_allowed_tools,
                        plan_mode: session.session_plan_mode,
                        exited_plan: session.session_exited_plan,
                        can_ask,
                    },
                    tool_name,
                    cleaned_input.as_ref().unwrap_or(input),
                )
            };
            if let ToolRequestDecision::Answer(response) = decision {
                permission_response = session.persistent_session.clone().map(|ps| (ps, response));
                if permission_response.is_none() {
                    tracing::warn!(
                        target: "claudette::ws",
                        chat_session_id = %chat_session_id,
                        request_id = %request_id,
                        tool_name = %tool_name,
                        "cannot respond to control_request: no active persistent session"
                    );
                }
            } else {
                if tool_name == "ExitPlanMode" {
                    session.session_exited_plan = true;
                }
                session.pending_permissions.insert(
                    tool_use_id.clone(),
                    PendingPermission {
                        child_owned,
                        request_id: request_id.clone(),
                        tool_name: tool_name.clone(),
                        original_input: input.clone(),
                    },
                );
                if child_owned && let Some(ps) = &session.persistent_session {
                    ps.child_request_put_to_user(request_id);
                }
                emit_prompt = true;
            }
        } else if is_interactive {
            emit_prompt = true;
        } else {
            tracing::warn!(
                target: "claudette::ws",
                chat_session_id = %chat_session_id,
                request_id = %request_id,
                tool_name = %tool_name,
                "cannot respond to control_request: chat session state not found"
            );
        }
    }

    if emit_prompt {
        state.emit(json!({
            "event": "agent-permission-prompt",
            "payload": {
                "workspace_id": workspace_id,
                "chat_session_id": chat_session_id,
                "tool_use_id": tool_use_id,
                "child_owned": child_owned,
                "tool_name": tool_name,
                "request_id": request_id,
                "input": input,
            }
        }));
    } else if let Some((ps, response)) = permission_response
        && let Err(e) = ps.send_control_response(request_id, response).await
    {
        tracing::warn!(
            target: "claudette::ws",
            chat_session_id = %chat_session_id,
            tool_name = %tool_name,
            error = %e,
            "failed to respond to control_request"
        );
    }

    true
}

pub fn observe_process(
    state: Arc<ServerState>,
    workspace_id: String,
    session: String,
    pid: u32,
    generation: i64,
    mut rx: Receiver<AgentEvent>,
    mut controls: ChildControlReplay,
) {
    tokio::spawn(async move {
        let mut tracker = SubagentTracker::default();
        let mut restore_controls = true;
        loop {
            if restore_controls {
                sync_controls(
                    &state,
                    &workspace_id,
                    &session,
                    pid,
                    generation,
                    controls.reconcile(true),
                )
                .await;
                restore_controls = false;
            }
            match rx.recv().await {
                Ok(AgentEvent::SubagentControl(_) | AgentEvent::SubagentControlResolved { .. }) => {
                    sync_controls(
                        &state,
                        &workspace_id,
                        &session,
                        pid,
                        generation,
                        controls.reconcile(false),
                    )
                    .await;
                }
                Ok(AgentEvent::ProcessExited(_)) | Err(RecvError::Closed) => break,
                Err(RecvError::Lagged(count)) => {
                    tracing::warn!(count, "subagent observer missed process events");
                    disconnect(&state, &session, pid, generation).await;
                    restore_controls = true;
                }
                Ok(event) => {
                    if let Some(update) = tracker.observe(&event) {
                        let agents = state.agents.read().await;
                        if agents
                            .get(&session)
                            .and_then(|s| s.persistent_session.as_ref())
                            .is_none_or(|ps| ps.pid() != pid)
                        {
                            continue;
                        }
                        drop(agents);
                        persist(&state, &session, generation, &update);
                    }
                }
            }
        }
        sync_controls(
            &state,
            &workspace_id,
            &session,
            pid,
            generation,
            controls.finish(),
        )
        .await;
        disconnect(&state, &session, pid, generation).await;
    });
}

fn persist(
    state: &ServerState,
    session: &str,
    generation: i64,
    update: &claudette::agent::SubagentRunUpdate,
) {
    match Database::open(&state.db_path)
        .and_then(|db| db.observe_subagent(session, generation, update))
    {
        Ok(Some(row)) => {
            state.emit(serde_json::json!({"event":"subagent-run-updated","payload":row}))
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(%error,"failed to save subagent update"),
    }
}

async fn sync_controls(
    state: &ServerState,
    workspace_id: &str,
    session: &str,
    pid: u32,
    generation: i64,
    changes: Vec<AgentEvent>,
) {
    for change in changes {
        match change {
            AgentEvent::SubagentControlResolved { tool_use_id } => {
                {
                    let mut agents = state.agents.write().await;
                    if let Some(agent) = agents.get_mut(session) {
                        agent.pending_permissions.remove(&tool_use_id);
                    }
                }
                state.emit(json!({
                    "event": "subagent-control-resolved",
                    "payload": {
                        "chat_session_id": session,
                        "tool_use_id": tool_use_id,
                    }
                }));
            }
            AgentEvent::SubagentControl(request) => {
                route_control_request(
                    state,
                    workspace_id,
                    session,
                    &AgentEvent::Stream(request),
                    Some(pid),
                )
                .await;
            }
            AgentEvent::SubagentRun(update) => {
                persist(state, session, generation, &update);
            }
            _ => unreachable!(
                "reconciliation only returns worker controls and attention observations"
            ),
        }
    }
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
