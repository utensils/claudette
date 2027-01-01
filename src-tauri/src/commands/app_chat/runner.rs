//! Ephemeral agent runner for Claudette Chat.
//!
//! Spawns a read-only agent session in `<db_dir>/app-chat-cwd` (never a git
//! repo, no checkpoints, no env-provider plugins, no repository MCP servers)
//! with `additional_dirs` set to all existing registered repository paths and
//! the dedicated Claudette Chat MCP server injected via [`AppChatBridgeSink`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use tauri::{AppHandle, Manager};

use claudette::agent::{
    self, AcpPermissionLevel, AcpSession, AcpSessionOptions, AgentEvent, AgentSession,
    AgentSettings, AntigravityAcpOptions, AntigravityAcpSession, AntigravityPermissionLevel,
    ClaudeCodeHarness, CodexAppServerOptions, CodexAppServerSession, CodexPermissionLevel,
    ControlRequestInner, Delta, InnerStreamEvent, PersistentSessionStart, StartContentBlock,
    StreamEvent, UserContentBlock, UserMessageContent, normalize_codex_reasoning_effort,
};
use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::agent_mcp::bridge::McpBridgeSession;
use claudette::agent_mcp::launch::{self, ServerFeatures};
use claudette::app_chat::{AppChatContext, AppChatMessage, AppChatToolCall, prompt};
use claudette::chat::{extract_assistant_text, extract_event_thinking};
use claudette::db::Database;
use claudette::permissions::app_chat_allowed_tools;

use super::sink::AppChatBridgeSink;
use super::{
    AppChatPendingPermission, AppChatPendingQuestion, emit_delta, emit_state_updated, now_rfc3339,
};
use crate::state::AppState;

/// Decision for a CLI `control_request: can_use_tool` in Claudette Chat.
#[derive(Debug, PartialEq)]
pub(crate) enum AppChatControlDecision {
    /// Surface as an interactive question card and wait for `app_chat_submit_answer`.
    AskUser { questions: Value },
    /// Immediately send a `control_response` (`allow` or `deny`).
    Respond(Value),
}

/// Evaluate a `can_use_tool` control request under Claudette Chat's strict
/// read-only + `claudette_*` MCP allowlist policy.
pub(crate) fn evaluate_app_chat_control_request(
    allowed_tools: &[String],
    tool_name: &str,
    tool_input: &Value,
) -> AppChatControlDecision {
    if tool_name == "AskUserQuestion" {
        let questions = tool_input
            .get("questions")
            .cloned()
            .unwrap_or_else(|| tool_input.clone());
        return AppChatControlDecision::AskUser { questions };
    }

    if allowed_tools.iter().any(|allowed| allowed == tool_name) {
        return AppChatControlDecision::Respond(serde_json::json!({
            "behavior": "allow",
            "updatedInput": tool_input,
        }));
    }

    AppChatControlDecision::Respond(serde_json::json!({
        "behavior": "deny",
        "message": format!(
            "{tool_name} is not permitted in Claudette Chat. Claudette Chat is read-only and configures Claudette via claudette_* MCP tools."
        ),
    }))
}

fn app_chat_cwd(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("app-chat-cwd")
}

fn build_app_chat_mcp_config(bridge: &McpBridgeSession) -> Result<String, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("current_exe: {e}"))?
        .to_string_lossy()
        .to_string();
    let mut entry = launch::server_entry(
        &exe,
        bridge.handle(),
        ServerFeatures {
            interaction: true,
            documents: false,
        },
    );
    launch::set_app_chat(&mut entry, true);
    launch::set_rich_blocks(&mut entry, true);
    launch::merge_into_mcp_config(None, entry)
}

fn build_session_hash(
    backend_hash: &str,
    model: Option<&str>,
    thinking_enabled: bool,
    effort: Option<&str>,
    additional_dirs: &[String],
) -> String {
    format!(
        "{backend_hash}|model:{}|thinking:{thinking_enabled}|effort:{}|dirs:{}",
        model.unwrap_or(""),
        effort.unwrap_or(""),
        additional_dirs.join("\u{1f}")
    )
}

async fn start_app_chat_session(
    cwd: &Path,
    session_id: &str,
    allowed_tools: &[String],
    system_prompt: &str,
    settings: &AgentSettings,
) -> Result<Arc<AgentSession>, String> {
    match settings.backend_runtime.harness {
        AgentBackendRuntimeHarness::ClaudeCode => {
            let started = ClaudeCodeHarness::start_persistent(PersistentSessionStart {
                working_dir: cwd,
                session_id,
                is_resume: false,
                allowed_tools,
                custom_instructions: Some(system_prompt),
                settings,
                workspace_env: None,
                resolved_env: None,
                agent_identity: None,
            })
            .await?;
            Ok(Arc::new(AgentSession::from_claude_code(started)))
        }
        AgentBackendRuntimeHarness::CodexAppServer => {
            let started = CodexAppServerSession::start_with_options(
                cwd,
                env!("CARGO_PKG_VERSION"),
                CodexAppServerOptions {
                    model: settings.model.clone(),
                    permission_level: CodexPermissionLevel::Readonly,
                    review_post_url: None,
                    plan_mode: false,
                    fast_mode: false,
                    reasoning_effort: normalize_codex_reasoning_effort(settings.effort.as_deref()),
                    resume_thread_id: None,
                    custom_instructions: Some(system_prompt.to_string()),
                    additional_dirs: settings.additional_dirs.clone(),
                    mcp_config: settings.mcp_config.clone(),
                    workspace_env: None,
                    resolved_env: None,
                    agent_identity: None,
                    probe_mode: false,
                },
            )
            .await?;
            Ok(Arc::new(AgentSession::from_codex_app_server(started)))
        }
        AgentBackendRuntimeHarness::AntigravityAcp => {
            let started = AntigravityAcpSession::start_with_options(
                cwd,
                env!("CARGO_PKG_VERSION"),
                AntigravityAcpOptions {
                    model: settings.model.clone(),
                    permission_level: AntigravityPermissionLevel::Readonly,
                    review_session: false,
                    plan_mode: false,
                    reasoning_effort: settings.effort.clone(),
                    resume_session_id: None,
                    custom_instructions: Some(system_prompt.to_string()),
                    additional_dirs: settings.additional_dirs.clone(),
                    mcp_config: settings.mcp_config.clone(),
                    workspace_env: None,
                    resolved_env: None,
                    agent_identity: None,
                    probe_mode: false,
                },
            )
            .await?;
            Ok(Arc::new(AgentSession::from_antigravity_acp(started)))
        }
        AgentBackendRuntimeHarness::Acp => {
            let program = settings
                .backend_runtime
                .acp_command
                .as_deref()
                .map(PathBuf::from);
            let started = AcpSession::start_with_options(
                cwd,
                env!("CARGO_PKG_VERSION"),
                AcpSessionOptions {
                    program,
                    args: settings.backend_runtime.acp_args.clone(),
                    dialect: settings.backend_runtime.acp_dialect,
                    agent_label: settings.backend_runtime.acp_label.clone(),
                    harness_name: Some("acp".to_string()),
                    model: settings.model.clone(),
                    permission_level: AcpPermissionLevel::Readonly,
                    review_session: false,
                    plan_mode: false,
                    reasoning_effort: settings.effort.clone(),
                    resume_session_id: None,
                    custom_instructions: Some(system_prompt.to_string()),
                    additional_dirs: settings.additional_dirs.clone(),
                    mcp_config: settings.mcp_config.clone(),
                    workspace_env: None,
                    resolved_env: None,
                    agent_identity: None,
                    probe_mode: false,
                },
            )
            .await?;
            Ok(Arc::new(AgentSession::from_acp(started)))
        }
    }
}

fn tool_result_content_text(content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_string();
    }
    if let Some(items) = content.as_array() {
        return items
            .iter()
            .filter_map(|item| {
                item.as_str()
                    .or_else(|| item.get("text").and_then(Value::as_str))
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    content.to_string()
}

/// Send a user prompt into the ephemeral Claudette Chat session, spawning or
/// reusing its persistent read-only agent subprocess and streaming events back
/// to the webview.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn send_message(
    content: String,
    context: Option<AppChatContext>,
    backend_id: Option<String>,
    model: Option<String>,
    thinking_enabled: Option<bool>,
    effort: Option<String>,
    app: AppHandle,
    state: &AppState,
) -> Result<(), String> {
    if content.trim().is_empty() {
        return Err("Message content must not be empty".to_string());
    }

    let cwd = app_chat_cwd(&state.db_path);
    std::fs::create_dir_all(&cwd)
        .map_err(|e| format!("Failed to create app-chat working directory: {e}"))?;

    let (repos, resolved_backend_id, resolved_model) = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        let repos = db.list_repositories().map_err(|e| e.to_string())?;
        let (bid, mdl) = crate::commands::agent_backends::resolve_backend_request_defaults(
            &db,
            backend_id.as_deref(),
            model.as_deref(),
        )?;
        (repos, bid, mdl)
    };

    let backend_runtime = crate::commands::agent_backends::resolve_backend_runtime(
        state,
        resolved_backend_id.as_deref(),
        resolved_model.as_deref(),
    )
    .await?;

    let additional_dirs: Vec<String> = repos
        .iter()
        .filter(|r| Path::new(&r.path).is_dir())
        .map(|r| r.path.clone())
        .collect();
    let repo_summary: Vec<(String, String, String)> = repos
        .iter()
        .map(|r| (r.id.clone(), r.name.clone(), r.path.clone()))
        .collect();

    let thinking_on = thinking_enabled.unwrap_or(false);
    let runtime_hash = build_session_hash(
        &backend_runtime.hash,
        resolved_model.as_deref(),
        thinking_on,
        effort.as_deref(),
        &additional_dirs,
    );

    // Record the user message, check busy state, and inspect reusable session.
    let (effective_context, reusable_session, stale_pid_to_stop, turn_gen, snapshot_after_user) = {
        let mut app_chat = state.app_chat.write().await;
        if app_chat.status == "running" && app_chat.active_pid.is_some() {
            return Err(
                "Claudette Chat is already running a turn. Stop it first or wait for it to finish."
                    .to_string(),
            );
        }

        if context.is_some() {
            app_chat.last_context = context;
        }
        let effective_context = app_chat.last_context.clone();

        app_chat.messages.push(AppChatMessage {
            id: uuid::Uuid::new_v4().to_string(),
            role: "user".to_string(),
            content: content.clone(),
            thinking: None,
            tool_calls: Vec::new(),
            created_at: now_rfc3339(),
        });
        app_chat.error = None;
        app_chat.streaming_text.clear();
        app_chat.streaming_thinking.clear();
        app_chat.active_tool_calls.clear();
        app_chat.pending_question = None;
        app_chat.pending_permission = None;
        app_chat.status = "running".to_string();

        let (reusable, stale_pid) = if app_chat.persistent_session.is_some()
            && app_chat.session_backend_hash == runtime_hash
        {
            (app_chat.persistent_session.clone(), None)
        } else {
            let stale = app_chat
                .persistent_session
                .take()
                .map(|ps| ps.pid())
                .or(app_chat.active_pid.take());
            app_chat.mcp_bridge = None;
            app_chat.session_backend_hash.clear();
            (None, stale)
        };

        let current_gen = app_chat.turn_generation;
        (
            effective_context,
            reusable,
            stale_pid,
            current_gen,
            app_chat.snapshot(),
        )
    };

    emit_state_updated(&app, &snapshot_after_user);

    if let Some(pid) = stale_pid_to_stop {
        let _ = agent::stop_agent_graceful(pid).await;
    }

    let system_prompt = prompt::build_system_prompt(effective_context.as_ref(), &repo_summary);
    let allowed_tools = app_chat_allowed_tools();

    // Try reusing the existing persistent session first.
    let mut active_session: Option<(Arc<AgentSession>, Option<Arc<McpBridgeSession>>)> = None;
    let mut turn_handle = None;

    if let Some(ps) = reusable_session {
        let msg_uuid = uuid::Uuid::new_v4().to_string();
        match ps.send_turn_with_uuid(&content, &[], &msg_uuid).await {
            Ok(handle) => {
                active_session = Some((ps, None));
                turn_handle = Some(handle);
            }
            Err(err) => {
                tracing::warn!(
                    target: "claudette::app_chat",
                    pid = ps.pid(),
                    error = %err,
                    "reusable Claudette Chat session failed; spawning a fresh session"
                );
                let _ = agent::stop_agent(ps.pid()).await;
                let mut app_chat = state.app_chat.write().await;
                if app_chat.turn_generation == turn_gen {
                    app_chat.persistent_session = None;
                    app_chat.mcp_bridge = None;
                    app_chat.active_pid = None;
                    app_chat.session_backend_hash.clear();
                }
            }
        }
    }

    if turn_handle.is_none() {
        let sink = Arc::new(AppChatBridgeSink {
            app: app.clone(),
            db_path: state.db_path.clone(),
        });
        let bridge = match McpBridgeSession::start(sink).await {
            Ok(b) => Arc::new(b),
            Err(err) => {
                return Err(record_startup_error(&app, state, turn_gen, err).await);
            }
        };
        let mcp_config = match build_app_chat_mcp_config(&bridge) {
            Ok(cfg) => cfg,
            Err(err) => {
                return Err(record_startup_error(&app, state, turn_gen, err).await);
            }
        };
        let agent_settings = AgentSettings {
            model: resolved_model,
            fast_mode: false,
            thinking_enabled: thinking_on,
            plan_mode: false,
            effort,
            chrome_enabled: false,
            mcp_config: Some(mcp_config),
            disable_1m_context: false,
            team_agent_session_tabs_enabled: false,
            backend_runtime,
            hook_bridge: None,
            extra_claude_flags: Vec::new(),
            review_session: false,
            additional_dirs,
            claude_artifact_opt_in: false,
            session_rules: None,
        };

        // Always start a fresh CLI session UUID when spawning a new process so
        // Claude CLI never fails trying to reuse an existing session ID.
        let spawn_sid = uuid::Uuid::new_v4().to_string();

        let ps = match start_app_chat_session(
            &cwd,
            &spawn_sid,
            &allowed_tools,
            &system_prompt,
            &agent_settings,
        )
        .await
        {
            Ok(ps) => ps,
            Err(raw_err) => {
                let friendly = crate::missing_cli::handle_err(&app, &raw_err).unwrap_or(raw_err);
                return Err(record_startup_error(&app, state, turn_gen, friendly).await);
            }
        };

        let msg_uuid = uuid::Uuid::new_v4().to_string();
        let handle = match ps.send_turn_with_uuid(&content, &[], &msg_uuid).await {
            Ok(handle) => handle,
            Err(err) => {
                let _ = agent::stop_agent(ps.pid()).await;
                return Err(record_startup_error(&app, state, turn_gen, err).await);
            }
        };

        active_session = Some((ps, Some(bridge)));
        turn_handle = Some(handle);
    }

    let (ps, maybe_new_bridge) = active_session.expect("active_session set above");
    let handle = turn_handle.expect("turn_handle set above");
    let spawned_pid = ps.pid();

    {
        let mut app_chat = state.app_chat.write().await;
        if app_chat.turn_generation != turn_gen {
            // Reset or stop raced with startup — kill the newly started child.
            drop(app_chat);
            let _ = agent::stop_agent(spawned_pid).await;
            return Ok(());
        }
        app_chat.persistent_session = Some(ps.clone());
        if let Some(bridge) = maybe_new_bridge {
            app_chat.mcp_bridge = Some(bridge);
        }
        app_chat.active_pid = Some(spawned_pid);
        app_chat.session_backend_hash = runtime_hash;
        app_chat.turn_count = app_chat.turn_count.saturating_add(1);
    }

    let mut rx = handle.event_rx;
    let app_for_task = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut tool_input_buffers: HashMap<usize, (String, String)> = HashMap::new();
        let mut assistant_text_parts: Vec<String> = Vec::new();
        let mut assistant_thinking_parts: Vec<String> = Vec::new();
        let mut saw_text_delta_in_step = false;
        let mut saw_thinking_delta_in_step = false;
        let mut need_text_separator = false;
        let mut stderr_lines: Vec<String> = Vec::new();
        let mut finalized = false;

        while let Some(event) = rx.recv().await {
            let state = app_for_task.state::<AppState>();

            // Bail early if stop/reset superseded this turn.
            {
                let app_chat = state.app_chat.read().await;
                if app_chat.turn_generation != turn_gen {
                    return;
                }
            }

            if let AgentEvent::Stderr(line) = &event {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    stderr_lines.push(trimmed.to_string());
                }
                continue;
            }

            // 1. Control requests (permissions & AskUserQuestion).
            if let AgentEvent::Stream(StreamEvent::ControlRequest {
                request_id,
                request:
                    ControlRequestInner::CanUseTool {
                        tool_name,
                        tool_use_id,
                        input,
                        ..
                    },
            }) = &event
            {
                match evaluate_app_chat_control_request(&allowed_tools, tool_name, input) {
                    AppChatControlDecision::AskUser { questions } => {
                        let snapshot = {
                            let mut app_chat = state.app_chat.write().await;
                            if app_chat.turn_generation != turn_gen {
                                return;
                            }
                            app_chat.status = "needs_attention".to_string();
                            app_chat.pending_question = Some(AppChatPendingQuestion::of_control(
                                tool_use_id,
                                questions,
                                input,
                            ));
                            app_chat.pending_permission = Some(AppChatPendingPermission::Cli {
                                request_id: request_id.clone(),
                                tool_use_id: tool_use_id.clone(),
                                original_input: input.clone(),
                            });
                            app_chat.snapshot()
                        };
                        emit_state_updated(&app_for_task, &snapshot);
                    }
                    AppChatControlDecision::Respond(response) => {
                        if let Err(err) = ps.send_control_response(request_id, response).await {
                            tracing::warn!(
                                target: "claudette::app_chat",
                                tool_name = %tool_name,
                                error = %err,
                                "failed to send control_response in Claudette Chat"
                            );
                        }
                    }
                }
                continue;
            }

            // 2. Streaming deltas & tool-call lifecycle.
            if let AgentEvent::Stream(StreamEvent::Stream { event: inner }) = &event {
                match inner {
                    InnerStreamEvent::ContentBlockStart {
                        index,
                        content_block: Some(StartContentBlock::ToolUse { id, name, input }),
                    } => {
                        tool_input_buffers.insert(*index, (id.clone(), String::new()));
                        let snapshot = {
                            let mut app_chat = state.app_chat.write().await;
                            if app_chat.turn_generation != turn_gen {
                                return;
                            }
                            if let Some(existing) = app_chat
                                .active_tool_calls
                                .iter_mut()
                                .find(|tc| tc.tool_use_id == *id)
                            {
                                existing.name = name.clone();
                                if let Some(val) = input {
                                    existing.input = val.clone();
                                }
                                existing.status = "running".to_string();
                            } else {
                                app_chat.active_tool_calls.push(AppChatToolCall {
                                    tool_use_id: id.clone(),
                                    name: name.clone(),
                                    input: input.clone().unwrap_or(Value::Null),
                                    output: None,
                                    is_error: false,
                                    status: "running".to_string(),
                                });
                            }
                            app_chat.snapshot()
                        };
                        emit_state_updated(&app_for_task, &snapshot);
                    }
                    InnerStreamEvent::ContentBlockDelta { index, delta } => match delta {
                        Delta::Text { text } if !text.is_empty() => {
                            let mut chunk = String::new();
                            let mut app_chat = state.app_chat.write().await;
                            if app_chat.turn_generation != turn_gen {
                                return;
                            }
                            if need_text_separator
                                && !app_chat.streaming_text.is_empty()
                                && !app_chat.streaming_text.ends_with('\n')
                                && !text.starts_with('\n')
                            {
                                chunk.push_str("\n\n");
                            }
                            need_text_separator = false;
                            chunk.push_str(text);
                            app_chat.streaming_text.push_str(&chunk);
                            saw_text_delta_in_step = true;
                            drop(app_chat);
                            emit_delta(&app_for_task, "text", chunk);
                        }
                        Delta::Thinking { thinking } if !thinking.is_empty() => {
                            let mut app_chat = state.app_chat.write().await;
                            if app_chat.turn_generation != turn_gen {
                                return;
                            }
                            app_chat.streaming_thinking.push_str(thinking);
                            saw_thinking_delta_in_step = true;
                            drop(app_chat);
                            emit_delta(&app_for_task, "thinking", thinking.clone());
                        }
                        Delta::InputJson {
                            partial_json: Some(part),
                        }
                        | Delta::ToolUse {
                            partial_json: Some(part),
                        } => {
                            if let Some((_, buf)) = tool_input_buffers.get_mut(index) {
                                buf.push_str(part);
                            }
                        }
                        _ => {}
                    },
                    InnerStreamEvent::ContentBlockStop { index } => {
                        if let Some((tool_use_id, raw_json)) = tool_input_buffers.remove(index)
                            && !raw_json.trim().is_empty()
                            && let Ok(parsed) = serde_json::from_str::<Value>(&raw_json)
                        {
                            let snapshot = {
                                let mut app_chat = state.app_chat.write().await;
                                if app_chat.turn_generation != turn_gen {
                                    return;
                                }
                                if let Some(tc) = app_chat
                                    .active_tool_calls
                                    .iter_mut()
                                    .find(|tc| tc.tool_use_id == tool_use_id)
                                {
                                    tc.input = parsed;
                                }
                                app_chat.snapshot()
                            };
                            emit_state_updated(&app_for_task, &snapshot);
                        }
                    }
                    _ => {}
                }
                continue;
            }

            // 3. Tool results returned to the model.
            if let AgentEvent::Stream(StreamEvent::User { message, .. }) = &event
                && let UserMessageContent::Blocks(blocks) = &message.content
            {
                let mut updated_any = false;
                let snapshot = {
                    let mut app_chat = state.app_chat.write().await;
                    if app_chat.turn_generation != turn_gen {
                        return;
                    }
                    for block in blocks {
                        if let UserContentBlock::ToolResult {
                            tool_use_id,
                            content,
                            is_error,
                        } = block
                            && let Some(tc) = app_chat
                                .active_tool_calls
                                .iter_mut()
                                .find(|tc| tc.tool_use_id == *tool_use_id)
                        {
                            let err_flag = is_error.unwrap_or(false);
                            tc.output = Some(tool_result_content_text(content));
                            tc.is_error = err_flag;
                            tc.status = if err_flag {
                                "error".to_string()
                            } else {
                                "done".to_string()
                            };
                            updated_any = true;
                        }
                    }
                    updated_any.then(|| app_chat.snapshot())
                };
                if let Some(snap) = snapshot {
                    emit_state_updated(&app_for_task, &snap);
                }
                continue;
            }

            // 4. Complete Assistant message steps (covers non-delta harnesses
            //    and records clean separation across tool-calling steps).
            if let AgentEvent::Stream(stream @ StreamEvent::Assistant { message, .. }) = &event
                && !stream.is_subagent_message()
            {
                let text = extract_assistant_text(message);
                let thinking = extract_event_thinking(message);
                if !text.is_empty() {
                    assistant_text_parts.push(text.clone());
                    if !saw_text_delta_in_step {
                        let mut chunk = String::new();
                        let mut app_chat = state.app_chat.write().await;
                        if app_chat.turn_generation != turn_gen {
                            return;
                        }
                        if !app_chat.streaming_text.is_empty()
                            && !app_chat.streaming_text.ends_with('\n')
                            && !text.starts_with('\n')
                        {
                            chunk.push_str("\n\n");
                        }
                        chunk.push_str(&text);
                        app_chat.streaming_text.push_str(&chunk);
                        drop(app_chat);
                        emit_delta(&app_for_task, "text", chunk);
                    }
                    need_text_separator = true;
                }
                if let Some(th) = thinking
                    && !th.is_empty()
                {
                    assistant_thinking_parts.push(th.clone());
                    if !saw_thinking_delta_in_step {
                        let mut app_chat = state.app_chat.write().await;
                        if app_chat.turn_generation != turn_gen {
                            return;
                        }
                        app_chat.streaming_thinking.push_str(&th);
                        drop(app_chat);
                        emit_delta(&app_for_task, "thinking", th);
                    }
                }
                saw_text_delta_in_step = false;
                saw_thinking_delta_in_step = false;
                continue;
            }

            // 5. Turn result -> finalize assistant message & return to idle.
            if let AgentEvent::Stream(StreamEvent::Result {
                subtype,
                is_error,
                result,
                ..
            }) = &event
            {
                let errored = is_error.unwrap_or(false) || subtype != "success";
                let snapshot = {
                    let mut app_chat = state.app_chat.write().await;
                    if app_chat.turn_generation != turn_gen {
                        return;
                    }
                    let final_text = if !app_chat.streaming_text.is_empty() {
                        std::mem::take(&mut app_chat.streaming_text)
                    } else if !assistant_text_parts.is_empty() {
                        assistant_text_parts.join("\n\n")
                    } else if !errored {
                        result.clone().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let final_thinking = if !app_chat.streaming_thinking.is_empty() {
                        Some(std::mem::take(&mut app_chat.streaming_thinking))
                    } else if !assistant_thinking_parts.is_empty() {
                        Some(assistant_thinking_parts.join("\n\n"))
                    } else {
                        None
                    };
                    let mut tool_calls = std::mem::take(&mut app_chat.active_tool_calls);
                    for tc in &mut tool_calls {
                        if tc.status == "running" {
                            tc.status = if errored {
                                "error".to_string()
                            } else {
                                "done".to_string()
                            };
                        }
                    }

                    if !final_text.is_empty() || final_thinking.is_some() || !tool_calls.is_empty()
                    {
                        app_chat.messages.push(AppChatMessage {
                            id: uuid::Uuid::new_v4().to_string(),
                            role: "assistant".to_string(),
                            content: final_text,
                            thinking: final_thinking,
                            tool_calls,
                            created_at: now_rfc3339(),
                        });
                    }
                    if errored {
                        let msg = result
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .or_else(|| (!stderr_lines.is_empty()).then(|| stderr_lines.join("\n")))
                            .unwrap_or_else(|| format!("Turn failed ({subtype})"));
                        app_chat.error = Some(msg);
                        // Tear down persistent session after error so the next
                        // turn starts cleanly.
                        app_chat.persistent_session = None;
                        app_chat.mcp_bridge = None;
                        app_chat.session_backend_hash.clear();
                    }
                    app_chat.active_pid = None;
                    app_chat.pending_question = None;
                    app_chat.pending_permission = None;
                    app_chat.status = "idle".to_string();
                    app_chat.snapshot()
                };
                emit_state_updated(&app_for_task, &snapshot);
                finalized = true;
                break;
            }

            // 6. Subprocess exited unexpectedly during turn.
            if let AgentEvent::ProcessExited(code) = &event {
                let snapshot = {
                    let mut app_chat = state.app_chat.write().await;
                    if app_chat.turn_generation != turn_gen {
                        return;
                    }
                    app_chat.persistent_session = None;
                    app_chat.mcp_bridge = None;
                    app_chat.active_pid = None;
                    app_chat.session_backend_hash.clear();
                    app_chat.pending_question = None;
                    app_chat.pending_permission = None;

                    if !finalized {
                        let partial_text = std::mem::take(&mut app_chat.streaming_text);
                        let partial_thinking = std::mem::take(&mut app_chat.streaming_thinking);
                        let mut tool_calls = std::mem::take(&mut app_chat.active_tool_calls);
                        for tc in &mut tool_calls {
                            if tc.status == "running" {
                                tc.status = "error".to_string();
                            }
                        }
                        if !partial_text.is_empty() || !tool_calls.is_empty() {
                            app_chat.messages.push(AppChatMessage {
                                id: uuid::Uuid::new_v4().to_string(),
                                role: "assistant".to_string(),
                                content: partial_text,
                                thinking: (!partial_thinking.is_empty())
                                    .then_some(partial_thinking),
                                tool_calls,
                                created_at: now_rfc3339(),
                            });
                        }
                        if *code != Some(0) {
                            let detail = if !stderr_lines.is_empty() {
                                stderr_lines.join("\n")
                            } else {
                                format!("Claudette Chat agent exited unexpectedly (code: {code:?})")
                            };
                            app_chat.error = Some(detail);
                        }
                        app_chat.status = "idle".to_string();
                        finalized = true;
                    }
                    app_chat.snapshot()
                };
                emit_state_updated(&app_for_task, &snapshot);
                break;
            }
        }

        // Stream ended without Result or ProcessExited.
        if !finalized {
            let state = app_for_task.state::<AppState>();
            let snapshot = {
                let mut app_chat = state.app_chat.write().await;
                if app_chat.turn_generation != turn_gen {
                    return;
                }
                let text = std::mem::take(&mut app_chat.streaming_text);
                let thinking = std::mem::take(&mut app_chat.streaming_thinking);
                let tool_calls = std::mem::take(&mut app_chat.active_tool_calls);
                if !text.is_empty() || !tool_calls.is_empty() {
                    app_chat.messages.push(AppChatMessage {
                        id: uuid::Uuid::new_v4().to_string(),
                        role: "assistant".to_string(),
                        content: text,
                        thinking: (!thinking.is_empty()).then_some(thinking),
                        tool_calls,
                        created_at: now_rfc3339(),
                    });
                }
                app_chat.active_pid = None;
                app_chat.pending_question = None;
                app_chat.pending_permission = None;
                app_chat.status = "idle".to_string();
                app_chat.snapshot()
            };
            emit_state_updated(&app_for_task, &snapshot);
        }
    });

    Ok(())
}

async fn record_startup_error(
    app: &AppHandle,
    state: &AppState,
    turn_gen: u64,
    err: String,
) -> String {
    let snapshot = {
        let mut app_chat = state.app_chat.write().await;
        if app_chat.turn_generation == turn_gen {
            app_chat.status = "idle".to_string();
            app_chat.active_pid = None;
            app_chat.persistent_session = None;
            app_chat.mcp_bridge = None;
            app_chat.session_backend_hash.clear();
            app_chat.error = Some(err.clone());
            Some(app_chat.snapshot())
        } else {
            None
        }
    };
    if let Some(snap) = snapshot {
        emit_state_updated(app, &snap);
    }
    err
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn control_request_policy_allows_readonly_and_mcp_surfaces_ask_and_denies_writes() {
        let allowed = app_chat_allowed_tools();

        // Read-only tools are auto-allowed.
        for tool in [
            "Read",
            "Glob",
            "Grep",
            "mcp__claudette__ask_user",
            "mcp__claudette__claudette_list_settings",
            "mcp__claudette__claudette_update_setting",
            "mcp__claudette__claudette_propose_factory",
        ] {
            let input = json!({ "path": "Cargo.toml" });
            match evaluate_app_chat_control_request(&allowed, tool, &input) {
                AppChatControlDecision::Respond(resp) => {
                    assert_eq!(resp["behavior"], "allow", "expected allow for {tool}");
                    assert_eq!(resp["updatedInput"], input);
                }
                other => panic!("expected Respond(allow) for {tool}, got {other:?}"),
            }
        }

        // AskUserQuestion routes to interactive question flow.
        let q_input = json!({ "questions": [{ "question": "Proceed?" }] });
        match evaluate_app_chat_control_request(&allowed, "AskUserQuestion", &q_input) {
            AppChatControlDecision::AskUser { questions } => {
                assert_eq!(questions[0]["question"], "Proceed?");
            }
            other => panic!("expected AskUser, got {other:?}"),
        }

        // Write & shell tools are strictly denied.
        for forbidden in [
            "Bash",
            "Edit",
            "Write",
            "MultiEdit",
            "NotebookEdit",
            "PowerShell",
        ] {
            let input = json!({ "command": "rm -rf /" });
            match evaluate_app_chat_control_request(&allowed, forbidden, &input) {
                AppChatControlDecision::Respond(resp) => {
                    assert_eq!(resp["behavior"], "deny", "expected deny for {forbidden}");
                    assert!(
                        resp["message"]
                            .as_str()
                            .is_some_and(|m| m.contains("read-only")),
                        "deny message should explain read-only policy"
                    );
                }
                other => panic!("expected Respond(deny) for {forbidden}, got {other:?}"),
            }
        }
    }
}
