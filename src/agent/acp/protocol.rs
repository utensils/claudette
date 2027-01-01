//! Wire protocol types, capability negotiation, prompt block encoding,
//! config/mode resolution, tool normalization, and control-request translation
//! for the Agent Client Protocol (ACP v1, `agentclientprotocol.com`).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

use crate::agent_backend::AgentBackendModel;

use crate::agent::codex_app_server::{
    CODEX_COMMAND_APPROVAL_TOOL, CODEX_FILE_CHANGE_APPROVAL_TOOL, CODEX_PERMISSIONS_APPROVAL_TOOL,
};
use crate::agent::{
    AgentEvent, ControlRequestInner, FileAttachment, StreamEvent, TokenUsage, TokenUsageIteration,
};

pub const ACP_PROTOCOL_VERSION: i64 = 1;
pub const MAX_ACP_STDOUT_PREAMBLE_LINES: usize = 256;
pub const ACP_AUTH_REQUIRED_CODE: i64 = -32000;
const ACP_MAX_IMAGE_BASE64_BYTES: usize = 28 * 1024 * 1024;
const ACP_MAX_TOTAL_IMAGE_BASE64_BYTES: usize = 30 * 1024 * 1024;
const ACP_MAX_IMAGE_COUNT: usize = 20;
const WARNING_MAX_CHARS: usize = 512;

/// Effort level suffixes used by leveled model catalogs (e.g. `gemini-4-neon-high`).
pub const ACP_EFFORT_SUFFIXES: &[&str] =
    &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AcpRpcId {
    Integer(i64),
    String(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AcpRpcMessage {
    Request(AcpRpcRequest),
    Notification(AcpRpcNotification),
    Response(AcpRpcResponse),
    Error(AcpRpcError),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpRpcRequest {
    pub id: AcpRpcId,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpRpcNotification {
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpRpcResponse {
    pub id: Option<AcpRpcId>,
    pub result: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpRpcError {
    pub id: Option<AcpRpcId>,
    pub error: AcpRpcErrorBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpRpcErrorBody {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AcpRpcServerResponse {
    pub jsonrpc: &'static str,
    pub id: AcpRpcId,
    pub result: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AcpPermissionLevel {
    #[default]
    Readonly,
    Standard,
    Full,
}

impl AcpPermissionLevel {
    pub fn from_claudette_level(level: &str) -> Self {
        match level {
            // `review` (factory reviewers) maps like `readonly`: ACP `default`
            // mode, never `--dangerously-skip-permissions`.
            "readonly" | "review" => Self::Readonly,
            "standard" => Self::Standard,
            "full" => Self::Full,
            _ => Self::Readonly,
        }
    }
}

/// Capabilities negotiated from the ACP server's `initialize` response.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AcpCapabilities {
    pub load_session: bool,
    pub resume_session: bool,
    pub close_session: bool,
    pub fork_session: bool,
    pub list_sessions: bool,
    pub accepts_images: bool,
    pub embedded_context: bool,
    pub supports_system_prompt_append: bool,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
}

/// Slash command advertised by an ACP agent via `available_commands_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpSlashCommand {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_hint: Option<String>,
}

/// Build the ACP v1 `initialize` request, advertising form elicitation and
/// ACP v1 `subagents` support so compliant agents expose child sessions.
pub fn build_acp_initialize_request(id: i64, client_version: &str) -> AcpRpcRequest {
    AcpRpcRequest {
        id: AcpRpcId::Integer(id),
        method: "initialize".to_string(),
        params: Some(json!({
            "protocolVersion": ACP_PROTOCOL_VERSION,
            "clientCapabilities": {
                "fs": {
                    "readTextFile": false,
                    "writeTextFile": false,
                },
                "terminal": false,
                "elicitation": {
                    "form": {},
                },
                "subagents": {},
            },
            "clientInfo": {
                "name": "claudette",
                "title": "Claudette",
                "version": client_version,
            },
        })),
    }
}

pub fn parse_acp_capabilities(result: &Value) -> AcpCapabilities {
    let caps = result.get("agentCapabilities");
    let load_session = caps
        .and_then(|c| c.get("loadSession").or_else(|| c.get("load_session")))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let session_caps = caps.and_then(|c| {
        c.get("sessionCapabilities")
            .or_else(|| c.get("session_capabilities"))
    });
    let has_session_cap = |key: &str| {
        session_caps
            .and_then(|s| s.get(key))
            .is_some_and(|v| !v.is_null())
    };
    let resume_session = has_session_cap("resume");
    let close_session = has_session_cap("close");
    let fork_session = has_session_cap("fork");
    let list_sessions = has_session_cap("list");
    let prompt_caps = caps.and_then(|c| c.get("promptCapabilities"));
    let accepts_images = prompt_caps
        .and_then(|p| p.get("image"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let embedded_context = prompt_caps
        .and_then(|p| p.get("embeddedContext"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let supports_system_prompt_append = caps
        .and_then(|c| c.get("_meta"))
        .and_then(|m| m.get("antigravity"))
        .and_then(|a| a.get("systemPrompt"))
        .and_then(|sp| sp.get("append"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let agent_info = result.get("agentInfo");
    let agent_name = agent_info
        .and_then(|info| info.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let agent_version = agent_info
        .and_then(|info| info.get("version"))
        .and_then(Value::as_str)
        .map(str::to_string);
    AcpCapabilities {
        load_session,
        resume_session,
        close_session,
        fork_session,
        list_sessions,
        accepts_images,
        embedded_context,
        supports_system_prompt_append,
        agent_name,
        agent_version,
    }
}

/// Extract available models from an ACP `session/new` response, preferring
/// `configOptions` (`category: "model"`) and falling back to legacy
/// `models.availableModels`.
pub fn extract_acp_session_models(
    session_result: &Value,
    default_context_window: u32,
) -> Vec<AgentBackendModel> {
    if let Some(config_options) = session_result
        .get("configOptions")
        .and_then(Value::as_array)
        && let Some(opt) = find_config_option_by_category(config_options, "model", &["model"])
        && let Some(items) = opt.get("options").and_then(Value::as_array)
    {
        let models: Vec<AgentBackendModel> = items
            .iter()
            .filter_map(|item| {
                let id = item.get("value").and_then(Value::as_str)?.trim();
                if id.is_empty() {
                    return None;
                }
                let label = item
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(id);
                Some(AgentBackendModel {
                    id: id.to_string(),
                    label: label.to_string(),
                    context_window_tokens: default_context_window,
                    discovered: true,
                    cyber_access: None,
                })
            })
            .collect();
        if !models.is_empty() {
            return models;
        }
    }

    session_result
        .get("models")
        .and_then(|m| m.get("availableModels"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item.get("modelId").and_then(Value::as_str)?.trim();
                    if id.is_empty() {
                        return None;
                    }
                    let label = item
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(id);
                    Some(AgentBackendModel {
                        id: id.to_string(),
                        label: label.to_string(),
                        context_window_tokens: default_context_window,
                        discovered: true,
                        cyber_access: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parse `available_commands_update` payload into structured slash commands.
pub fn parse_available_commands(update: &Value) -> Vec<AcpSlashCommand> {
    update
        .get("availableCommands")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let name = item.get("name").and_then(Value::as_str)?.trim();
                    if name.is_empty() {
                        return None;
                    }
                    let description = item
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    let input_hint = item
                        .get("input")
                        .and_then(|i| i.get("hint"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    Some(AcpSlashCommand {
                        name: name.to_string(),
                        description,
                        input_hint,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Translate Claudette's `--mcp-config` JSON (`{ "mcpServers": { ... } }`) into
/// the ACP `mcpServers` array expected by `session/new`, `session/resume`, and
/// `session/load`.
pub fn acp_mcp_servers_from_claude_config(mcp_config: Option<&str>) -> Vec<Value> {
    let Some(raw) = mcp_config else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(servers) = parsed
        .get("mcpServers")
        .or_else(|| parsed.get("mcp_servers"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, server) in servers {
        let Some(obj) = server.as_object() else {
            continue;
        };
        if let Some(command) = obj.get("command").and_then(Value::as_str) {
            let args: Vec<Value> = obj
                .get("args")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let env: Vec<Value> = obj
                .get("env")
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .filter_map(|(k, v)| {
                            v.as_str().map(|val| json!({ "name": k, "value": val }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            out.push(json!({
                "name": name,
                "command": command,
                "args": args,
                "env": env,
            }));
        } else if let Some(url) = obj.get("url").and_then(Value::as_str) {
            let transport = match obj.get("type").and_then(Value::as_str) {
                Some("sse") => "sse",
                _ => "http",
            };
            let headers: Vec<Value> = obj
                .get("headers")
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .filter_map(|(k, v)| {
                            v.as_str().map(|val| json!({ "name": k, "value": val }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            out.push(json!({
                "type": transport,
                "name": name,
                "url": url,
                "headers": headers,
            }));
        }
    }
    out
}

/// Encode prompt text and attachments into ACP v1 content blocks.
///
/// When `accepts_embedded_context` is true, text attachments with content are
/// emitted as native ACP `resource` blocks (`promptCapabilities.embeddedContext`),
/// letting the agent see structured URIs and MIME types directly.
pub fn build_acp_prompt_blocks_with_context(
    prompt: &str,
    attachments: &[FileAttachment],
    accepts_images: bool,
    accepts_embedded_context: bool,
) -> Result<Vec<Value>, String> {
    let mut blocks = Vec::new();
    if !prompt.is_empty() || attachments.is_empty() {
        blocks.push(json!({
            "type": "text",
            "text": prompt,
        }));
    }
    let mut image_count = 0usize;
    let mut total_image_bytes = 0usize;
    for attachment in attachments {
        if attachment.media_type.starts_with("image/") {
            if !accepts_images {
                return Err(
                    "This ACP server does not advertise image attachment support.".to_string(),
                );
            }
            if image_count >= ACP_MAX_IMAGE_COUNT {
                return Err(format!(
                    "ACP accepts at most {ACP_MAX_IMAGE_COUNT} images per turn."
                ));
            }
            let len = attachment.data_base64.len();
            if len > ACP_MAX_IMAGE_BASE64_BYTES {
                return Err("Attached image exceeds the 20 MiB ACP attachment limit.".to_string());
            }
            if total_image_bytes + len > ACP_MAX_TOTAL_IMAGE_BASE64_BYTES {
                return Err(
                    "Combined image attachments exceed the ACP message size limit.".to_string(),
                );
            }
            image_count += 1;
            total_image_bytes += len;
            blocks.push(json!({
                "type": "image",
                "mimeType": attachment.media_type,
                "data": attachment.data_base64,
            }));
        } else if let Some(text_content) = attachment.text_content.as_deref() {
            if accepts_embedded_context {
                let uri = attachment_resource_uri(attachment.filename.as_deref());
                let mut resource = serde_json::Map::new();
                resource.insert("uri".to_string(), Value::String(uri));
                if !attachment.media_type.trim().is_empty() {
                    resource.insert(
                        "mimeType".to_string(),
                        Value::String(attachment.media_type.clone()),
                    );
                }
                resource.insert("text".to_string(), Value::String(text_content.to_string()));
                blocks.push(json!({
                    "type": "resource",
                    "resource": Value::Object(resource),
                }));
            } else {
                let header = attachment
                    .filename
                    .as_deref()
                    .map(|name| format!("Attached file ({name}):\n"))
                    .unwrap_or_default();
                blocks.push(json!({
                    "type": "text",
                    "text": format!("{header}{text_content}"),
                }));
            }
        } else if let Some(filename) = attachment.filename.as_deref() {
            blocks.push(json!({
                "type": "text",
                "text": format!("Attached file: {filename}"),
            }));
        }
    }
    Ok(blocks)
}

/// Backward-compatible wrapper (embeddedContext disabled).
pub fn build_acp_prompt_blocks(
    prompt: &str,
    attachments: &[FileAttachment],
    accepts_images: bool,
) -> Result<Vec<Value>, String> {
    build_acp_prompt_blocks_with_context(prompt, attachments, accepts_images, false)
}

fn attachment_resource_uri(filename: Option<&str>) -> String {
    let Some(name) = filename.map(str::trim).filter(|s| !s.is_empty()) else {
        return "attachment://file".to_string();
    };
    if name.starts_with("file://") || name.contains("://") {
        name.to_string()
    } else if name.starts_with('/') {
        format!("file://{name}")
    } else {
        format!("attachment://{name}")
    }
}

pub fn normalize_acp_reasoning_effort(effort: Option<&str>) -> Option<String> {
    match effort.map(str::trim).filter(|e| !e.is_empty()) {
        Some(val @ ("low" | "medium" | "high" | "xhigh" | "max")) => Some(val.to_string()),
        Some("auto" | "default") | None => Some("high".to_string()),
        Some(_) => None,
    }
}

/// Split a leveled model ID (e.g. `gemini-4-neon-high`) into `("gemini-4-neon", "high")`.
pub fn split_level_suffix(model_id: &str) -> Option<(&str, &str)> {
    for suffix in ACP_EFFORT_SUFFIXES {
        if let Some(prefix) = model_id
            .strip_suffix(suffix)
            .and_then(|s| s.strip_suffix('-'))
            && !prefix.is_empty()
        {
            return Some((prefix, *suffix));
        }
    }
    None
}

pub(crate) fn find_config_option_by_category<'a>(
    options: &'a [Value],
    category: &str,
    fallback_ids: &[&str],
) -> Option<&'a Value> {
    options
        .iter()
        .find(|opt| opt.get("category").and_then(Value::as_str) == Some(category))
        .or_else(|| {
            options.iter().find(|opt| {
                opt.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| fallback_ids.contains(&id))
            })
        })
}

pub(crate) fn config_option_values(option: &Value) -> Vec<String> {
    option
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            item.get("value")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect()
}

pub(crate) fn resolve_model_config_option(
    config_options: &[Value],
    requested_model: &str,
) -> Option<(String, String, Option<String>)> {
    let opt = find_config_option_by_category(config_options, "model", &["model"])?;
    let id = opt.get("id").and_then(Value::as_str)?.to_string();
    let choices = config_option_values(opt);
    if choices.iter().any(|c| c == requested_model) {
        return Some((id, requested_model.to_string(), None));
    }
    if let Some((family, level)) = split_level_suffix(requested_model)
        && choices.iter().any(|c| c == family)
    {
        return Some((id, family.to_string(), Some(level.to_string())));
    }
    None
}

pub(crate) fn resolve_effort_config_option(
    config_options: &[Value],
    requested_effort: &str,
) -> Option<(String, String)> {
    let opt = find_config_option_by_category(
        config_options,
        "thought_level",
        &["thought_level", "thinking_level"],
    )?;
    let id = opt.get("id").and_then(Value::as_str)?.to_string();
    let choices = config_option_values(opt);
    if choices.iter().any(|c| c == requested_effort) {
        return Some((id, requested_effort.to_string()));
    }
    // Graceful downgrade: `max` -> `xhigh` -> `high` when a model doesn't offer the higher tier.
    if requested_effort == "max" {
        if choices.iter().any(|c| c == "xhigh") {
            return Some((id, "xhigh".to_string()));
        }
        if choices.iter().any(|c| c == "high") {
            return Some((id, "high".to_string()));
        }
    }
    if requested_effort == "xhigh" && choices.iter().any(|c| c == "high") {
        return Some((id, "high".to_string()));
    }
    None
}

pub(crate) fn desired_acp_mode_candidates(
    permission_level: AcpPermissionLevel,
    plan_mode: bool,
) -> Vec<&'static str> {
    if plan_mode {
        return vec!["plan", "default"];
    }
    match permission_level {
        AcpPermissionLevel::Readonly => vec!["default"],
        AcpPermissionLevel::Standard => vec!["accept-edits", "auto_edit", "default"],
        AcpPermissionLevel::Full => vec!["yolo", "auto", "default"],
    }
}

pub(crate) fn resolve_mode_config_option(
    config_options: &[Value],
    candidates: &[&str],
) -> Option<(String, String)> {
    let opt = find_config_option_by_category(config_options, "mode", &["mode"])?;
    let id = opt.get("id").and_then(Value::as_str)?.to_string();
    let choices = config_option_values(opt);
    for candidate in candidates {
        if choices.iter().any(|c| c == candidate) {
            return Some((id, (*candidate).to_string()));
        }
    }
    None
}

pub(crate) fn resolve_legacy_mode_id(
    session_result: &Value,
    candidates: &[&str],
) -> Option<String> {
    let modes = session_result
        .get("modes")
        .and_then(|m| m.get("availableModes"))
        .and_then(Value::as_array)?;
    for candidate in candidates {
        if modes
            .iter()
            .any(|m| m.get("id").and_then(Value::as_str) == Some(*candidate))
        {
            return Some((*candidate).to_string());
        }
    }
    None
}

pub(crate) fn token_usage_from_prompt_result(
    result: &Value,
    last_window: Option<u64>,
    last_context_used: Option<u64>,
) -> Option<TokenUsage> {
    let usage = result.get("usage")?;
    let input_tokens = usage
        .get("inputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = usage
        .get("outputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_read = usage.get("cachedReadTokens").and_then(Value::as_u64);
    let cache_write = usage.get("cachedWriteTokens").and_then(Value::as_u64);
    let total_tokens = usage.get("totalTokens").and_then(Value::as_u64);
    let aggregate_nonzero = total_tokens.unwrap_or(0) > 0
        || input_tokens > 0
        || output_tokens > 0
        || cache_read.unwrap_or(0) > 0
        || cache_write.unwrap_or(0) > 0;
    // ACP `session/prompt` result.usage aggregates tokens across every model
    // call in the turn, while `usage_update.used` reports point-in-time
    // context fill. Populate `iterations[0]` with the latest context fill so
    // the ContextMeter and assistant-message reload fallback reflect actual
    // context occupancy, while top-level fields remain the turn aggregate for
    // spend attribution and TurnFooter. Ignore a startup-only `used: 0` when
    // the turn actually consumed tokens.
    let iterations = last_context_used
        .filter(|&used| used > 0 || !aggregate_nonzero)
        .map(|used| {
            vec![TokenUsageIteration {
                total_tokens: Some(used),
                input_tokens: used,
                output_tokens: 0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                model_context_window: last_window,
            }]
        });
    Some(TokenUsage {
        total_tokens,
        input_tokens,
        output_tokens,
        cache_creation_input_tokens: cache_write,
        cache_read_input_tokens: cache_read,
        model_context_window: last_window,
        iterations,
    })
}

pub(crate) fn resolve_acp_tool_name(update: &Value, previous: Option<&str>) -> String {
    super::tools::resolve_acp_tool_name_with_mcp(update, previous, &[])
}

/// Normalize ACP `rawInput` command/path variants and `diff` content blocks
/// into shapes Claudette's `ToolActivityRow` renders cleanly.
pub fn normalize_acp_tool_input(update: &Value) -> Option<Value> {
    let tool_name = resolve_acp_tool_name(update, None);
    super::tools::normalize_acp_tool_input_for_tool(update, &tool_name)
}

pub(crate) fn extract_acp_exit_code(update: &Value) -> Option<i64> {
    let raw_output = update.get("rawOutput")?.as_object()?;
    raw_output
        .get("exitCode")
        .or_else(|| raw_output.get("exit_code"))
        .and_then(Value::as_i64)
}

pub fn extract_acp_tool_output(update: &Value) -> Option<String> {
    if let Some(content) = update.get("content").and_then(Value::as_array) {
        let texts: Vec<&str> = content
            .iter()
            .filter_map(|block| {
                if block.get("type").and_then(Value::as_str) == Some("content") {
                    let inner = block.get("content")?;
                    if inner.get("type").and_then(Value::as_str) == Some("text") {
                        return inner.get("text").and_then(Value::as_str);
                    }
                }
                None
            })
            .collect();
        if !texts.is_empty() {
            return Some(texts.join("\n"));
        }
    }
    let raw_output = update.get("rawOutput")?;
    if let Some(s) = raw_output.as_str() {
        return Some(s.to_string());
    }
    if let Some(obj) = raw_output.as_object() {
        if let Some(combined) = first_string_field(obj, &["combinedOutput", "combined_output"]) {
            return Some(combined);
        }
        let stdout = obj.get("stdout").and_then(Value::as_str);
        let stderr = obj.get("stderr").and_then(Value::as_str);
        if stdout.is_some() || stderr.is_some() {
            let mut parts = Vec::new();
            if let Some(s) = stdout
                && !s.is_empty()
            {
                parts.push(s);
            }
            if let Some(s) = stderr
                && !s.is_empty()
            {
                parts.push(s);
            }
            return Some(parts.join("\n"));
        }
    }
    serde_json::to_string(raw_output).ok()
}

fn first_string_field(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(val) = obj.get(*key).and_then(Value::as_str)
            && !val.trim().is_empty()
        {
            return Some(val.to_string());
        }
    }
    None
}

/// Convert an incoming ACP client request (`session/request_permission` or
/// `elicitation/create`) into Claudette's `StreamEvent::ControlRequest`.
pub fn acp_server_request_to_control_event_with_label(
    request: &AcpRpcRequest,
    agent_label: &str,
) -> Result<Option<AgentEvent>, String> {
    let request_id = serde_json::to_string(&request.id)
        .map_err(|e| format!("Failed to encode ACP request id: {e}"))?;
    let params = request.params.as_ref().unwrap_or(&Value::Null);

    match request.method.as_str() {
        "session/request_permission" => {
            let tool_call = params.get("toolCall").unwrap_or(&Value::Null);
            let tool_call_id = tool_call
                .get("toolCallId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&request_id)
                .to_string();
            let options = params
                .get("options")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();

            // Formless servers ask user questions via `interaction_*` permission
            // requests. Map to AskUserQuestion so they are never auto-approved.
            if tool_call_id.starts_with("interaction_") {
                let question_text = tool_call
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Question");
                let q_options: Vec<Value> = options
                    .iter()
                    .filter_map(|opt| {
                        let option_id = acp_option_id(opt)?;
                        let name = opt.get("name").and_then(Value::as_str);
                        // The id and kind let a client say which choices
                        // last, and answer with the one pressed.
                        Some(json!({
                            "label": name.filter(|n| !n.trim().is_empty()).unwrap_or(option_id),
                            "description": option_id,
                            "optionId": option_id,
                            "kind": acp_kind_of_id(&options, option_id),
                        }))
                    })
                    .collect();
                let input = json!({
                    "acpMethod": "session/request_permission",
                    "acpOptions": options,
                    "questions": [{
                        "id": "interaction",
                        "header": agent_label,
                        "question": question_text,
                        "options": q_options,
                    }],
                });
                return Ok(Some(AgentEvent::Stream(StreamEvent::ControlRequest {
                    request_id,
                    request: ControlRequestInner::CanUseTool {
                        tool_name: "AskUserQuestion".to_string(),
                        tool_use_id: tool_call_id,
                        input,
                        agent_id: None,
                    },
                })));
            }

            let kind = tool_call.get("kind").and_then(Value::as_str).unwrap_or("");
            let (tool_name, approval_kind) = match kind {
                "execute" => (CODEX_COMMAND_APPROVAL_TOOL, "commandExecution"),
                "edit" | "delete" | "move" => (CODEX_FILE_CHANGE_APPROVAL_TOOL, "fileChange"),
                _ => (CODEX_PERMISSIONS_APPROVAL_TOOL, "permissions"),
            };

            let mut input = serde_json::Map::new();
            input.insert(
                "acpMethod".to_string(),
                Value::String("session/request_permission".to_string()),
            );
            input.insert("acpOptions".to_string(), Value::Array(options.clone()));
            input.insert(
                "codexApprovalKind".to_string(),
                Value::String(approval_kind.to_string()),
            );
            input.insert(
                "codexAgentLabel".to_string(),
                Value::String(agent_label.to_string()),
            );

            if let Some(norm) = normalize_acp_tool_input(tool_call)
                && let Some(obj) = norm.as_object()
            {
                if let Some(cmd) = obj.get("command").and_then(Value::as_str) {
                    input.insert("command".to_string(), Value::String(cmd.to_string()));
                }
                if let Some(cwd) = obj.get("cwd").and_then(Value::as_str) {
                    input.insert("cwd".to_string(), Value::String(cwd.to_string()));
                }
                if let Some(path) = obj.get("file_path").and_then(Value::as_str) {
                    input.insert("path".to_string(), Value::String(path.to_string()));
                }
                if let Some(old_s) = obj.get("old_string").and_then(Value::as_str) {
                    input.insert("oldText".to_string(), Value::String(old_s.to_string()));
                }
                if let Some(new_s) = obj.get("new_string").and_then(Value::as_str) {
                    input.insert("newText".to_string(), Value::String(new_s.to_string()));
                }
            }

            let security_warning = extract_agy_security_warning(&options);
            if let Some(ref warning) = security_warning {
                input.insert(
                    "securityWarning".to_string(),
                    Value::String(warning.clone()),
                );
            }
            let title = tool_call
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let reason = match (title, security_warning) {
                (Some(t), Some(w)) => Some(format!("{t}\n{w}")),
                (Some(t), None) => Some(t.to_string()),
                (None, Some(w)) => Some(w),
                (None, None) => None,
            };
            if let Some(reason) = reason {
                input.insert("reason".to_string(), Value::String(reason));
            }

            Ok(Some(AgentEvent::Stream(StreamEvent::ControlRequest {
                request_id,
                request: ControlRequestInner::CanUseTool {
                    tool_name: tool_name.to_string(),
                    tool_use_id: tool_call_id,
                    input: Value::Object(input),
                    agent_id: None,
                },
            })))
        }
        "elicitation/create" => {
            super::elicitation::elicitation_request_to_control_event(request_id, params)
        }
        _ => Ok(None),
    }
}

pub fn acp_server_request_to_control_event(
    request: &AcpRpcRequest,
) -> Result<Option<AgentEvent>, String> {
    acp_server_request_to_control_event_with_label(request, "Antigravity")
}

fn extract_agy_security_warning(options: &[Value]) -> Option<String> {
    for opt in options {
        let Some(warning) = opt
            .get("_meta")
            .and_then(|m| m.get("agy.security.warning"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        let text = warning
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                warning
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            });
        if let Some(text) = text {
            return Some(text.chars().take(WARNING_MAX_CHARS).collect());
        }
    }
    None
}

/// True when `original_input` belongs to an ACP control request.
pub fn is_acp_control_input(original_input: &Value) -> bool {
    original_input
        .get("acpMethod")
        .and_then(Value::as_str)
        .is_some()
}

/// Build the `send_control_response` payload for an ACP approval.
pub fn build_acp_approval_response_payload(
    original_input: &Value,
    approved: bool,
) -> Result<Value, String> {
    build_acp_approval_response_payload_with_option(original_input, approved, None)
}

/// ACP permission option kinds that decline the request. Every other kind,
/// including a missing or unknown one, grants it.
const ACP_REJECT_OPTION_KINDS: &[&str] = &["reject_once", "reject_always"];

/// The one kind a plain approval may select: every other kind that grants is
/// lasting, or may be (D103).
const ACP_ALLOW_ONCE_KIND: &str = "allow_once";

/// A permission option's kind as it is compared everywhere, whatever case the
/// agent writes it in. Empty when it has none.
fn acp_option_kind(option: &Value) -> String {
    let kind = option.get("kind").and_then(Value::as_str);
    kind.unwrap_or_default().trim().to_ascii_lowercase()
}

/// The kind the host gives an option id: its option's, or the widest when
/// several share the id, since the agent is sent only the id. An option that
/// declines is the narrowest, and one that may last the widest (D103).
fn acp_kind_of_id(options: &[Value], id: &str) -> String {
    options
        .iter()
        .filter(|o| acp_option_id(o) == Some(id))
        .map(acp_option_kind)
        .max_by_key(|kind| match kind.as_str() {
            k if ACP_REJECT_OPTION_KINDS.contains(&k) => 0,
            ACP_ALLOW_ONCE_KIND => 1,
            _ => 2,
        })
        .unwrap_or_default()
}

/// A permission option's id, unless it is blank.
fn acp_option_id(option: &Value) -> Option<&str> {
    option
        .get("optionId")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
}

/// Whether selecting this permission option grants the request: every kind
/// but a reject kind does, including a missing or unknown one.
pub fn acp_option_grants(option: &Value) -> bool {
    !ACP_REJECT_OPTION_KINDS.contains(&acp_option_kind(option).as_str())
}

/// The id of the option that allows a request this once, from a request's
/// list of `options`. `None`: approving it takes a choice of the user's.
pub fn acp_allow_once_id(options: &Value) -> Option<&str> {
    let mut options = options.as_array()?.iter();
    options.find_map(|o| {
        (acp_option_kind(o) == ACP_ALLOW_ONCE_KIND)
            .then(|| acp_option_id(o))
            .flatten()
    })
}

/// The request option an explicit `optionId` names, or `None` when the id is
/// blank or not one of the request's `acpOptions` (the response then falls
/// back to choosing by `approved`).
fn find_explicit_acp_option<'a>(
    original_input: &'a Value,
    explicit_option_id: Option<&str>,
) -> Option<&'a Value> {
    let requested_id = explicit_option_id.filter(|s| !s.trim().is_empty())?;
    let options = original_input.get("acpOptions").and_then(Value::as_array)?;
    let find = |same: &dyn Fn(&str) -> bool| {
        let id = |opt: &Value| {
            opt.get("optionId")
                .and_then(Value::as_str)
                .is_some_and(same)
        };
        options.iter().find(|opt| id(opt))
    };
    // As the agent wrote it first: older clients trim the id they send.
    find(&|id| id == requested_id).or_else(|| find(&|id| id.trim() == requested_id.trim()))
}

/// Whether the ACP approval response built from these arguments grants the
/// request. An explicit option the request offers decides by its kind (only
/// `reject_once` / `reject_always` decline); otherwise `approved` decides.
/// Callers that gate approvals (the factory review ceiling) use this so they
/// judge what will actually be sent, not the `approved` flag alone.
pub fn acp_approval_response_allows(
    original_input: &Value,
    approved: bool,
    explicit_option_id: Option<&str>,
) -> bool {
    match find_explicit_acp_option(original_input, explicit_option_id) {
        Some(opt) => acp_option_grants(opt),
        None => approved,
    }
}

/// Refuse an answer that would do something other than it says, for every
/// caller:
///
/// - a denial (`approved = false`) that names an option granting the request
///   (no UI sends that pair);
/// - a plain approval, which names no option the request offers, when nothing
///   allows it just once. Which lasting grant to give, and whether to, is for
///   the user to choose by name (D103).
pub fn check_acp_approval(
    original_input: &Value,
    approved: bool,
    explicit_option_id: Option<&str>,
) -> Result<(), String> {
    if find_explicit_acp_option(original_input, explicit_option_id).is_some() {
        if approved || !acp_approval_response_allows(original_input, approved, explicit_option_id) {
            return Ok(());
        }
        return Err(format!(
            "approval_option_mismatch: option {:?} grants the request but approved is false",
            explicit_option_id.unwrap_or_default().trim()
        ));
    }
    let options = original_input.get("acpOptions").unwrap_or(&Value::Null);
    if !approved || acp_allow_once_id(options).is_some() {
        return Ok(());
    }
    let choices: Vec<String> = options
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| acp_option_grants(o))
        .filter_map(|o| {
            let id = acp_option_id(o)?;
            let name = o.get("name").and_then(Value::as_str).unwrap_or(id);
            Some(format!("{name:?} (option_id {id:?})"))
        })
        .collect();
    Err(if choices.is_empty() {
        "approval_option_required: the agent offers no option to approve this with; deny it instead"
            .to_string()
    } else {
        format!(
            "approval_option_required: the agent offers no one-time approval, so approving takes \
             one of its own options, which may last: {}. Choose it by name, or deny",
            choices.join(", ")
        )
    })
}

/// Build the `send_control_response` payload for an ACP approval, optionally
/// selecting an explicit ACP `optionId` (e.g. `allow_always` vs `allow_once`).
/// Without one, an approval selects the option that allows the request once
/// and never another; see [`check_acp_approval`] for what is refused.
pub fn build_acp_approval_response_payload_with_option(
    original_input: &Value,
    approved: bool,
    explicit_option_id: Option<&str>,
) -> Result<Value, String> {
    check_acp_approval(original_input, approved, explicit_option_id)?;
    if let Some(requested_id) = find_explicit_acp_option(original_input, explicit_option_id)
        .and_then(|opt| opt.get("optionId"))
        .and_then(Value::as_str)
    {
        return Ok(json!({
            "acpMethod": "session/request_permission",
            "response": {
                "outcome": {
                    "outcome": "selected",
                    "optionId": requested_id,
                },
            },
        }));
    }
    let options = original_input.get("acpOptions").unwrap_or(&Value::Null);
    let selected_id = if approved {
        acp_allow_once_id(options)
    } else {
        let options = options.as_array().map(Vec::as_slice).unwrap_or_default();
        ACP_REJECT_OPTION_KINDS.iter().find_map(|wanted| {
            options.iter().find_map(|opt| {
                (acp_option_kind(opt) == *wanted)
                    .then(|| opt.get("optionId").and_then(Value::as_str))
                    .flatten()
            })
        })
    };
    let outcome = match selected_id {
        Some(option_id) => json!({ "outcome": "selected", "optionId": option_id }),
        None => json!({ "outcome": "cancelled" }),
    };
    Ok(json!({
        "acpMethod": "session/request_permission",
        "response": {
            "outcome": outcome,
        },
    }))
}

/// What an answer to an ACP question selects among its permission options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpAnswer<'a> {
    /// No option: a form, another agent's question, or an answer that names
    /// none (the response is then `cancelled`).
    NoOption,
    /// An option that declines.
    Declines(&'a str),
    /// An option that allows the request this once.
    AllowsOnce(&'a str),
    /// An option that allows it and can cover later requests: any other kind,
    /// including a missing or unknown one (D103).
    MayLast(&'a str),
}

impl<'a> AcpAnswer<'a> {
    fn option_id(self) -> Option<&'a str> {
        match self {
            Self::NoOption => None,
            Self::Declines(id) | Self::AllowsOnce(id) | Self::MayLast(id) => Some(id),
        }
    }

    /// Whether it grants the permission asked for.
    pub fn grants(self) -> bool {
        matches!(self, Self::AllowsOnce(_) | Self::MayLast(_))
    }
}

/// What answering an `interaction_*` question (a permission request) selects.
/// Every host and every check reads an answer here, so what is judged is what
/// is sent.
///
/// `option_id` is the option the user pressed. Without it (a client from
/// before it, the CLI, a factory lead) the answers are matched against the
/// options' names and ids, and refused when they fit more than one option.
/// Options that share an id cannot be told apart by the agent either, so the
/// widest of their kinds counts.
pub fn acp_answer<'a>(
    original_input: &'a Value,
    answers: &HashMap<String, String>,
    option_id: Option<&str>,
) -> Result<AcpAnswer<'a>, String> {
    if original_input.get("acpMethod").and_then(Value::as_str) != Some("session/request_permission")
    {
        return Ok(AcpAnswer::NoOption);
    }
    let options = original_input
        .get("acpOptions")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let selected = if option_id.is_some_and(|id| !id.trim().is_empty()) {
        find_explicit_acp_option(original_input, option_id)
            .and_then(acp_option_id)
            .ok_or("answer_option_unknown: the agent does not offer the option this answer names")?
    } else {
        let given: Vec<&str> = answers.values().map(|a| a.trim()).collect();
        let named = |o: &Value, id: &str| {
            let name = o.get("name").and_then(Value::as_str).unwrap_or(id);
            given
                .iter()
                .any(|a| !a.is_empty() && (*a == name.trim() || *a == id.trim()))
        };
        let mut ids: Vec<&str> = options
            .iter()
            .filter_map(|o| acp_option_id(o).filter(|id| named(o, id)))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        match ids[..] {
            [] => return Ok(AcpAnswer::NoOption),
            [id] => id,
            _ => {
                return Err(format!(
                    "answer_ambiguous: this answer fits more than one of the agent's options \
                     (option ids {ids:?}). Choose one by its id"
                ));
            }
        }
    };
    Ok(match acp_kind_of_id(options, selected).as_str() {
        k if ACP_REJECT_OPTION_KINDS.contains(&k) => AcpAnswer::Declines(selected),
        ACP_ALLOW_ONCE_KIND => AcpAnswer::AllowsOnce(selected),
        _ => AcpAnswer::MayLast(selected),
    })
}

/// Build the `send_control_response` payload for an ACP question
/// (`elicitation/create` form or `interaction_*` permission request).
pub fn build_acp_user_input_response_payload(
    original_input: &Value,
    answers: &HashMap<String, String>,
    option_id: Option<&str>,
) -> Result<Value, String> {
    let method = original_input
        .get("acpMethod")
        .and_then(Value::as_str)
        .ok_or_else(|| "ACP user-input payload is missing acpMethod".to_string())?;
    match method {
        "session/request_permission" => {
            let outcome = match acp_answer(original_input, answers, option_id)?.option_id() {
                Some(id) => json!({ "outcome": "selected", "optionId": id }),
                None => json!({ "outcome": "cancelled" }),
            };
            Ok(json!({
                "acpMethod": method,
                "response": { "outcome": outcome },
            }))
        }
        "elicitation/create" => Ok(super::elicitation::build_elicitation_response_payload(
            original_input,
            answers,
        )),
        _ => Err(format!("Unsupported ACP user-input method `{method}`")),
    }
}

pub fn build_acp_server_response_from_control_response(
    request_id: &str,
    response: Value,
) -> Result<Value, String> {
    let id = serde_json::from_str::<AcpRpcId>(request_id)
        .map_err(|e| format!("Invalid ACP server request id `{request_id}`: {e}"))?;
    if let Some(payload) = response.get("response").cloned() {
        return Ok(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": payload,
        }));
    }
    Ok(json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": { "outcome": { "outcome": "cancelled" } },
    }))
}

pub(crate) fn json_rpc_request_value(request: &AcpRpcRequest) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("jsonrpc".to_string(), Value::String("2.0".to_string()));
    obj.insert(
        "id".to_string(),
        serde_json::to_value(&request.id).unwrap_or(Value::Null),
    );
    obj.insert("method".to_string(), Value::String(request.method.clone()));
    if let Some(params) = &request.params {
        obj.insert("params".to_string(), params.clone());
    }
    Value::Object(obj)
}

pub(crate) fn json_rpc_notification_value(notification: &AcpRpcNotification) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("jsonrpc".to_string(), Value::String("2.0".to_string()));
    obj.insert(
        "method".to_string(),
        Value::String(notification.method.clone()),
    );
    if let Some(params) = &notification.params {
        obj.insert("params".to_string(), params.clone());
    }
    Value::Object(obj)
}

pub(crate) async fn write_acp_message<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &Value,
) -> Result<(), String> {
    let mut line = serde_json::to_string(value)
        .map_err(|e| format!("Failed to serialize ACP JSON-RPC message: {e}"))?;
    line.push('\n');
    writer
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("Failed to write ACP message: {e}"))?;
    writer
        .flush()
        .await
        .map_err(|e| format!("Failed to flush ACP stdin: {e}"))
}

pub(crate) async fn read_acp_message<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Option<AcpRpcMessage>, String> {
    let mut line = String::new();
    let mut skipped_preamble_lines = 0usize;
    loop {
        line.clear();
        let bytes = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("Failed to read ACP stdout: {e}"))?;
        if bytes == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !trimmed.starts_with('{') {
            skipped_preamble_lines += 1;
            if skipped_preamble_lines > MAX_ACP_STDOUT_PREAMBLE_LINES {
                return Err(format!(
                    "ACP stdout produced too many non-JSON lines; last: {trimmed}"
                ));
            }
            continue;
        }
        return serde_json::from_str::<AcpRpcMessage>(trimmed)
            .map(Some)
            .map_err(|e| format!("Failed to parse ACP JSON-RPC line: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn permission_input() -> Value {
        json!({
            "acpMethod": "session/request_permission",
            "acpOptions": [
                { "optionId": "allow-1", "kind": "allow_once" },
                { "optionId": "always-1", "kind": "allow_always" },
                { "optionId": "reject-1", "kind": "reject_once" },
                { "optionId": "never-1", "kind": "reject_always" },
                { "optionId": "odd-1", "kind": "something_new" },
            ],
        })
    }

    fn selected(payload: &Value) -> &str {
        payload["response"]["outcome"]["optionId"].as_str().unwrap()
    }

    /// The ceiling judges the option that will be sent: any option the request
    /// offers grants unless its kind is a reject kind; an unknown or blank id
    /// falls back to `approved`.
    #[test]
    fn acp_approval_response_allows_follows_the_explicit_option_kind() {
        let input = permission_input();
        for (approved, option, allows) in [
            (false, Some("allow-1"), true),
            (false, Some("always-1"), true),
            (false, Some("odd-1"), true),
            (true, Some("reject-1"), false),
            (false, Some("never-1"), false),
            (true, Some("missing"), true),
            (false, Some("missing"), false),
            (false, Some("  "), false),
            (true, None, true),
            (false, None, false),
        ] {
            assert_eq!(
                acp_approval_response_allows(&input, approved, option),
                allows,
                "approved={approved} option={option:?}"
            );
        }
    }

    /// A denial naming a granting option is refused; every other pair builds
    /// the payload it did before (allow-always button, reject by id, fallback).
    #[test]
    fn acp_approval_payload_refuses_a_denial_that_names_an_allow_option() {
        let input = permission_input();
        for option in ["allow-1", "always-1", "odd-1"] {
            let err = build_acp_approval_response_payload_with_option(&input, false, Some(option))
                .unwrap_err();
            assert!(err.contains("approval_option_mismatch"), "{err}");
        }
        let build = |approved, option| {
            build_acp_approval_response_payload_with_option(&input, approved, option).unwrap()
        };
        assert_eq!(selected(&build(true, Some("always-1"))), "always-1");
        assert_eq!(selected(&build(true, Some("allow-1"))), "allow-1");
        assert_eq!(selected(&build(false, Some("never-1"))), "never-1");
        assert_eq!(selected(&build(true, Some("missing"))), "allow-1");
        assert_eq!(selected(&build(false, Some("missing"))), "reject-1");
        assert_eq!(selected(&build(false, None)), "reject-1");
    }

    /// D103: a plain approval allows the request this once, or is refused with
    /// the options to choose from. It never picks a lasting grant, whatever
    /// the agent offers and however it writes the kinds.
    #[test]
    fn a_plain_approval_selects_allow_once_or_nothing() {
        let opt = |id: &str, kind: &str| json!({ "optionId": id, "name": format!("Do {id}"), "kind": kind });
        let once = opt("once", "allow_once");
        let always = opt("always", "allow_always");
        let reject = opt("no", "reject_once");
        let odd = opt("odd", "something_new");
        let bare = json!({ "optionId": "bare", "name": "Do bare" });
        for (offered, picked) in [
            // Once only, both (in either order), an odd case.
            (json!([once, reject]), Some("once")),
            (json!([once, always]), Some("once")),
            (json!([always, odd, once]), Some("once")),
            (
                json!([opt("A", "Allow_Always"), opt("o", " Allow_Once ")]),
                Some("o"),
            ),
            // Always only, in any case; neither; no kind; nothing.
            (json!([always, reject]), None),
            (json!([opt("A", "ALLOW_ALWAYS")]), None),
            (json!([odd, bare, reject]), None),
            (json!([reject]), None),
            (json!([opt(" ", "allow_once"), always]), None),
            (json!([]), None),
            (Value::Null, None),
        ] {
            let input = json!({ "acpMethod": "session/request_permission", "acpOptions": offered });
            // An id the request does not offer is no choice either.
            for option in [None, Some("  "), Some("missing")] {
                let built = build_acp_approval_response_payload_with_option(&input, true, option);
                match picked {
                    Some(id) => assert_eq!(selected(&built.unwrap()), id, "{offered}"),
                    None => {
                        let err = built.unwrap_err();
                        assert!(err.starts_with("approval_option_required: "), "{err}");
                        assert_eq!(check_acp_approval(&input, true, option), Err(err));
                    }
                }
            }
            // A denial always goes through.
            assert_eq!(check_acp_approval(&input, false, None), Ok(()));
        }

        // The refusal names what the user can choose, and choosing it works.
        let input = json!({ "acpOptions": [always, odd, reject] });
        let err = check_acp_approval(&input, true, None).unwrap_err();
        for named in ["\"Do always\" (option_id \"always\")", "\"odd\""] {
            assert!(err.contains(named), "{err}");
        }
        assert!(!err.contains("Do no"), "{err}");
        for id in ["always", "odd"] {
            let built = build_acp_approval_response_payload_with_option(&input, true, Some(id));
            assert_eq!(selected(&built.unwrap()), id);
        }
    }

    /// An id with spaces around it can be chosen, by a client that keeps them
    /// and by one that trims them, and is sent as the agent wrote it.
    #[test]
    fn an_option_id_is_matched_exactly_then_without_outer_spaces() {
        let opt = |id: &str| json!({ "optionId": id, "kind": "allow_always" });
        let sent = |options: Value, id: &str| {
            let input = json!({ "acpOptions": options });
            let built = build_acp_approval_response_payload_with_option(&input, true, Some(id));
            selected(&built.unwrap()).to_string()
        };
        assert_eq!(sent(json!([opt(" a ")]), "a"), " a ");
        assert_eq!(sent(json!([opt("a")]), " a "), "a");
        assert_eq!(sent(json!([opt("a"), opt(" a ")]), " a "), " a ");
        assert_eq!(sent(json!([opt(" a "), opt("a")]), "a"), "a");
    }

    /// Only the id reaches the agent, so a button whose id a lasting option
    /// shares says that it lasts, as the host judges its answer.
    #[test]
    fn a_question_option_shows_the_widest_kind_its_id_has() {
        let opt = |id: &str, kind: &str| json!({ "optionId": id, "name": kind, "kind": kind });
        let request = AcpRpcRequest {
            id: serde_json::from_value(json!(1)).unwrap(),
            method: "session/request_permission".into(),
            params: Some(json!({
                "toolCall": { "toolCallId": "interaction_1", "title": "Go on?" },
                "options": [
                    opt("a", "allow_once"), opt("a", "allow_always"),
                    opt("b", "allow_once"), opt("b", "reject_once"),
                    opt("c", "allow_once"), opt("c", "brand_new"),
                ],
            })),
        };
        let event = acp_server_request_to_control_event_with_label(&request, "Agent").unwrap();
        let Some(AgentEvent::Stream(StreamEvent::ControlRequest {
            request: ControlRequestInner::CanUseTool { input, .. },
            ..
        })) = event
        else {
            panic!("not a question: {event:?}");
        };
        let shown = input["questions"][0]["options"].as_array().unwrap().iter();
        let shown: Vec<_> = shown.map(|o| o["kind"].as_str().unwrap()).collect();
        let once = "allow_once";
        let always = "allow_always";
        assert_eq!(
            shown,
            [always, always, once, once, "brand_new", "brand_new"]
        );
        let judged = |id| acp_answer(&input, &HashMap::new(), Some(id)).unwrap();
        assert_eq!(judged("a"), AcpAnswer::MayLast("a"));
        assert_eq!(judged("b"), AcpAnswer::AllowsOnce("b"));
        assert_eq!(judged("c"), AcpAnswer::MayLast("c"));
    }

    /// A reject kind declines in any case, so it is neither an approval nor
    /// what a denial leaves out.
    #[test]
    fn reject_kinds_are_known_in_any_case() {
        let input = json!({ "acpOptions": [{ "optionId": "no", "kind": "Reject_Once" }] });
        assert!(!acp_approval_response_allows(&input, true, Some("no")));
        let deny = build_acp_approval_response_payload_with_option(&input, false, None).unwrap();
        assert_eq!(selected(&deny), "no");
    }

    /// An answer to an `interaction_*` question grants exactly when it
    /// selects a non-reject permission option (by name or id); the payload
    /// builder selects that same option.
    #[test]
    fn an_acp_answer_grants_as_the_answered_option_does() {
        let input = json!({
            "acpMethod": "session/request_permission",
            "acpOptions": [
                { "optionId": "allow-1", "name": "Allow", "kind": "allow_once" },
                { "optionId": "reject-1", "name": "Deny", "kind": "reject_once" },
                { "optionId": "odd-1", "name": "Maybe", "kind": "something_new" },
            ],
        });
        let answer = |a: &str| HashMap::from([("q".to_string(), a.to_string())]);
        let grants = |input: &Value, answers: &HashMap<String, String>| {
            acp_answer(input, answers, None).unwrap().grants()
        };
        for (given, allows) in [
            ("Allow", true),
            ("allow-1", true),
            (" Maybe ", true),
            ("Deny", false),
            ("reject-1", false),
            ("unrelated", false),
        ] {
            assert_eq!(grants(&input, &answer(given)), allows, "{given}");
        }
        assert!(!grants(&input, &HashMap::new()));
        let payload =
            build_acp_user_input_response_payload(&input, &answer("Allow"), None).unwrap();
        assert_eq!(selected(&payload), "allow-1");
        let payload = build_acp_user_input_response_payload(&input, &answer("x"), None).unwrap();
        assert_eq!(payload["response"]["outcome"]["outcome"], "cancelled");
        // Genuine questions carry no permission options and never grant.
        let form = json!({ "acpMethod": "elicitation/create", "acpOptions": input["acpOptions"] });
        assert!(!grants(&form, &answer("Allow")));
        let claude = json!({ "questions": [{ "question": "q" }] });
        assert!(!grants(&claude, &answer("Allow")));
    }

    /// Only `allow_once` allows once. Any other kind that grants may last, and
    /// so does an id that a lasting option shares.
    #[test]
    fn an_acp_answer_says_whether_the_option_may_last() {
        let kind_of = |options: Value, id: &str| {
            let input = json!({ "acpMethod": "session/request_permission", "acpOptions": options });
            format!(
                "{:?}",
                acp_answer(&input, &HashMap::new(), Some(id)).unwrap()
            )
        };
        for (kind, expected) in [
            (json!(" Allow_Once "), "AllowsOnce(\"a\")"),
            (json!("allow_always"), "MayLast(\"a\")"),
            (json!("something_new"), "MayLast(\"a\")"),
            (Value::Null, "MayLast(\"a\")"),
            (json!("Reject_Always"), "Declines(\"a\")"),
        ] {
            let options = json!([{ "optionId": "a", "kind": kind }]);
            assert_eq!(kind_of(options, "a"), expected, "{kind}");
        }
        let shared = json!([
            { "optionId": "a", "kind": "allow_once" }, { "optionId": "a", "kind": "allow_always" },
        ]);
        assert_eq!(kind_of(shared, "a"), "MayLast(\"a\")");
    }

    /// An answer that fits two options is refused, by name, by id or by two
    /// answers; the option's own id settles it. A client that sends no id
    /// still answers by a name that fits one option.
    #[test]
    fn an_acp_answer_that_fits_two_options_is_refused_unless_it_names_the_id() {
        let input = json!({
            "acpMethod": "session/request_permission",
            "acpOptions": [
                { "optionId": "once", "name": "Allow", "kind": "allow_once" },
                { "optionId": "always", "name": "Allow ", "kind": "allow_always" },
                { "optionId": "no", "name": "Deny", "kind": "reject_once" },
                { "optionId": "odd", "name": "no", "kind": "allow_always" },
            ],
        });
        let answers = |given: &[&str]| -> HashMap<String, String> {
            let answer = |(i, a): (usize, &&str)| (i.to_string(), a.to_string());
            given.iter().enumerate().map(answer).collect()
        };
        for given in [&["Allow"][..], &["no"], &["Deny", "always"]] {
            let err = acp_answer(&input, &answers(given), None).unwrap_err();
            assert!(err.starts_with("answer_ambiguous: "), "{given:?}: {err}");
            let sent = build_acp_user_input_response_payload(&input, &answers(given), None);
            assert!(sent.is_err(), "{given:?}");
        }
        for (given, id, sent) in [
            ("Allow", Some("once"), "once"),
            ("Allow", Some("always"), "always"),
            ("Deny", None, "no"),
            ("once", None, "once"),
        ] {
            let payload = build_acp_user_input_response_payload(&input, &answers(&[given]), id);
            assert_eq!(selected(&payload.unwrap()), sent, "{given} {id:?}");
        }
        let err = acp_answer(&input, &answers(&["Deny"]), Some("gone")).unwrap_err();
        assert!(err.starts_with("answer_option_unknown: "), "{err}");
    }

    #[test]
    fn token_usage_from_prompt_result_preserves_aggregate_and_sets_context_iteration() {
        // Multi-iteration turn where `result.usage` sums every LLM call in the
        // turn (exceeding the 1 MiB context window), while the latest
        // `usage_update` reported the true 120k context occupancy.
        let result = json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 40_000,
                "outputTokens": 5_000,
                "cachedReadTokens": 1_200_000,
                "cachedWriteTokens": 0,
                "totalTokens": 1_245_000,
            }
        });
        let usage = token_usage_from_prompt_result(&result, Some(1_048_576), Some(120_000))
            .expect("usage should parse");

        // Top-level fields stay the turn aggregate for spend attribution.
        assert_eq!(usage.total_tokens, Some(1_245_000));
        assert_eq!(usage.input_tokens, 40_000);
        assert_eq!(usage.output_tokens, 5_000);
        assert_eq!(usage.cache_read_input_tokens, Some(1_200_000));
        assert_eq!(usage.cache_creation_input_tokens, Some(0));
        assert_eq!(usage.model_context_window, Some(1_048_576));

        // `iterations[0]` carries the point-in-time context fill for the meter.
        assert_eq!(
            usage.iterations,
            Some(vec![TokenUsageIteration {
                total_tokens: Some(120_000),
                input_tokens: 120_000,
                output_tokens: 0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                model_context_window: Some(1_048_576),
            }])
        );
    }

    #[test]
    fn token_usage_from_prompt_result_omits_iteration_when_context_fill_missing_or_startup_zero() {
        let result = json!({
            "usage": {
                "inputTokens": 5_000,
                "outputTokens": 200,
                "totalTokens": 5_200,
            }
        });
        let without_update =
            token_usage_from_prompt_result(&result, Some(1_048_576), None).unwrap();
        assert_eq!(without_update.iterations, None);

        let with_startup_zero =
            token_usage_from_prompt_result(&result, Some(1_048_576), Some(0)).unwrap();
        assert_eq!(with_startup_zero.iterations, None);

        // Zero context fill is preserved when the turn itself reported zero tokens.
        let zero_result = json!({
            "usage": {
                "inputTokens": 0,
                "outputTokens": 0,
                "totalTokens": 0,
            }
        });
        let zero_turn =
            token_usage_from_prompt_result(&zero_result, Some(1_048_576), Some(0)).unwrap();
        assert_eq!(
            zero_turn.iterations.as_ref().map(|v| v[0].total_tokens),
            Some(Some(0))
        );
    }
}
