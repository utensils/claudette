//! Antigravity dialect wrapper over the generic Agent Client Protocol client
//! ([`crate::agent::acp`]).
//!
//! Keeps Antigravity-specific subprocess hygiene, model listing parser,
//! empty-output retry notice detection, and Google Cloud Code Assist error
//! formatting isolated from the generic ACP v1 protocol implementation.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::Value;
use tokio::sync::broadcast;

use crate::agent_backend::AgentBackendModel;

use super::acp::{AcpDialect, AcpSession, AcpSessionOptions, format_acp_rpc_error_for_dialect};
use super::{AgentEvent, FileAttachment, TurnHandle};

pub use super::acp::{
    AcpPermissionLevel as AntigravityPermissionLevel, AcpRpcError, AcpRpcErrorBody, AcpRpcId,
    AcpRpcMessage, AcpRpcNotification, AcpRpcRequest, AcpRpcResponse, AcpRpcServerResponse,
    acp_mcp_servers_from_claude_config, acp_server_request_to_control_event,
    build_acp_approval_response_payload as build_antigravity_approval_response_payload,
    build_acp_approval_response_payload_with_option as build_antigravity_approval_response_payload_with_option,
    build_acp_initialize_request, build_acp_prompt_blocks,
    build_acp_server_response_from_control_response,
    build_acp_user_input_response_payload as build_antigravity_user_input_response_payload,
    extract_acp_tool_output, is_acp_control_input as is_antigravity_acp_control_input,
    normalize_acp_reasoning_effort as normalize_antigravity_reasoning_effort,
    normalize_acp_tool_input, split_level_suffix as split_antigravity_level_suffix,
};

/// Default context window reported by Antigravity Gemini models (1 MiB tokens).
pub const ANTIGRAVITY_DEFAULT_CONTEXT_WINDOW: u32 = 1_048_576;

pub const ANTIGRAVITY_AUTH_REQUIRED_MESSAGE: &str = "Antigravity is not authenticated. Run /login (or `agy acp --login` in a terminal), then send the message again.";

#[derive(Debug, Clone)]
pub struct AntigravityAcpOptions {
    pub model: Option<String>,
    pub permission_level: AntigravityPermissionLevel,
    /// A factory reviewer (the `review` level): the host answers its
    /// permission requests itself ([`crate::agent::review_gate`]).
    pub review_session: bool,
    pub plan_mode: bool,
    pub reasoning_effort: Option<String>,
    pub resume_session_id: Option<String>,
    pub custom_instructions: Option<String>,
    pub additional_dirs: Vec<String>,
    pub mcp_config: Option<String>,
    pub workspace_env: Option<crate::env::WorkspaceEnv>,
    pub resolved_env: Option<crate::env_provider::ResolvedEnv>,
    /// Chat identity for `claudette agent run`; `None` clears inherited vars.
    pub agent_identity: Option<crate::child_run::AgentIdentity>,
    /// Short-lived connectivity probe mode: skips `--dangerously-skip-permissions`
    /// and never creates a session.
    pub probe_mode: bool,
}

impl Default for AntigravityAcpOptions {
    fn default() -> Self {
        Self {
            model: None,
            permission_level: AntigravityPermissionLevel::Readonly,
            review_session: false,
            plan_mode: false,
            reasoning_effort: None,
            resume_session_id: None,
            custom_instructions: None,
            additional_dirs: Vec::new(),
            mcp_config: None,
            workspace_env: None,
            resolved_env: None,
            agent_identity: None,
            probe_mode: false,
        }
    }
}

impl From<AntigravityAcpOptions> for AcpSessionOptions {
    fn from(opts: AntigravityAcpOptions) -> Self {
        Self {
            program: None,
            args: Vec::new(),
            dialect: AcpDialect::Antigravity,
            agent_label: Some("Antigravity".to_string()),
            harness_name: Some("antigravity".to_string()),
            model: opts.model,
            permission_level: opts.permission_level,
            review_session: opts.review_session,
            plan_mode: opts.plan_mode,
            reasoning_effort: opts.reasoning_effort,
            resume_session_id: opts.resume_session_id,
            custom_instructions: opts.custom_instructions,
            additional_dirs: opts.additional_dirs,
            mcp_config: opts.mcp_config,
            workspace_env: opts.workspace_env,
            resolved_env: opts.resolved_env,
            agent_identity: opts.agent_identity,
            probe_mode: opts.probe_mode,
        }
    }
}

/// Persistent Antigravity ACP session (`agy acp`), backed by [`AcpSession`].
pub struct AntigravityAcpSession(AcpSession);

impl AntigravityAcpSession {
    pub async fn start_with_options(
        working_dir: &Path,
        client_version: &str,
        options: AntigravityAcpOptions,
    ) -> Result<Self, String> {
        AcpSession::start_with_options(working_dir, client_version, options.into())
            .await
            .map(Self)
    }

    #[doc(hidden)]
    pub fn new_for_test(pid: u32) -> Self {
        Self(AcpSession::new_for_test(pid, AcpDialect::Antigravity))
    }

    pub fn pid(&self) -> u32 {
        self.0.pid()
    }

    pub(super) fn child_control_replay(&self) -> super::ChildControlReplay {
        self.0.child_control_replay()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AgentEvent> {
        self.0.subscribe()
    }

    pub async fn agent_version(&self) -> Option<String> {
        self.0.agent_version().await
    }

    pub async fn available_commands(&self) -> Vec<super::acp::AcpSlashCommand> {
        self.0.available_commands().await
    }

    pub async fn update_session_config(
        &self,
        model: Option<&str>,
        effort: Option<&str>,
        permission_level: AntigravityPermissionLevel,
        plan_mode: bool,
    ) -> Result<(), String> {
        self.0
            .update_session_config(model, effort, permission_level, plan_mode)
            .await
    }

    pub async fn list_sessions_probe(&self) -> Result<(), String> {
        self.0.list_sessions_probe().await
    }

    pub async fn send_turn(
        &self,
        prompt: &str,
        attachments: &[FileAttachment],
    ) -> Result<TurnHandle, String> {
        self.0.send_turn(prompt, attachments).await
    }

    pub async fn interrupt_turn(&self) -> Result<(), String> {
        self.0.interrupt_turn().await
    }

    pub async fn close_session(&self) -> Result<(), String> {
        self.0.close_session().await
    }

    pub async fn fork_session(&self) -> Result<String, String> {
        self.0.fork_session().await
    }

    pub async fn send_control_response(
        &self,
        request_id: &str,
        response: Value,
    ) -> Result<(), String> {
        self.0.send_control_response(request_id, response).await
    }
}

pub fn antigravity_acp_args(
    permission_level: AntigravityPermissionLevel,
    plan_mode: bool,
    probe_mode: bool,
) -> Vec<&'static str> {
    if !probe_mode && !plan_mode && permission_level == AntigravityPermissionLevel::Full {
        vec!["acp", "--dangerously-skip-permissions"]
    } else {
        vec!["acp"]
    }
}

pub fn antigravity_acp_args_with_dirs(
    permission_level: AntigravityPermissionLevel,
    plan_mode: bool,
    probe_mode: bool,
    additional_dirs: &[String],
) -> Vec<String> {
    let mut args: Vec<String> = antigravity_acp_args(permission_level, plan_mode, probe_mode)
        .into_iter()
        .map(str::to_string)
        .collect();
    if !probe_mode {
        for dir in additional_dirs {
            args.push("--add-dir".to_string());
            args.push(dir.clone());
        }
    }
    args
}

/// Apply Antigravity subprocess environment hygiene:
/// - Disable background auto-updater (`AGY_CLI_DISABLE_AUTO_UPDATE=true`) so
///   Windows focus isn't stolen and `agy` isn't replaced mid-probe.
/// - Strip any inherited `CLAUDETTE_MCP_TOKEN`.
/// - Scrub inherited `GEMINI_API_KEY` and `GOOGLE_API_KEY` when `agy` isn't
///   configured for an explicit `modelProvider` in its `settings.json`.
pub fn apply_antigravity_acp_env(cmd: &mut tokio::process::Command, uses_api_key_provider: bool) {
    cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    cmd.env_remove("CHROME_CRASHPAD_PIPE_NAME");
    cmd.env_remove("ANTIGRAVITY_HARNESS_PATH");
    cmd.env_remove(crate::agent_mcp::server::ENV_TOKEN);
    if !uses_api_key_provider {
        cmd.env_remove("GEMINI_API_KEY");
        cmd.env_remove("GOOGLE_API_KEY");
    }
}

/// Check `~/.gemini/antigravity-cli/settings.json` for a configured
/// `modelProvider`.
pub fn agy_uses_api_key(home: Option<&Path>) -> bool {
    let Some(home) = home else {
        return false;
    };
    let path = home
        .join(".gemini")
        .join("antigravity-cli")
        .join("settings.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(val) => val
            .get("modelProvider")
            .is_some_and(|provider| match provider {
                Value::Null => false,
                Value::Bool(b) => *b,
                Value::String(s) => !s.trim().is_empty(),
                _ => true,
            }),
        Err(_) => true,
    }
}

/// Parse `agy models` stdout (`<id>\t<Display Name>` or space-aligned columns)
/// into grouped model families.
pub fn parse_agy_model_listing(stdout: &str) -> Vec<AgentBackendModel> {
    let mut raw_models: Vec<(String, String)> = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = if let Some((id, label)) = trimmed.split_once('\t') {
            let id = id.trim();
            let label = label.trim();
            (!id.is_empty() && !label.is_empty() && !label.contains('\t'))
                .then(|| (id.to_string(), label.to_string()))
        } else {
            let mut parts = trimmed.splitn(2, "  ");
            match (parts.next(), parts.next()) {
                (Some(id), Some(rest)) => {
                    let id = id.trim();
                    let label = rest.trim();
                    (!id.is_empty() && !label.is_empty() && !id.contains(' '))
                        .then(|| (id.to_string(), label.to_string()))
                }
                _ => None,
            }
        };
        if let Some(pair) = parsed {
            raw_models.push(pair);
        }
    }
    group_antigravity_model_families(&raw_models)
}

pub fn group_antigravity_model_families(raw_models: &[(String, String)]) -> Vec<AgentBackendModel> {
    let exact_ids: HashSet<&str> = raw_models.iter().map(|(id, _)| id.as_str()).collect();
    let mut family_counts: HashMap<&str, usize> = HashMap::new();
    for (id, _) in raw_models {
        if let Some((family, _)) = split_antigravity_level_suffix(id)
            && !exact_ids.contains(family)
        {
            *family_counts.entry(family).or_default() += 1;
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut result = Vec::new();
    for (id, label) in raw_models {
        if let Some((family, _)) = split_antigravity_level_suffix(id)
            && family_counts.get(family).copied().unwrap_or(0) > 1
        {
            if seen.insert(family.to_string()) {
                let clean_label = strip_trailing_parenthetical(label);
                result.push(AgentBackendModel {
                    id: family.to_string(),
                    label: clean_label.to_string(),
                    context_window_tokens: ANTIGRAVITY_DEFAULT_CONTEXT_WINDOW,
                    discovered: true,
                    cyber_access: None,
                });
            }
        } else if seen.insert(id.clone()) {
            result.push(AgentBackendModel {
                id: id.clone(),
                label: label.clone(),
                context_window_tokens: ANTIGRAVITY_DEFAULT_CONTEXT_WINDOW,
                discovered: true,
                cyber_access: None,
            });
        }
    }
    result
}

fn strip_trailing_parenthetical(label: &str) -> &str {
    let trimmed = label.trim_end();
    if let Some(without_close) = trimmed.strip_suffix(')')
        && let Some(open_idx) = without_close.rfind('(')
    {
        let inside = &without_close[open_idx + 1..];
        if !inside.contains('(') && !inside.contains(')') {
            let prefix = without_close[..open_idx].trim_end();
            if !prefix.is_empty() {
                return prefix;
            }
        }
    }
    trimmed
}

/// Detect `agy 1.5+`'s automatic empty-output retry notice (`⚠ Model produced
/// invalid output.`) so retries don't pollute the assistant's text stream.
pub fn is_antigravity_retry_notice(text: &str) -> bool {
    text.trim() == "\u{26a0} Model produced invalid output."
}

/// Parse Antigravity executor/auth notices that arrive as `agent_message_chunk`
/// text before `stopReason: "end_turn"`.
pub fn parse_antigravity_turn_failure_notice(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("\u{26a0} UNAUTHENTICATED (code 401):") {
        return Some(format!(
            "{ANTIGRAVITY_AUTH_REQUIRED_MESSAGE}\n\nDetails: {trimmed}"
        ));
    }
    if trimmed.starts_with("\u{26a0} agent executor error:") {
        return Some(format_antigravity_executor_error(trimmed));
    }
    if trimmed == "API key not valid. Please pass a valid API key."
        || trimmed.starts_with("Agent execution error: failed to create Gemini client:")
        || trimmed.starts_with(
            "Agent connection was lost and could not be re-established: Failed to rebuild agent:",
        )
    {
        return Some(trimmed.to_string());
    }
    None
}

/// Format `⚠ agent executor error: ... Error NNN, Message: <msg>, Status: <ST>[, Details: ...]`
/// so the user sees Google's clear sentence first.
pub fn format_antigravity_executor_error(notice: &str) -> String {
    if notice.len() > 16_384 {
        return notice.to_string();
    }
    let Some(err_idx) = notice.find("Error ") else {
        return notice.to_string();
    };
    let rest = &notice[err_idx + "Error ".len()..];
    let Some((code, rest)) = rest.split_once(", Message: ") else {
        return notice.to_string();
    };
    if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return notice.to_string();
    }
    let Some((raw_message, status_and_details)) = rest.split_once(", Status: ") else {
        return notice.to_string();
    };
    let (status, details) = match status_and_details.split_once(", Details: ") {
        Some((st, det)) => (st.trim(), Some(det.trim())),
        None => (status_and_details.trim(), None),
    };
    let message = raw_message.trim();
    let key_rejected = details.is_some_and(|d| d.contains("reason:API_KEY_"));
    if message.is_empty() {
        format!("Google returned error {code} ({status}).")
    } else if key_rejected {
        format!("Google rejected the API key: {message}")
    } else {
        format!("Google returned an error: {message}")
    }
}

/// Format a JSON-RPC error from `agy acp`, unwrapping Cloud Code Assist JSON
/// envelopes and mapping `-32000` to an actionable sign-in hint.
pub fn format_acp_rpc_error(method: &str, error: &AcpRpcError) -> String {
    format_acp_rpc_error_for_dialect(AcpDialect::Antigravity, "Antigravity", method, error)
}

pub(crate) fn extract_cloud_code_assist_message(text: &str) -> Option<String> {
    let prefix = "Cloud Code Assist API error (";
    let rest = text.strip_prefix(prefix)?;
    let (_, after_close) = rest.split_once("):")?;
    let parsed: Value = serde_json::from_str(after_close.trim()).ok()?;
    parsed
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::acp::protocol::{
        desired_acp_mode_candidates, extract_acp_exit_code, resolve_acp_tool_name,
        resolve_effort_config_option, resolve_model_config_option,
    };
    use crate::agent::codex_app_server::CODEX_COMMAND_APPROVAL_TOOL;
    use crate::agent::{ControlRequestInner, StreamEvent};
    use serde_json::json;

    #[test]
    fn parse_agy_model_listing_groups_multi_level_families_and_keeps_singletons() {
        let stdout = "\
gemini-4-neon-high\tGemini 4 Neon (High)\n\
gemini-4-neon-xhigh\tGemini 4 Neon (XHigh)\n\
gemini-4-neon-medium\tGemini 4 Neon (Medium)\n\
gemini-4-neon-low\tGemini 4 Neon (Low)\n\
gemini-pro-orchestrator-neon\tOrchestrator (Neon)\n\
claude-opus-5-5-high\tClaude Opus 5.5 (High)\n\
claude-opus-5-5-low\tClaude Opus 5.5 (Low)\n\
gpt-oss-120b-medium\tGPT-OSS 120B (Medium)\n";
        let models = parse_agy_model_listing(stdout);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        let labels: Vec<&str> = models.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "gemini-4-neon",
                "gemini-pro-orchestrator-neon",
                "claude-opus-5-5",
                "gpt-oss-120b-medium",
            ]
        );
        assert_eq!(
            labels,
            vec![
                "Gemini 4 Neon",
                "Orchestrator (Neon)",
                "Claude Opus 5.5",
                "GPT-OSS 120B (Medium)",
            ]
        );
        assert!(
            models
                .iter()
                .all(|m| m.context_window_tokens == ANTIGRAVITY_DEFAULT_CONTEXT_WINDOW)
        );
    }

    #[test]
    fn resolves_model_and_effort_config_options_across_agy_versions() {
        let v14 = vec![
            json!({
                "id": "model",
                "category": "model",
                "options": [{ "value": "gemini-3.8-flash" }, { "value": "gemini-3.1-pro" }]
            }),
            json!({
                "id": "thinking_level",
                "category": "thought_level",
                "options": [{ "value": "low" }, { "value": "high" }]
            }),
        ];
        assert_eq!(
            resolve_model_config_option(&v14, "gemini-3.8-flash-high"),
            Some((
                "model".to_string(),
                "gemini-3.8-flash".to_string(),
                Some("high".to_string()),
            ))
        );
        assert_eq!(
            resolve_effort_config_option(&v14, "xhigh"),
            Some(("thinking_level".to_string(), "high".to_string()))
        );

        let v15 = vec![json!({
            "id": "thought_level",
            "category": "thought_level",
            "options": [{ "value": "low" }, { "value": "medium" }, { "value": "high" }, { "value": "xhigh" }]
        })];
        assert_eq!(
            resolve_effort_config_option(&v15, "xhigh"),
            Some(("thought_level".to_string(), "xhigh".to_string()))
        );
    }

    #[test]
    fn intercepts_retry_and_failure_notices_and_formats_executor_errors() {
        assert!(is_antigravity_retry_notice(
            "\n\u{26a0} Model produced invalid output.\n"
        ));
        assert!(!is_antigravity_retry_notice("Hello world"));

        let api_err = "\u{26a0} agent executor error: generating and executing: Error 400, Message: API key not valid., Status: INVALID_ARGUMENT, Details: [map[reason:API_KEY_INVALID]]";
        let formatted = parse_antigravity_turn_failure_notice(api_err).expect("should match");
        assert_eq!(formatted, "Google rejected the API key: API key not valid.");

        let unauth = "\u{26a0} UNAUTHENTICATED (code 401): token expired";
        let formatted_unauth = parse_antigravity_turn_failure_notice(unauth).expect("should match");
        assert!(formatted_unauth.contains("Antigravity is not authenticated"));
    }

    #[test]
    fn unwraps_cloud_code_assist_rpc_errors_and_auth_code() {
        let auth_err = AcpRpcError {
            id: Some(AcpRpcId::Integer(1)),
            error: AcpRpcErrorBody {
                code: -32000,
                message: "Authentication required".to_string(),
                data: None,
            },
        };
        assert_eq!(
            format_acp_rpc_error("session/new", &auth_err),
            ANTIGRAVITY_AUTH_REQUIRED_MESSAGE
        );

        let cca_err = AcpRpcError {
            id: Some(AcpRpcId::Integer(2)),
            error: AcpRpcErrorBody {
                code: -32603,
                message: r#"Cloud Code Assist API error (429): {"error":{"message":"Quota exceeded for model."}}"#.to_string(),
                data: None,
            },
        };
        assert_eq!(
            format_acp_rpc_error("session/prompt", &cca_err),
            "Quota exceeded for model."
        );
    }

    #[test]
    fn normalizes_antigravity_command_tool_fields_and_output() {
        let update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-1",
            "kind": "execute",
            "rawInput": {
                "CommandLine": "cargo test",
                "WorkingDirectory": "/tmp/repo"
            },
            "rawOutput": {
                "combinedOutput": "ok",
                "exit_code": 0
            }
        });
        assert_eq!(resolve_acp_tool_name(&update, None), "Bash");
        assert_eq!(
            normalize_acp_tool_input(&update),
            Some(json!({ "command": "cargo test", "cwd": "/tmp/repo" }))
        );
        assert_eq!(extract_acp_tool_output(&update).as_deref(), Some("ok"));
        assert_eq!(extract_acp_exit_code(&update), Some(0));
    }

    #[test]
    fn translates_mcp_servers_stdio_and_http_to_acp_array() {
        let cfg = r#"{
            "mcpServers": {
                "claudette": {
                    "command": "/bin/claudette",
                    "args": ["--mcp"],
                    "env": { "TOKEN": "abc" }
                },
                "remote": {
                    "type": "sse",
                    "url": "https://example.com/sse",
                    "headers": { "Authorization": "Bearer xyz" }
                }
            }
        }"#;
        let servers = acp_mcp_servers_from_claude_config(Some(cfg));
        assert_eq!(servers.len(), 2);
        let stdio = servers
            .iter()
            .find(|s| s.get("name").and_then(Value::as_str) == Some("claudette"))
            .unwrap();
        assert_eq!(
            stdio.get("command").and_then(Value::as_str),
            Some("/bin/claudette")
        );
        assert_eq!(
            stdio.get("env").and_then(Value::as_array).unwrap()[0],
            json!({ "name": "TOKEN", "value": "abc" })
        );
        let sse = servers
            .iter()
            .find(|s| s.get("name").and_then(Value::as_str) == Some("remote"))
            .unwrap();
        assert_eq!(sse.get("type").and_then(Value::as_str), Some("sse"));
        assert_eq!(
            sse.get("headers").and_then(Value::as_array).unwrap()[0],
            json!({ "name": "Authorization", "value": "Bearer xyz" })
        );
    }

    #[test]
    fn permission_request_routes_interaction_as_question_and_execute_as_approval() {
        let q_req = AcpRpcRequest {
            id: AcpRpcId::Integer(5),
            method: "session/request_permission".to_string(),
            params: Some(json!({
                "sessionId": "s1",
                "toolCall": { "toolCallId": "interaction_1", "title": "Continue?" },
                "options": [
                    { "optionId": "yes", "name": "Yes", "kind": "allow_once" },
                    { "optionId": "no", "name": " ", "kind": "reject_once" }
                ]
            })),
        };
        let ev = acp_server_request_to_control_event(&q_req)
            .unwrap()
            .expect("should produce control request");
        match ev {
            AgentEvent::Stream(StreamEvent::ControlRequest {
                request:
                    ControlRequestInner::CanUseTool {
                        tool_name, input, ..
                    },
                ..
            }) => {
                assert_eq!(tool_name, "AskUserQuestion");
                assert_eq!(
                    input["questions"][0]["options"][0],
                    json!({ "label": "Yes", "description": "yes", "optionId": "yes", "kind": "allow_once" })
                );
                // A blank name shows the id, so the option can be told apart.
                assert_eq!(input["questions"][0]["options"][1]["label"], "no");
                let mut answers = HashMap::new();
                answers.insert("Continue?".to_string(), "Yes".to_string());
                let reply =
                    build_antigravity_user_input_response_payload(&input, &answers, None).unwrap();
                assert_eq!(
                    reply["response"]["outcome"],
                    json!({ "outcome": "selected", "optionId": "yes" })
                );
            }
            other => panic!("unexpected event: {other:?}"),
        }

        let exec_req = AcpRpcRequest {
            id: AcpRpcId::Integer(6),
            method: "session/request_permission".to_string(),
            params: Some(json!({
                "sessionId": "s1",
                "toolCall": {
                    "toolCallId": "call_2",
                    "kind": "execute",
                    "title": "Run cargo test",
                    "rawInput": { "CommandLine": "cargo test" }
                },
                "options": [
                    {
                        "optionId": "allow_1",
                        "name": "Allow",
                        "kind": "allow_once",
                        "_meta": { "agy.security.warning": { "message": "Modifies workspace" } }
                    },
                    { "optionId": "deny_1", "name": "Deny", "kind": "reject_once" }
                ]
            })),
        };
        let ev = acp_server_request_to_control_event(&exec_req)
            .unwrap()
            .expect("should produce approval request");
        match ev {
            AgentEvent::Stream(StreamEvent::ControlRequest {
                request:
                    ControlRequestInner::CanUseTool {
                        tool_name, input, ..
                    },
                ..
            }) => {
                assert_eq!(tool_name, CODEX_COMMAND_APPROVAL_TOOL);
                assert_eq!(input["codexAgentLabel"], "Antigravity");
                assert_eq!(input["command"], "cargo test");
                assert!(
                    input["reason"]
                        .as_str()
                        .unwrap()
                        .contains("Modifies workspace")
                );
                let allow = build_antigravity_approval_response_payload(&input, true).unwrap();
                assert_eq!(
                    allow["response"]["outcome"],
                    json!({ "outcome": "selected", "optionId": "allow_1" })
                );
                let deny = build_antigravity_approval_response_payload(&input, false).unwrap();
                assert_eq!(
                    deny["response"]["outcome"],
                    json!({ "outcome": "selected", "optionId": "deny_1" })
                );
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn review_level_maps_like_readonly() {
        let review = AntigravityPermissionLevel::from_claudette_level("review");
        assert_eq!(review, AntigravityPermissionLevel::Readonly);
        for plan_mode in [false, true] {
            assert_eq!(
                desired_acp_mode_candidates(review, plan_mode),
                desired_acp_mode_candidates(AntigravityPermissionLevel::Readonly, plan_mode)
            );
        }
    }

    #[test]
    fn review_level_never_skips_permissions() {
        let review = AntigravityPermissionLevel::from_claudette_level("review");
        for plan_mode in [false, true] {
            for probe_mode in [false, true] {
                let args = antigravity_acp_args(review, plan_mode, probe_mode);
                assert!(
                    !args.contains(&"--dangerously-skip-permissions"),
                    "review emitted the skip flag (plan={plan_mode}, probe={probe_mode})"
                );
            }
        }
    }

    #[test]
    fn antigravity_acp_args_respects_full_access_plan_and_probe() {
        assert_eq!(
            antigravity_acp_args(AntigravityPermissionLevel::Full, false, false),
            vec!["acp", "--dangerously-skip-permissions"]
        );
        assert_eq!(
            antigravity_acp_args(AntigravityPermissionLevel::Full, true, false),
            vec!["acp"]
        );
        assert_eq!(
            antigravity_acp_args(AntigravityPermissionLevel::Full, false, true),
            vec!["acp"]
        );
        assert_eq!(
            antigravity_acp_args(AntigravityPermissionLevel::Standard, false, false),
            vec!["acp"]
        );
    }

    #[test]
    fn antigravity_acp_args_with_dirs_appends_add_dir_except_in_probe() {
        let dirs = vec!["/extra/a".to_string(), "/extra/b".to_string()];
        assert_eq!(
            antigravity_acp_args_with_dirs(AntigravityPermissionLevel::Full, false, false, &dirs),
            vec![
                "acp",
                "--dangerously-skip-permissions",
                "--add-dir",
                "/extra/a",
                "--add-dir",
                "/extra/b",
            ]
        );
        assert_eq!(
            antigravity_acp_args_with_dirs(AntigravityPermissionLevel::Full, false, true, &dirs),
            vec!["acp"]
        );
    }

    #[test]
    fn apply_antigravity_acp_env_disables_updater_and_scrubs_api_keys_for_oauth() {
        let mut cmd = crate::process::command("agy");
        cmd.env("GEMINI_API_KEY", "secret")
            .env("GOOGLE_API_KEY", "secret");
        apply_antigravity_acp_env(&mut cmd, false);
        let envs: Vec<_> = cmd.as_std().get_envs().collect();
        assert!(envs.iter().any(|(k, v)| *k == "AGY_CLI_DISABLE_AUTO_UPDATE"
            && v.and_then(|v| v.to_str()) == Some("true")));
        assert!(
            envs.iter()
                .any(|(k, v)| *k == "GEMINI_API_KEY" && v.is_none())
        );
        assert!(
            envs.iter()
                .any(|(k, v)| *k == "GOOGLE_API_KEY" && v.is_none())
        );
        assert!(
            envs.iter()
                .any(|(k, v)| *k == crate::agent_mcp::server::ENV_TOKEN && v.is_none())
        );
    }
}
