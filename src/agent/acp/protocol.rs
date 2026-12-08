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
use crate::agent::{AgentEvent, ControlRequestInner, FileAttachment, StreamEvent, TokenUsage};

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
    Some(TokenUsage {
        total_tokens,
        input_tokens,
        output_tokens,
        cache_creation_input_tokens: cache_write,
        cache_read_input_tokens: cache_read,
        model_context_window: last_window,
        iterations: None,
    })
}

pub(crate) fn resolve_acp_tool_name(update: &Value, previous: Option<&str>) -> String {
    match update.get("kind").and_then(Value::as_str) {
        Some("execute") => return "Bash".to_string(),
        Some("read") => return "Read".to_string(),
        Some("edit") => return "Edit".to_string(),
        Some("search") => return "Grep".to_string(),
        Some("fetch") => return "WebFetch".to_string(),
        _ => {}
    }
    update
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or(previous)
        .or_else(|| {
            update
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| update.get("kind").and_then(Value::as_str))
        .unwrap_or("tool")
        .to_string()
}

/// Normalize ACP `rawInput` command/path variants and `diff` content blocks
/// into shapes Claudette's `ToolActivityRow` renders cleanly.
pub fn normalize_acp_tool_input(update: &Value) -> Option<Value> {
    if let Some(content) = update.get("content").and_then(Value::as_array) {
        for block in content {
            if block.get("type").and_then(Value::as_str) == Some("diff")
                && let Some(path) = block.get("path").and_then(Value::as_str)
            {
                let old_text = block
                    .get("oldText")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let new_text = block
                    .get("newText")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                return Some(json!({
                    "file_path": path,
                    "old_string": old_text,
                    "new_string": new_text,
                }));
            }
        }
    }

    let raw_input = update.get("rawInput")?;
    if let Some(obj) = raw_input.as_object() {
        let command = first_string_field(
            obj,
            &["CommandLine", "command_line", "commandLine", "command"],
        );
        let cwd = first_string_field(
            obj,
            &[
                "Cwd",
                "WorkingDirectory",
                "working_dir",
                "workingDir",
                "cwd",
            ],
        );
        if let Some(command) = command {
            let mut normalized = serde_json::Map::new();
            normalized.insert("command".to_string(), Value::String(command));
            if let Some(cwd) = cwd {
                normalized.insert("cwd".to_string(), Value::String(cwd));
            }
            return Some(Value::Object(normalized));
        }
        let file_path = first_string_field(
            obj,
            &[
                "file_path",
                "filePath",
                "TargetFile",
                "target_file",
                "path",
                "Path",
            ],
        );
        if let Some(path) = file_path {
            let mut normalized = obj.clone();
            normalized
                .entry("file_path".to_string())
                .or_insert_with(|| Value::String(path));
            return Some(Value::Object(normalized));
        }
    }
    Some(raw_input.clone())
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
                        let option_id = opt.get("optionId").and_then(Value::as_str)?;
                        let name = opt.get("name").and_then(Value::as_str).unwrap_or(option_id);
                        Some(json!({
                            "label": name,
                            "description": option_id,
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
                },
            })))
        }
        "elicitation/create" => {
            if params.get("mode").and_then(Value::as_str) != Some("form") {
                return Ok(None);
            }
            let message = params
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let suppress_message = is_generic_question_form_message(message);
            let Some(properties) = params
                .get("requestedSchema")
                .and_then(|s| s.get("properties"))
                .and_then(Value::as_object)
            else {
                return Err("ACP elicitation form missing requestedSchema.properties".to_string());
            };

            let mut questions = Vec::new();
            let mut field_meta = Vec::new();
            for (idx, (key, prop)) in properties.iter().enumerate() {
                let prop_type = prop.get("type").and_then(Value::as_str).unwrap_or("string");
                let title = prop.get("title").and_then(Value::as_str).unwrap_or(key);
                let desc = prop.get("description").and_then(Value::as_str);
                let q_text = if !suppress_message && idx == 0 && !message.is_empty() {
                    format!("{message}\n\n{title}")
                } else if let Some(d) = desc {
                    format!("{title}\n{d}")
                } else {
                    title.to_string()
                };
                let mut options = Vec::new();
                if prop_type == "boolean" {
                    options.push(json!({ "label": "Yes", "description": "true" }));
                    options.push(json!({ "label": "No", "description": "false" }));
                } else if let Some(one_of) = prop.get("oneOf").and_then(Value::as_array) {
                    for choice in one_of {
                        if let Some(val) = choice.get("const").and_then(Value::as_str) {
                            let label = choice.get("title").and_then(Value::as_str).unwrap_or(val);
                            let cdesc = choice
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            options.push(
                                json!({ "label": label, "description": cdesc, "value": val }),
                            );
                        }
                    }
                } else if let Some(enums) = prop.get("enum").and_then(Value::as_array) {
                    for val in enums.iter().filter_map(Value::as_str) {
                        options.push(json!({ "label": val, "description": "" }));
                    }
                }
                questions.push(json!({
                    "id": key,
                    "header": title,
                    "question": q_text,
                    "multiSelect": prop_type == "array",
                    "options": options,
                }));
                field_meta.push(json!({
                    "key": key,
                    "question": q_text,
                    "type": prop_type,
                    "options": options,
                }));
            }
            if questions.is_empty() {
                return Ok(None);
            }
            let tool_use_id = format!("acp-elicit-{request_id}");
            let input = json!({
                "acpMethod": "elicitation/create",
                "acpFieldMeta": field_meta,
                "questions": questions,
            });
            Ok(Some(AgentEvent::Stream(StreamEvent::ControlRequest {
                request_id,
                request: ControlRequestInner::CanUseTool {
                    tool_name: "AskUserQuestion".to_string(),
                    tool_use_id,
                    input,
                },
            })))
        }
        _ => Ok(None),
    }
}

pub fn acp_server_request_to_control_event(
    request: &AcpRpcRequest,
) -> Result<Option<AgentEvent>, String> {
    acp_server_request_to_control_event_with_label(request, "Antigravity")
}

fn is_generic_question_form_message(message: &str) -> bool {
    let trimmed = message.trim();
    if trimmed == "The agent has a question." {
        return true;
    }
    trimmed
        .strip_prefix("The agent has ")
        .and_then(|rest| rest.strip_suffix(" questions."))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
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
    let options = original_input
        .get("acpOptions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let preferred_kinds: &[&str] = if approved {
        &["allow_once", "allow_always"]
    } else {
        &["reject_once", "reject_always"]
    };
    let selected_id = preferred_kinds.iter().find_map(|wanted| {
        options.iter().find_map(|opt| {
            (opt.get("kind").and_then(Value::as_str) == Some(*wanted))
                .then(|| opt.get("optionId").and_then(Value::as_str))
                .flatten()
                .map(str::to_string)
        })
    });
    let outcome = match selected_id {
        Some(option_id) => json!({
            "outcome": "selected",
            "optionId": option_id,
        }),
        None if approved => {
            if let Some(first_id) = options
                .first()
                .and_then(|o| o.get("optionId"))
                .and_then(Value::as_str)
            {
                json!({ "outcome": "selected", "optionId": first_id })
            } else {
                json!({ "outcome": "cancelled" })
            }
        }
        None => json!({ "outcome": "cancelled" }),
    };
    Ok(json!({
        "acpMethod": "session/request_permission",
        "response": {
            "outcome": outcome,
        },
    }))
}

/// Build the `send_control_response` payload for an ACP question
/// (`elicitation/create` form or `interaction_*` permission request).
pub fn build_acp_user_input_response_payload(
    original_input: &Value,
    answers: &HashMap<String, String>,
) -> Result<Value, String> {
    let method = original_input
        .get("acpMethod")
        .and_then(Value::as_str)
        .ok_or_else(|| "ACP user-input payload is missing acpMethod".to_string())?;
    match method {
        "session/request_permission" => {
            let options = original_input
                .get("acpOptions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let chosen = answers.values().next().map(|s| s.trim());
            let option_id = chosen.and_then(|answer| {
                options.iter().find_map(|opt| {
                    let oid = opt.get("optionId").and_then(Value::as_str)?;
                    let name = opt.get("name").and_then(Value::as_str).unwrap_or(oid);
                    (name == answer || oid == answer).then(|| oid.to_string())
                })
            });
            let outcome = match option_id {
                Some(id) => json!({ "outcome": "selected", "optionId": id }),
                None => json!({ "outcome": "cancelled" }),
            };
            Ok(json!({
                "acpMethod": method,
                "response": { "outcome": outcome },
            }))
        }
        "elicitation/create" => {
            let mut content = serde_json::Map::new();
            if let Some(fields) = original_input.get("acpFieldMeta").and_then(Value::as_array) {
                for field in fields {
                    let Some(key) = field.get("key").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(q_text) = field.get("question").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(answer) = answers.get(q_text).or_else(|| answers.get(key)) else {
                        continue;
                    };
                    let prop_type = field
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("string");
                    let value = match prop_type {
                        "boolean" => {
                            let lower = answer.trim().to_ascii_lowercase();
                            Value::Bool(matches!(lower.as_str(), "yes" | "true" | "1"))
                        }
                        "array" => Value::Array(
                            answer
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(|s| Value::String(s.to_string()))
                                .collect(),
                        ),
                        _ => {
                            let mapped = field
                                .get("options")
                                .and_then(Value::as_array)
                                .and_then(|opts| {
                                    opts.iter().find_map(|opt| {
                                        (opt.get("label").and_then(Value::as_str)
                                            == Some(answer.as_str()))
                                        .then(|| opt.get("value").and_then(Value::as_str))
                                        .flatten()
                                    })
                                })
                                .unwrap_or(answer.as_str());
                            Value::String(mapped.to_string())
                        }
                    };
                    content.insert(key.to_string(), value);
                }
            }
            Ok(json!({
                "acpMethod": method,
                "response": {
                    "action": "accept",
                    "content": Value::Object(content),
                },
            }))
        }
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
