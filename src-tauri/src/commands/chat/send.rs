use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, State};

use claudette::agent::background::{
    AgentBackgroundTaskEventKind, parse_background_task_binding, parse_task_notification,
    parse_workflow_task_binding,
};
use claudette::agent::{
    self, AcpPermissionLevel, AcpSession, AcpSessionOptions, AgentEvent, AgentSession,
    AgentSettings, AntigravityAcpOptions, AntigravityAcpSession, AntigravityPermissionLevel,
    ClaudeCodeHarness, CodexAppServerOptions, CodexAppServerSession, CodexPermissionLevel,
    ControlRequestInner, FileAttachment, InnerStreamEvent, PersistentSessionStart,
    StartContentBlock, StreamEvent, is_codex_approval_tool_name, normalize_codex_reasoning_effort,
};
use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::base64_decode;
use claudette::chat::{
    CheckpointArgs, PersistAssistantArgs, RequestedFlags, SessionFlags,
    assistant_usage_fields_from_result, build_compaction_sentinel, create_turn_checkpoint,
    extract_assistant_text, persist_main_chat_assistant, persistent_session_flags_drifted,
};
use claudette::db::Database;
use claudette::env::WorkspaceEnv;
use claudette::mcp_supervisor::McpSupervisor;
use claudette::model::{ChatMessage, ChatRole};
use claudette::ops::attachments;
use claudette::permissions::tools_for_level;
use claudette::tool_requests::{self, ToolRequestContext, ToolRequestDecision};

use crate::state::{
    AgentSessionState, AppState, ClaudeRemoteControlLifecycle, ClaudeRemoteControlStatus,
    PendingPermission,
};

use super::background_stop;
use super::interaction::{deny_drained_permissions, drain_pending_permissions};
use super::naming::{claim_auto_rename, try_auto_rename, try_generate_session_name};
use super::{
    ATTENTION_NOTIFY_DELAY_MS, AgentStreamPayload, AttachmentInput, AttachmentResponse,
    ChatHistoryPage, build_agent_hook_bridge, fire_completion_notification, now_iso,
    start_bridge_and_inject_mcp,
};

#[cfg(test)]
mod app_sent_tests;
#[cfg(test)]
mod attachment_tests;
mod auth_reset;
pub(super) mod background_tasks;
pub(super) mod detached_turns;
mod env_restart;
mod team_agents;
pub(crate) mod turn_usage;

use self::background_tasks::{
    BackgroundTaskInputTracker, append_agent_bash_output, apply_task_notification_status,
    arm_background_task_from_system_notification, emit_agent_background_task_event,
    get_or_create_agent_shell_terminal_tab, is_final_terminal_task_status, live_shell_task_id,
    mirror_background_task_output, schedule_background_task_wake, should_defer_persistent_restart,
    terminal_text,
};
use self::env_restart::EnvChange;
use self::team_agents::TeamAgentInputTracker;
pub(super) use self::team_agents::team_agent_session_tabs_enabled;

fn remote_control_should_survive_local_respawn(status: &ClaudeRemoteControlStatus) -> bool {
    matches!(
        status.state,
        ClaudeRemoteControlLifecycle::Enabling
            | ClaudeRemoteControlLifecycle::Ready
            | ClaudeRemoteControlLifecycle::Connected
            | ClaudeRemoteControlLifecycle::Reconnecting
    )
}

fn remote_control_requested_or_active(status: &ClaudeRemoteControlStatus) -> bool {
    !matches!(status.state, ClaudeRemoteControlLifecycle::Disabled)
}

fn remote_control_should_restore_for_turn(status: &ClaudeRemoteControlStatus) -> bool {
    remote_control_should_survive_local_respawn(status)
}

fn remote_control_requested_or_active_for_turn(status: &ClaudeRemoteControlStatus) -> bool {
    remote_control_requested_or_active(status)
}

fn env_provider_drifted(
    session: &AgentSessionState,
    resolved_env: &claudette::env_provider::ResolvedEnv,
) -> bool {
    env_provider_drifted_parts(
        &session.session_resolved_env,
        &session.session_resolved_env_signature,
        &resolved_env.vars,
        &resolved_env.source_signature(),
    )
}

fn env_provider_drifted_parts(
    session_vars: &claudette::env_provider::types::EnvMap,
    session_signature: &str,
    resolved_vars: &claudette::env_provider::types::EnvMap,
    resolved_signature: &str,
) -> bool {
    session_vars != resolved_vars || session_signature != resolved_signature
}

const ENV_TRUST_WARNING_PREFIX: &str = "**Environment setup needed.**";

fn is_env_trust_warning_message(message: &ChatMessage) -> bool {
    message.role == ChatRole::System && message.content.starts_with(ENV_TRUST_WARNING_PREFIX)
}

fn has_env_trust_warning(messages: &[ChatMessage]) -> bool {
    messages.iter().any(is_env_trust_warning_message)
}

fn control_prompt_attention_kind(tool_name: &str) -> crate::state::AttentionKind {
    if tool_name == "ExitPlanMode" {
        crate::state::AttentionKind::Plan
    } else {
        crate::state::AttentionKind::Ask
    }
}

fn queue_control_prompt(
    session: &mut AgentSessionState,
    request_id: String,
    tool_name: String,
    tool_use_id: String,
    input: serde_json::Value,
) -> crate::state::AttentionKind {
    let kind = control_prompt_attention_kind(&tool_name);
    session.needs_attention = true;
    session.attention_kind = Some(kind);
    if tool_name == "ExitPlanMode" {
        session.session_exited_plan = true;
    }
    session.pending_permissions.insert(
        tool_use_id,
        PendingPermission {
            child_owned: false,
            request_id,
            tool_name,
            original_input: input,
        },
    );
    kind
}

#[derive(Debug, PartialEq)]
enum ControlRequestSessionRoute {
    Interactive { kind: crate::state::AttentionKind },
    PermissionResponse { response: serde_json::Value },
}

#[allow(clippy::too_many_arguments)]
fn route_control_request_session_state(
    session: &mut AgentSessionState,
    request_id: &str,
    tool_name: &str,
    tool_use_id: &str,
    input: &serde_json::Value,
    // The URL of the pull request this session may ask the user to post on.
    post_url: Option<&str>,
    child_owned: bool,
    // Somebody may answer (`tool_requests::can_ask`).
    can_ask: bool,
) -> ControlRequestSessionRoute {
    let post = super::review_posts::judge(&session.session_allowed_tools, post_url, input);
    if matches!(tool_name, "AskUserQuestion" | "ExitPlanMode")
        || is_codex_approval_tool_name(tool_name)
        || (tool_name == "Bash" && post == super::review_posts::Post::Ask)
    {
        put_to_user(
            session,
            request_id,
            tool_name,
            tool_use_id,
            input,
            child_owned,
        )
    } else if tool_name == "Bash" && post == super::review_posts::Post::Malformed {
        ControlRequestSessionRoute::PermissionResponse {
            response: super::review_posts::malformed_response(post_url.unwrap_or_default()),
        }
    } else {
        let cleaned_input = if child_owned {
            Some(claudette::agent::strip_subagent_run_id(input))
        } else {
            None
        };
        let tool_input = cleaned_input.as_ref().unwrap_or(input);
        let ctx = ToolRequestContext {
            allowed_tools: &session.session_allowed_tools,
            plan_mode: session.session_plan_mode,
            exited_plan: session.session_exited_plan,
            can_ask,
        };
        match tool_requests::decide(ctx, tool_name, tool_input) {
            ToolRequestDecision::Answer(response) => {
                ControlRequestSessionRoute::PermissionResponse { response }
            }
            ToolRequestDecision::AskUser => put_to_user(
                session,
                request_id,
                tool_name,
                tool_use_id,
                input,
                child_owned,
            ),
        }
    }
}

/// Hold the request until the user, or the factory lead, answers it.
fn put_to_user(
    session: &mut AgentSessionState,
    request_id: &str,
    tool_name: &str,
    tool_use_id: &str,
    input: &serde_json::Value,
    child_owned: bool,
) -> ControlRequestSessionRoute {
    let kind = queue_control_prompt(
        session,
        request_id.to_string(),
        tool_name.to_string(),
        tool_use_id.to_string(),
        input.clone(),
    );
    if child_owned && let Some(ps) = &session.persistent_session {
        ps.child_request_put_to_user(request_id);
    }
    ControlRequestSessionRoute::Interactive { kind }
}

pub(super) async fn route_turn_control_request(
    app: &AppHandle,
    workspace_id: &str,
    chat_session_id: &str,
    event: &AgentEvent,
) -> bool {
    route_process_control_request(app, workspace_id, chat_session_id, event, None).await
}

pub(super) async fn route_process_control_request(
    app: &AppHandle,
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
            target: "claudette::chat",
            chat_session_id = %chat_session_id,
            request_id = %request_id,
            "ignoring unhandled control_request subtype"
        );
        return false;
    };

    let app_state = app.state::<AppState>();
    // Read before the lock: no SQLite under the `agents` write lock.
    let post_url = super::review_posts::post_url(&app_state.db_path, chat_session_id, tool_name);
    let can_ask = tool_requests::can_ask(&app_state.db_path, chat_session_id);
    let mut agents = app_state.agents.write().await;
    if let Some(owner) = owner_pid
        && agents
            .get(chat_session_id)
            .and_then(|s| s.persistent_session.as_ref())
            .is_none_or(|ps| ps.pid() != owner)
    {
        tracing::warn!(
            target: "claudette::chat",
            chat_session_id = %chat_session_id,
            request_id = %request_id,
            tool_name = %tool_name,
            owner_pid = owner,
            "dropping control_request from inactive or replaced process"
        );
        return false;
    }
    let mut permission_response = None;
    let kind = if let Some(session) = agents.get_mut(chat_session_id) {
        match route_control_request_session_state(
            session,
            request_id,
            tool_name,
            tool_use_id,
            input,
            post_url.as_deref(),
            owner_pid.is_some(),
            can_ask,
        ) {
            ControlRequestSessionRoute::Interactive { kind } => {
                // Only the process-owned subagent listener supplies owner_pid.
                if let Some(pending) = session.pending_permissions.get_mut(tool_use_id) {
                    pending.child_owned = owner_pid.is_some();
                }
                Some(kind)
            }
            ControlRequestSessionRoute::PermissionResponse { response } => {
                permission_response = session.persistent_session.clone().map(|ps| (ps, response));
                if permission_response.is_none() {
                    tracing::warn!(
                        target: "claudette::chat",
                        chat_session_id = %chat_session_id,
                        request_id = %request_id,
                        tool_name = %tool_name,
                        "cannot respond to control_request: no active persistent session"
                    );
                }
                None
            }
        }
    } else if matches!(tool_name.as_str(), "AskUserQuestion" | "ExitPlanMode")
        || is_codex_approval_tool_name(tool_name)
    {
        Some(control_prompt_attention_kind(tool_name))
    } else {
        tracing::warn!(
            target: "claudette::chat",
            chat_session_id = %chat_session_id,
            request_id = %request_id,
            tool_name = %tool_name,
            "cannot respond to control_request: chat session state not found"
        );
        None
    };
    drop(agents);

    if let Some(kind) = kind {
        crate::tray::rebuild_tray(app);
        let attention_prompt =
            claudette::factory::prompts::build_attention_prompt(tool_use_id, tool_name, input);
        crate::commands::factory::orchestrator::on_attention_prompt(
            app,
            chat_session_id,
            attention_prompt,
        );
        let payload = serde_json::json!({
            "workspace_id": workspace_id,
            "chat_session_id": chat_session_id,
            "tool_use_id": tool_use_id,
            "child_owned": owner_pid.is_some(),
            "tool_name": tool_name,
            "input": input,
        });
        let _ = app.emit("agent-permission-prompt", &payload);

        // Fire the system notification after the frontend has the data it
        // needs to render the card. The task is detached, so it re-checks
        // that the same request is still pending before notifying.
        let app_for_notify = app.clone();
        let ws_id_for_notify = workspace_id.to_string();
        let session_id_for_notify = chat_session_id.to_string();
        let tool_use_id_for_notify = tool_use_id.clone();
        let request_id_for_notify = request_id.clone();
        let tool_name_for_notify = tool_name.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(ATTENTION_NOTIFY_DELAY_MS)).await;

            let app_state = app_for_notify.state::<AppState>();
            let should_notify = {
                let mut agents = app_state.agents.write().await;
                let Some(session) = agents.get_mut(&session_id_for_notify) else {
                    return;
                };
                if session.attention_notification_sent {
                    false
                } else {
                    let still_pending = session
                        .pending_permissions
                        .get(&tool_use_id_for_notify)
                        .is_some_and(|p| {
                            p.request_id == request_id_for_notify
                                && p.tool_name == tool_name_for_notify
                        });
                    if still_pending {
                        session.attention_notification_sent = true;
                    }
                    still_pending
                }
            };

            if should_notify
                && !crate::commands::factory::notifications::should_suppress_session_notification(
                    &app_state.db_path,
                    &session_id_for_notify,
                )
            {
                crate::tray::notify_attention(&app_for_notify, &ws_id_for_notify, kind);
            }
        });
    } else if let Some((ps, response)) = permission_response
        && let Err(e) = ps.send_control_response(request_id, response).await
    {
        tracing::warn!(
            target: "claudette::chat",
            tool_name = %tool_name,
            error = %e,
            "failed to respond to control_request"
        );
    }

    true
}

fn auth_failure_message_from_stderr(stderr_lines: &[String]) -> Option<String> {
    let output = stderr_lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if !crate::commands::auth::looks_like_auth_failure(&output) {
        return None;
    }
    stderr_lines
        .iter()
        .map(|line| line.trim())
        .find(|line| crate::commands::auth::looks_like_auth_failure(line))
        .map(ToOwned::to_owned)
        .or(Some(output))
}

fn auth_failure_message_from_assistant_text(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || !crate::commands::auth::looks_like_auth_failure(text) {
        return None;
    }
    Some(text.to_string())
}

fn post_agent_auth_failure_message(
    app: &AppHandle,
    db_path: &std::path::Path,
    workspace_id: &str,
    chat_session_id: &str,
    stderr_lines: &[String],
) {
    let Some(content) = auth_failure_message_from_stderr(stderr_lines) else {
        return;
    };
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

    match Database::open(db_path).and_then(|db| db.insert_chat_message(&message)) {
        Ok(()) => {
            let _ = app.emit("chat-system-message", &message);
        }
        Err(err) => {
            tracing::warn!(
                target: "claudette::chat",
                error = %err,
                "failed to post Claude auth failure message"
            );
        }
    }
}

fn first_user_message_text(messages: &[ChatMessage]) -> Option<String> {
    messages.iter().find_map(|message| {
        if message.role == ChatRole::User {
            let text = message
                .content
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            (!text.is_empty()).then_some(text)
        } else {
            None
        }
    })
}

fn remote_control_title(
    session_name: &str,
    workspace_name: &str,
    prompt: &str,
    messages: &[ChatMessage],
) -> String {
    let session_name = session_name.trim();
    if !session_name.is_empty() && session_name != "New chat" {
        return session_name.to_string();
    }
    if let Some(first_user_text) = first_user_message_text(messages) {
        return first_user_text.chars().take(75).collect();
    }
    let prompt_title = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if !prompt_title.is_empty() {
        return prompt_title.chars().take(75).collect();
    }
    workspace_name.to_string()
}

fn should_run_auto_naming(_remote_control_active: bool) -> bool {
    true
}

fn should_reenable_remote_control_after_turn_result(
    should_restore: bool,
    status: &ClaudeRemoteControlStatus,
    persistent_pid: Option<u32>,
    turn_pid: u32,
    was_respawned: bool,
) -> bool {
    // Only re-enable the bridge when the persistent CC was actually
    // (re-)spawned during this turn. A pure-reuse turn already owns the
    // existing bridge handle, so calling `set_remote_control(true)` again is
    // at best a no-op and at worst — if the upstream CLI changes that
    // contract — would tear down and re-create the bridge, fragmenting the
    // remote conversation across distinct claude.ai sessions.
    was_respawned
        && should_restore
        && matches!(
            status.state,
            ClaudeRemoteControlLifecycle::Reconnecting | ClaudeRemoteControlLifecycle::Enabling
        )
        && persistent_pid == Some(turn_pid)
}

/// Defer drift-driven persistent-session teardowns while Claude Remote Control
/// is live. Tearing down the persistent CC kills the bridge environment in the
/// process; the post-respawn `set_remote_control(true)` call then creates a
/// fresh bridge and the user sees a brand-new session/URL on claude.ai.
///
/// This trades off "drift takes effect mid-conversation" for "bridge identity
/// stays stable across alternating local/remote turns". Drift applies on the
/// next disable→enable cycle. Mirrors `should_defer_persistent_restart`'s
/// pattern for in-flight background tasks.
///
fn remote_control_should_defer_drift_teardown_for_turn(status: &ClaudeRemoteControlStatus) -> bool {
    matches!(
        status.state,
        ClaudeRemoteControlLifecycle::Enabling
            | ClaudeRemoteControlLifecycle::Ready
            | ClaudeRemoteControlLifecycle::Connected
            | ClaudeRemoteControlLifecycle::Reconnecting
    )
}

fn remote_control_reconnecting_status(
    current: &ClaudeRemoteControlStatus,
    should_restore: bool,
) -> ClaudeRemoteControlStatus {
    if should_restore {
        ClaudeRemoteControlStatus {
            state: ClaudeRemoteControlLifecycle::Reconnecting,
            detail: Some("Reconnecting Claude Remote Control.".to_string()),
            last_error: None,
            ..current.clone()
        }
    } else {
        ClaudeRemoteControlStatus::disabled()
    }
}

fn should_resume_persistent_session(
    saved_session_id: &str,
    saved_turn_count: u32,
    has_persisted_claude_session: bool,
) -> bool {
    !saved_session_id.trim().is_empty() && (has_persisted_claude_session || saved_turn_count > 1)
}

/// Resolve the session id to launch claude with, given whether we intend to
/// resume the saved session or start fresh. When `is_resume` is false we MUST
/// generate a fresh UUID — passing `--session-id <existing-saved-sid>` to
/// `claude` (without `--resume`) tells the CLI to *create* a new session at
/// that id, which silently nukes the prior transcript stored under that id
/// and leaves the agent with no conversational context. The respawn path
/// previously skipped this branch and reused `saved_session_id` regardless,
/// which is the bug `respawn_uses_fresh_sid_when_not_resuming` pins.
fn resolve_spawn_session_id(saved_session_id: &str, is_resume: bool) -> String {
    if is_resume {
        saved_session_id.to_string()
    } else {
        uuid::Uuid::new_v4().to_string()
    }
}

/// Recovery sequence shared by every spawn-failed branch in the persistent-
/// session start logic below: clear the persisted Claude session row in the
/// DB, reset the in-memory `AgentSessionState` to "no live session", and
/// route the error through `crate::missing_cli::handle_err` so structured
/// sentinels (`MISSING_CLI:<tool>`, `MISSING_CWD:<path>`) emit their
/// corresponding Tauri event and get rewritten into a friendly message.
///
/// Both the initial-start path and the respawn path call this from two
/// different match arms each (the structural-failure short-circuit and the
/// terminal-error case), so a regression that updates one site without the
/// others would leave the next turn looking at stale state — exactly the
/// asymmetry that originally let `claude --session-id <stale-sid>` re-launch
/// fresh sessions pinned to dead transcripts. Keeping the cleanup in one
/// helper makes that class of drift impossible.
///
/// We open a fresh `Database` inside the helper (rather than borrowing the
/// caller's connection) because `rusqlite::Connection` is `!Sync` — holding
/// a `&Database` across the `state.agents.write().await` would make the
/// outer Tauri command's future `!Send`. This matches the conventional
/// "open a fresh DB connection per command" pattern documented in the
/// project CLAUDE.md.
async fn fail_after_clearing_session_state(
    app: &AppHandle,
    state: &AppState,
    db_path: &std::path::Path,
    chat_session_id: &str,
    err: String,
) -> String {
    if let Ok(db) = Database::open(db_path) {
        let _ = db.clear_chat_session_state(chat_session_id);
    }
    let mut agents = state.agents.write().await;
    if let Some(session) = agents.get_mut(chat_session_id) {
        session.session_id = String::new();
        session.turn_count = 0;
    }
    drop(agents);
    crate::missing_cli::handle_err(app, &err).unwrap_or(err)
}

fn tool_result_content_text(content: &serde_json::Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_string();
    }
    if let Some(items) = content.as_array() {
        return items
            .iter()
            .filter_map(|item| {
                item.as_str()
                    .or_else(|| item.get("text").and_then(serde_json::Value::as_str))
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    content.to_string()
}

fn shell_result_summary(content: &serde_json::Value) -> &'static str {
    let exit_code = content
        .get("exitCode")
        .or_else(|| content.get("exit_code"))
        .and_then(serde_json::Value::as_i64);
    match exit_code {
        Some(0) | None => "Command completed",
        Some(_) => "Command failed",
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ChatTurnSettingsPayload<'a> {
    workspace_id: &'a str,
    chat_session_id: &'a str,
    model: Option<&'a str>,
    backend_id: Option<&'a str>,
    fast_mode: bool,
    thinking_enabled: bool,
    plan_mode: bool,
    effort: Option<&'a str>,
    chrome_enabled: bool,
    disable_1m_context: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ChatTurnStartedPayload<'a> {
    workspace_id: &'a str,
    chat_session_id: &'a str,
}

#[tauri::command]
pub async fn load_chat_history(
    session_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<ChatMessage>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let mut messages = db
        .list_chat_messages_for_session(&session_id)
        .map_err(|e| e.to_string())?;
    claudette::attribution::attach_authors(&db, &mut messages);
    Ok(messages)
}

/// Load a page of chat history starting from the newest messages.
///
/// Pass `before_message_id` to page backwards: set it to the `id` of the
/// oldest message already held by the client and the next `limit` older
/// messages are returned, together with their attachments.
///
/// The response also carries `total_count` so the frontend can compute the
/// global index offset of the returned page without a separate round-trip
/// (`global_offset = total_count - already_loaded_count`).
#[tauri::command]
pub async fn load_chat_history_page(
    session_id: String,
    limit: i64,
    before_message_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<ChatHistoryPage, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;

    let total_count = db
        .count_chat_messages_for_session(&session_id)
        .map_err(|e| e.to_string())?;

    let mut messages = db
        .list_chat_messages_page(&session_id, limit, before_message_id.as_deref())
        .map_err(|e| e.to_string())?;
    claudette::attribution::attach_authors(&db, &mut messages);

    // `has_more` reflects whether older rows exist beyond the cursor — never
    // just `messages.len() == limit`, which over-reports on sessions whose
    // total is an exact multiple of the page size and triggers a wasted fetch.
    let has_more = match before_message_id.as_deref() {
        // First page: the page covers the newest `messages.len()` rows; older
        // rows exist iff the total exceeds what we returned.
        None => total_count > messages.len() as i64,
        // Subsequent page: assume more if we filled the page. Hitting an exact
        // boundary still wastes one fetch, but avoiding it would require a
        // second count keyed to the cursor — not worth the round-trip.
        Some(_) => messages.len() as i64 == limit,
    };

    // Build the attachment lookup set. Start with the page's own message ids,
    // then — when the page begins mid-turn (first row isn't a User) — also
    // include the most recent User message before the cursor. Agent-origin
    // attachments are FK-anchored to the triggering User message, so a turn
    // that straddles a page boundary would otherwise drop its attachments
    // until older history is loaded.
    //
    // We track the carry-over user id separately so we can filter its
    // attachments to `origin = "agent"` only — fetching its user-origin
    // rows would re-inline large image/text bytes that the page never needs
    // to render (the user message itself is on the previous page).
    let mut message_ids: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
    let mut carry_over_user_id: Option<String> = None;
    if let Some(first) = messages.first()
        && first.role != ChatRole::User
        && let Some(prev_user) = db
            .previous_user_message_id(&session_id, &first.id)
            .map_err(|e| e.to_string())?
    {
        message_ids.push(prev_user.clone());
        carry_over_user_id = Some(prev_user);
    }
    let att_map = db
        .list_attachments_for_messages(&message_ids)
        .map_err(|e| e.to_string())?;

    let mut attachments = Vec::new();
    for (msg_id, atts) in att_map {
        let is_carry_over = carry_over_user_id.as_deref() == Some(msg_id.as_str());
        for a in atts {
            // For the carry-over user, skip non-agent attachments — the user
            // message itself is on the previous page, so its own attachments
            // (potentially large images / text files) shouldn't be inlined
            // into this response.
            if is_carry_over && !matches!(a.origin, claudette::model::AttachmentOrigin::Agent) {
                continue;
            }
            let is_text = matches!(
                a.media_type.as_str(),
                "text/plain" | "text/csv" | "text/markdown" | "application/json"
            );
            let data_base64 = if a.media_type.starts_with("image/") || is_text {
                claudette::base64_encode(&a.data)
            } else {
                String::new()
            };
            let text_content = if is_text {
                std::str::from_utf8(&a.data).ok().map(str::to_owned)
            } else {
                None
            };
            attachments.push(AttachmentResponse {
                id: a.id,
                message_id: a.message_id,
                filename: a.filename,
                media_type: a.media_type,
                data_base64,
                text_content,
                width: a.width,
                height: a.height,
                size_bytes: a.size_bytes,
                origin: a.origin,
                tool_use_id: a.tool_use_id,
            });
        }
    }

    Ok(ChatHistoryPage {
        messages,
        attachments,
        has_more,
        total_count,
    })
}

struct PreparedUserSend {
    user_msg: ChatMessage,
    att_models: Vec<claudette::model::Attachment>,
    cli_atts: Vec<FileAttachment>,
    /// The UI sent it by itself (`send_chat_message`'s `app_sent`).
    app_sent: bool,
}

/// The types and caps are the same as for another device's attachments, which
/// were checked further before they got here (`ops::attachments`).
fn prepare_user_send(
    workspace_id: &str,
    chat_session_id: &str,
    message_id: Option<String>,
    content: &str,
    attachments: Option<&[AttachmentInput]>,
    scheduled_task_id: Option<String>,
) -> Result<PreparedUserSend, String> {
    let user_msg = ChatMessage {
        id: message_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        workspace_id: workspace_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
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
        scheduled_task_id,
        author: None,
    };

    let mut att_models: Vec<claudette::model::Attachment> = Vec::new();
    let mut cli_atts: Vec<FileAttachment> = Vec::new();

    if let Some(inputs) = attachments {
        for input in inputs {
            let max = attachments::max_bytes(&input.media_type)
                .ok_or_else(|| format!("Unsupported attachment type: {}", input.media_type))?;
            let data = base64_decode(&input.data_base64).map_err(|e| format!("Bad base64: {e}"))?;
            if data.len() > max {
                return Err(format!(
                    "Attachment too large: {} bytes (max {})",
                    data.len(),
                    max
                ));
            }
            if input.media_type == "application/pdf" && !data.starts_with(b"%PDF-") {
                return Err("Invalid PDF: missing %PDF- header".to_string());
            }
            let text_content = if attachments::is_text(&input.media_type) {
                let check_len = data.len().min(8192);
                if data[..check_len].contains(&0) {
                    return Err(format!(
                        "Invalid {} attachment: binary content detected",
                        input.media_type
                    ));
                }
                let decoded = std::str::from_utf8(&data).map_err(|_| {
                    format!(
                        "Invalid {} attachment: payload is not valid UTF-8",
                        input.media_type
                    )
                })?;
                Some(
                    input
                        .text_content
                        .clone()
                        .unwrap_or_else(|| decoded.to_owned()),
                )
            } else {
                None
            };
            let size_bytes = data.len() as i64;
            att_models.push(claudette::model::Attachment {
                id: uuid::Uuid::new_v4().to_string(),
                message_id: user_msg.id.clone(),
                filename: input.filename.clone(),
                media_type: input.media_type.clone(),
                width: None,
                height: None,
                size_bytes,
                data,
                created_at: now_iso(),
                origin: claudette::model::AttachmentOrigin::User,
                tool_use_id: None,
            });
            cli_atts.push(FileAttachment {
                media_type: input.media_type.clone(),
                data_base64: input.data_base64.clone(),
                text_content,
                filename: Some(input.filename.clone()),
            });
        }
    }

    Ok(PreparedUserSend {
        user_msg,
        att_models,
        cli_atts,
        app_sent: false,
    })
}

/// Save the message. One the app sends by itself (it runs inside
/// `orchestrator::not_the_owner`, or the UI says so) is marked, so that a
/// factory's lead is not told it is the owner's.
fn persist_user_send(db: &Database, prepared: &PreparedUserSend) -> Result<(), String> {
    if !prepared.app_sent && crate::commands::factory::orchestrator::by_the_owner() {
        db.insert_chat_message(&prepared.user_msg)
    } else {
        db.insert_app_sent_message(&prepared.user_msg)
    }
    .map_err(|e| e.to_string())?;
    if !prepared.att_models.is_empty() {
        db.insert_attachments_batch(&prepared.att_models)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// True when this turn should be intercepted as a native compaction
/// instead of a normal user turn. The Codex app-server harness needs
/// the intercept — it exposes a `start_compact()` that swaps in for
/// `send_turn`. Claude Code is excluded: its CLI handles the literal
/// `/compact` user input natively, so routing it through
/// `start_compact()` would be wrong.
///
/// Routing /compact through `send_chat_message` (and only swapping
/// `send_turn` for `start_compact` at the very last step) lets us reuse
/// the full spawn-or-reuse machinery, so /compact works whether or not
/// an agent process is currently alive — matching the Claude UX.
pub(super) fn is_native_compact_intent(harness: AgentBackendRuntimeHarness, prompt: &str) -> bool {
    if prompt.trim() != "/compact" {
        return false;
    }
    matches!(harness, AgentBackendRuntimeHarness::CodexAppServer)
}

fn cleanup_failed_steer_persistence(
    db: &Database,
    checkpoint_id: &str,
    message_id: &str,
    cause: &str,
) {
    if let Err(e) = db.delete_chat_message(message_id) {
        tracing::warn!(
            target: "claudette::chat",
            message_id,
            cause,
            error = %e,
            "failed to clean up steered user message"
        );
    }
    if let Err(e) = db.delete_checkpoint(checkpoint_id) {
        tracing::warn!(
            target: "claudette::chat",
            checkpoint_id,
            cause,
            error = %e,
            "failed to clean up pre-steer checkpoint"
        );
    }
}

#[tauri::command]
pub async fn steer_queued_chat_message(
    session_id: String,
    message_id: Option<String>,
    content: String,
    mentioned_files: Option<Vec<String>>,
    attachments: Option<Vec<AttachmentInput>>,
    // As in `send_chat_message`.
    app_sent: Option<bool>,
    state: State<'_, AppState>,
) -> Result<Option<claudette::model::ConversationCheckpoint>, String> {
    let take_over = crate::commands::remote_work::owner_prompt(
        &state.db_path,
        &session_id,
        app_sent == Some(true),
    )
    .await?;
    let _begun = crate::commands::workflow::turn::begin_turn(&state, &session_id).await?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;

    let chat_session_id = session_id;
    let chat_session = db
        .get_chat_session(&chat_session_id)
        .map_err(|e| e.to_string())?
        .ok_or("Chat session not found")?;
    let workspace_id = chat_session.workspace_id.clone();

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

    let ps = {
        let agents = state.agents.read().await;
        let session = agents
            .get(&chat_session_id)
            .ok_or("No active local Claude session for this chat")?;
        if session.persistent_session.is_none() {
            return Err("No active persistent Claude session for this chat".to_string());
        }
        if session.active_pid.is_none() {
            return Err("No running Claude turn to steer".to_string());
        }
        session
            .persistent_session
            .clone()
            .ok_or("No active persistent Claude session for this chat")?
    };

    let mut prepared_user_send = prepare_user_send(
        &workspace_id,
        &chat_session_id,
        message_id,
        &content,
        attachments.as_deref(),
        // Steering re-sends a user-edited prompt; never a scheduled fire.
        None,
    )?;
    prepared_user_send.app_sent = app_sent.unwrap_or(false);

    let anchor_msg_id = db
        .last_chat_message_id_for_session(&chat_session_id)
        .map_err(|e| e.to_string())?
        .ok_or("Cannot steer before chat history has a message")?;
    let pre_steer_checkpoint = create_turn_checkpoint(CheckpointArgs {
        db_path: &state.db_path,
        workspace_id: &workspace_id,
        chat_session_id: &chat_session_id,
        anchor_msg_id: &anchor_msg_id,
        worktree_path: &worktree_path,
        created_at: now_iso(),
    })
    .await
    .ok_or("Failed to create pre-steer checkpoint")?;
    let pre_steer_checkpoint_id = pre_steer_checkpoint.id.clone();

    let prompt = claudette::file_expand::expand_file_mentions(
        std::path::Path::new(&worktree_path),
        &content,
        mentioned_files.as_deref().unwrap_or(&[]),
    )
    .await;
    // Name who sent it, when the user asked for that (#1127).
    let prompt =
        claudette::attribution::with_agent_context(&db, &prepared_user_send.user_msg.id, prompt);

    let saved = crate::commands::remote_work::saving(&db, &chat_session_id, take_over.as_ref())
        .and_then(|()| persist_user_send(&db, &prepared_user_send));
    if let Err(e) = saved {
        cleanup_failed_steer_persistence(
            &db,
            &pre_steer_checkpoint_id,
            &prepared_user_send.user_msg.id,
            "persist failure",
        );
        return Err(e);
    }
    // Before it is written: if the turn ends first, the CLI runs the message
    // as a turn of its own, and Remote Control must not take its echo for a
    // prompt typed on claude.ai and save it again, as the owner's.
    let steer_uuid = uuid::Uuid::new_v4().to_string();
    if let Some(session) = state.agents.write().await.get_mut(&chat_session_id) {
        let message_id = prepared_user_send.user_msg.id.clone();
        session.remember_steer_uuid(steer_uuid.clone(), message_id);
    }
    if let Err(e) = ps
        .steer_user_message(&prompt, &prepared_user_send.cli_atts, &steer_uuid)
        .await
    {
        cleanup_failed_steer_persistence(
            &db,
            &pre_steer_checkpoint_id,
            &prepared_user_send.user_msg.id,
            "stdin write failure",
        );
        return Err(e);
    }
    if let Some(take_over) = take_over {
        take_over.finish(true);
    }
    Ok(Some(pre_steer_checkpoint))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
#[tracing::instrument(
    target = "claudette::chat",
    skip(content, mentioned_files, attachments, scheduled_task_id, app, state),
    fields(
        chat_session_id = %session_id,
        message_id = message_id.as_deref(),
        permission_level = permission_level.as_deref(),
        plan_mode = plan_mode.unwrap_or(false),
        backend_id = backend_id.as_deref(),
        // Filled in once we resolve the chat_session row below.
        workspace_id = tracing::field::Empty,
    ),
)]
pub async fn send_chat_message(
    session_id: String,
    message_id: Option<String>,
    content: String,
    mentioned_files: Option<Vec<String>>,
    permission_level: Option<String>,
    model: Option<String>,
    fast_mode: Option<bool>,
    thinking_enabled: Option<bool>,
    plan_mode: Option<bool>,
    effort: Option<String>,
    chrome_enabled: Option<bool>,
    disable_1m_context: Option<bool>,
    backend_id: Option<String>,
    attachments: Option<Vec<AttachmentInput>>,
    // Set by the scheduler when a scheduled task fires this prompt, so the
    // persisted user message carries the task id for the "Scheduled" badge.
    // `None` for ordinary user / IPC sends.
    scheduled_task_id: Option<String>,
    // When `Some(true)`, suppress clean `Finished` completion notifications
    // for this turn while still notifying on `Error` (autonomous factory lead
    // wakes).
    quiet_completion: Option<bool>,
    // When `Some(true)`, refuse the message if the workspace is asleep instead
    // of waking it (what the executor sends to a bot).
    never_wakes: Option<bool>,
    // `Some(true)` when the UI sends by itself (a CI auto-fix), so that the
    // message is not saved as the owner's. It can only take that away.
    app_sent: Option<bool>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let quiet_completion = quiet_completion.unwrap_or(false);
    let take_over = crate::commands::remote_work::owner_prompt(
        &state.db_path,
        &session_id,
        app_sent == Some(true) || scheduled_task_id.is_some(),
    )
    .await?;
    let startup = state.session_startup.acquire(&session_id).await;
    // Before anything is saved: a refused message leaves no trace. Held until
    // `active_pid` says that the turn runs.
    let begun = crate::commands::workflow::turn::begin_turn(&state, &session_id).await?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;

    let chat_session_id = session_id;
    let chat_session = db
        .get_chat_session(&chat_session_id)
        .map_err(|e| e.to_string())?
        .ok_or("Chat session not found")?;
    let has_persisted_claude_session = chat_session
        .session_id
        .as_deref()
        .is_some_and(|sid| !sid.trim().is_empty());
    let workspace_id = chat_session.workspace_id.clone();
    // Now that we know which workspace this turn belongs to, stamp it
    // into the enclosing span so every nested event (DB write, MCP
    // supervision, broadcast emit) inherits both `chat_session_id` and
    // `workspace_id` without re-passing them through helpers.
    tracing::Span::current().record("workspace_id", workspace_id.as_str());
    // Stamp this workspace as freshly active so the SCM polling loop keeps
    // it on the 30s hot-tier cadence for ~1h past the last turn. (Workspaces
    // with an in-flight agent are also hot, but this keeps them hot after
    // the agent finishes too — exactly when CI/PR status churn matters most.)
    state
        .workspace_activity
        .write()
        .await
        .insert(workspace_id.clone(), std::time::Instant::now());
    let _is_first_session = chat_session.sort_order == 0;
    let session_name_already_edited = chat_session.name_edited;

    // Look up workspace for worktree path.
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
    // A turn starting in a sleeping workspace (a CLI or remote send) wakes
    // it, so the flag never claims "asleep" while an agent runs there.
    // One that belongs to a bot is refused instead.
    if claudette::ops::workspace_sleep::send_wakes(ws.sleeping, never_wakes.unwrap_or(false))? {
        crate::commands::workspace_sleep::wake_workspace_inner(&workspace_id, &app, &state).await?;
    }

    // Save user message to DB. Use the frontend-provided ID so optimistic
    // UI state (attachments keyed by message ID) stays consistent.
    let mut prepared_user_send = prepare_user_send(
        &workspace_id,
        &chat_session_id,
        message_id,
        &content,
        attachments.as_deref(),
        scheduled_task_id,
    )?;
    prepared_user_send.app_sent = app_sent.unwrap_or(false);
    // Resolve the backend runtime *before* persisting the user turn so
    // a harness/payload incompatibility (e.g. Pi + attachments) bails
    // out without leaving an orphan user-message + attachment row in
    // the chat history. The resolved value is reused downstream — the
    // original resolution site has been removed to avoid double work.
    let (resolved_backend_id, resolved_model) =
        crate::commands::agent_backends::resolve_backend_request_defaults(
            &db,
            backend_id.as_deref(),
            model.as_deref(),
        )?;
    let mut backend_runtime = crate::commands::agent_backends::resolve_backend_runtime(
        &state,
        resolved_backend_id.as_deref(),
        resolved_model.as_deref(),
    )
    .await?;
    // Run as the workspace's Claude account (none = the system login).
    claudette::claude_accounts::apply_workspace_account(&db, &workspace_id, &mut backend_runtime)?;
    // Daybreak on or off for this chat (Codex only).
    claudette::agent::cyber_access::apply_to_runtime(&db, &chat_session_id, &mut backend_runtime)?;
    // Native `/compact` doesn't take attachments — `start_compact()`
    // ignores them. Reject up-front so attachments never get persisted as
    // orphan rows under the synthesized `/compact` user message (the body
    // wouldn't reference them and the compaction RPC has no slot for
    // them either). The check runs after attachment validation so the
    // generic shape rules still apply first.
    if is_native_compact_intent(backend_runtime.harness, &content)
        && !prepared_user_send.cli_atts.is_empty()
    {
        return Err(
            "/compact does not accept attachments — clear the attachments before invoking it."
                .to_string(),
        );
    }
    let factory_session =
        crate::commands::factory::orchestrator::factory_session(&db, &chat_session_id)?;
    crate::commands::factory::orchestrator::note_factory_session(
        &factory_session,
        &chat_session_id,
    );
    // Read before the message is saved: a failure must stop the send, not
    // start a review without its rules.
    let session_rules = claudette::pr_review::rules::session_rules(&db, &chat_session_id)
        .map_err(|e| e.to_string())?;
    if factory_session.project_review.is_some() {
        claudette::ops::review_workspace::check_review_harness(backend_runtime.harness)
            .map_err(|e| e.to_string())?;
    }
    crate::commands::factory::orchestrator::on_owner_send(
        &app,
        &db,
        &factory_session,
        prepared_user_send.user_msg.scheduled_task_id.is_some() || prepared_user_send.app_sent,
    );
    crate::commands::remote_work::saving(&db, &chat_session_id, take_over.as_ref())?;
    persist_user_send(&db, &prepared_user_send)?;
    if let Some(take_over) = take_over {
        take_over.finish(true);
    }
    let user_msg = prepared_user_send.user_msg.clone();
    let image_attachments = prepared_user_send.cli_atts;

    // Resolve allowed tools from permission level. A factory review session
    // is capped at `review` whoever sends (D31).
    let level = crate::commands::factory::orchestrator::effective_level(
        &factory_session,
        permission_level.as_deref(),
    );
    if !claudette::permissions::is_known_level(level) {
        tracing::warn!(
            target: "claudette::chat",
            level = %level,
            "unknown permission level — falling back to readonly"
        );
    }
    let allowed_tools = tools_for_level(level);
    let codex_permission_level =
        factory_session.gated_level(CodexPermissionLevel::from_claudette_level(level));
    let review_post_url = factory_session.post_url().map(str::to_string);

    // Resolve custom instructions: .claudette.json > repo settings > none.
    // Only resolved on the first turn — cached in the session for subsequent turns.
    let repo = db
        .get_repository(&ws.repository_id)
        .map_err(|e| e.to_string())?;

    // Load repository MCP configs for injection on every turn.
    // Each Claude CLI process is independent and needs the MCP config passed.
    // This is done BEFORE acquiring the agents lock to avoid blocking other workspaces.
    let db_rows = db
        .list_repository_mcp_servers(&ws.repository_id)
        .map_err(|e| {
            tracing::warn!(
                target: "claudette::chat",
                repo_id = %ws.repository_id,
                error = %e,
                "failed to load MCP servers"
            );
            e.to_string()
        })?;
    let mcp_config = claudette::mcp::cli_config_from_rows(&db_rows);

    // Get or create agent session. Custom instructions are resolved once on
    // the first turn and cached for the session lifetime.
    //
    // Session state is persisted to SQLite so that `--resume` survives app
    // restarts. The in-memory HashMap acts as a hot cache; on a cache miss we
    // restore from the database before falling back to creating a new session.
    // Resolve custom instructions once — used for both restored and new sessions.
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

    // Agents are keyed by the `chat_sessions.id` of the target tab. The
    // workspace id is carried alongside so tray/notification code can group
    // per workspace.
    let mut agents = state.agents.write().await;
    let session = agents.entry(chat_session_id.clone()).or_insert_with(|| {
        // Try restoring a persisted session from the chat_sessions row.
        if let Ok(Some(chat_session)) = db.get_chat_session(&chat_session_id)
            && let Some(claude_sid) = chat_session.session_id.clone()
        {
            return AgentSessionState {
                workspace_id: workspace_id.clone(),
                session_id: claude_sid,
                turn_count: chat_session.turn_count,
                active_pid: None,
                custom_instructions: instructions.clone(),
                needs_attention: false,
                attention_kind: None,
                attention_notification_sent: false,
                persistent_session: None,
                claude_remote_control: crate::state::ClaudeRemoteControlStatus::disabled(),
                claude_remote_control_monitor_pid: None,
                local_user_message_uuids: Default::default(),
                mcp_config_dirty: false,
                session_plan_mode: false,
                session_allowed_tools: Vec::new(),
                session_fast_mode: false,
                session_disable_1m_context: false,
                session_backend_hash: String::new(),
                session_additional_dirs: Vec::new(),
                pending_permissions: std::collections::HashMap::new(),
                running_background_tasks: std::collections::HashSet::new(),
                background_wake_active: false,
                teardown: Default::default(),
                background_task_output_paths: std::collections::HashMap::new(),
                session_exited_plan: false,
                session_resolved_env: Default::default(),
                session_resolved_env_signature: String::new(),
                mcp_bridge: None,
                last_user_msg_id: None,
                posted_env_trust_warning: false,
                pending_history_prelude: None,
            };
        }

        AgentSessionState {
            workspace_id: workspace_id.clone(),
            session_id: uuid::Uuid::new_v4().to_string(),
            turn_count: 0,
            active_pid: None,
            custom_instructions: instructions.clone(),
            needs_attention: false,
            attention_kind: None,
            attention_notification_sent: false,
            persistent_session: None,
            claude_remote_control: crate::state::ClaudeRemoteControlStatus::disabled(),
            claude_remote_control_monitor_pid: None,
            local_user_message_uuids: Default::default(),
            mcp_config_dirty: false,
            session_plan_mode: false,
            session_allowed_tools: Vec::new(),
            session_fast_mode: false,
            session_disable_1m_context: false,
            session_backend_hash: String::new(),
            session_additional_dirs: Vec::new(),
            pending_permissions: std::collections::HashMap::new(),
            running_background_tasks: std::collections::HashSet::new(),
            background_wake_active: false,
            teardown: Default::default(),
            background_task_output_paths: std::collections::HashMap::new(),
            session_exited_plan: false,
            session_resolved_env: Default::default(),
            session_resolved_env_signature: String::new(),
            mcp_bridge: None,
            last_user_msg_id: None,
            posted_env_trust_warning: false,
            pending_history_prelude: None,
        }
    });
    if session.turn_count == 0 {
        // A pre-first-turn Remote Control enable creates a placeholder
        // AgentSessionState so the desired lifecycle survives until the user's
        // first real prompt. Refresh instructions here so that placeholder
        // still launches with the same repo-level prompt a normal first turn
        // would have used.
        session.custom_instructions = instructions.clone();
    }

    // Clear any unresolved permission requests so the CLI doesn't hang when
    // we send the next turn. This replaces the old behaviour where the
    // AgentQuestionCard dismissed on a new user message — the CLI is actually
    // blocked mid-turn and needs an explicit control_response. The drain is
    // synchronous (under the lock); the deny sends happen after we drop it.
    let had_attention = session.needs_attention;
    let to_deny_new_turn = super::interaction::drain_parent_permissions(session);
    let drained_cleared_attention = had_attention && !session.needs_attention;

    // If a previous turn is still running and there's no persistent session,
    // stop the stale process. With a persistent session, the process is shared
    // and the CLI serializes turns internally.
    if session.persistent_session.is_none()
        && let Some(old_pid) = session.active_pid.take()
    {
        tracing::info!(
            target: "claudette::chat",
            workspace_id = %workspace_id,
            chat_session_id = %chat_session_id,
            stale_pid = old_pid,
            "stopping stale process before new turn"
        );
        drop(agents); // release lock while waiting
        if let Some(drained) = to_deny_new_turn {
            deny_drained_permissions(
                state.inner(),
                &chat_session_id,
                drained,
                "User sent a new message instead of answering.",
            )
            .await;
        }
        if drained_cleared_attention {
            crate::tray::rebuild_tray(&app);
            crate::commands::factory::orchestrator::on_attention_cleared(&app, &chat_session_id);
        }
        let _ = agent::stop_agent(old_pid).await;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        agents = state.agents.write().await;
        let session = agents.get_mut(&chat_session_id).ok_or("Session lost")?;
        session.active_pid = None;
    } else if let Some(drained) = to_deny_new_turn {
        // No stale-pid teardown — release the lock just for the deny sends,
        // then re-acquire so the rest of this function can mutate the session.
        drop(agents);
        deny_drained_permissions(
            state.inner(),
            &chat_session_id,
            drained,
            "User sent a new message instead of answering.",
        )
        .await;
        if drained_cleared_attention {
            crate::tray::rebuild_tray(&app);
            crate::commands::factory::orchestrator::on_attention_cleared(&app, &chat_session_id);
        }
        agents = state.agents.write().await;
    }
    let session = agents.get_mut(&chat_session_id).ok_or("Session lost")?;

    // The user message has been persisted; record its id as the FK anchor
    // for any agent-authored attachments produced during this turn (see
    // `agent_mcp_sink::ChatBridgeSink`).
    session.last_user_msg_id = Some(user_msg.id.clone());
    let restore_remote_control_after_respawn =
        remote_control_should_restore_for_turn(&session.claude_remote_control);
    let remote_control_active_for_turn =
        remote_control_requested_or_active_for_turn(&session.claude_remote_control);

    // MCP config changed while a previous turn was in flight — tear down the
    // persistent session so the next spawn picks up updated --mcp-config.
    // The session is idle between turns so a graceful SIGTERM is sufficient.
    //
    // When Claude Remote Control is live we defer instead — the teardown
    // would close the bridge and the post-respawn re-enable would create a
    // new session/URL on claude.ai, fragmenting the remote conversation.
    // The dirty flag stays set so the change applies once Remote Control is
    // disabled and the next turn lands here without the deferral.
    if session.mcp_config_dirty && should_defer_persistent_restart(session) {
        tracing::info!(
            target: "claudette::chat",
            workspace_id = %workspace_id,
            chat_session_id = %chat_session_id,
            reason = "background_tasks_running",
            "MCP config dirty — deferring persistent session restart"
        );
    } else if session.mcp_config_dirty
        && remote_control_should_defer_drift_teardown_for_turn(&session.claude_remote_control)
    {
        tracing::info!(
            target: "claudette::chat",
            workspace_id = %workspace_id,
            chat_session_id = %chat_session_id,
            reason = "remote_control_active",
            "MCP config dirty — deferring persistent session restart"
        );
    } else if session.mcp_config_dirty {
        tracing::info!(
            target: "claudette::chat",
            workspace_id = %workspace_id,
            chat_session_id = %chat_session_id,
            "MCP config dirty — tearing down persistent session"
        );
        let to_deny_mcp = drain_pending_permissions(session);
        let stale_pid = session.persistent_session.as_ref().map(|ps| ps.pid());
        let of_bot = stale_pid.and_then(|_| {
            background_stop::take_from_editing_bot(&state.db_path, &chat_session_id, session)
        });
        session.persistent_session = None;
        session.claude_remote_control = remote_control_reconnecting_status(
            &session.claude_remote_control,
            restore_remote_control_after_respawn,
        );
        session.claude_remote_control_monitor_pid = None;
        // Tear down the agent-MCP bridge alongside the persistent session.
        // Drop runs the listener cancellation + socket file unlink.
        session.mcp_bridge = None;
        // Clear active_pid alongside persistent_session so a failed respawn
        // can't leave the next turn with a stale PID that the kernel may
        // have recycled (would get SIGKILLed by the stale-process branch).
        session.active_pid = None;
        session.mcp_config_dirty = false;
        if stale_pid.is_some() || to_deny_mcp.is_some() {
            drop(agents);
            if let Some(drained) = to_deny_mcp {
                deny_drained_permissions(
                    state.inner(),
                    &chat_session_id,
                    drained,
                    "Session restarted with new MCP config.",
                )
                .await;
            }
            if let Some(pid) = stale_pid {
                background_stop::end_replaced(&app, &chat_session_id, of_bot, pid).await;
            }
            agents = state.agents.write().await;
        }
    }
    let session = agents.get_mut(&chat_session_id).ok_or("Session lost")?;

    // `send_to_user` is a Settings → Plugins toggle (default on); the
    // interaction tools are gated by the experimental "Claudette MCP" flag
    // (Settings → Experimental, default OFF). They share one MCP server with the
    // always-on scheduling tools, so it's injected unconditionally (further
    // down, before spawn); each feature's nudge is gated independently.
    let send_to_user_enabled = claudette::agent_mcp::is_builtin_plugin_enabled(&db, "send_to_user");
    let interaction_enabled = claudette::agent_mcp::claudette_mcp_enabled(&db);
    let rich_blocks_enabled = claudette::agent_mcp::rich_blocks_enabled(&db);

    // Compose the system prompt for fresh spawns: bundled global prompt →
    // MCP nudges (scheduling always; `send_to_user` and the interaction tools
    // when their toggles are on) → per-repo instructions. Resume turns reuse
    // the persistent CLI process and never re-pass the prompt.
    //
    // Factory subagents (implement, fix, review, merge-review) do not talk to
    // the human owner directly: omit the ordinary-chat "block on the user"
    // interaction nudge and route any questions/approvals to the factory lead.
    let is_factory_subagent = factory_session
        .active_run
        .as_ref()
        .is_some_and(|r| r.role_kind != claudette::model::RoleKind::Lead)
        || factory_session.reviewer;
    let (nudge, harness_rules) = if is_factory_subagent {
        (
            claudette::agent_mcp::compose_factory_subagent_mcp_nudge_for_harness(
                backend_runtime.harness,
                send_to_user_enabled,
                rich_blocks_enabled,
            ),
            claudette::agent_mcp::factory_subagent_rules(backend_runtime.harness),
        )
    } else {
        (
            claudette::agent_mcp::compose_mcp_nudge_for_harness(
                backend_runtime.harness,
                claudette::agent_mcp::McpNudgeOptions {
                    send_to_user: send_to_user_enabled,
                    interaction: interaction_enabled,
                    rich_blocks: rich_blocks_enabled,
                    documents: claudette::agent_mcp::DocumentsNudge::for_session(
                        &db,
                        &chat_session_id,
                        backend_runtime.harness == AgentBackendRuntimeHarness::ClaudeCode,
                    ),
                },
            ),
            claudette::agent_mcp::harness_mcp_rules_with_blocks(
                backend_runtime.harness,
                interaction_enabled,
                rich_blocks_enabled,
            ),
        )
    };
    let custom_instructions = claudette::global_prompt::compose_system_prompt(
        session.custom_instructions.as_deref(),
        Some(nudge.as_str()),
        harness_rules.as_deref(),
    );
    session.turn_count += 1;
    session.refresh_pending_attention();

    // backend_runtime / resolved_model were resolved up front (before
    // persist). Reuse them here instead of re-resolving. ACP harnesses apply
    // model/effort changes live via `session/set_config_option`, so only Codex
    // folds reasoning effort into the respawn hash.
    if backend_runtime.harness == AgentBackendRuntimeHarness::CodexAppServer
        && let Some(codex_effort) = normalize_codex_reasoning_effort(effort.as_deref())
    {
        backend_runtime
            .hash
            .push_str(&format!("|codex-reasoning-effort:{codex_effort}"));
    }

    // Resolve user-toggled `claude --help` flags from the cached defs.
    // Treat "still discovering" / "discovery failed" as no extra flags so
    // we never block a turn — the Settings panel shows the error state.
    let extra_claude_flags = {
        let guard = state.claude_flag_defs.read().await;
        match &*guard {
            crate::state::ClaudeFlagDiscovery::Ok(defs) => {
                match claudette::claude_flags_store::resolve_for_repo(
                    &db,
                    defs,
                    Some(ws.repository_id.as_str()),
                ) {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!(
                            target: "claudette::chat",
                            repo_id = %ws.repository_id,
                            error = %e,
                            "failed to resolve claude flags"
                        );
                        Vec::new()
                    }
                }
            }
            crate::state::ClaudeFlagDiscovery::Err(msg) => {
                tracing::warn!(target: "claudette::chat", error = %msg, "claude flag discovery failed");
                Vec::new()
            }
            crate::state::ClaudeFlagDiscovery::Loading => Vec::new(),
        }
    };

    let team_agent_tabs_enabled = team_agent_session_tabs_enabled(&db);
    let additional_dirs =
        claudette::session_dirs::list_session_dirs(&db, &chat_session_id).unwrap_or_default();

    // Build agent settings from frontend params.
    let agent_settings = AgentSettings {
        model: resolved_model,
        fast_mode: fast_mode.unwrap_or(false),
        thinking_enabled: thinking_enabled.unwrap_or(false),
        plan_mode: plan_mode.unwrap_or(false),
        effort,
        chrome_enabled: chrome_enabled.unwrap_or(false),
        mcp_config,
        disable_1m_context: disable_1m_context.unwrap_or(false),
        team_agent_session_tabs_enabled: team_agent_tabs_enabled,
        backend_runtime: backend_runtime.clone(),
        hook_bridge: None,
        extra_claude_flags,
        review_session: level == "review",
        additional_dirs,
        claude_artifact_opt_in: claudette::documents::settings::claude_artifact_opt_in(&db),
        session_rules,
    };

    // Tell the frontend toolbar what this turn is actually using so the input
    // bar reflects reality — matters when a turn arrives from a non-GUI surface
    // (CLI, IPC) whose flags don't pass through the toolbar slice setters.
    let _ = app.emit(
        "chat-turn-settings",
        &ChatTurnSettingsPayload {
            workspace_id: &workspace_id,
            chat_session_id: &chat_session_id,
            model: agent_settings.model.as_deref(),
            backend_id: agent_settings.backend_runtime.backend_id.as_deref(),
            fast_mode: agent_settings.fast_mode,
            thinking_enabled: agent_settings.thinking_enabled,
            plan_mode: agent_settings.plan_mode,
            effort: agent_settings.effort.as_deref(),
            chrome_enabled: agent_settings.chrome_enabled,
            disable_1m_context: agent_settings.disable_1m_context,
        },
    );
    super::turn_settings::record(state.inner(), &chat_session_id, &agent_settings);

    // `--permission-mode` and `--allowedTools` are baked into the persistent
    // `claude` process at spawn — subsequent stdin turns cannot change them.
    // If the caller's requested values no longer match what the current
    // process was spawned with, tear it down so the next spawn can apply the
    // new flags. The common case this fixes: user finishes plan mode, clicks
    // "Approve plan", and the next turn arrives with `plan_mode=false`.
    // Without a teardown the process stays in plan mode and every mutating
    // tool is silently auto-denied.
    if should_defer_persistent_restart(session)
        && persistent_session_flags_drifted(
            SessionFlags {
                plan_mode: session.session_plan_mode,
                allowed_tools: &session.session_allowed_tools,
                exited_plan: session.session_exited_plan,
                fast_mode: session.session_fast_mode,
                disable_1m_context: session.session_disable_1m_context,
                backend_hash: &session.session_backend_hash,
                additional_dirs: &session.session_additional_dirs,
            },
            RequestedFlags {
                plan_mode: agent_settings.plan_mode,
                allowed_tools: &allowed_tools,
                fast_mode: agent_settings.fast_mode,
                disable_1m_context: agent_settings.disable_1m_context,
                backend_hash: &agent_settings.backend_runtime.hash,
                additional_dirs: &agent_settings.additional_dirs,
            },
        )
    {
        tracing::info!(
            target: "claudette::chat",
            workspace_id = %workspace_id,
            chat_session_id = %chat_session_id,
            reason = "background_tasks_running",
            "session flags drifted — deferring persistent session restart"
        );
    } else if remote_control_should_defer_drift_teardown_for_turn(&session.claude_remote_control)
        && session.persistent_session.is_some()
        && persistent_session_flags_drifted(
            SessionFlags {
                plan_mode: session.session_plan_mode,
                allowed_tools: &session.session_allowed_tools,
                exited_plan: session.session_exited_plan,
                fast_mode: session.session_fast_mode,
                disable_1m_context: session.session_disable_1m_context,
                backend_hash: &session.session_backend_hash,
                additional_dirs: &session.session_additional_dirs,
            },
            RequestedFlags {
                plan_mode: agent_settings.plan_mode,
                allowed_tools: &allowed_tools,
                fast_mode: agent_settings.fast_mode,
                disable_1m_context: agent_settings.disable_1m_context,
                backend_hash: &agent_settings.backend_runtime.hash,
                additional_dirs: &agent_settings.additional_dirs,
            },
        )
    {
        // Same trade-off as the MCP-dirty branch above: keep the bridge
        // alive across local turns. The flags-drift state remains so the
        // teardown happens after Remote Control is disabled.
        tracing::info!(
            target: "claudette::chat",
            workspace_id = %workspace_id,
            chat_session_id = %chat_session_id,
            reason = "remote_control_active",
            "session flags drifted — deferring persistent session restart"
        );
    } else if session.persistent_session.is_some()
        && persistent_session_flags_drifted(
            SessionFlags {
                plan_mode: session.session_plan_mode,
                allowed_tools: &session.session_allowed_tools,
                exited_plan: session.session_exited_plan,
                fast_mode: session.session_fast_mode,
                disable_1m_context: session.session_disable_1m_context,
                backend_hash: &session.session_backend_hash,
                additional_dirs: &session.session_additional_dirs,
            },
            RequestedFlags {
                plan_mode: agent_settings.plan_mode,
                allowed_tools: &allowed_tools,
                fast_mode: agent_settings.fast_mode,
                disable_1m_context: agent_settings.disable_1m_context,
                backend_hash: &agent_settings.backend_runtime.hash,
                additional_dirs: &agent_settings.additional_dirs,
            },
        )
    {
        tracing::info!(
            target: "claudette::chat",
            workspace_id = %workspace_id,
            chat_session_id = %chat_session_id,
            plan_mode_drifted = session.session_plan_mode != agent_settings.plan_mode,
            allowed_tools_changed = session.session_allowed_tools != allowed_tools,
            exited_plan = session.session_exited_plan,
            fast_mode_drifted = session.session_fast_mode != agent_settings.fast_mode,
            disable_1m_context_drifted = session.session_disable_1m_context != agent_settings.disable_1m_context,
            backend_hash_changed = session.session_backend_hash != agent_settings.backend_runtime.hash,
            additional_dirs_changed = session.session_additional_dirs != agent_settings.additional_dirs,
            "session flags drifted — tearing down persistent session"
        );
        // Resolve any pending permission requests against the doomed process
        // before we kill it, so the next turn doesn't carry stale tool_use_ids.
        let to_deny_drift = drain_pending_permissions(session);
        let stale_pid = session.persistent_session.as_ref().map(|ps| ps.pid());
        let of_bot = stale_pid.and_then(|_| {
            background_stop::take_from_editing_bot(&state.db_path, &chat_session_id, session)
        });
        session.persistent_session = None;
        session.claude_remote_control = remote_control_reconnecting_status(
            &session.claude_remote_control,
            restore_remote_control_after_respawn,
        );
        session.claude_remote_control_monitor_pid = None;
        session.mcp_bridge = None;
        // Clear active_pid alongside persistent_session. A concurrent turn
        // streaming this process at drift time would leave active_pid set;
        // without this clear, a failed respawn + next turn would SIGKILL a
        // potentially recycled PID via the stale-process teardown branch.
        session.active_pid = None;
        // The spawn-completion sites below also clear this alongside
        // `session_plan_mode`; resetting here too documents that drift-driven
        // teardown ends the plan observation at the teardown point, not the
        // respawn point.
        session.session_exited_plan = false;
        if stale_pid.is_some() || to_deny_drift.is_some() {
            drop(agents);
            if let Some(drained) = to_deny_drift {
                deny_drained_permissions(
                    state.inner(),
                    &chat_session_id,
                    drained,
                    "Session restarted with new flags.",
                )
                .await;
            }
            if let Some(pid) = stale_pid {
                background_stop::end_replaced(&app, &chat_session_id, of_bot, pid).await;
            }
            agents = state.agents.write().await;
        }
    }
    let session = agents.get_mut(&chat_session_id).ok_or("Session lost")?;

    // Expand @-file mentions into inline file content for the agent prompt.
    let expanded_user_content = claudette::file_expand::expand_file_mentions(
        std::path::Path::new(&worktree_path),
        &content,
        mentioned_files.as_deref().unwrap_or(&[]),
    )
    .await;
    // Name who sent it, when the user asked for that (#1127).
    let expanded_user_content =
        claudette::attribution::with_agent_context(&db, &user_msg.id, expanded_user_content);

    // Cross-harness migration: if `prepare_cross_harness_migration` queued
    // a prelude on this session, prepend the prior-conversation transcript
    // to the user's content before it reaches the harness. The persisted
    // `chat_messages` row stays as the bare user input (set up further
    // above via `prepare_user_send`), so the UI doesn't show the prelude
    // text — only the agent does. The prelude is consumed once per
    // migration: after this turn the new harness has the full prior
    // context in its native turn-1 input and subsequent turns flow
    // through unchanged.
    // Detect `/compact` against a native-compaction harness from the
    // raw `content` (the slash command the user typed) — **before** the
    // cross-harness migration prelude is merged below. A queued prelude
    // would make `prompt` look like `"{prelude…}\n/compact"`, defeating
    // the literal-string check in `is_native_compact_intent` and routing
    // the compact intent as a regular user turn (reintroducing the
    // original agent-narrates-/compact bug).
    let is_native_compact = is_native_compact_intent(backend_runtime.harness, &content);

    let prompt = if is_native_compact {
        // Don't consume a pending cross-harness migration prelude for a
        // compaction action — there's no model-visible prompt for
        // `start_compact()` to attach the prelude to. Leave the prelude
        // queued so the next *real* user turn picks it up. Compaction
        // operates on the existing thread state, which already contains
        // the prelude's intent.
        expanded_user_content
    } else {
        match session.pending_history_prelude.take() {
            Some(prelude) => claudette::agent::history_seeder::merge_prelude_with_user_message(
                &prelude,
                &expanded_user_content,
            ),
            None => expanded_user_content,
        }
    };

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
    let mut ws_env = WorkspaceEnv::from_workspace(ws, repo_path, default_branch);
    ws_env.session_vars = crate::commands::factory::orchestrator::session_env_vars(
        &factory_session,
        &chat_session_id,
    );

    // Resolve the env-provider layer (direnv / mise / dotenv / nix-devshell)
    // once per turn. The mtime-keyed cache makes this essentially free on
    // turns where nothing changed; on the first turn or after the user
    // edits `.envrc` / `mise.toml` / etc., it re-runs the affected plugin.
    let ws_info_for_env = claudette::plugin_runtime::host_api::WorkspaceInfo {
        id: ws.id.clone(),
        name: ws.name.clone(),
        branch: ws.branch_name.clone(),
        worktree_path: worktree_path.clone(),
        repo_path: repo_path.to_string(),
        repo_id: repo.as_ref().map(|r| r.id.clone()),
        code_trust: Some(claudette::code_trust::for_workspace_at(
            &state.db_path,
            &ws.id,
        )),
    };
    let disabled_env_providers = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        let repo_id = repo.as_ref().map(|r| r.id.as_str()).unwrap_or("");
        crate::commands::env::load_disabled_providers(&db, repo_id)
    };
    let resolved_env = {
        // Snapshot — see `plugins_snapshot` doc; agent spawn must not
        // block the Plugins settings UI while env resolves.
        let registry = state.plugins_snapshot().await;
        let (progress, output) =
            crate::commands::env::make_env_sinks(app.clone(), ws_info_for_env.id.clone());
        let mut resolved = claudette::env_provider::resolve_with_registry_streaming(
            &registry,
            &state.env_cache,
            std::path::Path::new(&worktree_path),
            &ws_info_for_env,
            &disabled_env_providers,
            Some(&progress),
            Some(output),
        )
        .await;
        if factory_session.project_review.is_some() {
            resolved.keep_users_gh_target();
        }
        // Layer the workspace's declared input values over the env-provider
        // stack — the agent CLI subprocess sees them as plain env vars,
        // and the drift check below treats them like any other source.
        if let Ok(db) = Database::open(&state.db_path) {
            crate::commands::env::merge_workspace_input_env(&db, &ws.id, &mut resolved);
        }
        resolved
    };
    crate::commands::env::register_resolved_with_watcher(
        &state,
        std::path::Path::new(&worktree_path),
        &resolved_env.sources,
    )
    .await;

    // Env-provider drift teardown: the env baked into the current
    // persistent session is fixed at spawn time; Claude's subprocess
    // won't see `.envrc` / `mise.toml` / `direnv allow` changes until
    // it's respawned. Compare the freshly-resolved vars against the
    // snapshot stored at spawn and teardown on any divergence. The
    // mtime-keyed cache makes this re-resolve nearly free on quiet
    // turns, so the check costs nothing in the common case.
    let env_change = env_restart::on_env_change(env_restart::RunningAgent {
        has_process: session.persistent_session.is_some(),
        env_drifted: env_provider_drifted(session, &resolved_env),
        gate_moved: claudette::code_trust::gate_moved(
            &session.session_resolved_env,
            &resolved_env.vars,
        ),
        background_tasks: should_defer_persistent_restart(session),
        remote_control_live: remote_control_should_defer_drift_teardown_for_turn(
            &session.claude_remote_control,
        ),
    });
    if env_change == EnvChange::WaitForBackgroundTasks {
        tracing::info!(
            target: "claudette::chat",
            workspace_id = %workspace_id,
            "env-provider output changed but background tasks are running — deferring persistent session restart"
        );
    } else if env_change == EnvChange::WaitForRemoteControl {
        // Env-provider output can drift spuriously between turns when the
        // workspace files Claude touched bumped a watched mtime (e.g. a
        // direnv .envrc rerun returns the same vars in a different
        // HashMap iteration order, or an idempotent mise plugin re-emits
        // identical exports). Deferring keeps the bridge identity stable
        // across alternating local/remote turns; real env changes apply
        // on the next disable→enable cycle.
        tracing::info!(
            target: "claudette::chat",
            workspace_id = %workspace_id,
            "env-provider output changed but Claude Remote Control is active — deferring persistent session restart"
        );
    } else if env_change == EnvChange::Restart {
        tracing::info!(
            target: "claudette::chat",
            workspace_id = %workspace_id,
            vars_before = session.session_resolved_env.len(),
            vars_after = resolved_env.vars.len(),
            "env-provider output changed — tearing down persistent session",
        );
        let to_deny_env = drain_pending_permissions(session);
        let stale_pid = session.persistent_session.as_ref().map(|ps| ps.pid());
        let of_bot = stale_pid.and_then(|_| {
            background_stop::take_from_editing_bot(&state.db_path, &chat_session_id, session)
        });
        session.persistent_session = None;
        session.claude_remote_control = remote_control_reconnecting_status(
            &session.claude_remote_control,
            restore_remote_control_after_respawn,
        );
        session.claude_remote_control_monitor_pid = None;
        session.mcp_bridge = None;
        session.active_pid = None;
        session.session_exited_plan = false;
        // Env vars changed → re-arm the trust-warning dedupe so a fresh
        // failure (e.g. user ran `mise trust` but `.envrc` is still
        // blocked) reposts exactly once for the new error set.
        session.posted_env_trust_warning = false;
        if stale_pid.is_some() || to_deny_env.is_some() {
            drop(agents);
            if let Some(drained) = to_deny_env {
                deny_drained_permissions(
                    state.inner(),
                    &chat_session_id,
                    drained,
                    "Session restarted because workspace env changed.",
                )
                .await;
            }
            if let Some(pid) = stale_pid {
                background_stop::end_replaced(&app, &chat_session_id, of_bot, pid).await;
            }
            agents = state.agents.write().await;
        }
    }
    let session = agents.get_mut(&chat_session_id).ok_or("Session lost")?;

    // If any env-provider reported a trust/priming error (`mise trust`,
    // `direnv allow`, …) surface it inline as a System message. Without
    // this the agent spawns with a degraded env and the user sees no
    // explanation for the resulting silent failure (#478). Dedupe against
    // both memory and persisted history so spawn/auth failures that clear
    // `state.agents` cannot repost the same warning on every retry in the
    // same chat session.
    if let Some(body) = resolved_env.format_trust_message() {
        let already_posted = session.posted_env_trust_warning
            || match db.list_chat_messages_for_session(&chat_session_id) {
                Ok(messages) => has_env_trust_warning(&messages),
                Err(err) => {
                    tracing::warn!(
                        target: "claudette::chat",
                        error = %err,
                        "failed to check env-trust warning history"
                    );
                    false
                }
            };
        if already_posted {
            session.posted_env_trust_warning = true;
        } else {
            let warning = ChatMessage {
                id: uuid::Uuid::new_v4().to_string(),
                workspace_id: workspace_id.clone(),
                chat_session_id: chat_session_id.clone(),
                role: ChatRole::System,
                content: body,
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
            if let Err(err) = db.insert_chat_message(&warning) {
                // Logging-only: a missing warning shouldn't block the turn.
                tracing::warn!(target: "claudette::chat", error = %err, "failed to post env-trust warning");
            } else {
                session.posted_env_trust_warning = true;
                // Emit so the open chat panel can render the warning
                // immediately without waiting for the failing turn to
                // finalize and trigger a history reload.
                let _ = app.emit("chat-system-message", &warning);
            }
        }
    }

    // Use persistent session to keep MCP servers alive across turns.
    // First turn or after restart: start a PersistentSession.
    // Subsequent turns in same session: reuse the existing process via stdin.
    let existing_persistent = session.persistent_session.clone();
    let existing_persistent_pid = existing_persistent.as_ref().map(|ps| ps.pid());
    let saved_session_id = session.session_id.clone();
    let saved_turn_count = session.turn_count;

    // Helper: start a persistent session, using --resume for restored sessions.
    // The closure intentionally returns the *raw* error (sentinels included)
    // so each call site can choose between retry-with-fresh-session and
    // surface-the-structured-error before any event emission happens.
    let ws_env_for_persistent = ws_env.clone();
    let agent_identity = state.child_auth.identity_for(&chat_session_id);
    let resolved_env_for_persistent = resolved_env.clone();
    let codex_permission_level_for_persistent = codex_permission_level;
    // Pre-cloned for the Codex rate-limit subscriber task spawned
    // inside the persistent-session closure. The closure may be
    // invoked more than once (initial try + resume fallback), so we
    // can't move `app` into it directly — clone here, re-clone per
    // invocation, then re-clone again for the spawned task.
    let app_for_persistent = app.clone();
    let start_persistent = move |worktree: String,
                                 sid: String,
                                 is_resume: bool,
                                 tools: Vec<String>,
                                 instructions: Option<String>,
                                 settings: AgentSettings| {
        let env = ws_env_for_persistent.clone();
        let identity = agent_identity.clone();
        let resolved = resolved_env_for_persistent.clone();
        let app_handle_for_this_call = app_for_persistent.clone();
        let review_post_url = review_post_url.clone();
        async move {
            // Note: do NOT route the error through `crate::missing_cli::handle_err`
            // here. The caller's resume-fallback arm needs to inspect the raw
            // `MISSING_CLI` / `MISSING_CWD` sentinel via
            // `claudette::missing_cli::is_sentinel` to decide whether retrying
            // with a fresh session is worthwhile, and `handle_err` rewrites
            // the sentinel into a friendly message — making the structural
            // signal unrecoverable. The terminal-failure arms below call
            // `handle_err` themselves, which keeps event emission attributed
            // to the actual decision-to-fail rather than to the speculative
            // first attempt of a resume.
            match settings.backend_runtime.harness {
                AgentBackendRuntimeHarness::ClaudeCode => {
                    let started = ClaudeCodeHarness::start_persistent(PersistentSessionStart {
                        working_dir: std::path::Path::new(&worktree),
                        session_id: &sid,
                        is_resume,
                        allowed_tools: &tools,
                        custom_instructions: instructions.as_deref(),
                        settings: &settings,
                        workspace_env: Some(&env),
                        resolved_env: Some(&resolved),
                        agent_identity: Some(&identity),
                    })
                    .await?;
                    Ok::<Arc<AgentSession>, String>(Arc::new(AgentSession::from_claude_code(
                        started,
                    )))
                }
                AgentBackendRuntimeHarness::CodexAppServer => {
                    let started = CodexAppServerSession::start_with_options(
                        std::path::Path::new(&worktree),
                        env!("CARGO_PKG_VERSION"),
                        CodexAppServerOptions {
                            model: settings.model.clone(),
                            permission_level: codex_permission_level_for_persistent,
                            review_post_url,
                            plan_mode: settings.plan_mode,
                            fast_mode: settings.fast_mode,
                            reasoning_effort: settings.effort.clone(),
                            resume_thread_id: is_resume.then(|| sid.clone()),
                            custom_instructions: settings
                                .instructions(instructions.as_deref(), false),
                            additional_dirs: settings.additional_dirs.clone(),
                            mcp_config: settings.mcp_config.clone(),
                            workspace_env: Some(env.clone()),
                            resolved_env: Some(resolved.clone()),
                            agent_identity: Some(identity.clone()),
                            probe_mode: false,
                        },
                    )
                    .await?;
                    // Drain Codex's `account/rateLimits/updated` pushes
                    // (and the one-shot seed we fire below) into
                    // `AppState.codex_rate_limits` so the composer
                    // usage meter shows live quota data instead of
                    // local-aggregate token totals. The task ends
                    // when the session is dropped — the broadcast
                    // sender goes away and `recv()` returns Closed.
                    //
                    // `seed_rate_limits` is fired AFTER subscribing
                    // so the seed value is captured by this
                    // receiver. `start_with_options` no longer seeds
                    // implicitly (the value would be dropped before
                    // any subscriber existed).
                    let mut rate_limits_rx = started.subscribe_rate_limits();
                    started.seed_rate_limits().await;
                    let app_handle = app_handle_for_this_call.clone();
                    tokio::spawn(async move {
                        loop {
                            match rate_limits_rx.recv().await {
                                Ok(snapshot) => {
                                    if let Some(state) = app_handle.try_state::<AppState>() {
                                        *state.codex_rate_limits.write().await =
                                            Some(snapshot.clone());
                                        // Mirror to SQLite so the next app launch
                                        // can render the meter instantly on Codex
                                        // model selection, without waiting for a
                                        // chat turn. Best-effort: log and continue.
                                        let db_path = state.db_path.clone();
                                        tokio::task::spawn_blocking(move || {
                                            if let Err(err) = claudette::db::Database::open(
                                                &db_path,
                                            )
                                            .and_then(|db| db.save_codex_rate_limits(&snapshot))
                                            {
                                                tracing::warn!(
                                                    target: "claudette::usage",
                                                    error = %err,
                                                    "failed to persist Codex rate-limits snapshot",
                                                );
                                            }
                                        });
                                    }
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                    // Skipped some intermediate snapshots — fine,
                                    // we only care about the latest value.
                                    continue;
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                    break;
                                }
                            }
                        }
                    });
                    Ok::<Arc<AgentSession>, String>(Arc::new(AgentSession::from_codex_app_server(
                        started,
                    )))
                }
                AgentBackendRuntimeHarness::AntigravityAcp => {
                    let permission_level = match codex_permission_level_for_persistent {
                        CodexPermissionLevel::Readonly | CodexPermissionLevel::Review => {
                            AntigravityPermissionLevel::Readonly
                        }
                        CodexPermissionLevel::Standard => AntigravityPermissionLevel::Standard,
                        CodexPermissionLevel::Full => AntigravityPermissionLevel::Full,
                    };
                    let started = AntigravityAcpSession::start_with_options(
                        std::path::Path::new(&worktree),
                        env!("CARGO_PKG_VERSION"),
                        AntigravityAcpOptions {
                            model: settings.model.clone(),
                            permission_level,
                            review_session: claudette::agent::review_gate::is_review_session(
                                codex_permission_level_for_persistent,
                            ),
                            plan_mode: settings.plan_mode,
                            reasoning_effort: settings.effort.clone(),
                            resume_session_id: is_resume.then(|| sid.clone()),
                            custom_instructions: instructions.clone(),
                            additional_dirs: settings.additional_dirs.clone(),
                            mcp_config: settings.mcp_config.clone(),
                            workspace_env: Some(env.clone()),
                            resolved_env: Some(resolved.clone()),
                            agent_identity: Some(identity.clone()),
                            probe_mode: false,
                        },
                    )
                    .await?;
                    Ok::<Arc<AgentSession>, String>(Arc::new(AgentSession::from_antigravity_acp(
                        started,
                    )))
                }
                AgentBackendRuntimeHarness::Acp => {
                    let permission_level = match codex_permission_level_for_persistent {
                        CodexPermissionLevel::Readonly | CodexPermissionLevel::Review => {
                            AcpPermissionLevel::Readonly
                        }
                        CodexPermissionLevel::Standard => AcpPermissionLevel::Standard,
                        CodexPermissionLevel::Full => AcpPermissionLevel::Full,
                    };
                    let program = settings
                        .backend_runtime
                        .acp_command
                        .as_deref()
                        .map(std::path::PathBuf::from);
                    let started = AcpSession::start_with_options(
                        std::path::Path::new(&worktree),
                        env!("CARGO_PKG_VERSION"),
                        AcpSessionOptions {
                            program,
                            args: settings.backend_runtime.acp_args.clone(),
                            dialect: settings.backend_runtime.acp_dialect,
                            agent_label: settings.backend_runtime.acp_label.clone(),
                            harness_name: Some("acp".to_string()),
                            model: settings.model.clone(),
                            permission_level,
                            review_session: claudette::agent::review_gate::is_review_session(
                                codex_permission_level_for_persistent,
                            ),
                            plan_mode: settings.plan_mode,
                            reasoning_effort: settings.effort.clone(),
                            resume_session_id: is_resume.then(|| sid.clone()),
                            custom_instructions: instructions.clone(),
                            additional_dirs: settings.additional_dirs.clone(),
                            mcp_config: settings.mcp_config.clone(),
                            workspace_env: Some(env.clone()),
                            resolved_env: Some(resolved.clone()),
                            agent_identity: Some(identity.clone()),
                            probe_mode: false,
                        },
                    )
                    .await?;
                    Ok::<Arc<AgentSession>, String>(Arc::new(AgentSession::from_acp(started)))
                }
            }
        }
    };

    let mut child_events = None;
    let turn_handle = if let Some(ref ps) = existing_persistent {
        if matches!(
            ps.kind(),
            claudette::agent::AgentHarnessKind::AntigravityAcp
                | claudette::agent::AgentHarnessKind::Acp
        ) {
            let acp_perm = match codex_permission_level {
                // A review session is read-only for ACP modes, like the spawn mapping.
                CodexPermissionLevel::Readonly | CodexPermissionLevel::Review => {
                    AcpPermissionLevel::Readonly
                }
                CodexPermissionLevel::Standard => AcpPermissionLevel::Standard,
                CodexPermissionLevel::Full => AcpPermissionLevel::Full,
            };
            ps.update_acp_session_config(
                agent_settings.model.as_deref(),
                agent_settings.effort.as_deref(),
                acp_perm,
                agent_settings.plan_mode,
            )
            .await?;
        }
        // Reuse existing persistent process — send turn via stdin. Mark the
        // process busy before writing so the Remote Control monitor does not
        // mistake the CLI's `--replay-user-messages` echo of this local prompt
        // for a remote-origin turn.
        let reuse_pid = ps.pid();
        let local_user_message_uuid = uuid::Uuid::new_v4().to_string();
        session.active_pid = Some(reuse_pid);
        session.remember_local_user_message_uuid(local_user_message_uuid.clone());
        ps.set_cyber_access_program(agent_settings.backend_runtime.cyber_access_program.clone());
        let turn_result = if is_native_compact {
            ps.start_compact().await
        } else {
            ps.send_turn_with_uuid(&prompt, &image_attachments, &local_user_message_uuid)
                .await
        };
        match turn_result {
            Ok(handle) => handle,
            Err(e) => {
                // Persistent session died — drop lock before async spawn to
                // avoid blocking other workspaces during process startup.
                tracing::warn!(
                    target: "claudette::chat",
                    workspace_id = %workspace_id,
                    chat_session_id = %chat_session_id,
                    pid = reuse_pid,
                    error = %e,
                    "persistent session failed — respawning"
                );
                // The agent may still live, or leave commands behind.
                let of_bot = background_stop::take_from_editing_bot(
                    &state.db_path,
                    &chat_session_id,
                    session,
                );
                if session.active_pid == Some(reuse_pid) {
                    session.active_pid = None;
                }
                session.persistent_session = None;
                session.claude_remote_control = remote_control_reconnecting_status(
                    &session.claude_remote_control,
                    restore_remote_control_after_respawn,
                );
                session.claude_remote_control_monitor_pid = None;
                session.mcp_bridge = None;
                // The dead process's background tasks can never report back.
                session.forget_background_tasks();
                drop(agents);
                if of_bot.is_some() {
                    background_stop::end_replaced(&app, &chat_session_id, of_bot, reuse_pid).await;
                }

                let mut respawn_settings = agent_settings.clone();
                let (bridge, generation) = match respawn_settings.backend_runtime.harness {
                    // Injected unconditionally for the same reason as the
                    // spawn path above — scheduling tools ride this server.
                    AgentBackendRuntimeHarness::ClaudeCode
                    | AgentBackendRuntimeHarness::CodexAppServer
                    | AgentBackendRuntimeHarness::AntigravityAcp
                    | AgentBackendRuntimeHarness::Acp => {
                        let (b, mcp_with_claudette, generation) = start_bridge_and_inject_mcp(
                            &app,
                            &state.db_path,
                            &workspace_id,
                            &chat_session_id,
                            agent_settings.backend_runtime.harness,
                            agent_settings.mcp_config.clone(),
                            interaction_enabled,
                        )
                        .await?;
                        respawn_settings.mcp_config = mcp_with_claudette;
                        (Some(b), generation)
                    }
                };
                if let Some(bridge) = bridge.as_ref()
                    && matches!(
                        respawn_settings.backend_runtime.harness,
                        AgentBackendRuntimeHarness::ClaudeCode
                    )
                {
                    respawn_settings.hook_bridge = Some(build_agent_hook_bridge(bridge)?);
                }

                let is_resume = should_resume_persistent_session(
                    &saved_session_id,
                    saved_turn_count,
                    has_persisted_claude_session,
                );
                // When `is_resume` is false we MUST NOT reuse `saved_session_id` —
                // see the doc comment on `resolve_spawn_session_id`. The
                // non-respawn branch below uses the same helper; keep them in
                // lockstep so a subtle inconsistency between paths can't
                // silently overwrite an existing JSONL again.
                let spawn_sid = resolve_spawn_session_id(&saved_session_id, is_resume);
                if !is_resume {
                    // Mirror non-respawn line ~2030: persist the fresh sid in
                    // memory before the spawn so the post-spawn save_chat_session_state
                    // writes the right value back to the DB.
                    let mut agents = state.agents.write().await;
                    if let Some(session) = agents.get_mut(&chat_session_id) {
                        session.session_id = spawn_sid.clone();
                    }
                    drop(agents);
                }
                let (ps, final_sid) = match start_persistent(
                    worktree_path.clone(),
                    spawn_sid.clone(),
                    is_resume,
                    allowed_tools.clone(),
                    custom_instructions.clone(),
                    respawn_settings.clone(),
                )
                .await
                {
                    Ok(ps) => (ps, spawn_sid.clone()),
                    // Mirrors the sibling sentinel guard further below in this
                    // command — when the resume failure is structural (CLI
                    // missing or worktree deleted), retrying with a fresh
                    // session would fail identically and double-emit the
                    // missing-dependency / missing-worktree event. Short-
                    // circuit and surface the structured error directly.
                    Err(e2) if is_resume && claudette::missing_cli::is_sentinel(&e2) => {
                        return Err(fail_after_clearing_session_state(
                            &app,
                            &state,
                            &state.db_path,
                            &chat_session_id,
                            e2,
                        )
                        .await);
                    }
                    Err(e2) if is_resume => {
                        tracing::warn!(
                            target: "claudette::chat",
                            workspace_id = %workspace_id,
                            chat_session_id = %chat_session_id,
                            error = %e2,
                            "--resume respawn failed — starting fresh"
                        );
                        let fresh = uuid::Uuid::new_v4().to_string();
                        let ps = start_persistent(
                            worktree_path.clone(),
                            fresh.clone(),
                            false,
                            allowed_tools.clone(),
                            custom_instructions.clone(),
                            respawn_settings.clone(),
                        )
                        .await
                        .map_err(|e| crate::missing_cli::handle_err(&app, &e).unwrap_or(e))?;
                        (ps, fresh)
                    }
                    Err(e2) => {
                        // Symmetric with the structural-failure arm above —
                        // see `fail_after_clearing_session_state`. The
                        // shared helper exists specifically to keep this
                        // and that arm in lockstep; previously diverging
                        // resets here re-opened a window where the next
                        // turn saw `has_persisted=false` but a non-empty
                        // `saved_session_id`, causing
                        // `claude --session-id <stale-sid>` to launch a
                        // fresh session pinned to a dead transcript id.
                        return Err(fail_after_clearing_session_state(
                            &app,
                            &state,
                            &state.db_path,
                            &chat_session_id,
                            e2,
                        )
                        .await);
                    }
                };
                let local_user_message_uuid = uuid::Uuid::new_v4().to_string();
                {
                    let mut agents = state.agents.write().await;
                    let session = agents.get_mut(&chat_session_id).ok_or("Session lost")?;
                    session.remember_local_user_message_uuid(local_user_message_uuid.clone());
                }
                child_events = Some((ps.subscribe(), ps.child_control_replay(), generation));
                ps.set_cyber_access_program(
                    agent_settings.backend_runtime.cyber_access_program.clone(),
                );
                let handle = if is_native_compact {
                    ps.start_compact().await?
                } else {
                    ps.send_turn_with_uuid(&prompt, &image_attachments, &local_user_message_uuid)
                        .await?
                };

                agents = state.agents.write().await;
                let session = agents.get_mut(&chat_session_id).ok_or("Session lost")?;
                session.persistent_session = Some(ps);
                session.mcp_bridge = bridge;
                session.session_id = final_sid;
                session.session_plan_mode = agent_settings.plan_mode;
                session.session_allowed_tools = allowed_tools.clone();
                session.session_fast_mode = agent_settings.fast_mode;
                session.session_disable_1m_context = agent_settings.disable_1m_context;
                session.session_backend_hash = agent_settings.backend_runtime.hash.clone();
                session.session_additional_dirs = agent_settings.additional_dirs.clone();
                // Fresh process — any prior ExitPlanMode observation belongs
                // to the dead session. Keep this in lockstep with the
                // spawn-time flags above so the latch can't leak across
                // respawns (including paths that skip the drift branch).
                session.session_exited_plan = false;
                session.session_resolved_env = resolved_env.vars.clone();
                session.session_resolved_env_signature = resolved_env.source_signature();
                handle
            }
        }
    } else {
        // No persistent session — start one. Use --resume if we have a saved
        // session from the DB (app restart), fresh ID if brand new.
        let is_resume = should_resume_persistent_session(
            &saved_session_id,
            saved_turn_count,
            has_persisted_claude_session,
        );
        // Lockstep with the respawn branch above (~line 1955) so both spawn
        // paths agree on "fresh sid for fresh sessions, never reuse a saved
        // sid without `--resume`". `resolve_spawn_session_id`'s doc comment
        // has the consequence-of-mismatch.
        let sid = resolve_spawn_session_id(&saved_session_id, is_resume);
        if !is_resume {
            session.session_id = sid.clone();
        }
        // Drop lock before async process spawn.
        drop(agents);

        // Start the agent-MCP bridge and merge the synthetic `claudette`
        // server entry into the spawn-time `--mcp-config` JSON
        // unconditionally for Claude / Codex — the server carries the
        // always-on scheduling tools (ScheduleWakeup / Cron*) alongside
        // the toggleable `send_to_user` tool, so injection cannot be
        // gated on the Agent Attachments plugin without taking
        // scheduling offline. The toggle now gates only that tool's
        // call-time policy + prompt nudge, not the whole server. The
        // bridge is stored on the session below so it lives exactly as
        // long as the persistent CLI process.
        let mut spawn_settings = agent_settings.clone();
        let (bridge, generation) = match spawn_settings.backend_runtime.harness {
            // The Claudette MCP server carries always-on scheduling tools
            // (ScheduleWakeup / Cron*) alongside the toggleable send_to_user
            // tool, so it is injected unconditionally — the send_to_user
            // plugin toggle gates that tool's prompt nudge (above), not the
            // whole server. Codex consumes the same MCP server as Claude.
            AgentBackendRuntimeHarness::ClaudeCode
            | AgentBackendRuntimeHarness::CodexAppServer
            | AgentBackendRuntimeHarness::AntigravityAcp
            | AgentBackendRuntimeHarness::Acp => {
                let (b, mcp_with_claudette, generation) = start_bridge_and_inject_mcp(
                    &app,
                    &state.db_path,
                    &workspace_id,
                    &chat_session_id,
                    agent_settings.backend_runtime.harness,
                    agent_settings.mcp_config.clone(),
                    interaction_enabled,
                )
                .await?;
                spawn_settings.mcp_config = mcp_with_claudette;
                (Some(b), generation)
            }
        };
        if let Some(bridge) = bridge.as_ref()
            && matches!(
                spawn_settings.backend_runtime.harness,
                AgentBackendRuntimeHarness::ClaudeCode
            )
        {
            spawn_settings.hook_bridge = Some(build_agent_hook_bridge(bridge)?);
        }

        let (ps, final_sid) = match start_persistent(
            worktree_path.clone(),
            sid.clone(),
            is_resume,
            allowed_tools.clone(),
            custom_instructions.clone(),
            spawn_settings.clone(),
        )
        .await
        {
            Ok(ps) => (ps, sid),
            // Resume failed and the failure is a *structural* problem
            // (binary or worktree gone) — retrying with a fresh session
            // will fail identically. Skip the retry and surface the
            // structured error directly so the UI shows the right banner /
            // dialog instead of double-emitting events.
            Err(e) if is_resume && claudette::missing_cli::is_sentinel(&e) => {
                return Err(fail_after_clearing_session_state(
                    &app,
                    &state,
                    &state.db_path,
                    &chat_session_id,
                    e,
                )
                .await);
            }
            Err(e) if is_resume => {
                // Resume failed (stale/corrupt session) — start fresh instead.
                tracing::warn!(
                    target: "claudette::chat",
                    workspace_id = %workspace_id,
                    chat_session_id = %chat_session_id,
                    error = %e,
                    "--resume failed — starting fresh session"
                );
                let fresh_sid = uuid::Uuid::new_v4().to_string();
                let ps = start_persistent(
                    worktree_path.clone(),
                    fresh_sid.clone(),
                    false,
                    allowed_tools.clone(),
                    custom_instructions.clone(),
                    spawn_settings.clone(),
                )
                .await
                .map_err(|e| crate::missing_cli::handle_err(&app, &e).unwrap_or(e))?;
                (ps, fresh_sid)
            }
            Err(e) => {
                // Spawn failed entirely — clear the per-session Claude state
                // so the next attempt doesn't try --resume with a dead
                // session ID. Must be per-session (not workspace-scoped)
                // because other tabs in this workspace may still be live.
                return Err(fail_after_clearing_session_state(
                    &app,
                    &state,
                    &state.db_path,
                    &chat_session_id,
                    e,
                )
                .await);
            }
        };
        let local_user_message_uuid = uuid::Uuid::new_v4().to_string();
        {
            let mut agents = state.agents.write().await;
            let session = agents.get_mut(&chat_session_id).ok_or("Session lost")?;
            session.remember_local_user_message_uuid(local_user_message_uuid.clone());
        }
        child_events = Some((ps.subscribe(), ps.child_control_replay(), generation));
        ps.set_cyber_access_program(agent_settings.backend_runtime.cyber_access_program.clone());
        let handle = if is_native_compact {
            ps.start_compact().await?
        } else {
            ps.send_turn_with_uuid(&prompt, &image_attachments, &local_user_message_uuid)
                .await?
        };

        agents = state.agents.write().await;
        let session = agents.get_mut(&chat_session_id).ok_or("Session lost")?;
        session.persistent_session = Some(ps);
        session.mcp_bridge = bridge;
        session.session_id = final_sid.clone();
        session.session_plan_mode = agent_settings.plan_mode;
        session.session_allowed_tools = allowed_tools.clone();
        session.session_fast_mode = agent_settings.fast_mode;
        session.session_disable_1m_context = agent_settings.disable_1m_context;
        session.session_backend_hash = agent_settings.backend_runtime.hash.clone();
        session.session_additional_dirs = agent_settings.additional_dirs.clone();
        // See the sibling reset above — fresh process, fresh latch.
        session.session_exited_plan = false;
        session.session_resolved_env = resolved_env.vars.clone();
        session.session_resolved_env_signature = resolved_env.source_signature();
        let _ = db.save_chat_session_state(&chat_session_id, &final_sid, session.turn_count);
        handle
    };

    let spawned_pid = turn_handle.pid;
    // The persistent CC was respawned this turn whenever the captured pid
    // differs from the pre-turn snapshot — covers fresh spawns (no prior
    // session), drift-driven teardowns, and reuse-failure respawns. A pure
    // reuse keeps the same pid and must NOT trigger a bridge re-enable.
    let persistent_session_was_respawned = existing_persistent_pid != Some(spawned_pid);
    let ps_for_remote_control_reenable;
    let should_reenable_remote_control;
    {
        let session = agents.get_mut(&chat_session_id).ok_or("Session lost")?;
        session.active_pid = Some(spawned_pid);
        ps_for_remote_control_reenable = session.persistent_session.clone();
        // Record turns the CLI starts on its own between sends (answers to
        // finished background tasks). Idempotent per process.
        if let Some(ps) = ps_for_remote_control_reenable.as_ref() {
            detached_turns::watch(
                &app,
                state.db_path.clone(),
                workspace_id.clone(),
                chat_session_id.clone(),
                ps,
            );
        }
        should_reenable_remote_control = should_reenable_remote_control_after_turn_result(
            restore_remote_control_after_respawn,
            &session.claude_remote_control,
            ps_for_remote_control_reenable.as_ref().map(|ps| ps.pid()),
            spawned_pid,
            persistent_session_was_respawned,
        );
        let _ =
            db.save_chat_session_state(&chat_session_id, &session.session_id, session.turn_count);
        let _ = db.insert_agent_session(&session.session_id, &workspace_id, &ws.repository_id);
        let _ = db.reopen_agent_session(&session.session_id);
        let _ = db.update_agent_session_turn(&session.session_id, session.turn_count);
        // The canonical "turn is now running" moment — every dispatch path
        // (fresh spawn, persistent reuse, drift-respawn) converges here.
        // Tell the frontend so the sidebar status icon flips to the running
        // spinner immediately, even for CLI- and IPC-dispatched turns that
        // bypass ChatPanel's optimistic Running setter. The matching Idle/
        // Stopped transition is already handled by useAgentStream's
        // ProcessExited path on the frontend.
        let _ = app.emit(
            "chat-turn-started",
            &ChatTurnStartedPayload {
                workspace_id: &workspace_id,
                chat_session_id: &chat_session_id,
            },
        );
        if db
            .get_app_setting("first_session_at")
            .ok()
            .flatten()
            .is_none()
        {
            let _ = db.set_app_setting("first_session_at", &chrono::Utc::now().to_rfc3339());
        }
    }
    drop(agents);
    let exited = ps_for_remote_control_reenable
        .as_ref()
        .map(|ps| ps.subscribe());
    super::child_processes::watch(&app, &chat_session_id, spawned_pid, exited);

    if let Some((rx, controls, generation)) = child_events {
        super::subagents::observe_process(
            &app,
            &workspace_id,
            &chat_session_id,
            spawned_pid,
            generation,
            rx,
            controls,
        );
    }

    drop(begun);
    drop(startup);

    // Capture rename context before the bridge spawn.
    let has_repo = repo.is_some();
    let rename_old_branch = ws.branch_name.clone();
    let rename_old_name = ws.name.clone();
    let rename_prompt = content.clone();
    let rename_prefs = repo
        .as_ref()
        .and_then(|r| r.branch_rename_preferences.clone());
    let rename_ws_env = ws_env.clone();
    let remote_control_title_messages = db
        .list_chat_messages_for_session(&chat_session_id)
        .unwrap_or_default();
    let mut remote_control_reenable_after_result =
        if should_reenable_remote_control && let Some(ps) = ps_for_remote_control_reenable {
            Some((
                ps,
                remote_control_title(
                    &chat_session.name,
                    &ws.name,
                    &content,
                    &remote_control_title_messages,
                ),
            ))
        } else {
            None
        };

    // Atomically claim the one-shot auto-rename slot here — on the calling
    // task's existing DB handle — so the spawned bridge doesn't need to
    // reopen the database just to flip a flag, and so any SQLite error
    // surfaces as a visible log rather than silently skipping the rename.
    // The flag is a persistent per-workspace marker; a session that restarts
    // for any reason (app reopen, stop_agent, spawn failure, `!got_init`
    // early exit) can't re-trigger a rename on a later prompt because the
    // claim has already been taken. The flag tracks the claim, not the
    // outcome: a Haiku/git failure below intentionally does not release it.
    // A bot's session never takes it: see `claim_auto_rename`.
    let claimed_rename = has_repo
        && should_run_auto_naming(remote_control_active_for_turn)
        && claim_auto_rename(&db, &workspace_id, &factory_session);

    crate::tray::rebuild_tray(&app);

    // Bridge: read from mpsc receiver, emit Tauri events.
    let ws_id = workspace_id.clone();
    let chat_session_id_for_stream = chat_session_id.clone();
    let db_path = state.db_path.clone();
    let wt_path = worktree_path.clone();
    let user_msg_id = user_msg.id.clone();
    let repo_id_for_mcp = ws.repository_id.clone();
    let mut turn_usage_tracker = turn_usage::TurnUsageTracker::new(
        &db,
        &agent_settings,
        &workspace_id,
        &chat_session_id,
        &ws.repository_id,
    )
    .with_fallback_anchor(&user_msg_id);
    let naming_target = crate::commands::agent_backends::resolve_naming_target(
        &db,
        &agent_settings.backend_runtime,
        agent_settings.model.as_deref(),
    );
    drop(ws_env); // consumed by rename_ws_env; notification path rebuilds from DB
    tokio::spawn(async move {
        if claimed_rename {
            let ws_id2 = ws_id.clone();
            let wt_path2 = wt_path.clone();
            let old_branch2 = rename_old_branch.clone();
            let old_name2 = rename_old_name.clone();
            let prompt2 = rename_prompt.clone();
            let db_path2 = db_path.clone();
            let app2 = app.clone();
            let prefs2 = rename_prefs.clone();
            let ws_env2 = rename_ws_env.clone();
            let naming_target2 = naming_target.clone();
            tokio::spawn(async move {
                try_auto_rename(
                    &ws_id2,
                    &wt_path2,
                    &old_name2,
                    &old_branch2,
                    &prompt2,
                    prefs2.as_deref(),
                    &db_path2,
                    &app2,
                    &ws_env2,
                    &naming_target2,
                )
                .await;
            });
        }

        // Also spawn a background task to generate a human-readable session
        // name for the tab. Fires on every new session's first turn (not just
        // the first session of the workspace). Skipped if the user already
        // renamed the session manually.
        if saved_turn_count <= 1
            && !session_name_already_edited
            && should_run_auto_naming(remote_control_active_for_turn)
        {
            let sid2 = chat_session_id_for_stream.clone();
            let wt_path2 = wt_path.clone();
            let prompt2 = rename_prompt.clone();
            let db_path2 = db_path.clone();
            let app2 = app.clone();
            let ws_env2 = rename_ws_env.clone();
            let naming_target2 = naming_target.clone();
            tokio::spawn(async move {
                try_generate_session_name(
                    &sid2,
                    &wt_path2,
                    &prompt2,
                    &db_path2,
                    &app2,
                    &ws_env2,
                    &naming_target2,
                )
                .await;
            });
        }

        let mut rx = turn_handle.event_rx;
        let mut got_init = false;
        // MCP monitoring: map tool_use_id → tool_name for MCP error detection.
        let mut mcp_tool_names: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        let mut background_task_inputs = BackgroundTaskInputTracker::default();
        let mut team_agent_inputs = TeamAgentInputTracker::default();
        // Track the last assistant message inserted in THIS turn. Falls back
        // to the user message ID for tool-only turns (AskUserQuestion, plan
        // approval) so that checkpoint creation isn't skipped entirely.
        let mut last_assistant_msg_id: Option<String> = None;
        // Accumulate thinking from thinking-only assistant events so it can
        // be attached to the next text-bearing assistant message. The CLI
        // may fire a thinking-only event followed by a text-only event.
        let mut pending_thinking: Option<String> = None;
        // Tracks the most recent per-message usage observed on a MessageDelta
        // event. Written into the next persisted assistant ChatMessage and reset
        // to None after each persistence so per-message counts stay distinct
        // across multi-message turns.
        let mut latest_usage: Option<claudette::agent::TokenUsage> = None;
        let mut stderr_lines: Vec<String> = Vec::new();
        let mut notified_via_result = false;
        let mut assistant_auth_failure_seen = false;
        let mut factory_turn = crate::commands::factory::orchestrator::TurnObserver::for_session(
            &chat_session_id_for_stream,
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
            // Review gate notices quote the agent's own command, so they stay
            // out of the stderr scans (auth-failure detection).
            if let AgentEvent::Stderr(line) = &event
                && !claudette::agent::review_gate::is_review_notice(line)
            {
                stderr_lines.push(line.clone());
            }

            // Track whether the CLI initialized successfully.
            if let AgentEvent::Stream(StreamEvent::System {
                subtype,
                session_id,
                ..
            }) = &event
                && subtype == "init"
            {
                got_init = true;
                if let Some(canonical_sid) = session_id.as_deref().map(str::trim)
                    && !canonical_sid.is_empty()
                {
                    // Under the agents lock, so a Stop that claims this turn
                    // cannot interleave with the row reopen.
                    let app_state = app.state::<AppState>();
                    let mut agents = app_state.agents.write().await;
                    if let Some(session) = agents.get_mut(&chat_session_id_for_stream) {
                        let db = Database::open(&db_path).ok();
                        super::session_end::reconcile_init_session(
                            session,
                            spawned_pid,
                            canonical_sid,
                            super::session_end::InitIds {
                                chat_session_id: &chat_session_id_for_stream,
                                workspace_id: &ws_id,
                                repository_id: &repo_id_for_mcp,
                            },
                            db.as_ref(),
                        );
                    }
                }
            }

            // Claude Code emits a structured SDK event for terminal
            // task-notifications before feeding the XML notification back to
            // the model. Use it to keep read-only agent task tabs accurate
            // even when the corresponding user-role XML is collapsed or delayed.
            if let AgentEvent::Stream(StreamEvent::System {
                subtype,
                task_id: Some(task_id),
                tool_use_id,
                output_file,
                summary,
                status: Some(status),
                ..
            }) = &event
                && subtype == "task_notification"
            {
                apply_task_notification_status(
                    &app,
                    &db_path,
                    &ws_id,
                    &chat_session_id_for_stream,
                    task_id,
                    tool_use_id.as_deref(),
                    status,
                    summary.as_deref(),
                    output_file.as_deref(),
                )
                .await;
                if status == "running" && tool_use_id.as_deref() == Some(task_id.as_str()) {
                    background_task_inputs.mark_bash_tool_started(task_id);
                }
                if is_final_terminal_task_status(status)
                    && tool_use_id.as_deref() == Some(task_id.as_str())
                {
                    background_task_inputs.finish_bash_tool_result(task_id);
                }
                // Arm the wake for ANY background task the CLI reports — not
                // just Bash. A non-terminal (`running`/`starting`) notification
                // means the task is still in flight, so track it in
                // `running_background_tasks`; the `Result`-event gate below then
                // schedules `schedule_background_task_wake`, which catches the
                // eventual terminal notification and re-invokes the model. This
                // is the trusted System-event path, so the Workflow tool and
                // backgrounded `Agent` subagents get the same auto-report-back
                // that background Bash already had. Terminal statuses are
                // removed by `apply_task_notification_status` above.
                if !is_final_terminal_task_status(status) {
                    arm_background_task_from_system_notification(
                        &app,
                        &chat_session_id_for_stream,
                        task_id,
                        output_file.as_deref(),
                    )
                    .await;
                }
            }

            background_task_inputs.observe_bash_input_delta(&event);
            team_agent_inputs.observe_event(
                &event,
                team_agent_tabs_enabled,
                &app,
                &chat_session_id_for_stream,
            );
            background_task_inputs
                .observe_bash_input_stop(
                    &event,
                    &app,
                    &db_path,
                    &ws_id,
                    &chat_session_id_for_stream,
                )
                .await;

            // Compaction boundary event: the CLI emits this after context
            // compaction completes. Persist a structured sentinel system
            // message so the timeline renders a divider on live + reload,
            // and set the sentinel's cache_read_tokens to post_tokens so
            // Phase 2.5's extractLatestCallUsage picks up the new meter
            // baseline on workspace reload.
            if let AgentEvent::Stream(StreamEvent::System {
                subtype,
                compact_metadata: Some(meta),
                ..
            }) = &event
                && subtype == "compact_boundary"
                && let Ok(db) = Database::open(&db_path)
            {
                let msg =
                    build_compaction_sentinel(&ws_id, &chat_session_id_for_stream, meta, now_iso());
                let _ = db.insert_chat_message(&msg);
            }
            super::model_switch::post_notice(
                &app,
                &db_path,
                &event,
                &ws_id,
                &chat_session_id_for_stream,
            );

            // Handle control_request: can_use_tool from the CLI's stdio
            // permission prompt protocol. Three branches:
            //   1. AskUserQuestion / ExitPlanMode — stash a pending record and
            //      emit `agent-permission-prompt` so the UI card renders only
            //      after the Rust side is ready to receive the answer.
            //      Needed even in bypass mode: the agent wants the user's
            //      *answer*, not just permission.
            //   2. Session spawned in bypass mode + plan mode OFF — auto-allow.
            //      The CLI still routes some tools (MCP, Skills, certain
            //      edge-path built-ins) through `--permission-prompt-tool
            //      stdio` even under `--permission-mode bypassPermissions`, so
            //      without this branch "full" users see spurious denials.
            //   3. Otherwise — deny with a message that names the escalation
            //      path (the model paraphrases this to the user).
            route_turn_control_request(&app, &ws_id, &chat_session_id_for_stream, &event).await;

            // Detect tool calls that require user input (question, plan approval).
            // The tray state flip happens here (on ContentBlockStart) so the
            // icon/menu update is immediate. The *notification* itself fires
            // later, from the ControlRequest branch, once the frontend has the
            // data it needs to render the question/plan card.
            if let AgentEvent::Stream(StreamEvent::Stream {
                event:
                    InnerStreamEvent::ContentBlockStart {
                        content_block: Some(StartContentBlock::ToolUse { name, .. }),
                        ..
                    },
            }) = &event
                && matches!(name.as_str(), "AskUserQuestion" | "ExitPlanMode")
            {
                let kind = if name == "AskUserQuestion" {
                    crate::state::AttentionKind::Ask
                } else {
                    crate::state::AttentionKind::Plan
                };
                let app_state = app.state::<AppState>();
                let mut agents = app_state.agents.write().await;
                if let Some(session) = agents.get_mut(&chat_session_id_for_stream) {
                    session.needs_attention = true;
                    session.attention_kind = Some(kind);
                    // Observed ExitPlanMode — the plan phase is ending. Mark
                    // so the next turn forces a subprocess teardown even if
                    // the frontend fails to flip `plan_mode=false`.
                    if name == "ExitPlanMode" {
                        session.session_exited_plan = true;
                    }
                }
            }

            // MCP monitoring: track tool_use_id → tool_name for all MCP tool calls.
            if let AgentEvent::Stream(StreamEvent::Stream {
                event:
                    InnerStreamEvent::ContentBlockStart {
                        content_block: Some(StartContentBlock::ToolUse { id, name, .. }),
                        ..
                    },
            }) = &event
                && claudette::mcp_supervisor::extract_mcp_server_name(name).is_some()
            {
                mcp_tool_names.insert(id.clone(), name.clone());
            }

            // Synthetic user messages (post-compaction continuation). The
            // CLI sets isSynthetic: true at the top level of the user
            // event (sibling of `message`, not inside it). Persist as a
            // system-role message with a SYNTHETIC_SUMMARY sentinel so
            // the frontend can render a collapsed-by-default summary
            // block instead of a spurious user bubble.
            if let AgentEvent::Stream(StreamEvent::User {
                message,
                is_synthetic: true,
                ..
            }) = &event
                && let claudette::agent::UserMessageContent::Text(body) = &message.content
                && let Ok(db) = Database::open(&db_path)
            {
                let sentinel = format!("SYNTHETIC_SUMMARY:\n{body}");
                let msg = ChatMessage {
                    id: uuid::Uuid::new_v4().to_string(),
                    workspace_id: ws_id.clone(),
                    chat_session_id: chat_session_id_for_stream.clone(),
                    role: ChatRole::System,
                    content: sentinel,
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
                let _ = db.insert_chat_message(&msg);
            }

            if let AgentEvent::Stream(StreamEvent::User {
                message, is_replay, ..
            }) = &event
            {
                // On replay (CLI's `--replay-user-messages` echo of stdin and
                // anything the CLI re-emits from a resumed transcript) every
                // ToolResult that already landed on disk would be re-appended
                // to the workspace `terminal.output` and trigger another
                // mirror spawn for any background-task binding. That is the
                // O(n²) growth path documented in issue #937 — the
                // workspace's terminal.output file reached 15.6 GB and the
                // process held ~46 GB RSS before the OOM. Skip the side
                // effects on replay; the original event already produced
                // them and the persisted file already has the content.
                let is_replay = *is_replay;
                match &message.content {
                    claudette::agent::UserMessageContent::Blocks(blocks) => {
                        for block in blocks {
                            match block {
                                claudette::agent::UserContentBlock::ToolResult {
                                    tool_use_id,
                                    content,
                                    ..
                                } => {
                                    let text = tool_result_content_text(content);
                                    // Workflow tool launched in the background:
                                    // arm the wake from its trusted launch
                                    // announcement (`Workflow launched in
                                    // background. Task ID: …`). This during-turn
                                    // signal is guaranteed to arrive — the
                                    // belt-and-suspenders companion to the
                                    // System-event arming — so a Workflow reports
                                    // back on completion just like background
                                    // Bash. Only trusted because the tool-use was
                                    // observed as a `Workflow` invocation.
                                    if !is_replay
                                        && background_task_inputs
                                            .is_workflow_tool_result(tool_use_id)
                                        && let Some(task_id) = parse_workflow_task_binding(&text)
                                    {
                                        {
                                            let app_state = app.state::<AppState>();
                                            let mut agents = app_state.agents.write().await;
                                            if let Some(session) =
                                                agents.get_mut(&chat_session_id_for_stream)
                                            {
                                                session.running_background_tasks.insert(task_id);
                                            }
                                        }
                                        background_task_inputs
                                            .finish_workflow_tool_result(tool_use_id);
                                    }
                                    let background_binding = parse_background_task_binding(&text);
                                    let is_known_bash_tool_result =
                                        background_task_inputs.is_bash_tool_result(tool_use_id);
                                    let is_active_bash_tool_result =
                                        background_task_inputs.is_bash_tool_active(tool_use_id);
                                    let is_trusted_background_binding =
                                        if background_binding.is_some() {
                                            let app_state = app.state::<AppState>();
                                            let agents = app_state.agents.read().await;
                                            agents.get(&chat_session_id_for_stream).is_some_and(
                                                |session| {
                                                    session
                                                        .running_background_tasks
                                                        .contains(tool_use_id)
                                                },
                                            )
                                        } else {
                                            false
                                        };
                                    if let Some(binding) = background_binding
                                        && is_trusted_background_binding
                                        && !is_replay
                                    {
                                        {
                                            let app_state = app.state::<AppState>();
                                            let mut agents = app_state.agents.write().await;
                                            if let Some(session) =
                                                agents.get_mut(&chat_session_id_for_stream)
                                            {
                                                session
                                                    .running_background_tasks
                                                    .remove(tool_use_id);
                                                session
                                                    .running_background_tasks
                                                    .insert(binding.task_id.clone());
                                                session.background_task_output_paths.insert(
                                                    binding.task_id.clone(),
                                                    binding.output_path.clone(),
                                                );
                                                session.background_task_output_paths.insert(
                                                    tool_use_id.clone(),
                                                    binding.output_path.clone(),
                                                );
                                            }
                                        }
                                        background_task_inputs.finish_bash_tool_result(tool_use_id);
                                        let aggregate_path =
                                            claudette::agent::background::workspace_terminal_output_path(&ws_id);
                                        mirror_background_task_output(
                                            std::path::PathBuf::from(&binding.output_path),
                                            aggregate_path,
                                        );
                                        if let Ok(db) = Database::open(&db_path) {
                                            let _ = db.update_agent_shell_terminal_tab_status(
                                                &chat_session_id_for_stream,
                                                Some(&binding.task_id),
                                                "running",
                                                None,
                                            );
                                            if let Ok(Some(tab)) = db.get_agent_shell_terminal_tab(
                                                &chat_session_id_for_stream,
                                            ) {
                                                emit_agent_background_task_event(
                                                    &app,
                                                    AgentBackgroundTaskEventKind::Bound,
                                                    &ws_id,
                                                    &chat_session_id_for_stream,
                                                    tab,
                                                );
                                            }
                                        }
                                    } else if is_known_bash_tool_result && !is_replay {
                                        let path =
                                            claudette::agent::background::workspace_terminal_output_path(&ws_id);
                                        let mut bytes = terminal_text(&text).into_bytes();
                                        if !bytes.ends_with(b"\r\n") {
                                            bytes.extend_from_slice(b"\r\n");
                                        }
                                        if let Err(err) =
                                            append_agent_bash_output(path, bytes).await
                                        {
                                            tracing::warn!(
                                                target: "claudette::chat",
                                                error = %err,
                                                "failed to append agent bash output"
                                            );
                                        }
                                        if live_shell_task_id(&app, &db_path, &ws_id)
                                            .await
                                            .is_none()
                                            && let Ok(db) = Database::open(&db_path)
                                        {
                                            let status = if is_active_bash_tool_result {
                                                "running"
                                            } else {
                                                "completed"
                                            };
                                            let summary = if is_active_bash_tool_result {
                                                None
                                            } else {
                                                Some(shell_result_summary(content))
                                            };
                                            let _ = get_or_create_agent_shell_terminal_tab(
                                                &db_path,
                                                &ws_id,
                                                &chat_session_id_for_stream,
                                            );
                                            let _ = db.update_agent_shell_terminal_tab_status(
                                                &chat_session_id_for_stream,
                                                None,
                                                status,
                                                summary,
                                            );
                                            if let Ok(Some(tab)) = db.get_agent_shell_terminal_tab(
                                                &chat_session_id_for_stream,
                                            ) {
                                                emit_agent_background_task_event(
                                                    &app,
                                                    AgentBackgroundTaskEventKind::Status,
                                                    &ws_id,
                                                    &chat_session_id_for_stream,
                                                    tab,
                                                );
                                            }
                                        }
                                        if !is_active_bash_tool_result {
                                            background_task_inputs
                                                .finish_bash_tool_result(tool_use_id);
                                        }
                                    }
                                }
                                claudette::agent::UserContentBlock::Text { text } => {
                                    if let Some(notification) = parse_task_notification(text) {
                                        let status =
                                            notification.status.as_deref().unwrap_or("running");
                                        apply_task_notification_status(
                                            &app,
                                            &db_path,
                                            &ws_id,
                                            &chat_session_id_for_stream,
                                            &notification.task_id,
                                            notification.tool_use_id.as_deref(),
                                            status,
                                            notification.summary.as_deref(),
                                            notification.output_file.as_deref(),
                                        )
                                        .await;
                                    }
                                }
                                claudette::agent::UserContentBlock::Unknown => {}
                            }
                        }
                    }
                    claudette::agent::UserMessageContent::Text(body) => {
                        if let Some(notification) = parse_task_notification(body) {
                            let status = notification.status.as_deref().unwrap_or("running");
                            apply_task_notification_status(
                                &app,
                                &db_path,
                                &ws_id,
                                &chat_session_id_for_stream,
                                &notification.task_id,
                                notification.tool_use_id.as_deref(),
                                status,
                                notification.summary.as_deref(),
                                notification.output_file.as_deref(),
                            )
                            .await;
                        }
                    }
                }
            }

            // MCP monitoring: check tool results for connection failure patterns.
            // Text-content user events (local-command-stdout, synthetic
            // continuations) skip this block — they're handled by Task 4's
            // bridge logic and have no tool_result shape to monitor.
            if let AgentEvent::Stream(StreamEvent::User { message, .. }) = &event
                && let claudette::agent::UserMessageContent::Blocks(blocks) = &message.content
            {
                for block in blocks {
                    if let claudette::agent::UserContentBlock::ToolResult {
                        tool_use_id,
                        content,
                        ..
                    } = block
                        && let Some(tool_name) = mcp_tool_names.get(tool_use_id)
                    {
                        let content_str = content.to_string();
                        if claudette::mcp_supervisor::is_terminal_mcp_error(&content_str)
                            && let Some(server_name) =
                                claudette::mcp_supervisor::extract_mcp_server_name(tool_name)
                        {
                            let sv = app.state::<Arc<McpSupervisor>>();
                            sv.report_tool_failure(&repo_id_for_mcp, server_name, &content_str)
                                .await;
                            if let Some(snapshot) = sv.get_status(&repo_id_for_mcp).await {
                                let _ = app.emit("mcp-status-changed", &snapshot);
                            }
                        }
                    }
                }
            }

            // When a persistent turn completes (Result event), clear active_pid
            // so the workspace shows as idle. The persistent process stays alive
            // for the next turn — only active_pid is cleared, not persistent_session.
            if let AgentEvent::Stream(StreamEvent::Result {
                subtype,
                is_error,
                result,
                ..
            }) = &event
            {
                let app_state = app.state::<AppState>();
                let (session_id_for_capture, needs_attention) = {
                    let mut agents = app_state.agents.write().await;
                    // A turn that failed on a usage/context limit ends the
                    // session (as Stop does; the next dispatch reopens it).
                    if let Ok(db) = Database::open(&db_path) {
                        super::session_end::end_session_on_limit_result(
                            agents.get(&chat_session_id_for_stream),
                            spawned_pid,
                            subtype,
                            *is_error,
                            result.as_deref(),
                            &db,
                        );
                    }
                    if let Some(session) = agents.get_mut(&chat_session_id_for_stream)
                        && session.active_pid == Some(spawned_pid)
                        && session.persistent_session.is_some()
                    {
                        session.active_pid = None;
                    }
                    let sid = agents
                        .get(&chat_session_id_for_stream)
                        .map(|s| s.session_id.clone())
                        .unwrap_or_default();
                    let attn = agents
                        .get(&chat_session_id_for_stream)
                        .is_some_and(|s| s.needs_attention);
                    (sid, attn)
                };
                // Rebuild tray so it reflects the idle state. Without this,
                // the tray stays stuck on "Running" because the persistent
                // process doesn't exit (only ProcessExited triggered rebuild).
                crate::tray::rebuild_tray(&app);
                // Clear any per-message usage that survived this turn without being
                // consumed (e.g. a thinking-only final message with no text to persist).
                // Ensures the next turn starts with a clean slate.
                let _ = latest_usage.take();
                // Metrics: persistent sessions never trigger ProcessExited
                // between turns, so per-session commit scraping must run on
                // every Result event. Idempotent on (workspace_id, commit_hash).
                claudette::metrics::capture_session_commits(
                    &db_path,
                    &ws_id,
                    &session_id_for_capture,
                    &repo_id_for_mcp,
                    &wt_path,
                )
                .await;
                if !needs_attention {
                    let is_error = subtype != "success";
                    if !crate::commands::factory::notifications::should_suppress_completion_notification(
                        &db_path,
                        &chat_session_id_for_stream,
                        is_error,
                        quiet_completion,
                    ) {
                        let event = if is_error {
                            crate::tray::NotificationEvent::Error
                        } else {
                            crate::tray::NotificationEvent::Finished
                        };
                        fire_completion_notification(
                            &db_path,
                            &app_state.cesp_playback,
                            event,
                            &ws_id,
                        )
                        .await;
                    }
                    notified_via_result = true;
                }

                let should_wake_background_tasks = {
                    let agents = app_state.agents.read().await;
                    agents
                        .get(&chat_session_id_for_stream)
                        .is_some_and(|s| !s.running_background_tasks.is_empty())
                };
                if should_wake_background_tasks {
                    schedule_background_task_wake(
                        app.clone(),
                        db_path.clone(),
                        ws_id.clone(),
                        chat_session_id_for_stream.clone(),
                    );
                }
                if assistant_auth_failure_seen {
                    remote_control_reenable_after_result = None;
                    auth_reset::reset_persistent_session_after_auth_failure(
                        &app,
                        &chat_session_id_for_stream,
                        spawned_pid,
                    )
                    .await;
                    assistant_auth_failure_seen = false;
                }
                if let Some((ps, title)) = remote_control_reenable_after_result.take() {
                    super::remote_control::reenable_remote_control_after_respawn(
                        app.clone(),
                        db_path.clone(),
                        ws_id.clone(),
                        chat_session_id_for_stream.clone(),
                        wt_path.clone(),
                        spawned_pid,
                        ps,
                        title,
                    );
                }
            }

            // Track per-assistant-message cumulative usage as the CLI streams it.
            // The final MessageDelta before message_stop carries the authoritative
            // per-message total; we overwrite on every delta and consume it when the
            // assistant message is persisted below.
            if let AgentEvent::Stream(StreamEvent::Stream {
                event: InnerStreamEvent::MessageDelta { usage: Some(u) },
            }) = &event
            {
                latest_usage = Some(u.clone());
            }

            if let AgentEvent::ProcessExited(code) = &event {
                let exit_code = *code;
                let app_state = app.state::<AppState>();
                let mut agents = app_state.agents.write().await;
                // Snapshot session_id before any mutation so metrics hooks
                // below can reference the session we just finished.
                let ended_session_id: Option<String> = agents
                    .get(&chat_session_id_for_stream)
                    .map(|s| s.session_id.clone());
                // Track whether this exit actually belongs to the live session
                // in `agents` — if a newer turn has replaced `active_pid`, the
                // old exit is stale and we must not end the (now-new) session
                // row. Only set when we own the exit.
                let mut ended_own_session = false;
                if !got_init {
                    // Failed to initialize — clear the per-session Claude
                    // state so the next attempt starts fresh instead of
                    // trying --resume. Must be per-session (not
                    // workspace-scoped) because other tabs in this
                    // workspace may still be live.
                    // A Stop that claimed the turn first records `stopped`
                    // itself; a newer turn's session is left alone.
                    let db = Database::open(&db_path).ok();
                    super::session_end::end_session_on_pre_init_exit(
                        &mut agents,
                        &chat_session_id_for_stream,
                        spawned_pid,
                        db.as_ref(),
                    );
                } else if let Some(session) = agents.get_mut(&chat_session_id_for_stream)
                    && session.active_pid == Some(spawned_pid)
                {
                    // Only clear active_pid if it still matches the process that
                    // exited. A new turn may have already replaced it.
                    session.active_pid = None;
                    // Process died — clear persistent session so the next turn
                    // spawns a fresh one. Drop the agent-MCP bridge alongside
                    // (RAII unlinks the socket file) so a subsequent spawn
                    // gets a fresh socket + token rather than reusing a bridge
                    // whose grandchild is gone.
                    session.persistent_session = None;
                    session.claude_remote_control =
                        crate::state::ClaudeRemoteControlStatus::disabled();
                    session.claude_remote_control_monitor_pid = None;
                    session.mcp_bridge = None;
                    // The process that owned any background tasks just died, so
                    // their terminal notifications can never arrive. Drop the
                    // tracking state instead of leaking phantom entries (which
                    // would keep the session pinned `IdleWithBackground` and,
                    // with the continue-on-timeout wake, spin a wake forever).
                    // Also cleanly terminates any in-flight wake: its
                    // `still_pending` check flips false on the next tick.
                    session.forget_background_tasks();
                    ended_own_session = true;
                }
                // Close out the agent_sessions row for post-init exits too, so
                // `active_sessions` doesn't inflate and `success_rate_30d`
                // doesn't silently drop crashed sessions. Only done when our
                // PID still owned the session (stale exits are left alone).
                if got_init
                    && ended_own_session
                    && let Some(ref sid) = ended_session_id
                    && !sid.is_empty()
                    && let Ok(db) = Database::open(&db_path)
                {
                    let reason = claudette::model::EndReason::from_process_exit(exit_code);
                    let _ = db.end_agent_session(sid, reason);
                }
                // Metrics: final commit scrape on process exit. This catches
                // anything that wasn't captured by the per-turn `Result`-event
                // capture below — e.g. when the process dies mid-turn before
                // emitting a `Result`. Persistent sessions normally capture
                // via the `Result` path, since their subprocess never exits
                // between turns.
                if got_init && let Some(sid) = ended_session_id.as_deref() {
                    claudette::metrics::capture_session_commits(
                        &db_path,
                        &ws_id,
                        sid,
                        &repo_id_for_mcp,
                        &wt_path,
                    )
                    .await;
                }
                if exit_code != Some(0) && !notified_via_result {
                    post_agent_auth_failure_message(
                        &app,
                        &db_path,
                        &ws_id,
                        &chat_session_id_for_stream,
                        &stderr_lines,
                    );
                }
                let needs_attention_now = agents
                    .get(&chat_session_id_for_stream)
                    .is_some_and(|s| s.needs_attention);
                let app_state = app.state::<crate::state::AppState>();
                if !needs_attention_now && !notified_via_result {
                    let is_error = exit_code != Some(0);
                    if !crate::commands::factory::notifications::should_suppress_completion_notification(
                        &db_path,
                        &chat_session_id_for_stream,
                        is_error,
                        quiet_completion,
                    ) {
                        let event = if is_error {
                            crate::tray::NotificationEvent::Error
                        } else {
                            crate::tray::NotificationEvent::Finished
                        };
                        fire_completion_notification(
                            &db_path,
                            &app_state.cesp_playback,
                            event,
                            &ws_id,
                        )
                        .await;
                    }
                }

                drop(agents);
                crate::tray::rebuild_tray(&app);
            }
            if let AgentEvent::Stream(StreamEvent::Assistant { ref message, .. }) = event
                && auth_failure_message_from_assistant_text(&extract_assistant_text(message))
                    .is_some()
            {
                assistant_auth_failure_seen = true;
            }
            // Persist main-session assistant messages (sub-agent messages
            // stay in the Agent widget). Thinking-only events accumulate
            // until a text-bearing message arrives.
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
                total_cost_usd,
                duration_ms,
                usage,
                ..
            }) = &event
            {
                if let Ok(db) = Database::open(&db_path)
                    && let Some(ref msg_id) = last_assistant_msg_id
                {
                    if let Some(usage) = usage {
                        let usage = assistant_usage_fields_from_result(usage);
                        let _ = db.update_chat_message_usage_if_missing(
                            msg_id,
                            usage.input_tokens,
                            usage.output_tokens,
                            usage.cache_read_input_tokens,
                            usage.cache_creation_input_tokens,
                        );
                    }
                    let reported_cost = if claudette::usage::turn_attribution::ignore_reported_cost(
                        turn_usage_tracker.backend_kind(),
                    ) {
                        None
                    } else {
                        *total_cost_usd
                    };
                    let _ = db.update_chat_message_cost_and_duration(
                        msg_id,
                        reported_cost,
                        *duration_ms,
                    );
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
                    let payload = serde_json::json!({
                        "workspace_id": &ws_id,
                        "chat_session_id": &chat_session_id_for_stream,
                        "checkpoint": &cp,
                    });
                    let _ = app.emit("checkpoint-created", &payload);
                }
            }

            factory_turn.observe(&event);
            let usage_write = turn_usage_tracker.on_event(&event, last_assistant_msg_id.as_deref());

            let payload = AgentStreamPayload {
                workspace_id: ws_id.clone(),
                chat_session_id: chat_session_id_for_stream.clone(),
                event,
            };
            let _ = app.emit("agent-stream", &payload);
            turn_usage::write_after_forward(usage_write, &app, &db_path);
        }
        factory_turn.finish(&app, &chat_session_id_for_stream);
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        ControlRequestSessionRoute, auth_failure_message_from_assistant_text,
        auth_failure_message_from_stderr, env_provider_drifted_parts, has_env_trust_warning,
        queue_control_prompt, remote_control_requested_or_active,
        remote_control_requested_or_active_for_turn,
        remote_control_should_defer_drift_teardown_for_turn,
        remote_control_should_restore_for_turn, remote_control_title, resolve_spawn_session_id,
        route_control_request_session_state, should_reenable_remote_control_after_turn_result,
        should_resume_persistent_session, should_run_auto_naming,
    };
    use crate::state::{
        AgentSessionState, AttentionKind, ClaudeRemoteControlLifecycle, ClaudeRemoteControlStatus,
    };
    use claudette::agent_backend::AgentBackendRuntimeHarness;
    use claudette::model::{ChatMessage, ChatRole};

    fn test_chat_message(role: ChatRole, content: &str) -> ChatMessage {
        ChatMessage {
            id: uuid::Uuid::new_v4().to_string(),
            workspace_id: "workspace-1".to_string(),
            chat_session_id: "chat-1".to_string(),
            role,
            content: content.to_string(),
            cost_usd: None,
            duration_ms: None,
            created_at: "2026-05-08T00:00:00Z".to_string(),
            thinking: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            scheduled_task_id: None,
            author: None,
        }
    }

    fn test_agent_session_state() -> AgentSessionState {
        AgentSessionState {
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
            turn_count: 1,
            active_pid: None,
            custom_instructions: None,
            needs_attention: false,
            attention_kind: None,
            attention_notification_sent: false,
            persistent_session: None,
            claude_remote_control: ClaudeRemoteControlStatus::disabled(),
            claude_remote_control_monitor_pid: None,
            local_user_message_uuids: Default::default(),
            mcp_config_dirty: false,
            session_plan_mode: false,
            session_allowed_tools: Vec::new(),
            session_fast_mode: false,
            session_disable_1m_context: false,
            session_backend_hash: String::new(),
            session_additional_dirs: Vec::new(),
            pending_permissions: Default::default(),
            running_background_tasks: Default::default(),
            background_task_output_paths: Default::default(),
            background_wake_active: false,
            teardown: Default::default(),
            session_exited_plan: false,
            session_resolved_env: Default::default(),
            session_resolved_env_signature: String::new(),
            mcp_bridge: None,
            last_user_msg_id: None,
            posted_env_trust_warning: false,
            pending_history_prelude: None,
        }
    }

    #[test]
    fn parent_turn_preserves_overlapping_child_controls_and_attention() {
        let mut session = test_agent_session_state();
        for (key, child_owned) in [("parent", false), ("child-a", true), ("child-b", true)] {
            queue_control_prompt(
                &mut session,
                key.into(),
                "AskUserQuestion".into(),
                key.into(),
                serde_json::json!({}),
            );
            session
                .pending_permissions
                .get_mut(key)
                .unwrap()
                .child_owned = child_owned;
        }
        super::super::interaction::drain_parent_permissions(&mut session);
        assert!(!session.pending_permissions.contains_key("parent"));
        session.pending_permissions.remove("child-a");
        session.refresh_pending_attention();
        assert!(session.pending_permissions.contains_key("child-b"));
        assert!(session.needs_attention);
        session.pending_permissions.remove("child-b");
        session.refresh_pending_attention();
        assert!(!session.needs_attention);
    }

    #[test]
    fn queue_control_prompt_sets_attention_for_codex_approval() {
        let mut session = test_agent_session_state();

        let kind = queue_control_prompt(
            &mut session,
            "request-1".to_string(),
            "CodexCommandApproval".to_string(),
            "tool-1".to_string(),
            serde_json::json!({"command": "cargo test"}),
        );

        assert_eq!(kind, AttentionKind::Ask);
        assert!(session.needs_attention);
        assert_eq!(session.attention_kind, Some(AttentionKind::Ask));
        assert!(!session.session_exited_plan);
        let pending = session.pending_permissions.get("tool-1").unwrap();
        assert_eq!(pending.request_id, "request-1");
        assert_eq!(pending.tool_name, "CodexCommandApproval");
        assert_eq!(pending.original_input["command"], "cargo test");
    }

    #[test]
    fn queue_control_prompt_sets_plan_attention_for_exit_plan_mode() {
        let mut session = test_agent_session_state();

        let kind = queue_control_prompt(
            &mut session,
            "request-2".to_string(),
            "ExitPlanMode".to_string(),
            "tool-2".to_string(),
            serde_json::json!({"plan": "ship it"}),
        );

        assert_eq!(kind, AttentionKind::Plan);
        assert!(session.needs_attention);
        assert_eq!(session.attention_kind, Some(AttentionKind::Plan));
        assert!(session.session_exited_plan);
        assert!(session.pending_permissions.contains_key("tool-2"));
    }

    #[test]
    fn control_request_route_queues_interactive_prompt() {
        let mut session = test_agent_session_state();

        let route = route_control_request_session_state(
            &mut session,
            "request-3",
            "AskUserQuestion",
            "tool-3",
            &serde_json::json!({"question": "Ship it?"}),
            None,
            false,
            true,
        );

        assert_eq!(
            route,
            ControlRequestSessionRoute::Interactive {
                kind: AttentionKind::Ask
            }
        );
        assert!(session.needs_attention);
        assert_eq!(session.attention_kind, Some(AttentionKind::Ask));
        let pending = session.pending_permissions.get("tool-3").unwrap();
        assert_eq!(pending.request_id, "request-3");
        assert_eq!(pending.tool_name, "AskUserQuestion");
        assert_eq!(pending.original_input["question"], "Ship it?");
    }

    /// The real control-request route denies every off-list tool for a
    /// review session, with the reviewer wording, and queues nothing.
    #[test]
    fn control_request_route_denies_off_list_tools_for_review() {
        for (tool, input) in [
            (
                "Write",
                serde_json::json!({"file_path": "a", "content": "x"}),
            ),
            ("Edit", serde_json::json!({"file_path": "a"})),
            ("Bash", serde_json::json!({"command": "rg --pre ./x y"})),
            (
                "Bash",
                serde_json::json!({"command": "git diff --output=/tmp/x"}),
            ),
        ] {
            let mut session = test_agent_session_state();
            session.session_allowed_tools = claudette::permissions::tools_for_level("review");

            let route = route_control_request_session_state(
                &mut session,
                "request-r",
                tool,
                "tool-r",
                &input,
                None,
                false,
                true,
            );

            let ControlRequestSessionRoute::PermissionResponse { response } = route else {
                panic!("expected a permission response for {tool}");
            };
            assert_eq!(response["behavior"], "deny", "{tool} {input}");
            let message = match tool {
                "Bash" => claudette::permissions::review_read_refusal(),
                _ => format!("{tool} is not available to reviewers."),
            };
            assert_eq!(response["message"], message);
            assert!(session.pending_permissions.is_empty());
            assert!(!session.needs_attention);
        }
    }

    /// A project-page reviewer's post on its own pull request waits for the
    /// user; everything else it runs, and the same post from a factory
    /// reviewer, is refused without asking. The same holds for a request that
    /// comes from a child agent or between turns (`child_owned`).
    #[test]
    fn control_request_route_asks_only_for_a_post_on_the_reviewed_pr() {
        for child_owned in [false, true] {
            assert_asks_only_for_a_post_on_the_reviewed_pr(child_owned);
        }
    }

    /// The run of a child agent whose post waits for the user says so.
    #[tokio::test]
    async fn a_child_agents_post_shows_its_run_as_needing_approval() {
        use claudette::agent::{AgentEvent, AgentSession};
        use std::sync::Arc;
        const URL: &str = "https://github.com/o/r/pull/7";
        let (ps, _stdin, events) = claudette::agent::PersistentSession::new_in_memory_for_test(1);
        let mut rx = ps.subscribe();
        let mut session = test_agent_session_state();
        session.session_allowed_tools = claudette::permissions::tools_for_level("review");
        session.persistent_session = Some(Arc::new(AgentSession::from_claude_code(ps)));

        for (id, command, waits) in [
            ("status", "git status", false),
            (
                "post",
                "gh pr comment https://github.com/o/r/pull/7 --body 'x'",
                true,
            ),
        ] {
            let request = serde_json::json!({
                "type": "control_request",
                "request_id": id,
                "request": {
                    "subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": id,
                    "agent_id": "worker-1", "input": { "command": command },
                },
            });
            events
                .send(AgentEvent::Stream(serde_json::from_value(request).unwrap()))
                .unwrap();
            while !matches!(rx.recv().await.unwrap(), AgentEvent::SubagentControl(_)) {}
            route_control_request_session_state(
                &mut session,
                id,
                "Bash",
                id,
                &serde_json::json!({ "command": command }),
                Some(URL),
                true,
                true,
            );
            let shown = match rx.try_recv() {
                Ok(AgentEvent::SubagentRun(run)) => run.status,
                Err(_) => None,
                other => panic!("{other:?}"),
            };
            assert_eq!(shown.as_deref(), waits.then_some("needs_approval"), "{id}");
        }
    }

    fn assert_asks_only_for_a_post_on_the_reviewed_pr(child_owned: bool) {
        const URL: &str = "https://github.com/o/r/pull/7";
        let route = |level: &str, post_url: Option<&str>, tool: &str, command: &str| {
            let mut session = test_agent_session_state();
            session.session_allowed_tools = claudette::permissions::tools_for_level(level);
            let mut input = serde_json::json!({ "command": command });
            if child_owned {
                input["subagent_run_id"] = "worker-1".into();
            }
            let route = route_control_request_session_state(
                &mut session,
                "request-p",
                tool,
                "tool-p",
                &input,
                post_url,
                child_owned,
                true,
            );
            (route, session)
        };
        let post = "gh pr comment https://github.com/o/r/pull/7 --body 'Looks good'";

        let (asked, session) = route("review", Some(URL), "Bash", post);
        assert_eq!(
            asked,
            ControlRequestSessionRoute::Interactive {
                kind: AttentionKind::Ask
            }
        );
        assert!(session.needs_attention);
        assert_eq!(
            session.pending_permissions["tool-p"].original_input["command"],
            post
        );

        for (post_url, tool, command) in [
            // A factory reviewer has no pull request to post on.
            (None, "Bash", post),
            (Some("https://github.com/o/r/pull/8"), "Bash", post),
            (
                Some(URL),
                "Bash",
                "gh pr comment https://github.com/o/r/pull/7 --body 'x' && git push",
            ),
            (
                Some(URL),
                "Bash",
                "gh pr comment https://github.com/o/r/pull/7 --body 'x' -R evil/repo",
            ),
            (Some(URL), "Bash", "gh pr comment 7 --body 'x'"),
            (Some(URL), "Bash", "gh pr merge 7"),
            (Some(URL), "Bash", "git push"),
            (Some(URL), "Write", post),
        ] {
            let (route, session) = route("review", post_url, tool, command);
            let ControlRequestSessionRoute::PermissionResponse { response } = route else {
                panic!("{post_url:?} {tool} `{command}` was put to the user");
            };
            assert_eq!(response["behavior"], "deny", "{tool} `{command}`");
            assert!(session.pending_permissions.is_empty());
        }
        // At any other level the request is answered as before.
        let (full, _) = route("full", Some(URL), "Bash", post);
        assert!(matches!(
            full,
            ControlRequestSessionRoute::PermissionResponse { .. }
        ));
    }

    #[test]
    fn control_request_route_allows_non_interactive_tool_in_bypass_mode() {
        let mut session = test_agent_session_state();
        session.session_allowed_tools = vec!["*".to_string()];

        let route = route_control_request_session_state(
            &mut session,
            "request-4",
            "Write",
            "tool-4",
            &serde_json::json!({"file_path": "README.md"}),
            None,
            false,
            true,
        );

        let ControlRequestSessionRoute::PermissionResponse { response } = route else {
            panic!("expected permission response");
        };
        assert_eq!(response["behavior"], "allow");
        assert_eq!(response["updatedInput"]["file_path"], "README.md");
        assert!(session.pending_permissions.is_empty());
        assert!(!session.needs_attention);
    }

    #[test]
    fn child_owned_non_interactive_tool_strips_subagent_run_id_from_updated_input() {
        let mut session = test_agent_session_state();
        session.session_allowed_tools = vec!["*".to_string()];

        let route = route_control_request_session_state(
            &mut session,
            "request-child-bash",
            "Bash",
            "subagent-approval-1-request-child-bash",
            &serde_json::json!({"command": "git status", "subagent_run_id": "sub-1"}),
            None,
            true,
            true,
        );

        let ControlRequestSessionRoute::PermissionResponse { response } = route else {
            panic!("expected permission response");
        };
        assert_eq!(response["behavior"], "allow");
        assert_eq!(
            response["updatedInput"],
            serde_json::json!({"command": "git status"})
        );
        assert!(session.pending_permissions.is_empty());
        assert!(!session.needs_attention);
    }

    /// A `standard` session holds an off-list request until it is answered,
    /// also for a child agent; with nobody to answer, it is denied at once.
    #[test]
    fn control_request_route_asks_in_standard_when_somebody_can_answer() {
        for child_owned in [false, true] {
            for (can_ask, held) in [(true, true), (false, false)] {
                let mut session = test_agent_session_state();
                session.session_allowed_tools = claudette::permissions::tools_for_level("standard");
                for id in ["a", "b"] {
                    let route = route_control_request_session_state(
                        &mut session,
                        id,
                        "Bash",
                        id,
                        &serde_json::json!({ "command": "git push" }),
                        None,
                        child_owned,
                        can_ask,
                    );
                    assert_eq!(
                        matches!(route, ControlRequestSessionRoute::Interactive { .. }),
                        held
                    );
                    if let ControlRequestSessionRoute::PermissionResponse { response } = route {
                        assert_eq!(response["behavior"], "deny");
                    }
                }
                assert_eq!(session.pending_permissions.len(), if held { 2 } else { 0 });
                assert_eq!(session.needs_attention, held);
            }
        }
    }

    #[test]
    fn control_request_route_denies_non_interactive_tool_during_plan_mode() {
        let mut session = test_agent_session_state();
        session.session_allowed_tools = vec!["*".to_string()];
        session.session_plan_mode = true;

        let route = route_control_request_session_state(
            &mut session,
            "request-5",
            "Write",
            "tool-5",
            &serde_json::json!({"file_path": "README.md"}),
            None,
            false,
            true,
        );

        let ControlRequestSessionRoute::PermissionResponse { response } = route else {
            panic!("expected permission response");
        };
        assert_eq!(response["behavior"], "deny");
        assert!(
            response["message"]
                .as_str()
                .is_some_and(|message| message.contains("Write isn't enabled"))
        );
        assert!(session.pending_permissions.is_empty());
        assert!(!session.needs_attention);
    }

    #[test]
    fn env_trust_warning_detection_is_system_message_only() {
        let warning = test_chat_message(
            ChatRole::System,
            "**Environment setup needed.** One or more env-provider plugins reported a trust/priming error.",
        );
        assert!(has_env_trust_warning(&[warning]));

        let assistant_same_text = test_chat_message(
            ChatRole::Assistant,
            "**Environment setup needed.** One or more env-provider plugins reported a trust/priming error.",
        );
        assert!(!has_env_trust_warning(&[assistant_same_text]));

        let unrelated_system = test_chat_message(ChatRole::System, "Environment setup complete.");
        assert!(!has_env_trust_warning(&[unrelated_system]));
    }

    #[test]
    fn env_trust_warning_detection_pins_session_level_dedupe() {
        let messages = vec![
            test_chat_message(ChatRole::User, "ping"),
            test_chat_message(
                ChatRole::System,
                "**Environment setup needed.** One or more env-provider plugins reported a trust/priming error.\n\n- **direnv**",
            ),
            test_chat_message(ChatRole::User, "ping again"),
        ];
        assert!(has_env_trust_warning(&messages));
    }

    #[test]
    fn auth_failure_message_picks_matching_stderr_line() {
        let lines = vec![
            "debug: starting Claude".to_string(),
            "Not logged in · Please run /login".to_string(),
        ];

        assert_eq!(
            auth_failure_message_from_stderr(&lines).as_deref(),
            Some("Not logged in · Please run /login")
        );
    }

    #[test]
    fn auth_failure_message_ignores_unrelated_stderr() {
        let lines = vec![
            "warning: mcp server timed out".to_string(),
            "model haiku is unavailable".to_string(),
        ];

        assert_eq!(auth_failure_message_from_stderr(&lines), None);
    }

    #[test]
    fn auth_failure_message_detects_assistant_text() {
        assert_eq!(
            auth_failure_message_from_assistant_text(" Not logged in · Please run /login ")
                .as_deref(),
            Some("Not logged in · Please run /login")
        );
    }

    #[test]
    fn auth_failure_message_ignores_normal_assistant_text() {
        assert_eq!(auth_failure_message_from_assistant_text("pong"), None);
    }

    #[test]
    fn env_provider_drift_detects_source_signature_change_when_vars_match() {
        let mut vars = claudette::env_provider::types::EnvMap::new();
        vars.insert("PATH".to_string(), Some("/nix/store/bin".to_string()));

        assert!(env_provider_drifted_parts(
            &vars, "sig-old", &vars, "sig-new"
        ));
        assert!(!env_provider_drifted_parts(&vars, "sig", &vars, "sig"));
    }

    #[test]
    fn resume_uses_persisted_claude_session_even_when_turn_count_is_stale() {
        assert!(should_resume_persistent_session("sess-abc", 1, true));
    }

    #[test]
    fn resume_does_not_treat_fresh_first_turn_uuid_as_history() {
        assert!(!should_resume_persistent_session("fresh-uuid", 1, false));
        assert!(should_resume_persistent_session("fresh-uuid", 2, false));
        assert!(!should_resume_persistent_session("", 9, true));
    }

    #[test]
    fn respawn_uses_fresh_sid_when_not_resuming() {
        // Regression pin for the agent-resume bug observed in test-breaking-ci:
        // a respawn after a stdin-write failure was passing `saved_session_id`
        // straight to `claude --session-id <saved>`, which Claude treats as
        // "create a new session at this id" and silently nukes the prior
        // transcript stored under that id. The right behaviour is to mint a
        // fresh UUID whenever we cannot honour `--resume`. The non-respawn
        // path at the bottom of `chat_send_persistent` already did this; the
        // respawn path now uses the same helper.
        let saved = "abc-prior-session";
        let resumed = resolve_spawn_session_id(saved, true);
        assert_eq!(resumed, saved, "resume must reuse the saved sid verbatim");

        let fresh = resolve_spawn_session_id(saved, false);
        assert_ne!(
            fresh, saved,
            "non-resume MUST mint a new uuid; reusing the saved sid pins claude to an existing transcript id"
        );
        assert!(
            !fresh.is_empty(),
            "fresh sid must be a real uuid the CLI can route by"
        );
        // The minted value must look like a uuid so `claude --session-id <it>`
        // and downstream `~/.claude/projects/.../{sid}.jsonl` paths are
        // well-formed. Hyphen count alone is enough to flag a regression
        // where someone short-circuited to `String::new()` or similar.
        assert_eq!(
            fresh.matches('-').count(),
            4,
            "fresh sid must be uuid-shaped, got `{fresh}`"
        );
    }

    #[test]
    fn respawn_fresh_sids_do_not_collide_back_to_back() {
        // Cheap belt-and-suspenders: two fresh mints in a row must differ.
        // Catches accidental "same sid every call" regressions (e.g. a
        // stub left in for tests that leaks into prod via a feature flag).
        let a = resolve_spawn_session_id("saved", false);
        let b = resolve_spawn_session_id("saved", false);
        assert_ne!(a, b);
    }

    #[test]
    fn remote_control_active_for_any_non_disabled_state() {
        assert!(!remote_control_requested_or_active(
            &ClaudeRemoteControlStatus::disabled()
        ));
        for state in [
            ClaudeRemoteControlLifecycle::Enabling,
            ClaudeRemoteControlLifecycle::Ready,
            ClaudeRemoteControlLifecycle::Connected,
            ClaudeRemoteControlLifecycle::Reconnecting,
            ClaudeRemoteControlLifecycle::Error,
        ] {
            assert!(remote_control_requested_or_active(
                &ClaudeRemoteControlStatus {
                    state,
                    session_url: None,
                    connect_url: None,
                    environment_id: None,
                    detail: None,
                    last_error: None,
                }
            ));
        }
    }

    #[test]
    fn remote_control_turn_restore_and_active_state_track_lifecycle() {
        let status = ClaudeRemoteControlStatus {
            state: ClaudeRemoteControlLifecycle::Connected,
            session_url: None,
            connect_url: None,
            environment_id: None,
            detail: None,
            last_error: None,
        };

        assert!(remote_control_should_restore_for_turn(&status));
        assert!(remote_control_requested_or_active_for_turn(&status));
    }

    #[test]
    fn remote_control_does_not_suppress_claudette_auto_naming_helpers() {
        assert!(should_run_auto_naming(true));
        assert!(should_run_auto_naming(false));
    }

    #[test]
    fn pre_start_remote_control_reenables_after_first_turn_result_only() {
        let mut status = ClaudeRemoteControlStatus {
            state: ClaudeRemoteControlLifecycle::Enabling,
            session_url: None,
            connect_url: None,
            environment_id: None,
            detail: None,
            last_error: None,
        };

        // Cold-enable + first spawn: state=Enabling, was_respawned=true.
        assert!(should_reenable_remote_control_after_turn_result(
            true,
            &status,
            Some(42),
            42,
            true,
        ));
        // PID mismatch (race): no re-enable.
        assert!(!should_reenable_remote_control_after_turn_result(
            true,
            &status,
            Some(43),
            42,
            true,
        ));
        // Restore disabled: no re-enable.
        assert!(!should_reenable_remote_control_after_turn_result(
            false,
            &status,
            Some(42),
            42,
            true,
        ));

        status.state = ClaudeRemoteControlLifecycle::Ready;
        assert!(!should_reenable_remote_control_after_turn_result(
            true,
            &status,
            Some(42),
            42,
            true,
        ));

        status.state = ClaudeRemoteControlLifecycle::Connected;
        assert!(!should_reenable_remote_control_after_turn_result(
            true,
            &status,
            Some(42),
            42,
            true,
        ));

        status.state = ClaudeRemoteControlLifecycle::Reconnecting;
        // Reconnecting + respawned: re-enable.
        assert!(should_reenable_remote_control_after_turn_result(
            true,
            &status,
            Some(42),
            42,
            true,
        ));
        // Reconnecting but reuse (not respawned): NO re-enable. The bridge
        // is already alive in the existing CC; another set_remote_control
        // is at best a no-op and at worst forks the conversation.
        assert!(!should_reenable_remote_control_after_turn_result(
            true,
            &status,
            Some(42),
            42,
            false,
        ));

        status.state = ClaudeRemoteControlLifecycle::Enabling;
        // ping3 reuse path scenario: state happens to be Enabling but the
        // CC was reused — must not fork.
        assert!(!should_reenable_remote_control_after_turn_result(
            true,
            &status,
            Some(42),
            42,
            false,
        ));
    }

    #[test]
    fn alternating_local_remote_local_reuse_keeps_bridge_identity() {
        // Models the user's ping1→ping2(remote)→ping3 sequence at the
        // decision-point level: by the time send_chat_message reaches the
        // post-spawn re-enable check on ping3, the persistent CC was reused
        // (same pid as captured before the turn) and the lifecycle is
        // Connected. should_reenable must be false so set_remote_control(true)
        // is NOT re-issued — the bridge stays attached to the same remote
        // session URL across the alternating turns.
        let connected = ClaudeRemoteControlStatus {
            state: ClaudeRemoteControlLifecycle::Connected,
            session_url: Some("https://claude.ai/code/sess-1".to_string()),
            connect_url: Some("https://claude.ai/code?bridge=env_1".to_string()),
            environment_id: Some("env_1".to_string()),
            detail: None,
            last_error: None,
        };

        // ping3 reuse: same pid, was_respawned=false → no re-enable.
        assert!(!should_reenable_remote_control_after_turn_result(
            true,
            &connected,
            Some(7777),
            7777,
            false,
        ));

        // Sanity: if the same scenario somehow tripped a respawn (e.g.
        // CC died), we DO re-enable so the new CC gets a bridge again —
        // a fork is unavoidable in that case but the alternative is a
        // dead remote panel.
        let after_respawn = ClaudeRemoteControlStatus {
            state: ClaudeRemoteControlLifecycle::Reconnecting,
            ..connected
        };
        assert!(should_reenable_remote_control_after_turn_result(
            true,
            &after_respawn,
            Some(8888),
            8888,
            true,
        ));
    }

    #[test]
    fn remote_control_title_prefers_explicit_session_name() {
        assert_eq!(
            remote_control_title("Fix remote sync", "workspace-name", "ping 1", &[]),
            "Fix remote sync"
        );
        assert_eq!(
            remote_control_title("New chat", "workspace-name", "ping   1", &[]),
            "ping 1"
        );
        assert_eq!(
            remote_control_title("New chat", "workspace-name", "   ", &[]),
            "workspace-name"
        );
    }

    #[test]
    fn remote_control_title_keeps_first_user_prompt_across_respawns() {
        let messages = vec![
            test_chat_message(ChatRole::User, "ping 1"),
            test_chat_message(ChatRole::Assistant, "pong"),
            test_chat_message(ChatRole::User, "ping 2"),
            test_chat_message(ChatRole::Assistant, "pong"),
            test_chat_message(ChatRole::User, "ping 3"),
        ];

        assert_eq!(
            remote_control_title("New chat", "workspace-name", "ping 3", &messages),
            "ping 1"
        );
    }

    #[test]
    fn remote_control_should_defer_drift_teardown_matches_live_states() {
        let mut status = ClaudeRemoteControlStatus {
            state: ClaudeRemoteControlLifecycle::Disabled,
            session_url: None,
            connect_url: None,
            environment_id: None,
            detail: None,
            last_error: None,
        };

        // Disabled / Error: drift teardowns proceed normally.
        assert!(!remote_control_should_defer_drift_teardown_for_turn(
            &status
        ));
        status.state = ClaudeRemoteControlLifecycle::Error;
        assert!(!remote_control_should_defer_drift_teardown_for_turn(
            &status
        ));

        // Live states: defer drift teardowns to keep bridge identity stable.
        for state in [
            ClaudeRemoteControlLifecycle::Enabling,
            ClaudeRemoteControlLifecycle::Ready,
            ClaudeRemoteControlLifecycle::Connected,
            ClaudeRemoteControlLifecycle::Reconnecting,
        ] {
            status.state = state;
            assert!(
                remote_control_should_defer_drift_teardown_for_turn(&status),
                "expected defer for state {state:?}"
            );
        }
    }

    #[test]
    fn remote_control_drift_teardown_defers_for_connected_state() {
        let status = ClaudeRemoteControlStatus {
            state: ClaudeRemoteControlLifecycle::Connected,
            session_url: Some("https://claude.ai/code/sess-1".to_string()),
            connect_url: Some("https://claude.ai/code?bridge=env_1".to_string()),
            environment_id: Some("env_1".to_string()),
            detail: None,
            last_error: None,
        };
        assert!(remote_control_should_defer_drift_teardown_for_turn(&status));
    }

    #[test]
    fn native_compact_intent_detects_literal_slash_compact() {
        // The send pipeline checks this exactly: a native-compaction
        // harness AND the prompt (post @-mention expansion) is literally
        // "/compact". Anything else — whitespace around it is fine, but
        // adding an argument like "/compact foo" is NOT a compact intent
        // and must continue down the normal send_turn path.
        assert!(super::is_native_compact_intent(
            AgentBackendRuntimeHarness::CodexAppServer,
            "/compact",
        ));
        assert!(super::is_native_compact_intent(
            AgentBackendRuntimeHarness::CodexAppServer,
            "  /compact  \n",
        ));
        assert!(!super::is_native_compact_intent(
            AgentBackendRuntimeHarness::CodexAppServer,
            "/compact please",
        ));
        assert!(!super::is_native_compact_intent(
            AgentBackendRuntimeHarness::CodexAppServer,
            "tell me about compaction",
        ));
    }

    #[test]
    fn native_compact_intent_excludes_claude_code() {
        // Claude Code interprets the literal `/compact` natively; we
        // must NOT swap in start_compact for it.
        assert!(!super::is_native_compact_intent(
            AgentBackendRuntimeHarness::ClaudeCode,
            "/compact",
        ));
    }
}
