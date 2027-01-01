use std::sync::Arc;

use claudette::agent::{
    self, AgentEvent, AgentSettings, InnerStreamEvent, PersistentSession, StreamEvent,
};
use claudette::chat::{
    CheckpointArgs, PersistAssistantArgs, create_turn_checkpoint, persist_main_chat_assistant,
};
use claudette::db::Database;
use claudette::model::{ChatMessage, ChatRole};
use claudette::remote_access::Role;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde_json::json;

use crate::ws::{AgentSessionState, PtyHandle, QueuedMessage, ServerState};

use claudette::permissions::tools_for_level;

/// Dispatch a JSON-RPC request and return a JSON-RPC response.
pub async fn handle_request(
    state: &Arc<ServerState>,
    request: &serde_json::Value,
) -> serde_json::Value {
    let id = request
        .get("id")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let method = request.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or_default();
    rpc_envelope(id, dispatch(state, method, params).await)
}

/// Wrap a handler result in a JSON-RPC response envelope.
pub fn rpc_envelope(
    id: serde_json::Value,
    result: Result<serde_json::Value, String>,
) -> serde_json::Value {
    match result {
        Ok(value) => json!({"id": id, "result": value}),
        Err(msg) => json!({"id": id, "error": {"code": -1, "message": msg}}),
    }
}

/// [`rpc_envelope`] for an error that may carry structured `data`. With no
/// `data` the envelope is the same as [`rpc_envelope`]'s.
pub fn rpc_envelope_with_data(
    id: serde_json::Value,
    result: Result<serde_json::Value, claudette::rpc::RpcError>,
) -> serde_json::Value {
    match result {
        Ok(value) => json!({"id": id, "result": value}),
        Err(error) => json!({"id": id, "error": error}),
    }
}

/// Route one method call to its handler.
pub async fn dispatch(
    state: &Arc<ServerState>,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    match method {
        "load_initial_data" => handle_load_initial_data(state).await,
        "load_chat_history" => {
            let chat_session_id = param_chat_session_id(&params);
            handle_load_chat_history(state, &chat_session_id).await
        }
        "load_completed_turns" => {
            let chat_session_id = param_chat_session_id(&params);
            handle_load_completed_turns(state, &chat_session_id)
        }
        "get_chat_snapshot" => {
            let chat_session_id = param_chat_session_id(&params);
            let limit = crate::snapshot::clamp_limit(params.get("limit").and_then(|v| v.as_i64()));
            let before = params
                .get("before_message_id")
                .or_else(|| params.get("beforeMessageId"))
                .and_then(|v| v.as_str())
                .map(String::from);
            match crate::snapshot::build(state, &chat_session_id, limit, before.as_deref()).await {
                Ok(snapshot) => serde_json::to_value(snapshot).map_err(|e| e.to_string()),
                Err(e) => Err(e),
            }
        }
        "send_chat_message" => {
            let chat_session_id = param_chat_session_id(&params);
            let content = param_str(&params, "content");
            let permission_level = params
                .get("permission_level")
                .and_then(|v| v.as_str())
                .map(String::from);
            let model = params
                .get("model")
                .and_then(|v| v.as_str())
                .map(String::from);
            let fast_mode = params.get("fast_mode").and_then(|v| v.as_bool());
            let thinking_enabled = params.get("thinking_enabled").and_then(|v| v.as_bool());
            let plan_mode = params.get("plan_mode").and_then(|v| v.as_bool());
            let effort = params
                .get("effort")
                .and_then(|v| v.as_str())
                .map(String::from);
            let chrome_enabled = params.get("chrome_enabled").and_then(|v| v.as_bool());
            let disable_1m_context = params.get("disable_1m_context").and_then(|v| v.as_bool());
            let backend_id = params
                .get("backend_id")
                .and_then(|v| v.as_str())
                .map(String::from);
            let mentioned_files: Option<Vec<String>> = params
                .get("mentioned_files")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            // Clients pass their optimistic message's id so the persisted
            // row matches it (no duplicate after a history reload).
            let message_id = params
                .get("message_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from);
            handle_send_chat_message(
                state,
                &chat_session_id,
                message_id,
                &content,
                permission_level.as_deref(),
                model,
                fast_mode,
                thinking_enabled,
                plan_mode,
                effort,
                chrome_enabled,
                disable_1m_context,
                backend_id,
                mentioned_files,
            )
            .await
        }
        "steer_queued_chat_message" => {
            let chat_session_id = param_chat_session_id(&params);
            let content = param_str(&params, "content");
            let message_id = params
                .get("message_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from);
            let mentioned_files: Vec<String> = params
                .get("mentioned_files")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            handle_steer_queued_chat_message(
                state,
                &chat_session_id,
                &content,
                message_id,
                mentioned_files,
            )
            .await
        }
        // The host serves this with its caller's role; without a caller, with
        // the least role that may answer at all.
        "submit_agent_answer" => submit_agent_answer(state, &params, Role::Collaborator).await,
        "submit_plan_approval" => {
            let chat_session_id = param_chat_session_id(&params);
            let tool_use_id = param_str(&params, "tool_use_id");
            let approved = params
                .get("approved")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let reason = params
                .get("reason")
                .and_then(|v| v.as_str())
                .map(String::from);
            handle_submit_approval(
                state,
                &chat_session_id,
                &tool_use_id,
                approved,
                reason,
                ApprovalKind::PlanModeOnly,
            )
            .await
        }
        "submit_agent_approval" => {
            let chat_session_id = param_chat_session_id(&params);
            let tool_use_id = param_str(&params, "tool_use_id");
            let approved = params
                .get("approved")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let reason = params
                .get("reason")
                .and_then(|v| v.as_str())
                .map(String::from);
            handle_submit_approval(
                state,
                &chat_session_id,
                &tool_use_id,
                approved,
                reason,
                ApprovalKind::AnyApprovalTool,
            )
            .await
        }
        "stop_agent" => {
            let chat_session_id = param_chat_session_id(&params);
            handle_stop_agent(state, &chat_session_id).await
        }
        "list_session_additional_dirs" => {
            let chat_session_id = param_chat_session_id(&params);
            let db = open_db(state)?;
            let dirs = claudette::session_dirs::list_session_dirs(&db, &chat_session_id)?;
            serde_json::to_value(dirs).map_err(|e| e.to_string())
        }
        "add_session_additional_dir" => {
            let chat_session_id = param_chat_session_id(&params);
            let path = param_str(&params, "path");
            let db = open_db(state)?;
            let wt = worktree_path_for_session(&db, &chat_session_id);
            let res = claudette::session_dirs::add_session_dir(
                &db,
                &chat_session_id,
                &path,
                wt.as_deref(),
            )?;
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        "remove_session_additional_dir" => {
            let chat_session_id = param_chat_session_id(&params);
            let path = param_str(&params, "path");
            let db = open_db(state)?;
            let wt = worktree_path_for_session(&db, &chat_session_id);
            let res = claudette::session_dirs::remove_session_dir(
                &db,
                &chat_session_id,
                &path,
                wt.as_deref(),
            )?;
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        "clear_session_additional_dirs" => {
            let chat_session_id = param_chat_session_id(&params);
            let db = open_db(state)?;
            let count = claudette::session_dirs::clear_session_dirs(&db, &chat_session_id)?;
            serde_json::to_value(count).map_err(|e| e.to_string())
        }
        "reset_agent_session" => {
            let chat_session_id = param_chat_session_id(&params);
            let mut agents = state.agents.write().await;
            let why = Some("the agent session was reset");
            crate::queued::drop_session(state, &mut agents, &chat_session_id, why);
            Ok(json!(null))
        }
        "list_repositories" => {
            let db = open_db(state).map_err(|e| e.to_string());
            match db {
                Ok(db) => db
                    .list_repositories()
                    .map(|repos| serde_json::to_value(repos).unwrap_or_default())
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e),
            }
        }
        "list_workspaces" => {
            let db = open_db(state).map_err(|e| e.to_string());
            match db {
                Ok(db) => db
                    .list_workspaces()
                    .map(|ws| serde_json::to_value(ws).unwrap_or_default())
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e),
            }
        }
        "create_workspace" => {
            // `repo_id` is the desktop host's (IPC) spelling.
            let repository_id = Some(param_str(&params, "repository_id"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| param_str(&params, "repo_id"));
            let name = param_str(&params, "name");
            let preserve_supplied_name = params
                .get("preserve_name")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let input_values: Option<std::collections::HashMap<String, String>> = params
                .get("input_values")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            handle_create_workspace(
                state,
                &repository_id,
                &name,
                preserve_supplied_name,
                input_values,
            )
            .await
        }
        "archive_workspace" => {
            let workspace_id = param_str(&params, "workspace_id");
            let delete_branch = params.get("delete_branch").and_then(|v| v.as_bool());
            handle_archive_workspace(state, &workspace_id, delete_branch).await
        }
        "clear_attention" => {
            // Attention is derived from pending controls in snapshots; there
            // is no separate flag to clear. Accepted so clients that call it
            // after viewing a session don't get an error.
            Ok(json!(null))
        }
        "read_plan_file" => {
            let path = param_str(&params, "path");
            handle_read_plan_file(path).await
        }
        "restore_workspace" => {
            let workspace_id = param_str(&params, "workspace_id");
            handle_restore_workspace(state, &workspace_id).await
        }
        "allow_workspace_code" => {
            let workspace_id = param_str(&params, "workspace_id");
            let head_sha = param_str(&params, "head_sha");
            handle_allow_workspace_code(state, &workspace_id, &head_sha).await
        }
        "workspace_code_head" => {
            let workspace_id = param_str(&params, "workspace_id");
            let mut db = open_db(state)?;
            let head = claudette::ops::code_trust::head(&mut db, &workspace_id).await;
            Ok(json!({ "head_sha": head.map_err(|e| e.to_string())? }))
        }
        "load_diff_files" => {
            let workspace_id = param_str(&params, "workspace_id");
            handle_load_diff_files(state, &workspace_id).await
        }
        "load_file_diff" => {
            let worktree_path = param_str(&params, "worktree_path");
            let file_path = param_str(&params, "file_path");
            let merge_base = param_str(&params, "merge_base");
            let diff_layer = params
                .get("diff_layer")
                .and_then(|v| v.as_str())
                .map(String::from);
            // Caller-supplied path and revision: confine to shared workspaces.
            claudette::remote_access::confine::diff_request(
                &open_db(state)?,
                &worktree_path,
                &file_path,
                &merge_base,
            )
            .map_err(|e| e.to_string())?;
            handle_load_file_diff(
                &worktree_path,
                &file_path,
                &merge_base,
                diff_layer.as_deref(),
            )
            .await
        }
        "load_commit_file_diff" => {
            let worktree_path = param_str(&params, "worktree_path");
            let commit_hash = param_str(&params, "commit_hash");
            let file_path = param_str(&params, "file_path");
            claudette::remote_access::confine::diff_request(
                &open_db(state)?,
                &worktree_path,
                &file_path,
                &commit_hash,
            )
            .map_err(|e| e.to_string())?;
            handle_load_commit_file_diff(&worktree_path, &commit_hash, &file_path).await
        }
        "spawn_pty" => {
            let workspace_id = param_str(&params, "workspace_id");
            let cwd = param_str(&params, "cwd");
            let rows = params.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u16;
            let cols = params.get("cols").and_then(|v| v.as_u64()).unwrap_or(80) as u16;
            handle_spawn_pty(state, &workspace_id, &cwd, rows, cols).await
        }
        "write_pty" => {
            let pty_id = params.get("pty_id").and_then(|v| v.as_u64()).unwrap_or(0);
            let data: Vec<u8> = params
                .get("data")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|b| b.as_u64().map(|n| n as u8))
                        .collect()
                })
                .unwrap_or_default();
            handle_write_pty(state, pty_id, &data).await
        }
        "resize_pty" => {
            let pty_id = params.get("pty_id").and_then(|v| v.as_u64()).unwrap_or(0);
            let rows = params.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u16;
            let cols = params.get("cols").and_then(|v| v.as_u64()).unwrap_or(80) as u16;
            handle_resize_pty(state, pty_id, rows, cols).await
        }
        "close_pty" => {
            let pty_id = params.get("pty_id").and_then(|v| v.as_u64()).unwrap_or(0);
            handle_close_pty(state, pty_id).await
        }
        "get_app_setting" => {
            let key = param_str(&params, "key");
            handle_get_app_setting(state, &key)
        }
        "set_app_setting" => {
            let key = param_str(&params, "key");
            // Every caller here is remote: relay settings and role grants
            // are never writable from another device, whatever its role.
            claudette::remote_access::check_remote_setting_write(&key)
                .map_err(|e| e.to_string())?;
            let value = param_str(&params, "value");
            let out = handle_set_app_setting(state, &key, &value).await;
            if out.is_ok() {
                state.turn_settings.setting_changed(&key, Some(&value));
            }
            out
        }
        "list_chat_sessions" => {
            let workspace_id = param_str(&params, "workspace_id");
            let include_archived = params
                .get("include_archived")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            handle_list_chat_sessions(state, &workspace_id, include_archived)
        }
        "get_subagent_runs" => {
            let db = open_db(state)?;
            serde_json::to_value(
                db.list_subagent_runs(&param_chat_session_id(&params))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())
        }
        "resolve_subagent_model" => crate::subagents::resolve_subagent_model(
            state,
            &param_chat_session_id(&params),
            &params,
        ),
        "stop_agent_background_task" => {
            crate::subagents::stop_agent_background_task(
                state,
                &param_chat_session_id(&params),
                &param_str(&params, "task_id"),
            )
            .await
        }
        "list_child_runs" => crate::child_runs::list(state, &param_chat_session_id(&params)),
        "request_child_run_stop" => crate::child_runs::request_stop(
            state,
            &param_chat_session_id(&params),
            &param_str(&params, "id"),
        ),
        "get_chat_session" => {
            let chat_session_id = param_chat_session_id(&params);
            handle_get_chat_session(state, &chat_session_id)
        }
        "create_chat_session" => {
            let workspace_id = param_str(&params, "workspace_id");
            handle_create_chat_session(state, &workspace_id)
        }
        "rename_chat_session" => {
            let chat_session_id = param_chat_session_id(&params);
            let name = param_str(&params, "name");
            handle_rename_chat_session(state, &chat_session_id, &name)
        }
        "archive_chat_session" => {
            let chat_session_id = param_chat_session_id(&params);
            // Same casing the desktop IPC reads; absent means replace.
            let auto_replace = params
                .get("autoReplace")
                .or_else(|| params.get("auto_replace"))
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            handle_archive_chat_session(state, &chat_session_id, auto_replace).await
        }
        "refresh_claude_flags" => {
            // Drop the cache so the next `cached_claude_flag_defs` call
            // re-runs `discover_claude_flags()`. Useful when `claude` has
            // been upgraded while the server is running. Returns null —
            // the next turn (or an explicit list call, if the wire ever
            // grows one) re-fetches lazily.
            let mut guard = state.claude_flag_defs.write().await;
            *guard = None;
            Ok(json!(null))
        }
        // Mobile-facing methods live in their own module (`mobile.rs`).
        m if crate::mobile::handles(m) => crate::mobile::dispatch(state, m, params).await,
        _ => Err(format!("Unknown method: {method}")),
    }
}

/// Whether a session's running CLI must be torn down because the
/// env-provider output changed since it was spawned. Without a running
/// process there is nothing stale to tear down.
fn env_drift_requires_reset(
    has_running_process: bool,
    turn_count: u32,
    spawned_env: &claudette::env_provider::types::EnvMap,
    current_env: &claudette::env_provider::types::EnvMap,
) -> bool {
    has_running_process && turn_count > 0 && spawned_env != current_env
}

/// Start over with a new conversation in the new environment. Messages queued
/// for the old one are named in the chat, as nothing sends them any more.
pub(crate) fn reset_for_new_env(
    state: &ServerState,
    chat_session_id: &str,
    session: &mut crate::ws::AgentSessionState,
) {
    session.session_id = uuid::Uuid::new_v4().to_string();
    session.turn_count = 0;
    session.active_pid = None;
    session.session_resolved_env = Default::default();
    session.persistent_session = None;
    session.pending_permissions.clear();
    let queued = crate::queued::take_all(state, session);
    let why = "the agent was restarted because the environment changed";
    crate::queued::tell_not_sent(state, &session.workspace_id, chat_session_id, &queued, why);
}

/// Fingerprint of the spawn-time agent flags; a change forces a respawn.
#[allow(clippy::too_many_arguments)]
fn worktree_path_for_session(db: &Database, session_id: &str) -> Option<std::path::PathBuf> {
    let chat_session = db.get_chat_session(session_id).ok().flatten()?;
    let workspaces = db.list_workspaces().ok()?;
    let ws = workspaces
        .into_iter()
        .find(|w| w.id == chat_session.workspace_id)?;
    ws.worktree_path.map(std::path::PathBuf::from)
}

/// Whether the running agent for a chat executes tools without asking:
/// the level its CLI was spawned with (the first field of its
/// [`spawn_signature`]) is `full`. `None` when no CLI is running.
pub async fn session_bypasses_approval(state: &ServerState, chat_session_id: &str) -> Option<bool> {
    let agents = state.agents.read().await;
    let session = agents.get(chat_session_id)?;
    session.persistent_session.as_ref()?;
    signature_bypasses_approval(&session.spawn_signature)
}

/// Whether a [`spawn_signature`] was spawned at a level that bypasses
/// approval. `None` for an empty signature (nothing spawned yet).
fn signature_bypasses_approval(signature: &str) -> Option<bool> {
    let level = signature.split('|').next()?;
    (!level.is_empty()).then(|| claudette::permissions::is_bypass_tools(&tools_for_level(level)))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_signature(
    permission_level: &str,
    model: Option<&str>,
    fast_mode: Option<bool>,
    thinking_enabled: Option<bool>,
    plan_mode: Option<bool>,
    effort: Option<&str>,
    chrome_enabled: Option<bool>,
    disable_1m_context: Option<bool>,
    additional_dirs: &[String],
) -> String {
    format!(
        "{permission_level}|{}|{}|{}|{}|{}|{}|{}|{}",
        model.unwrap_or(""),
        fast_mode.unwrap_or(false),
        thinking_enabled.unwrap_or(false),
        plan_mode.unwrap_or(false),
        effort.unwrap_or(""),
        chrome_enabled.unwrap_or(false),
        disable_1m_context.unwrap_or(false),
        additional_dirs.join("\x1f"),
    )
}

/// Payload for the `agent-stream` event. The desktop UI keys streams on
/// `chat_session_id` (matching the local Tauri event); the mobile client
/// reads the older `session_id`. Emit both so neither breaks.
pub fn agent_stream_payload(
    workspace_id: &str,
    chat_session_id: &str,
    event: &AgentEvent,
) -> serde_json::Value {
    json!({
        "workspace_id": workspace_id,
        "chat_session_id": chat_session_id,
        "session_id": chat_session_id,
        "event": event,
    })
}

fn param_str(params: &serde_json::Value, key: &str) -> String {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// Read a chat session id from JSON-RPC params. Prefers the canonical
/// `chat_session_id` key (which the multi-session UI sends) and falls back
/// to the legacy `session_id` key so older clients keep working.
fn param_chat_session_id(params: &serde_json::Value) -> String {
    params
        .get("chat_session_id")
        .or_else(|| params.get("session_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn open_db(state: &ServerState) -> Result<Database, String> {
    Database::open(&state.db_path).map_err(|e| e.to_string())
}

use claudette::env_provider::load_disabled_providers;

/// Resolve the merged env-provider activation for a workspace turn.
/// When the server's plugin registry is `None` (no bundled or
/// user-installed plugins) this returns a default `ResolvedEnv`, which
/// applies as a no-op on the spawned command. That matches the
/// behaviour of `resolve_with_registry` against an empty registry and
/// keeps deployments without plugins working unchanged.
///
/// `disabled` is the per-repo set of disabled env-provider names
/// (typically from [`load_disabled_providers`]). Computing it
/// synchronously in the caller avoids holding `&Database` (which is
/// not `Sync`) across the `.await` on the plugin-registry lock —
/// `handle_request` is invoked from inside `tokio::spawn`, so its
/// future tree must stay `Send`.
pub async fn resolve_workspace_env(
    state: &ServerState,
    ws: &claudette::model::Workspace,
    repo: Option<&claudette::model::Repository>,
    worktree_path: &str,
    disabled: std::collections::HashSet<String>,
) -> claudette::env_provider::ResolvedEnv {
    let ws_info = claudette::plugin_runtime::host_api::WorkspaceInfo {
        id: ws.id.clone(),
        name: ws.name.clone(),
        branch: ws.branch_name.clone(),
        worktree_path: worktree_path.to_string(),
        repo_path: repo.map(|r| r.path.clone()).unwrap_or_default(),
        repo_id: Some(ws.repository_id.clone()),
        code_trust: Some(claudette::code_trust::for_workspace_at(
            &state.db_path,
            &ws.id,
        )),
    };
    let Some(plugins_lock) = state.plugins.as_ref() else {
        return claudette::env_provider::resolve_without_plugins(&ws_info).await;
    };
    let registry = plugins_lock.read().await;
    claudette::env_provider::resolve_with_registry(
        &registry,
        &state.env_cache,
        std::path::Path::new(worktree_path),
        &ws_info,
        &disabled,
    )
    .await
}

fn now_iso() -> String {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs();
    let days = secs / 86400;
    let time_secs = secs % 86400;
    let h = time_secs / 3600;
    let m = (time_secs % 3600) / 60;
    let s = time_secs % 60;
    // Hinnant's algorithm for epoch days → calendar date.
    let z = days + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02}")
}

// ---- Command handlers ----

async fn handle_load_initial_data(state: &ServerState) -> Result<serde_json::Value, String> {
    let db = open_db(state)?;
    let repositories = db.list_repositories().map_err(|e| e.to_string())?;
    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;

    let worktree_base_dir = {
        let dir = state.worktree_base_dir.read().await;
        dir.to_string_lossy().to_string()
    };

    // Check repo path validity.
    let repositories: Vec<_> = repositories
        .into_iter()
        .map(|mut r| {
            r.path_valid = std::path::Path::new(&r.path).is_dir();
            r
        })
        .collect();

    // Resolve default branches concurrently.
    let branch_futures: Vec<_> = repositories
        .iter()
        .filter(|r| r.path_valid)
        .map(|r| {
            let id = r.id.clone();
            let path = r.path.clone();
            let base = r.base_branch.clone();
            let remote = r.default_remote.clone();
            async move {
                let branch = match base {
                    Some(b) => Some(b),
                    None => claudette::git::default_branch(&path, remote.as_deref())
                        .await
                        .ok(),
                };
                branch.map(|b| (id, b))
            }
        })
        .collect();
    let branch_results = futures_util::future::join_all(branch_futures).await;
    let default_branches: std::collections::HashMap<String, String> =
        branch_results.into_iter().flatten().collect();

    // Resolve current branch for each active workspace with a valid worktree path.
    let workspace_branch_futures: Vec<_> = workspaces
        .iter()
        .filter(|ws| ws.status == claudette::model::WorkspaceStatus::Active)
        .filter_map(|ws| {
            ws.worktree_path
                .as_ref()
                .filter(|path| std::path::Path::new(path).is_dir())
                .map(|path| {
                    let id = ws.id.clone();
                    let path = path.clone();
                    async move {
                        match claudette::git::current_branch(&path).await {
                            Ok(branch) => (id, branch),
                            Err(_) => (id, "(detached)".to_string()),
                        }
                    }
                })
        })
        .collect();
    let workspace_branch_results = futures_util::future::join_all(workspace_branch_futures).await;
    let workspace_current_branches: std::collections::HashMap<String, String> =
        workspace_branch_results.into_iter().collect();

    // Update workspace branch_name with current branch from worktree.
    let workspaces: Vec<_> = workspaces
        .into_iter()
        .map(|mut ws| {
            if let Some(current) = workspace_current_branches.get(&ws.id) {
                ws.branch_name = current.clone();
            }
            ws
        })
        .collect();

    let last_messages = db.last_message_per_workspace().map_err(|e| e.to_string())?;

    Ok(json!({
        "repositories": repositories,
        "workspaces": workspaces,
        "worktree_base_dir": worktree_base_dir,
        "default_branches": default_branches,
        "last_messages": last_messages,
    }))
}

async fn handle_load_chat_history(
    state: &ServerState,
    chat_session_id: &str,
) -> Result<serde_json::Value, String> {
    let db = open_db(state)?;
    let mut messages = db
        .list_chat_messages_for_session(chat_session_id)
        .map_err(|e| e.to_string())?;
    claudette::attribution::attach_authors(&db, &mut messages);
    Ok(serde_json::to_value(messages).unwrap_or_default())
}

#[allow(clippy::too_many_arguments)]
async fn handle_send_chat_message(
    state: &Arc<ServerState>,
    chat_session_id: &str,
    message_id: Option<String>,
    content: &str,
    permission_level: Option<&str>,
    model: Option<String>,
    fast_mode: Option<bool>,
    thinking_enabled: Option<bool>,
    plan_mode: Option<bool>,
    effort: Option<String>,
    chrome_enabled: Option<bool>,
    disable_1m_context: Option<bool>,
    backend_id: Option<String>,
    mentioned_files: Option<Vec<String>>,
) -> Result<serde_json::Value, String> {
    // A sender that got no reply sends again under the same id. Before all
    // that can fail: an error would drop the record of who sent the message
    // that waits, and it would be stored as the owner's.
    if let Some(id) = &message_id
        && crate::queued::is_accepted(state, chat_session_id, id).await
    {
        return Ok(json!(null));
    }
    let db = open_db(state)?;
    // Stored since the claim looked: it must not join the queue below.
    if let Some(id) = &message_id
        && db
            .chat_session_of_message(id)
            .map_err(|e| e.to_string())?
            .is_some()
    {
        return Err(claudette::attribution::ClaimError::AlreadyStored.to_string());
    }

    let chat_session_id = chat_session_id.to_string();
    let chat_session = db
        .get_chat_session(&chat_session_id)
        .map_err(|e| e.to_string())?
        .ok_or("Chat session not found")?;
    let workspace_id = chat_session.workspace_id.clone();
    // The app may share this database and run a bot that edits files here.
    claudette::workflow::workspace_turn::check_recorded(&db, &chat_session_id)?;

    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let ws = workspaces
        .iter()
        .find(|w| w.id == workspace_id)
        .ok_or("Workspace not found")?;
    let worktree_path = ws
        .worktree_path
        .as_ref()
        .ok_or("Workspace has no worktree")?
        .clone();

    // A factory review session is capped at `review` from here too when
    // this server shares the app's database (D31). Read before anything is
    // written; a failed read fails the send.
    let capped_level =
        claudette::factory::orchestration::send_level(&db, &chat_session_id, permission_level)
            .map_err(|e| e.to_string())?;
    let session_rules = claudette::pr_review::rules::session_rules(&db, &chat_session_id)
        .map_err(|e| e.to_string())?;

    let level = capped_level.as_str();
    let allowed_tools = tools_for_level(level);

    let repo = db
        .get_repository(&ws.repository_id)
        .map_err(|e| e.to_string())?;

    // Expand @-file mentions into inline file content for the agent prompt.
    let prompt = claudette::file_expand::expand_file_mentions(
        std::path::Path::new(&worktree_path),
        content,
        mentioned_files.as_deref().unwrap_or(&[]),
    )
    .await;
    // One id for the queue, the row and the author recorded against it.
    let message_id = message_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    // Name who sent it, when the user asked for that (#1127).
    let prompt = claudette::attribution::with_agent_context(&db, &message_id, prompt);

    // Build workspace env vars for the agent subprocess.
    let repo_path = repo.as_ref().map(|r| r.path.as_str()).unwrap_or("");
    let default_branch = match repo.as_ref().and_then(|r| r.base_branch.as_deref()) {
        Some(b) => b.to_string(),
        None => claudette::git::default_branch(
            repo_path,
            repo.as_ref().and_then(|r| r.default_remote.as_deref()),
        )
        .await
        .unwrap_or_else(|_| "main".to_string()),
    };
    let ws_env = claudette::env::WorkspaceEnv::from_workspace(ws, repo_path, default_branch);

    // Resolve the env-provider layer (direnv / mise / dotenv / nix-devshell)
    // once per turn. Mirrors the Tauri path in src-tauri/src/commands/chat.rs:
    // the mtime-keyed cache makes this essentially free on quiet turns; on
    // the first turn or after the user edits `.envrc` / `mise.toml` / etc.,
    // it re-runs the affected plugin. Resolution happens before any
    // `state.agents` lock is taken so the registry RwLock can be acquired
    // without nested-lock concerns. The disabled-provider set is read
    // synchronously here from the already-open `db` so we avoid both a
    // duplicate SQLite connection and a non-`Send` borrow across `.await`.
    let disabled_env_providers =
        load_disabled_providers(&db, repo.as_ref().map(|r| r.id.as_str()).unwrap_or(""));
    let mut resolved_env = resolve_workspace_env(
        state,
        ws,
        repo.as_ref(),
        &worktree_path,
        disabled_env_providers,
    )
    .await;
    // Workspace input values layer over env-provider output (desktop parity).
    if let Ok(Some(values)) = db.get_workspace_input_values(&workspace_id) {
        for (k, v) in values {
            resolved_env.vars.insert(k, Some(v));
        }
    }

    let mut agents = state.agents.write().await;
    // Messages of an earlier turn still wait: this one goes behind them.
    // Under the lock that also starts the turn, and before it is saved, as the
    // queue saves what it sends.
    if let Some(session) = agents.get_mut(&chat_session_id)
        && crate::queued::waits(session)
    {
        claudette::remote_work::saving(&db, &chat_session_id)?;
        session.pending_message_queue.push_back(QueuedMessage {
            content: content.to_string(),
            message_id: Some(message_id),
            mentioned_files: mentioned_files.unwrap_or_default(),
        });
        return Ok(json!(null));
    }

    // Whose the chat is follows the order of its messages.
    claudette::remote_work::saving(&db, &chat_session_id)?;
    // Save user message.
    let user_msg = ChatMessage {
        id: message_id,
        workspace_id: workspace_id.clone(),
        chat_session_id: chat_session_id.clone(),
        role: ChatRole::User,
        content: content.to_string(),
        cost_usd: None,
        duration_ms: None,
        created_at: now_iso(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
        author: None,
    };
    db.insert_chat_message(&user_msg)
        .map_err(|e| e.to_string())?;

    let workspace_id_owned = workspace_id.clone();
    let session = agents.entry(chat_session_id.clone()).or_insert_with(|| {
        let instructions = {
            let from_config = repo.as_ref().and_then(|r| {
                let path = r.path.clone();
                claudette::config::load_config(std::path::Path::new(&path))
                    .ok()
                    .flatten()
                    .and_then(|c| c.instructions)
            });
            from_config.or_else(|| repo.as_ref().and_then(|r| r.custom_instructions.clone()))
        };
        // Resume the conversation saved on the chat_sessions row (by this
        // server or the desktop app sharing the DB) after a restart.
        let (session_id, turn_count) = match chat_session.session_id.clone() {
            Some(saved) if !saved.trim().is_empty() && chat_session.turn_count > 0 => {
                (saved, chat_session.turn_count)
            }
            _ => (uuid::Uuid::new_v4().to_string(), 0),
        };
        AgentSessionState {
            workspace_id: workspace_id_owned,
            session_id,
            turn_count,
            active_pid: None,
            custom_instructions: instructions,
            session_resolved_env: Default::default(),
            persistent_session: None,
            pending_permissions: std::collections::HashMap::new(),
            pending_message_queue: std::collections::VecDeque::new(),
            queue_ticket: None,
            spawn_signature: String::new(),
            session_allowed_tools: Vec::new(),
            session_plan_mode: false,
            session_exited_plan: false,
        }
    });

    // The user allowed this workspace's code (or it became untrusted) since
    // the process started: restart it on the same conversation. Checked
    // before the env drift below, which would start a new conversation.
    if session.persistent_session.is_some()
        && claudette::code_trust::gate_moved(&session.session_resolved_env, &resolved_env.vars)
    {
        session.persistent_session = None;
        session.active_pid = None;
        session.session_resolved_env = Default::default();
        session.pending_permissions.clear();
    }

    // Env-provider drift teardown: the env baked into a running agent's
    // env is fixed at spawn time, so the subprocess won't see `.envrc` /
    // `mise.toml` / `direnv allow` changes until it's respawned. Compare
    // the freshly-resolved vars against the snapshot stored at spawn and
    // reset the session on divergence so this turn launches with the new
    // env. Dropping `persistent_session` here lets `Arc::drop` kill the
    // running `claude` subprocess; the next turn will start a fresh one
    // with `is_resume = false` so the new env is picked up cleanly.
    // Only a *running* process has stale env baked in. A session restored
    // from the DB (server restart) or left idle after a stop has no
    // process, so the next spawn picks up the fresh env and resumes the
    // conversation as-is.
    if env_drift_requires_reset(
        session.persistent_session.is_some(),
        session.turn_count,
        &session.session_resolved_env,
        &resolved_env.vars,
    ) {
        tracing::info!(
            target: "claudette::ws",
            workspace_id = %workspace_id,
            vars_before = session.session_resolved_env.len(),
            vars_after = resolved_env.vars.len(),
            "env-provider output changed — resetting session"
        );
        reset_for_new_env(state, &chat_session_id, session);
    }

    let additional_dirs =
        claudette::session_dirs::list_session_dirs(&db, &chat_session_id).unwrap_or_default();

    // Run as the workspace's Claude account (none = the system login).
    let mut backend_runtime = claudette::agent_backend::AgentBackendRuntime::default();
    claudette::claude_accounts::apply_workspace_account(&db, &ws.id, &mut backend_runtime)?;

    // The CLI's model, permission and mode flags are fixed at spawn. When
    // the client changes any of them (e.g. plan mode turning off after a
    // plan is approved), restart the process on the same conversation so
    // the new flags apply. Mirrors the desktop's flag-change respawn.
    // The account is part of the signature too, so switching it restarts
    // the process the same way.
    let spawn_signature = spawn_signature(
        level,
        model.as_deref(),
        fast_mode,
        thinking_enabled,
        plan_mode,
        effort.as_deref(),
        chrome_enabled,
        disable_1m_context,
        &additional_dirs,
    ) + "|"
        + &backend_runtime.hash;
    if session.persistent_session.is_some() && session.spawn_signature != spawn_signature {
        tracing::info!(
            target: "claudette::ws",
            chat_session_id = %chat_session_id,
            "agent settings changed — restarting session with resume"
        );
        session.persistent_session = None;
        session.active_pid = None;
        session.pending_permissions.clear();
    }

    let is_resume = session.turn_count > 0;
    let session_id = session.session_id.clone();
    let custom_instructions = session.custom_instructions.clone();
    session.turn_count += 1;

    // Load repository MCP configs for injection on EVERY turn. Each `claude
    // --print` is an independent process — MCP connections are per-process and
    // NOT restored from session state on `--resume`.
    let mcp_config = {
        let db_rows = db
            .list_repository_mcp_servers(&ws.repository_id)
            .unwrap_or_default();
        claudette::mcp::cli_config_from_rows(&db_rows)
    };

    // Lazily resolve user-toggled `claude --help` flags. The server has no
    // UI to render the catalog, so we don't pre-warm at boot — instead we
    // discover on first need and cache the result for subsequent turns.
    // Fetch the defs (which may .await on discovery) BEFORE touching the
    // `!Send` `Database`, then resolve synchronously, so this future stays
    // `Send` for `tokio::spawn`.
    let claude_flag_defs = cached_claude_flag_defs(state).await;
    let extra_claude_flags = resolve_extra_claude_flags(&claude_flag_defs, &db, &ws.repository_id);

    let agent_settings = AgentSettings {
        model,
        fast_mode: fast_mode.unwrap_or(false),
        thinking_enabled: thinking_enabled.unwrap_or(false),
        plan_mode: plan_mode.unwrap_or(false),
        effort,
        chrome_enabled: chrome_enabled.unwrap_or(false),
        mcp_config,
        disable_1m_context: disable_1m_context.unwrap_or(false),
        // The standalone server binary does not implement Claudette's teammate
        // bridge child-mode args, so do not ask Claude Code to launch it as the
        // teammate command from headless remote sessions.
        team_agent_session_tabs_enabled: false,
        backend_runtime,
        hook_bridge: None,
        extra_claude_flags,
        review_session: level == "review",
        additional_dirs,
        claude_artifact_opt_in: claudette::documents::settings::claude_artifact_opt_in(&db),
        session_rules,
    };
    // This server runs every turn on Claude Code (no backend id).
    state.turn_settings.record_turn(
        &chat_session_id,
        agent_settings.plan_mode,
        agent_settings.model.as_deref(),
        None,
    );
    if backend_id.as_deref().is_some_and(|id| id != "anthropic") {
        tracing::warn!(
            target: "claudette::ws",
            backend_id = backend_id.as_deref(),
            "alternate backends are not supported over remote transport yet"
        );
    }

    // Lazily start (or reuse) the long-lived `claude` subprocess for this
    // chat session. Unlike the previous one-shot `run_turn` path, the CLI
    // stays alive with stdin piped so `submit_agent_answer` /
    // `submit_plan_approval` can write `control_response` lines back —
    // which is the only way `AskUserQuestion` / `ExitPlanMode` work over
    // a remote connection.
    let ps_arc = match session.persistent_session.as_ref() {
        Some(existing) => Arc::clone(existing),
        None => {
            tracing::info!(
                target: "claudette::ws",
                chat_session_id = %chat_session_id,
                workspace_id = %workspace_id,
                session_id = %session_id,
                is_resume,
                "starting persistent claude session for remote chat"
            );
            // If `PersistentSession::start` fails (missing `claude`
            // binary, invalid worktree, env-resolution error baked into
            // a bad spawn) the per-session entry we just created above
            // is left in `state.agents` with `turn_count == 1` but no
            // running CLI. Drop it on the failure path so the next
            // attempt re-enters the session-init branch cleanly.
            let ps = match PersistentSession::start(
                std::path::Path::new(&worktree_path),
                &session_id,
                is_resume,
                &allowed_tools,
                custom_instructions.as_deref(),
                &agent_settings,
                Some(&ws_env),
                Some(&resolved_env),
                // No local IPC here to register child runs against.
                None,
            )
            .await
            {
                Ok(ps) => ps,
                Err(e) => {
                    let why = Some("the agent could not be started");
                    crate::queued::drop_session(state, &mut agents, &chat_session_id, why);
                    return Err(e);
                }
            };
            crate::subagents::observe_process(
                state.clone(),
                workspace_id.clone(),
                chat_session_id.clone(),
                ps.pid(),
                db.begin_subagent_generation(&chat_session_id)
                    .map_err(|e| e.to_string())?,
                ps.subscribe(),
                ps.child_control_replay(),
            );
            state.emit(json!({"event":"subagent-runs-invalidated","payload":{"session_id":chat_session_id}}));
            let arc = Arc::new(ps);
            session.persistent_session = Some(Arc::clone(&arc));
            session.spawn_signature = spawn_signature;
            session.session_allowed_tools = allowed_tools.clone();
            session.session_plan_mode = agent_settings.plan_mode;
            session.session_exited_plan = false;
            arc
        }
    };
    // Persist the CLI session so a server (or app) restart resumes it.
    let _ = db.save_chat_session_state(&chat_session_id, &session_id, session.turn_count);

    session.active_pid = Some(ps_arc.pid());
    session.session_resolved_env = resolved_env.vars.clone();
    drop(agents);

    // Same cleanup discipline for `send_turn`: if the CLI rejects the
    // user message (e.g. the persistent process died between turns),
    // we drop the now-half-broken session so the next attempt
    // respawns rather than retrying against a corpse.
    let turn_handle = match ps_arc.send_turn(&prompt, &[]).await {
        Ok(handle) => handle,
        Err(e) => {
            let mut agents = state.agents.write().await;
            let why = Some("the agent process ended");
            crate::queued::drop_session(state, &mut agents, &chat_session_id, why);
            return Err(e);
        }
    };

    spawn_turn_event_bridge(
        Arc::clone(state),
        TurnBridgeContext {
            workspace_id: workspace_id.clone(),
            chat_session_id: chat_session_id.clone(),
            worktree_path: worktree_path.clone(),
            user_msg_id: user_msg.id.clone(),
        },
        turn_handle,
    );

    Ok(json!(null))
}

/// Bookkeeping passed into [`spawn_turn_event_bridge`]. Bundled into a
/// struct so the two call sites (initial `send_chat_message` and the
/// post-Result `dispatch_queued_message` follow-up) can't accidentally
/// disagree on what each turn forwards / persists.
pub struct TurnBridgeContext {
    pub workspace_id: String,
    pub chat_session_id: String,
    pub worktree_path: String,
    /// Anchor for the per-turn checkpoint when the assistant emits no
    /// text (e.g. a turn that only produced tool calls). Mirrors the
    /// desktop's `anchor_msg_id` fallback in
    /// `src-tauri/src/commands/chat/send.rs`.
    pub user_msg_id: String,
}

/// Spawn the per-turn event-bridge task. Reads `AgentEvent`s from
/// the running `claude` subprocess and:
///   - Forwards each as an `agent-stream` event on the WS.
///   - Routes `ControlRequest::CanUseTool` events to per-session
///     `pending_permissions` and emits `agent-permission-prompt` so
///     the client can render AskUserQuestion / ExitPlanMode UI.
///   - Persists assistant messages + usage to the DB.
///   - On `Result` (turn complete) creates a checkpoint and dispatches
///     the head of `pending_message_queue` if a steered message is
///     waiting.
///   - On `ProcessExited` clears the persistent session and drops the
///     map entry on a non-zero / pre-init exit.
///
/// Extracted so the queued-message path also gets all of the above —
/// before this lived only inline in `handle_send_chat_message`, so
/// steered turns silently lost their AskUserQuestion routing.
pub fn spawn_turn_event_bridge(
    state: Arc<ServerState>,
    ctx: TurnBridgeContext,
    turn_handle: claudette::agent::TurnHandle,
) {
    let TurnBridgeContext {
        workspace_id: ws_id,
        chat_session_id: chat_session_id_for_stream,
        worktree_path: wt_path,
        user_msg_id,
    } = ctx;
    let db_path = state.db_path.clone();
    tokio::spawn(async move {
        let mut rx = turn_handle.event_rx;
        let mut got_init = false;
        let mut pending_thinking: Option<String> = None;
        // Tracks the most recent per-message usage observed on a MessageDelta
        // event. Written into the next persisted assistant ChatMessage and
        // reset to None after each persistence so per-message counts stay
        // distinct across multi-message turns. Mirrors the Tauri bridge.
        let mut latest_usage: Option<claudette::agent::TokenUsage> = None;
        // Tracks the most recently persisted assistant message id so the
        // Result-event arm can update its cost/duration and use it as the
        // checkpoint anchor without re-querying the DB. Mirrors the Tauri
        // bridge.
        let mut last_assistant_msg_id: Option<String> = None;
        let mut turn_usage = claudette::usage::turn_attribution::TurnUsageRecorder::new(
            server_turn_context(&ws_id, &chat_session_id_for_stream),
        );
        while let Some(event) = rx.recv().await {
            if matches!(
                event,
                AgentEvent::SubagentRun(_)
                    | AgentEvent::SubagentControl(_)
                    | AgentEvent::SubagentControlResolved { .. }
            ) {
                continue;
            }
            if let AgentEvent::Stream(StreamEvent::System { ref subtype, .. }) = event
                && subtype == "init"
            {
                got_init = true;
            }

            if let AgentEvent::Stream(stream) = &event
                && let Some(notice) = claudette::agent::model_switch::notice(
                    stream,
                    &ws_id,
                    &chat_session_id_for_stream,
                    now_iso(),
                )
            {
                post_chat_message(&state, notice);
            }

            // Persist the captured `claude` invocation on first emit.
            // Mirrors the desktop path's `set_session_cli_invocation` Tauri
            // command — the underlying DB helper is first-emit-wins, so a
            // respawn within the same session leaves the original recorded
            // value in place. Banner is UX-cosmetic; drop on error.
            if let AgentEvent::Stream(StreamEvent::System {
                ref subtype,
                ref command_line,
                ..
            }) = event
                && subtype == "command_line"
                && let Some(line) = command_line.as_deref()
                && let Ok(db) = Database::open(&db_path)
                && let Err(e) =
                    db.set_chat_session_cli_invocation(&chat_session_id_for_stream, line)
            {
                tracing::warn!(target: "claudette::ws", error = %e, "persist cli_invocation failed");
            }

            // Route `can_use_tool` requests: interactive prompts queue into
            // `pending_permissions` and emit `agent-permission-prompt`, while
            // non-interactive permission checks (`Bash`, etc.) are answered
            // immediately via `build_permission_response`.
            crate::subagents::route_control_request(
                &state,
                &ws_id,
                &chat_session_id_for_stream,
                &event,
                None,
            )
            .await;

            if let AgentEvent::ProcessExited(code) = &event {
                // The CLI subprocess died — drop the session entry entirely
                // so the next `send_chat_message` starts a fresh
                // `PersistentSession` instead of trying to write to a
                // dead stdin. Doing the full `remove(...)` here (rather
                // than the previous "clear-then-conditionally-remove"
                // dance) avoids leaving a half-stale `AgentSessionState`
                // around when the CLI exits with `code == Some(0)` after
                // a normal turn — `PersistentSession` only stays alive
                // when the CLI is alive, so an exit is the canonical
                // "session ended" signal regardless of code. The unused
                // `got_init` / `code` are kept for the trace-level log
                // so a regression in process startup is still visible.
                tracing::info!(
                    target: "claudette::ws",
                    chat_session_id = %chat_session_id_for_stream,
                    got_init,
                    exit_code = ?code,
                    "claude subprocess exited — dropping session entry"
                );
                crate::queued::process_ended(&state, &chat_session_id_for_stream).await;
            }

            // Track per-assistant-message cumulative usage as the CLI streams
            // it. The final MessageDelta before message_stop carries the
            // authoritative per-message total; we overwrite on every delta and
            // consume it when the assistant message is persisted below.
            if let AgentEvent::Stream(StreamEvent::Stream {
                event: InnerStreamEvent::MessageDelta { usage: Some(u) },
            }) = &event
            {
                latest_usage = Some(u.clone());
            }

            // Persist assistant messages. The CLI may fire multiple assistant
            // events per turn (thinking-only, then text). Accumulate thinking
            // and save only when text content arrives.
            if let Some(msg_id) = persist_main_chat_assistant(
                &event,
                PersistAssistantArgs {
                    db_path: &db_path,
                    workspace_id: &ws_id,
                    chat_session_id: &chat_session_id_for_stream,
                    pending_thinking: &mut pending_thinking,
                    latest_usage: &mut latest_usage,
                    created_at: now_iso(),
                },
            ) {
                last_assistant_msg_id = Some(msg_id);
            }

            // Update cost/duration on result events, then create a checkpoint.
            if let AgentEvent::Stream(StreamEvent::Result {
                ref total_cost_usd,
                ref duration_ms,
                ..
            }) = event
            {
                // Turn complete — clear `active_pid` (the persistent session
                // stays alive for the next turn) and dispatch the head of
                // the queued-message queue if the client steered while the
                // turn was running. This mirrors the desktop's
                // `process_pending_message_queue` post-turn handoff.
                let ticket = {
                    let mut agents = state.agents.write().await;
                    agents
                        .get_mut(&chat_session_id_for_stream)
                        .and_then(crate::queued::turn_ended)
                };
                if let Some(ticket) = ticket {
                    let (state, session) = (Arc::clone(&state), chat_session_id_for_stream.clone());
                    crate::queued::send_next(state, ws_id.clone(), session, ticket).await;
                }

                if let (Some(cost), Some(dur)) = (total_cost_usd, duration_ms)
                    && let Some(ref msg_id) = last_assistant_msg_id
                    && let Ok(db) = Database::open(&db_path)
                {
                    let _ = db.update_chat_message_cost(msg_id, *cost, *dur);
                }

                let anchor_msg_id = last_assistant_msg_id.as_deref().unwrap_or(&user_msg_id);
                if let Some(cp) = create_turn_checkpoint(CheckpointArgs {
                    db_path: &db_path,
                    workspace_id: &ws_id,
                    chat_session_id: &chat_session_id_for_stream,
                    anchor_msg_id,
                    worktree_path: &wt_path,
                    created_at: now_iso(),
                })
                .await
                {
                    let event_msg = json!({
                        "event": "checkpoint-created",
                        "payload": {
                            "workspace_id": &ws_id,
                            "chat_session_id": &chat_session_id_for_stream,
                            "checkpoint": &cp,
                        }
                    });
                    state.emit(event_msg);
                }
            }

            let usage_write = turn_usage.take_event(&event, last_assistant_msg_id.as_deref());

            // Emit event over WebSocket.
            let event_msg = json!({
                "event": "agent-stream",
                "payload": agent_stream_payload(&ws_id, &chat_session_id_for_stream, &event),
            });
            state.emit(event_msg);
            write_turn_usage_after_forward(usage_write, &db_path);
        }
    });
}

/// Write a finished turn's `turn_usage` row after its `Result` went to the
/// clients, on the blocking pool so the turn bridge goes on at once.
fn write_turn_usage_after_forward(
    write: Option<claudette::usage::turn_attribution::PendingTurnUsage>,
    db_path: &std::path::Path,
) {
    let Some(write) = write else { return };
    let db_path = db_path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        if let Err(e) = write.write_to(&db_path) {
            tracing::warn!(target: "claudette::ws", error = %e, "failed to record turn usage");
        }
    });
}

/// What a server turn ran on, for its `turn_usage` row. The server always
/// launches the Claude CLI on its default backend and does not carry the
/// requested model into the stream, so the row has the harness and the
/// CLI-reported cost, and no backend or model.
fn server_turn_context(
    workspace_id: &str,
    chat_session_id: &str,
) -> claudette::usage::turn_attribution::TurnAttributionContext {
    claudette::usage::turn_attribution::TurnAttributionContext {
        workspace_id: workspace_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
        repository_id: None,
        backend_id: None,
        backend_kind: None,
        harness: claudette::agent_backend::AgentBackendRuntimeHarness::ClaudeCode,
        model: None,
        effort: None,
    }
}

/// Kill the process of a chat that no longer has it. When that fails while it
/// still runs, the chat has it again, so that a later stop finds it.
async fn kill_with<F>(
    state: &ServerState,
    chat_session_id: &str,
    pid: u32,
    kill: impl FnOnce(u32) -> F,
) -> Result<(), String>
where
    F: Future<Output = Result<(), String>>,
{
    let Err(error) = kill(pid).await else {
        return Ok(());
    };
    if !agent::is_running(pid).await {
        return Ok(());
    }
    if let Some(session) = state.agents.write().await.get_mut(chat_session_id) {
        session.active_pid.get_or_insert(pid);
    }
    Err(error)
}

async fn handle_stop_agent(
    state: &ServerState,
    chat_session_id: &str,
) -> Result<serde_json::Value, String> {
    let db = open_db(state)?;
    let chat_session_id = chat_session_id.to_string();
    let chat_session = db
        .get_chat_session(&chat_session_id)
        .map_err(|e| e.to_string())?
        .ok_or("Chat session not found")?;
    let workspace_id = chat_session.workspace_id.clone();

    // Capture the pid and drop the persistent session under the lock, then
    // run the async kill outside it. Dropping `persistent_session` here
    // ensures the next `send_chat_message` starts a fresh CLI instead of
    // trying to write to a stdin attached to a process we just killed. An
    // idle process is killed too: with commands in the background it would
    // go on, and nobody could find it any more.
    let pid_to_stop = {
        let mut agents = state.agents.write().await;
        if let Some(session) = agents.get_mut(&chat_session_id) {
            let process = session.persistent_session.take().map(|ps| ps.pid());
            session.pending_permissions.clear();
            crate::queued::take_all(state, session);
            session.active_pid.take().or(process)
        } else {
            None
        }
    };
    if let Some(pid) = pid_to_stop {
        kill_with(state, &chat_session_id, pid, agent::stop_agent).await?;
    }

    let msg = ChatMessage {
        id: uuid::Uuid::new_v4().to_string(),
        workspace_id,
        chat_session_id,
        role: ChatRole::System,
        content: "Agent stopped".to_string(),
        cost_usd: None,
        duration_ms: None,
        created_at: now_iso(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
        author: None,
    };
    db.insert_chat_message(&msg).map_err(|e| e.to_string())?;
    Ok(json!(null))
}

/// `submit_agent_answer`, for a caller that holds `role`: it decides which
/// answers are theirs to give ([`claudette::remote_access::check_answer`]).
pub async fn submit_agent_answer(
    state: &ServerState,
    params: &serde_json::Value,
    role: Role,
) -> Result<serde_json::Value, String> {
    let answers = params
        .get("answers")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    handle_submit_agent_answer(
        state,
        &param_chat_session_id(params),
        &param_str(params, "tool_use_id"),
        answers,
        params.get("annotations").cloned(),
        params.get("option_id").and_then(|v| v.as_str()),
        role,
    )
    .await
}

/// Resolve a pending `AskUserQuestion` request. Mirrors the desktop's
/// `submit_agent_answer` in `src-tauri/src/commands/chat/interaction.rs`:
/// look up the pending entry by `tool_use_id`, verify it's an
/// AskUserQuestion (not an approval-style tool), drain it, build a
/// `behavior: "allow"` response with `answers` layered onto the original
/// input, and write a `control_response` line to the CLI's stdin.
pub async fn handle_submit_agent_answer(
    state: &ServerState,
    chat_session_id: &str,
    tool_use_id: &str,
    answers: std::collections::HashMap<String, String>,
    annotations: Option<serde_json::Value>,
    option_id: Option<&str>,
    role: Role,
) -> Result<serde_json::Value, String> {
    let (pending, ps) = {
        let mut agents = state.agents.write().await;
        let session = agents.get_mut(chat_session_id).ok_or("Session not found")?;
        let ps = session
            .persistent_session
            .clone()
            .ok_or("Agent session is not active")?;
        match session.pending_permissions.get(tool_use_id) {
            None => {
                let pending_ids: Vec<String> =
                    session.pending_permissions.keys().cloned().collect();
                return Err(format!(
                    "No pending permission request for tool_use_id {tool_use_id} (pending: {pending_ids:?})"
                ));
            }
            Some(p) if p.tool_name != "AskUserQuestion" => {
                return Err(format!(
                    "Pending tool for {tool_use_id} is {}, not AskUserQuestion",
                    p.tool_name
                ));
            }
            Some(p) => {
                claudette::remote_access::check_answer(
                    Some(role),
                    &p.original_input,
                    &answers,
                    option_id,
                )?;
            }
        }
        let pending = session
            .pending_permissions
            .remove(tool_use_id)
            .expect("checked above");
        (pending, ps)
    };

    let mut updated_input = pending.original_input.clone();
    if !updated_input.is_object() {
        updated_input = serde_json::Value::Object(serde_json::Map::new());
    }
    if pending.child_owned {
        claudette::agent::strip_subagent_run_id_in_place(&mut updated_input);
    }
    if let Some(obj) = updated_input.as_object_mut() {
        let answers_value =
            serde_json::to_value(&answers).map_err(|e| format!("Failed to encode answers: {e}"))?;
        obj.insert("answers".to_string(), answers_value);
        if let Some(ann) = annotations {
            obj.insert("annotations".to_string(), ann);
        }
    }

    let response = json!({
        "behavior": "allow",
        "updatedInput": updated_input,
    });
    ps.send_control_response(&pending.request_id, response)
        .await?;
    Ok(json!(null))
}

/// Which approval-style tool kinds a given handler accepts. Mirrors the
/// desktop's split between `submit_plan_approval` (ExitPlanMode only —
/// the plan-mode UX shows specialized copy) and `submit_agent_approval`
/// (any approval-style tool — Codex variants etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalKind {
    PlanModeOnly,
    AnyApprovalTool,
}

impl ApprovalKind {
    fn accepts(&self, tool_name: &str) -> bool {
        match self {
            ApprovalKind::PlanModeOnly => tool_name == "ExitPlanMode",
            // Same predicate as the desktop: everything held but a question.
            ApprovalKind::AnyApprovalTool => {
                claudette::tool_requests::is_approval_request(tool_name)
            }
        }
    }
}

/// Resolve a pending `ExitPlanMode` (or other approval-style) tool
/// request. `approved=true` allows with the model's original input;
/// `approved=false` denies with the supplied reason (or a sensible
/// default that nudges the model to revise and resubmit the plan).
/// `kind` controls which pending `tool_name` values are accepted —
/// callers from `submit_plan_approval` pass `PlanModeOnly` (the UX
/// shows plan-specific copy and would mis-render for a Codex
/// approval), while `submit_agent_approval` passes `AnyApprovalTool`.
pub async fn handle_submit_approval(
    state: &ServerState,
    chat_session_id: &str,
    tool_use_id: &str,
    approved: bool,
    reason: Option<String>,
    kind: ApprovalKind,
) -> Result<serde_json::Value, String> {
    // A factory review session stays read-only here too when this server
    // shares the app's database (the same decision as the desktop). Read
    // before any lock, and refuse before the pending entry is removed.
    if approved
        && let Some(refusal) = claudette::factory::orchestration::review_approval_refusal(
            &open_db(state)?,
            chat_session_id,
        )
        .map_err(|e| format!("Failed to check factory review ceiling: {e}"))?
    {
        return Err(refusal.to_string());
    }
    // So does a pull request review. This server queues no post for approval,
    // so there only a plan can be approved.
    let project_review = approved
        && claudette::factory::orchestration::session_info(&open_db(state)?, chat_session_id)
            .map_err(|e| format!("Failed to check review ceiling: {e}"))?
            .project_review
            .is_some();
    let (pending, ps) = {
        let mut agents = state.agents.write().await;
        let session = agents.get_mut(chat_session_id).ok_or("Session not found")?;
        if project_review
            && session
                .pending_permissions
                .get(tool_use_id)
                .is_some_and(|p| p.tool_name != "ExitPlanMode")
        {
            return Err(claudette::agent::review_gate::PROJECT_REVIEW_REFUSED.to_string());
        }
        let ps = session
            .persistent_session
            .clone()
            .ok_or("Agent session is not active")?;
        match session.pending_permissions.get(tool_use_id) {
            None => {
                let pending_ids: Vec<String> =
                    session.pending_permissions.keys().cloned().collect();
                return Err(format!(
                    "No pending permission request for tool_use_id {tool_use_id} (pending: {pending_ids:?})"
                ));
            }
            Some(p) if !kind.accepts(&p.tool_name) => {
                return Err(format!(
                    "Pending tool for {tool_use_id} is {}, not an approval request accepted by this handler",
                    p.tool_name
                ));
            }
            _ => {}
        }
        let pending = session
            .pending_permissions
            .remove(tool_use_id)
            .expect("checked above");
        (pending, ps)
    };
    // An approved plan ends plan mode; the reported settings follow.
    if approved && pending.tool_name == "ExitPlanMode" {
        state.turn_settings.plan_approved(chat_session_id);
    }

    let response = if approved {
        let updated_input = if pending.child_owned {
            claudette::agent::strip_subagent_run_id(&pending.original_input)
        } else {
            pending.original_input.clone()
        };
        json!({
            "behavior": "allow",
            "updatedInput": updated_input,
        })
    } else if pending.tool_name != "ExitPlanMode" {
        claudette::tool_requests::denied_response(&pending.tool_name, reason.as_deref())
    } else {
        let feedback = reason.unwrap_or_else(|| "Plan denied. Please revise the approach.".into());
        let message = format!(
            "{feedback}\n\nRevise the plan to address this feedback, then call ExitPlanMode again to present the updated plan for approval. Do not begin implementation until the user approves the revised plan."
        );
        json!({
            "behavior": "deny",
            "message": message,
        })
    };
    ps.send_control_response(&pending.request_id, response)
        .await?;
    // Another client may show the same card. A child's request reports this by
    // itself.
    if !pending.child_owned {
        state.emit(json!({
            "event": "subagent-control-resolved",
            "payload": { "chat_session_id": chat_session_id, "tool_use_id": tool_use_id },
        }));
    }
    Ok(json!(null))
}

/// Steer a user message into the chat session. If a turn is currently
/// running (`active_pid.is_some()`), the message is queued and dispatched
/// after the running turn completes. If no turn is active, it's queued
/// for the caller's responsibility to follow up with `send_chat_message`
/// (we don't auto-dispatch from here because that path needs the full
/// agent settings context which only `send_chat_message` carries).
pub async fn handle_steer_queued_chat_message(
    state: &ServerState,
    chat_session_id: &str,
    content: &str,
    message_id: Option<String>,
    mentioned_files: Vec<String>,
) -> Result<serde_json::Value, String> {
    if content.trim().is_empty() {
        return Err("Cannot steer an empty message".into());
    }
    let db = open_db(state)?;
    let mut agents = state.agents.write().await;
    let session = agents.get_mut(chat_session_id).ok_or("Session not found")?;
    claudette::remote_work::saving(&db, chat_session_id)?;
    session.pending_message_queue.push_back(QueuedMessage {
        content: content.to_string(),
        message_id,
        mentioned_files,
    });
    Ok(json!({
        "queued": true,
        "queue_depth": session.pending_message_queue.len(),
    }))
}

/// Tell the clients something in a chat, and keep it there if the database can
/// be written.
pub(crate) fn post_system_message(
    state: &ServerState,
    workspace_id: &str,
    chat_session_id: &str,
    content: String,
) {
    let message = ChatMessage {
        id: uuid::Uuid::new_v4().to_string(),
        workspace_id: workspace_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
        role: ChatRole::System,
        content,
        cost_usd: None,
        duration_ms: None,
        created_at: now_iso(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
        author: None,
    };
    post_chat_message(state, message);
}

fn post_chat_message(state: &ServerState, message: ChatMessage) {
    let saved =
        open_db(state).and_then(|db| db.insert_chat_message(&message).map_err(|e| e.to_string()));
    if let Err(e) = saved {
        tracing::warn!(target: "claudette::ws", error = %e, "could not save a system message");
    }
    state.emit(json!({"event": "chat-system-message", "payload": message}));
}

/// Send a previously-queued user message into the active persistent
/// session. Called from the post-turn `Result` handler. We can't reuse
/// the full `handle_send_chat_message` path because that re-resolves env,
/// re-applies settings, and re-spawns — we want the lighter "next turn
/// on the same persistent session" path. The user message is persisted
/// so the chat transcript matches an interactive send.
///
/// Reuses [`spawn_turn_event_bridge`] so a queued turn gets the same
/// `ControlRequest::CanUseTool` routing as an initial turn — i.e. an
/// AskUserQuestion or ExitPlanMode emitted by the model during a
/// steered turn still surfaces as `agent-permission-prompt` to the
/// client and can be answered via `submit_agent_answer` /
/// `submit_plan_approval`. Before the helper was extracted, queued
/// turns silently dropped those prompts.
///
/// [`crate::queued`] calls this, with the session already marked as working.
pub(crate) async fn dispatch_queued_message(
    state: Arc<ServerState>,
    chat_session_id: String,
    queued: QueuedMessage,
) -> Result<(), String> {
    let (ps_arc, workspace_id, worktree_path) = {
        let agents = state.agents.read().await;
        let session = agents
            .get(&chat_session_id)
            .ok_or("Session not found in dispatch_queued_message")?;
        let ps = session
            .persistent_session
            .as_ref()
            .ok_or("No persistent session for queued message")?;
        (
            Arc::clone(ps),
            session.workspace_id.clone(),
            // Re-resolve the worktree path so the checkpoint anchor in
            // the event bridge has the same value the initial turn used.
            Database::open(&state.db_path)
                .ok()
                .and_then(|db| db.list_workspaces().ok())
                .and_then(|ws| {
                    ws.into_iter()
                        .find(|w| w.id == session.workspace_id)
                        .and_then(|w| w.worktree_path)
                })
                .unwrap_or_default(),
        )
    };

    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let user_msg = ChatMessage {
        id: queued
            .message_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        workspace_id: workspace_id.clone(),
        chat_session_id: chat_session_id.clone(),
        role: ChatRole::User,
        content: queued.content.clone(),
        cost_usd: None,
        duration_ms: None,
        created_at: now_iso(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
        author: None,
    };
    db.insert_chat_message(&user_msg)
        .map_err(|e| e.to_string())?;

    // Expand @-mentions against the worktree, as an interactive send does.
    let prompt = claudette::file_expand::expand_file_mentions(
        std::path::Path::new(&worktree_path),
        &queued.content,
        &queued.mentioned_files,
    )
    .await;
    let prompt = claudette::attribution::with_agent_context(&db, &user_msg.id, prompt);
    let turn_handle = ps_arc.send_turn(&prompt, &[]).await?;

    spawn_turn_event_bridge(
        Arc::clone(&state),
        TurnBridgeContext {
            workspace_id,
            chat_session_id,
            worktree_path,
            user_msg_id: user_msg.id,
        },
        turn_handle,
    );

    Ok(())
}

async fn handle_create_workspace(
    state: &ServerState,
    repository_id: &str,
    name: &str,
    preserve_supplied_name: bool,
    input_values: Option<std::collections::HashMap<String, String>>,
) -> Result<serde_json::Value, String> {
    use claudette::ops::{NoopHooks, workspace as ops_workspace};

    let mut db = open_db(state)?;
    let repo = db
        .get_repository(repository_id)
        .map_err(|e| e.to_string())?
        .ok_or("Repository not found")?;

    let worktree_base_dir = state.worktree_base_dir.read().await.clone();
    // Same branch-prefix setting the desktop app uses.
    let (prefix_mode, prefix_custom) = ops_workspace::read_branch_prefix_settings(&db);
    let branch_prefix = ops_workspace::resolve_branch_prefix(&prefix_mode, &prefix_custom).await;

    let params = ops_workspace::CreateParams {
        repo_id: repository_id,
        name,
        branch_prefix: &branch_prefix,
        // Validated against the repo's declared inputs inside the op.
        input_values: input_values.as_ref(),
        base_branch_override: None,
        branch_name_override: None,
        code_trust: claudette::model::CodeTrust::Trusted,
    };
    let out = if preserve_supplied_name {
        ops_workspace::create_preserving_supplied_name(
            &mut db,
            &NoopHooks,
            worktree_base_dir.as_path(),
            params,
        )
        .await
    } else {
        ops_workspace::create(&mut db, &NoopHooks, worktree_base_dir.as_path(), params).await
    }
    .map_err(|e| e.to_string())?;

    // Run the setup script (if configured) for parity with the GUI path.
    // Like the desktop, setup runs before the env-provider resolve, so the
    // only env it gets on top of the inherited one is the workspace inputs.
    let inputs_env = input_values.map(|values| {
        let mut env = claudette::env_provider::ResolvedEnv::default();
        for (k, v) in values {
            env.vars.insert(k, Some(v));
        }
        env
    });
    let mut workspace_with_inputs = out.workspace.clone();
    workspace_with_inputs.input_values = db
        .get_workspace_input_values(&out.workspace.id)
        .ok()
        .flatten();
    let setup_result = ops_workspace::resolve_and_run_setup(
        &workspace_with_inputs,
        std::path::Path::new(&repo.path),
        std::path::Path::new(&out.worktree_path),
        repo.setup_script.as_deref(),
        repo.base_branch.as_deref(),
        repo.default_remote.as_deref(),
        inputs_env.as_ref(),
    )
    .await;

    Ok(json!({
        "workspace": out.workspace,
        "default_session_id": out.default_session_id,
        "setup_result": setup_result,
    }))
}

pub async fn handle_archive_workspace(
    state: &ServerState,
    workspace_id: &str,
    delete_branch_override: Option<bool>,
) -> Result<serde_json::Value, String> {
    use claudette::ops::{NoopHooks, workspace as ops_workspace};

    ops_workspace::check_archivable(&open_db(state)?, workspace_id).map_err(|e| e.to_string())?;

    // Stop any running agents for sessions in this workspace. Collect the
    // PIDs to stop under the lock, then drop the lock before awaiting any
    // process teardowns to avoid blocking unrelated requests. Removing
    // each `AgentSessionState` from the map also drops its
    // `Arc<PersistentSession>` reference, which (assuming nothing else
    // holds an Arc clone) tears down the CLI subprocess via the existing
    // RAII path.
    let pids_to_stop: Vec<u32> = {
        let mut agents = state.agents.write().await;
        let to_remove: Vec<String> = agents
            .iter()
            .filter(|(_, s)| s.workspace_id == workspace_id)
            .map(|(k, _)| k.clone())
            .collect();
        to_remove
            .into_iter()
            .filter_map(|key| crate::queued::drop_session(state, &mut agents, &key, None))
            .filter_map(|session| session.active_pid)
            .collect()
    };
    for pid in pids_to_stop {
        let _ = agent::stop_agent(pid).await;
    }

    let mut db = open_db(state)?;
    // Same "delete branch on archive" setting the desktop honors; callers
    // can override per request.
    let delete_branch = delete_branch_override.unwrap_or_else(|| {
        db.get_app_setting("git_delete_branch_on_archive")
            .ok()
            .flatten()
            .as_deref()
            == Some("true")
    });
    let out = ops_workspace::archive(
        &mut db,
        &NoopHooks,
        ops_workspace::ArchiveParams {
            workspace_id,
            delete_branch,
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    // Older hosts answer `null`; these are what the client has to show.
    Ok(json!({
        "branch_deleted": out.branch_deleted,
        "workspace_deleted": out.workspace_deleted,
        "kept_worktree_path": out.kept_worktree_path,
        "worktree_left": out.worktree_left,
    }))
}

async fn handle_read_plan_file(path: String) -> Result<serde_json::Value, String> {
    use claudette::agent_files::{AgentFileKind, classify_agent_file};
    let text = tokio::task::spawn_blocking(move || {
        match classify_agent_file(std::path::Path::new(&path)) {
            Ok((canonical, AgentFileKind::Plan)) => std::fs::read_to_string(&canonical)
                .map_err(|e| format!("Failed to read plan file: {e}")),
            Ok(_) => Err("Only .claude/plans/*.md files can be read".to_string()),
            Err(e) => Err(e),
        }
    })
    .await
    .map_err(|e| format!("Failed to read plan file: {e}"))??;
    Ok(json!(text))
}

pub async fn handle_restore_workspace(
    state: &ServerState,
    workspace_id: &str,
) -> Result<serde_json::Value, String> {
    use claudette::ops::{NoopHooks, workspace as ops_workspace};

    let mut db = open_db(state)?;
    let worktree_base = state.worktree_base_dir.read().await.clone();

    let out = ops_workspace::restore(
        &mut db,
        &NoopHooks,
        worktree_base.as_path(),
        ops_workspace::RestoreParams { workspace_id },
    )
    .await
    .map_err(|e| e.to_string())?;

    Ok(json!({
        "workspace": out.workspace,
        "worktree_path": out.worktree_path,
    }))
}

/// "Allow for this workspace" from a paired client. Emits
/// `workspaces-changed` so every client's banner goes away.
pub async fn handle_allow_workspace_code(
    state: &ServerState,
    workspace_id: &str,
    head_sha: &str,
) -> Result<serde_json::Value, String> {
    use claudette::ops::{NoopHooks, code_trust};

    let mut db = open_db(state)?;
    let changed = code_trust::allow(&mut db, &NoopHooks, workspace_id, head_sha)
        .await
        .map_err(|e| e.to_string())?;
    let workspace = db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|w| w.id == workspace_id);
    if let Some(worktree) = workspace.as_ref().and_then(|w| w.worktree_path.as_deref()) {
        state
            .env_cache
            .invalidate(std::path::Path::new(worktree), None);
    }
    state.emit(json!({
        "event": "workspaces-changed",
        "payload": {
            "kind": "code_trust_changed",
            "workspace_id": workspace_id,
            "workspace": workspace,
        },
    }));
    Ok(json!({ "changed": changed }))
}

async fn handle_load_diff_files(
    state: &ServerState,
    workspace_id: &str,
) -> Result<serde_json::Value, String> {
    let db = open_db(state)?;
    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let ws = workspaces
        .iter()
        .find(|w| w.id == workspace_id)
        .ok_or("Workspace not found")?;
    let worktree_path = ws
        .worktree_path
        .as_ref()
        .ok_or("Workspace has no worktree")?;

    let repo = db
        .get_repository(&ws.repository_id)
        .map_err(|e| e.to_string())?
        .ok_or("Repository not found")?;

    let base_branch = match repo.base_branch.as_deref() {
        Some(b) => b.to_string(),
        None => claudette::git::default_branch(&repo.path, repo.default_remote.as_deref())
            .await
            .map_err(|e| format!("{e:?}"))?,
    };

    let merge_base = claudette::diff::merge_base(worktree_path, "HEAD", &base_branch)
        .await
        .map_err(|e| format!("{e:?}"))?;

    let (files, staged_files) = tokio::join!(
        claudette::diff::changed_files(worktree_path, &merge_base),
        claudette::diff::staged_changed_files(worktree_path, &merge_base),
    );

    let files = files.map_err(|e| format!("{e:?}"))?;
    let staged_files = staged_files.ok();

    Ok(json!({
        "files": files,
        "merge_base": merge_base,
        "staged_files": staged_files,
    }))
}

async fn handle_load_file_diff(
    worktree_path: &str,
    file_path: &str,
    merge_base: &str,
    diff_layer: Option<&str>,
) -> Result<serde_json::Value, String> {
    let raw =
        claudette::diff::file_diff_for_layer(worktree_path, merge_base, file_path, diff_layer)
            .await
            .map_err(|e| format!("{e:?}"))?;
    let parsed = claudette::diff::parse_unified_diff(&raw, file_path);
    Ok(serde_json::to_value(parsed).unwrap_or_default())
}

async fn handle_load_commit_file_diff(
    worktree_path: &str,
    commit_hash: &str,
    file_path: &str,
) -> Result<serde_json::Value, String> {
    let raw = claudette::diff::commit_file_diff(worktree_path, commit_hash, file_path)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let parsed = claudette::diff::parse_unified_diff(&raw, file_path);
    Ok(serde_json::to_value(parsed).unwrap_or_default())
}

async fn handle_spawn_pty(
    state: &Arc<ServerState>,
    workspace_id: &str,
    cwd: &str,
    rows: u16,
    cols: u16,
) -> Result<serde_json::Value, String> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| e.to_string())?;

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
    let mut cmd = CommandBuilder::new(&shell);
    cmd.cwd(cwd);

    // Inject workspace context env vars (best-effort — DB lookup may fail).
    let stored_trust = open_db(state).map_or(claudette::model::CodeTrust::Untrusted, |db| {
        claudette::code_trust::for_workspace(&db, workspace_id)
    });
    if let Ok(db) = open_db(state)
        && let Ok(wss) = db.list_workspaces()
        && let Some(ws) = wss.iter().find(|w| w.id == workspace_id)
    {
        let repo = db.get_repository(&ws.repository_id).ok().flatten();
        let repo_path = repo.as_ref().map(|r| r.path.as_str()).unwrap_or_default();
        let default_branch = match repo.as_ref().and_then(|r| r.base_branch.as_deref()) {
            Some(b) => b.to_string(),
            None => claudette::git::default_branch(
                repo_path,
                repo.as_ref().and_then(|r| r.default_remote.as_deref()),
            )
            .await
            .unwrap_or_else(|_| "main".into()),
        };
        let ws_env = claudette::env::WorkspaceEnv::from_workspace(ws, repo_path, default_branch);
        for (k, v) in ws_env.vars() {
            cmd.env(k, v);
        }
    }

    let dir = std::path::Path::new(cwd);
    if claudette::code_trust::effective(stored_trust, dir).is_untrusted() {
        let overlay =
            claudette::code_trust::git_guard::env_overlay(dir, |key| std::env::var(key).ok()).await;
        for (k, v) in overlay {
            if let Some(v) = v {
                cmd.env(k, v);
            }
        }
    }

    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    let pty_reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let pty_writer = pair.master.take_writer().map_err(|e| e.to_string())?;

    let pty_id = state.next_pty_id();

    {
        let mut ptys = state.ptys.write().await;
        ptys.insert(
            pty_id,
            PtyHandle {
                writer: std::sync::Mutex::new(pty_writer),
                master: std::sync::Mutex::new(pair.master),
                child: std::sync::Mutex::new(child),
            },
        );
    }

    // Spawn a reader task that forwards PTY output over WebSocket.
    let state_clone = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut reader = pty_reader;
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let data: Vec<u8> = buf[..n].to_vec();
                    state_clone.emit(json!({
                        "event": "pty-output",
                        "payload": {
                            "pty_id": pty_id,
                            "data": data,
                        }
                    }));
                }
                Err(_) => break,
            }
        }
        // Clean up PTY on exit.
        let rt = tokio::runtime::Handle::current();
        rt.block_on(async {
            let mut ptys = state_clone.ptys.write().await;
            ptys.remove(&pty_id);
        });
        state_clone.emit(json!({
            "event": "pty-exit",
            "payload": { "pty_id": pty_id },
        }));
    });

    Ok(json!({"pty_id": pty_id}))
}

async fn handle_write_pty(
    state: &ServerState,
    pty_id: u64,
    data: &[u8],
) -> Result<serde_json::Value, String> {
    let ptys = state.ptys.read().await;
    let handle = ptys.get(&pty_id).ok_or("PTY not found")?;
    let mut writer = handle.writer.lock().map_err(|e| e.to_string())?;
    writer.write_all(data).map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())?;
    Ok(json!(null))
}

async fn handle_resize_pty(
    state: &ServerState,
    pty_id: u64,
    rows: u16,
    cols: u16,
) -> Result<serde_json::Value, String> {
    let ptys = state.ptys.read().await;
    let handle = ptys.get(&pty_id).ok_or("PTY not found")?;
    let master = handle.master.lock().map_err(|e| e.to_string())?;
    master
        .resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| e.to_string())?;
    Ok(json!(null))
}

async fn handle_close_pty(state: &ServerState, pty_id: u64) -> Result<serde_json::Value, String> {
    let mut ptys = state.ptys.write().await;
    if let Some(handle) = ptys.remove(&pty_id)
        && let Ok(mut child) = handle.child.lock()
    {
        let _ = child.kill();
    }
    Ok(json!(null))
}

fn handle_get_app_setting(state: &ServerState, key: &str) -> Result<serde_json::Value, String> {
    let db = open_db(state)?;
    let value = db.get_app_setting(key).map_err(|e| e.to_string())?;
    Ok(json!(value))
}

async fn handle_set_app_setting(
    state: &ServerState,
    key: &str,
    value: &str,
) -> Result<serde_json::Value, String> {
    claudette::bots::refuse_reserved_setting(key)?;
    claudette::workflow::catalog::refuse_reserved_setting(key)?;
    let db = open_db(state)?;
    db.set_app_setting(key, value).map_err(|e| e.to_string())?;
    if key == "worktree_base_dir" {
        let mut dir = state.worktree_base_dir.write().await;
        *dir = std::path::PathBuf::from(value);
    }
    Ok(json!(null))
}

fn handle_list_chat_sessions(
    state: &ServerState,
    workspace_id: &str,
    include_archived: bool,
) -> Result<serde_json::Value, String> {
    let db = open_db(state)?;
    let sessions = db
        .list_chat_sessions_for_workspace(workspace_id, include_archived)
        .map_err(|e| e.to_string())?;
    serde_json::to_value(sessions).map_err(|e| e.to_string())
}

fn handle_load_completed_turns(
    state: &ServerState,
    chat_session_id: &str,
) -> Result<serde_json::Value, String> {
    let db = open_db(state)?;
    let turns = db
        .list_completed_turns_for_session(chat_session_id)
        .map_err(|e| e.to_string())?;
    serde_json::to_value(turns).map_err(|e| e.to_string())
}

fn handle_get_chat_session(
    state: &ServerState,
    chat_session_id: &str,
) -> Result<serde_json::Value, String> {
    let db = open_db(state)?;
    let session = db
        .get_chat_session(chat_session_id)
        .map_err(|e| e.to_string())?
        .ok_or("Session not found")?;
    serde_json::to_value(session).map_err(|e| e.to_string())
}

fn handle_create_chat_session(
    state: &ServerState,
    workspace_id: &str,
) -> Result<serde_json::Value, String> {
    let db = open_db(state)?;
    let session = db
        .create_chat_session(workspace_id)
        .map_err(|e| e.to_string())?;
    serde_json::to_value(session).map_err(|e| e.to_string())
}

fn handle_rename_chat_session(
    state: &ServerState,
    chat_session_id: &str,
    name: &str,
) -> Result<serde_json::Value, String> {
    let capped = claudette::model::validate_session_name(name).map_err(String::from)?;
    let db = open_db(state)?;
    db.rename_chat_session(chat_session_id, &capped)
        .map_err(|e| e.to_string())?;
    Ok(json!(null))
}

async fn handle_archive_chat_session(
    state: &ServerState,
    chat_session_id: &str,
    auto_replace: bool,
) -> Result<serde_json::Value, String> {
    let db = open_db(state)?;
    let session = db
        .get_chat_session(chat_session_id)
        .map_err(|e| e.to_string())?
        .ok_or("Session not found")?;
    let workspace_id = session.workspace_id.clone();

    // Stop and remove the live agent for this session.
    // Capture the PID under the lock, then drop the lock before the async stop.
    let pid_to_stop = {
        let mut agents = state.agents.write().await;
        crate::queued::drop_session(state, &mut agents, chat_session_id, None)
            .and_then(|session| session.active_pid)
    };
    if let Some(pid) = pid_to_stop {
        let _ = agent::stop_agent(pid).await;
    }

    // Without replacement the workspace may be left with no sessions, which
    // the client shows as its empty-tabs view.
    let fresh = if auto_replace {
        db.archive_chat_session_ensuring_active(chat_session_id, &workspace_id)
            .map_err(|e| e.to_string())?
    } else {
        db.archive_chat_session_only(chat_session_id)
            .map_err(|e| e.to_string())?;
        None
    };
    if let Some(fresh) = fresh {
        return serde_json::to_value(fresh).map_err(|e| e.to_string());
    }

    Ok(json!(null))
}

/// Resolve the cached `claude --help` defs (running discovery on first
/// call) into a clone the caller can use synchronously alongside a
/// `!Send` `Database`. Returning a clone — rather than holding the
/// `RwLock` guard across the resolver call — keeps the handler future
/// `Send`, which `tokio::spawn` requires.
async fn cached_claude_flag_defs(
    state: &Arc<crate::ws::ServerState>,
) -> Result<Vec<claudette::claude_help::ClaudeFlagDef>, String> {
    {
        let guard = state.claude_flag_defs.read().await;
        if let Some(cached) = guard.as_ref() {
            return cached.clone();
        }
    }
    let result = claudette::claude_help::discover_claude_flags().await;
    let mut guard = state.claude_flag_defs.write().await;
    if guard.is_none() {
        *guard = Some(result.clone());
    }
    guard.as_ref().expect("just populated").clone()
}

/// Synchronous resolver: combine the cached defs with persisted enable /
/// value state and produce the `(flag, optional_value)` list ready to
/// feed into `AgentSettings.extra_claude_flags`. Pulled out so the call
/// site can keep the `!Send` `Database` reference off the await stack.
fn resolve_extra_claude_flags(
    defs: &Result<Vec<claudette::claude_help::ClaudeFlagDef>, String>,
    db: &Database,
    repo_id: &str,
) -> Vec<(String, Option<String>)> {
    match defs {
        Ok(defs) => {
            match claudette::claude_flags_store::resolve_for_repo(db, defs, Some(repo_id)) {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(
                        target: "claudette::ws",
                        repo_id = %repo_id,
                        error = %e,
                        "failed to resolve claude flags"
                    );
                    Vec::new()
                }
            }
        }
        Err(msg) => {
            tracing::warn!(target: "claudette::ws", error = %msg, "claude flag discovery failed");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host without structured errors answers exactly as before: the
    /// default `dispatch_rpc` adds no `data`.
    #[tokio::test]
    async fn the_default_rpc_error_has_the_old_envelope() {
        struct Plain;
        #[async_trait::async_trait]
        impl crate::RpcHost for Plain {
            async fn dispatch(
                &self,
                _call: claudette::remote_access::AuthorizedCall,
            ) -> Result<serde_json::Value, String> {
                Err("boom".into())
            }
            fn subscribe(&self) -> tokio::sync::broadcast::Receiver<serde_json::Value> {
                tokio::sync::broadcast::channel(1).1
            }
            async fn session_bypasses_approval(&self, _chat_session_id: &str) -> Option<bool> {
                None
            }
        }
        let caller = claudette::remote_access::CallerContext::paired_session(
            "s",
            "test",
            claudette::remote_access::Role::Owner,
        );
        let call = claudette::remote_access::authorize(&caller, "version", json!(null)).unwrap();
        let result = crate::RpcHost::dispatch_rpc(&Plain, call).await;
        assert_eq!(
            rpc_envelope_with_data(json!(1), result),
            rpc_envelope(json!(1), Err("boom".into()))
        );
    }

    /// A send here resolves its level through the factory cap before it
    /// writes anything, and nothing after reads the raw request (D31).
    #[test]
    fn server_sends_resolve_their_level_through_the_reviewer_cap() {
        let src = include_str!("handler.rs");
        let body = &src[src.find("async fn handle_send_chat_message(").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        let cap = body
            .find("claudette::factory::orchestration::send_level(")
            .unwrap();
        assert!(cap < body.find("db.insert_chat_message(&user_msg)").unwrap());
        assert_eq!(body.matches("permission_level").count(), 2, "{body}");
        assert!(body.contains("let level = capped_level.as_str();"));
        assert!(!body.contains("permission_level.unwrap_or("));
    }

    /// Both transports answer a caller with the structured error, and
    /// only after the role (and scope) check produced the call.
    #[test]
    fn the_transport_answers_with_the_structured_error() {
        for (name, src, check) in [
            (
                "ws.rs",
                include_str!("ws.rs"),
                "crate::host::authorize_call(&*host, &caller, method, params)",
            ),
            (
                "relay.rs",
                include_str!("relay.rs"),
                "authorize_session_call(&*host, &caller, method, params, &owns)",
            ),
        ] {
            // `dispatch_attributed` records the author around
            // `dispatch_rpc` (#1127); pinned below.
            let dispatched = src
                .find("let result = crate::host::dispatch_attributed(&*host, call).await;")
                .unwrap_or_else(|| panic!("{name} does not dispatch_rpc the checked call"));
            let checked = src
                .find(check)
                .unwrap_or_else(|| panic!("{name} does not authorize"));
            assert!(checked < dispatched, "{name} dispatches before authorizing");
            assert!(
                src.contains("handler::rpc_envelope_with_data(id, result)"),
                "{name}"
            );
        }
        let host = include_str!("host.rs");
        let attributed = &host[host.find("pub async fn dispatch_attributed(").unwrap()..];
        let attributed = &attributed[..attributed.find("\n}\n").unwrap()];
        assert!(
            attributed.contains("host.dispatch_rpc(call).await"),
            "dispatch_attributed does not dispatch_rpc the checked call"
        );
    }

    /// The turn bridge cannot run in a unit test; pin its one usage call:
    /// after the cost write, right before the event goes to clients, and
    /// (T16) its write right after the event went out.
    #[test]
    fn server_turns_record_their_usage() {
        let src = include_str!("handler.rs");
        // Split so this test's own text does not match.
        let call = [
            "turn_usage.take_event(",
            "&event, last_assistant_msg_id.as_deref())",
        ]
        .concat();
        assert_eq!(src.matches(&call).count(), 1);
        let at = src.find(&call).unwrap();
        assert!(src[..at].rfind("update_chat_message_cost").is_some());
        let emit = src[at..].find("\"event\": \"agent-stream\"").unwrap();
        assert!(!src[at..at + emit].contains("if let AgentEvent"));
        let sent = at + src[at..].find("state.emit(event_msg);").unwrap();
        assert!(sent > at + emit);
        let next = src[sent + "state.emit(event_msg);".len()..].trim_start();
        assert!(
            next.starts_with(
                &["write_turn_usage_after_forward(", "usage_write, &db_path);"].concat()
            ),
            "{}",
            &next[..80]
        );
        let ctx = server_turn_context("w", "c");
        assert_eq!(
            ctx.harness,
            claudette::agent_backend::AgentBackendRuntimeHarness::ClaudeCode
        );
    }

    #[test]
    fn only_a_full_spawn_signature_bypasses_approval() {
        let sig =
            |level| spawn_signature(level, Some("opus"), None, None, None, None, None, None, &[]);
        assert_eq!(signature_bypasses_approval(&sig("full")), Some(true));
        assert_eq!(signature_bypasses_approval(&sig("standard")), Some(false));
        assert_eq!(signature_bypasses_approval(&sig("readonly")), Some(false));
        assert_eq!(signature_bypasses_approval(""), None);
    }

    #[test]
    fn restored_session_without_a_process_is_not_reset_for_env_drift() {
        let mut current = claudette::env_provider::types::EnvMap::default();
        current.insert("PATH".into(), Some("/usr/bin".into()));
        let empty = claudette::env_provider::types::EnvMap::default();
        // After a server restart the entry is rebuilt from the DB with an
        // empty env snapshot and no process: resume, don't reset.
        assert!(!env_drift_requires_reset(false, 3, &empty, &current));
        // A running process with stale env does need a respawn.
        assert!(env_drift_requires_reset(true, 3, &empty, &current));
        assert!(!env_drift_requires_reset(true, 3, &current, &current));
    }

    #[test]
    fn agent_stream_payload_carries_both_session_keys() {
        let payload = agent_stream_payload("ws-1", "chat-1", &AgentEvent::ProcessExited(Some(0)));
        assert_eq!(payload["workspace_id"], "ws-1");
        // Desktop reads `chat_session_id`; mobile reads `session_id`.
        assert_eq!(payload["chat_session_id"], "chat-1");
        assert_eq!(payload["session_id"], "chat-1");
        assert_eq!(payload["event"]["ProcessExited"], 0);
    }

    /// The standalone server shares the app's database, so a paired client
    /// could send to a factory review session and approve its prompts. An
    /// approval there is refused with the desktop's ceiling before the
    /// pending entry is removed; a denial, and other sessions, are unchanged.
    /// No agent runs here, so a response past the ceiling stops at "Agent
    /// session is not active".
    #[tokio::test]
    async fn server_approvals_respect_the_review_permission_ceiling() {
        use claudette::db::Database;
        use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
        use claudette::factory::recipe::default_recipe;
        use claudette::factory::runs::{PlanRun, mark_running, plan_run};
        use claudette::factory::state::{NewFactory, NewTask, create_task, move_task};
        use claudette::model::{
            AgentStatus, Repository, RoleKind, TaskStage, Workspace, WorkspaceStatus,
        };

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let db = Database::open(&db_path).unwrap();
        db.insert_repository(&Repository {
            id: "r1".into(),
            path: dir.path().to_string_lossy().into_owned(),
            name: "r1".into(),
            path_slug: "r1".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: Some("main".into()),
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        })
        .unwrap();
        for ws in ["lead-ws", "rev-ws"] {
            db.insert_workspace(&Workspace {
                id: ws.into(),
                repository_id: "r1".into(),
                name: ws.into(),
                branch_name: format!("b/{ws}"),
                worktree_path: Some(format!("/tmp/{ws}")),
                status: WorkspaceStatus::Active,
                agent_status: AgentStatus::Idle,
                status_line: String::new(),
                created_at: String::new(),
                sort_order: 0,
                input_values: None,
                sleeping: false,
                code_trust: claudette::model::CodeTrust::Trusted,
            })
            .unwrap();
        }
        let (f, _) = create_factory_with_lead(
            &db,
            NewFactory {
                repository_id: "r1".into(),
                lead_workspace_id: "lead-ws".into(),
                lead_session_id: None,
                name: "F".into(),
                goal: "G".into(),
                recipe: default_recipe(),
                permissions: Default::default(),
                max_workers: 2,
                budget_usd: None,
                delivery_mode: None,
                integration_branch: None,
            },
            Vec::new(),
            NewLeadRun {
                role_id: "lead".into(),
                agent: Default::default(),
                permission: "full".into(),
                chat_session_id: "lead-s".into(),
                choice_reason: None,
            },
        )
        .unwrap();
        let t = create_task(
            &db,
            NewTask {
                factory_id: f.id.clone(),
                title: "t".into(),
                ..Default::default()
            },
        )
        .unwrap();
        move_task(&db, &t.id, TaskStage::InFlight, None).unwrap();
        move_task(&db, &t.id, TaskStage::InReview, None).unwrap();
        let rev_session = "review-s";
        let rev_run = plan_run(
            &db,
            PlanRun {
                factory_id: f.id.clone(),
                task_id: Some(t.id.clone()),
                role_kind: RoleKind::Review,
                role_id: "review".into(),
                agent: Default::default(),
                permission: Some("review".into()),
                deadline_at: None,
                choice_reason: None,
                parent_run_id: None,
                case_insensitive_paths: false,
            },
        )
        .unwrap();
        mark_running(&db, &rev_run.id, "rev-ws", rev_session).unwrap();
        // A project-page review, which is not a factory session.
        let mut pr_ws = db.list_workspaces().unwrap().remove(0);
        pr_ws.id = "pr-ws".into();
        pr_ws.name = "review-7".into();
        pr_ws.branch_name = "review-7".into();
        let link = claudette::db::NewReviewLink {
            number: 7,
            url: "u",
            title: "t",
            head_sha: "a",
        };
        db.insert_review_workspace(&pr_ws, link).unwrap();
        let pr_session = db
            .default_session_id_for_workspace("pr-ws")
            .unwrap()
            .unwrap();
        drop(db);

        let state = ServerState::new(db_path, dir.path().join("worktrees"));
        let plain_session = "plain-s";
        for sid in [rev_session, plain_session, &pr_session] {
            let mut pending_permissions = std::collections::HashMap::new();
            pending_permissions.insert(
                "command-1".to_string(),
                crate::ws::PendingPermission {
                    child_owned: false,
                    request_id: "req-2".to_string(),
                    tool_name: "codex_request_command_approval".to_string(),
                    original_input: json!({ "command": "git push" }),
                },
            );
            pending_permissions.insert(
                "plan-1".to_string(),
                crate::ws::PendingPermission {
                    child_owned: false,
                    request_id: "req-1".to_string(),
                    tool_name: "ExitPlanMode".to_string(),
                    original_input: json!({ "plan": "edit files" }),
                },
            );
            state.agents.write().await.insert(
                sid.to_string(),
                crate::ws::AgentSessionState {
                    workspace_id: "rev-ws".into(),
                    session_id: sid.to_string(),
                    turn_count: 1,
                    active_pid: None,
                    custom_instructions: None,
                    session_resolved_env: Default::default(),
                    persistent_session: None,
                    pending_permissions,
                    pending_message_queue: std::collections::VecDeque::new(),
                    queue_ticket: None,
                    spawn_signature: String::new(),
                    session_allowed_tools: Vec::new(),
                    session_plan_mode: false,
                    session_exited_plan: false,
                },
            );
        }
        let not_active = "Agent session is not active";
        for (sid, approved, kind, expected) in [
            (
                rev_session,
                true,
                ApprovalKind::PlanModeOnly,
                "review_permission_ceiling",
            ),
            (
                rev_session,
                true,
                ApprovalKind::AnyApprovalTool,
                "review_permission_ceiling",
            ),
            (rev_session, false, ApprovalKind::PlanModeOnly, not_active),
            (plain_session, true, ApprovalKind::PlanModeOnly, not_active),
            (
                plain_session,
                true,
                ApprovalKind::AnyApprovalTool,
                not_active,
            ),
        ] {
            let err = handle_submit_approval(&state, sid, "plan-1", approved, None, kind)
                .await
                .unwrap_err();
            assert!(
                err.contains(expected),
                "{sid} approved={approved} {kind:?}: expected {expected}, got: {err}"
            );
        }
        // In a pull request review a plan can be approved, a command cannot.
        for (id, approved, expected) in [
            ("command-1", true, "review_permission_ceiling"),
            ("command-1", false, not_active),
            ("plan-1", true, not_active),
        ] {
            let kind = ApprovalKind::AnyApprovalTool;
            let err = handle_submit_approval(&state, &pr_session, id, approved, None, kind)
                .await
                .unwrap_err();
            assert!(err.contains(expected), "{id} approved={approved}: {err}");
        }
        assert_eq!(
            claudette::factory::orchestration::REVIEW_APPROVAL_REFUSED,
            handle_submit_approval(
                &state,
                rev_session,
                "plan-1",
                true,
                None,
                ApprovalKind::PlanModeOnly
            )
            .await
            .unwrap_err()
        );
        let agents = state.agents.read().await;
        for sid in [rev_session, plain_session] {
            assert!(
                agents[sid].pending_permissions.contains_key("plan-1"),
                "{sid}"
            );
        }
    }

    /// Whose a chat is follows the order of its messages, which the lock of
    /// the agents decides: for one that is saved, queued or steered.
    #[test]
    fn a_messages_place_decides_whose_the_chat_is() {
        let src = include_str!("handler.rs");
        let queue = ".pending_message_queue.push_back(";
        for (name, places) in [
            (
                "async fn handle_send_chat_message(",
                [queue, "db.insert_chat_message(&user_msg)"].as_slice(),
            ),
            ("async fn handle_steer_queued_chat_message(", &[queue]),
        ] {
            let body = &src[src.find(name).unwrap()..];
            let body = &body[..body.find("\n}\n").unwrap()];
            let mut from = body.find("state.agents.write().await;").unwrap();
            for place in places {
                let at = from + body[from..].find(place).unwrap();
                let before = &body[from..at];
                assert!(
                    before.contains("remote_work::saving(&db, "),
                    "{name} {place}"
                );
                from = at;
            }
        }
    }

    /// A process that could not be killed goes back to its chat, so that the
    /// next stop finds it. One that is gone does not.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_process_that_cannot_be_killed_stays_with_its_chat() {
        let dir = tempfile::tempdir().unwrap();
        let state = ServerState::new(dir.path().join("t.db"), dir.path().join("worktrees"));
        state.agents.write().await.insert(
            "chat".into(),
            crate::ws::AgentSessionState {
                workspace_id: "ws".into(),
                session_id: "sid".into(),
                turn_count: 1,
                active_pid: None,
                custom_instructions: None,
                session_resolved_env: Default::default(),
                persistent_session: None,
                pending_permissions: Default::default(),
                pending_message_queue: Default::default(),
                queue_ticket: None,
                spawn_signature: String::new(),
                session_allowed_tools: Vec::new(),
                session_plan_mode: false,
                session_exited_plan: false,
            },
        );
        let mut child = claudette::process::command("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let failed = |_| async { Err("not today".to_string()) };
        assert!(kill_with(&state, "chat", pid, failed).await.is_err());
        assert_eq!(state.agents.read().await["chat"].active_pid, Some(pid));
        state
            .agents
            .write()
            .await
            .get_mut("chat")
            .unwrap()
            .active_pid = None;
        child.kill().await.unwrap();
        assert!(kill_with(&state, "chat", pid, failed).await.is_ok());
        assert_eq!(state.agents.read().await["chat"].active_pid, None);
    }
}
