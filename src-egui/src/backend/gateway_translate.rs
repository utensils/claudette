//! Anthropic Messages ↔ OpenAI wire translation for the local gateway
//! (`backend::gateway`). Pure functions only: no sockets, no clients.
//!
//! Covers model resolution, the error envelope and the context-window
//! preflight, plus:
//! - Requests carry structured input (system → `instructions`, tool calls
//!   and tool results as their own items, images) instead of one flattened
//!   transcript string, and can target Chat Completions as well as the
//!   Responses API.
//! - Streaming is translated event by event ([`StreamTranslator`]) instead of
//!   being synthesized from a finished message, so text and tool-call
//!   arguments reach Claude Code as the upstream produces them.

use std::collections::{BTreeMap, HashMap};

use claudette::agent_backend::AgentBackendConfig;
use serde_json::{Map, Value, json};

/// Which OpenAI endpoint a request goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upstream {
    /// `POST /v1/responses`.
    Responses,
    /// `POST /v1/chat/completions` (fallback for servers without Responses).
    ChatCompletions,
}

impl Upstream {
    pub fn path(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::ChatCompletions => "chat/completions",
        }
    }
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// A failure to answer a `/v1/messages` call, with the status the gateway
/// should return. 4xx upstream statuses pass through so Claude Code stops
/// retrying permanent input errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayError {
    pub status: u16,
    pub message: String,
}

impl GatewayError {
    /// A local failure (the upstream could not be reached): 502.
    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            status: 502,
            message: message.into(),
        }
    }

    /// From an upstream non-2xx reply, reading OpenAI's
    /// `{error: {message}}` envelope when there is one.
    pub fn from_upstream(status: u16, body: &str) -> Self {
        let message = serde_json::from_str::<Value>(body)
            .ok()
            .as_ref()
            .and_then(|v| v.get("error"))
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if body.trim().is_empty() {
                    format!("upstream returned HTTP {status} with no body")
                } else {
                    truncate_for_error(body)
                }
            });
        let status = if (400..500).contains(&status) {
            status
        } else if is_permanent_failure(&message) {
            400
        } else {
            502
        };
        Self { status, message }
    }

    /// The Anthropic error envelope Claude Code parses.
    pub fn envelope(&self) -> Value {
        json!({
            "type": "error",
            "error": {"type": error_type_for(self.status), "message": self.message},
        })
    }
}

impl std::fmt::Display for GatewayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (status={})", self.message, self.status)
    }
}

/// Anthropic `error.type` for an outbound status, so 429s stay on the SDK's
/// retry path.
pub fn error_type_for(status: u16) -> &'static str {
    match status {
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        413 => "request_too_large",
        429 => "rate_limit_error",
        400..=499 => "invalid_request_error",
        _ => "api_error",
    }
}

/// Cap an upstream body that may end up in a user-visible error.
pub fn truncate_for_error(body: &str) -> String {
    const MAX: usize = 512;
    let trimmed = body.trim();
    if trimmed.len() <= MAX {
        return trimmed.to_string();
    }
    let mut cut = MAX;
    while cut > 0 && !trimmed.is_char_boundary(cut) {
        cut -= 1;
    }
    format!(
        "{}… [truncated, {} bytes total]",
        &trimmed[..cut],
        body.len()
    )
}

/// A 5xx message that will fail the same way on retry (context overflow,
/// model not loaded): demoted to 400 so the SDK does not back off and retry.
pub fn is_permanent_failure(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "context length",
        "tokens to keep",
        "context window",
        "exceeds the maximum",
        "model is not loaded",
        "model not loaded",
        "model not found",
        "no model is loaded",
        "input is too long",
        "prompt is too long",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

// ---------------------------------------------------------------------------
// Model resolution + preflight
// ---------------------------------------------------------------------------

fn backend_lists(config: &AgentBackendConfig, model: &str) -> bool {
    config
        .manual_models
        .iter()
        .chain(&config.discovered_models)
        .any(|m| m.id == model)
}

/// Model names Claude Code invents on its own (aliases, `claude-*` ids for
/// subagents and background calls): they never name an upstream model.
pub fn is_claude_code_alias(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    let m = lower.strip_suffix("[1m]").unwrap_or(&lower);
    matches!(m, "sonnet" | "opus" | "haiku" | "opusplan" | "fable")
        || m.starts_with("claude-")
        || m.starts_with("anthropic.claude-")
        || m.contains(".anthropic.claude-")
}

/// The upstream model for a request:
/// the requested id unless it is a Claude Code alias the backend does not
/// list, else the backend default, else its first model.
pub fn request_model(config: &AgentBackendConfig, req: &Value) -> Result<String, String> {
    let requested = req
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty());
    if let Some(model) = requested
        && (backend_lists(config, model) || !is_claude_code_alias(model))
    {
        return Ok(model.to_string());
    }
    config
        .default_model
        .as_deref()
        .filter(|m| !m.trim().is_empty())
        .or_else(|| {
            config
                .discovered_models
                .first()
                .or_else(|| config.manual_models.first())
                .map(|m| m.id.as_str())
        })
        .or(requested)
        .map(str::to_string)
        .ok_or_else(|| "Missing model".to_string())
}

/// Fail fast when the request obviously exceeds the model's known context
/// window (body / 4 vs 90%).
pub fn preflight_context(
    config: &AgentBackendConfig,
    model: &str,
    upstream_req: &Value,
) -> Option<GatewayError> {
    let context = config
        .discovered_models
        .iter()
        .chain(&config.manual_models)
        .find(|m| m.id == model)
        .map(|m| m.context_window_tokens)
        .filter(|n| *n > 0)?;
    let approx = upstream_req.to_string().len() / 4;
    if approx <= (context as usize).saturating_mul(9) / 10 {
        return None;
    }
    Some(GatewayError {
        status: 400,
        message: format!(
            "Prompt is too large for the model's loaded context window. Approx {approx} tokens \
             of input vs {context} tokens of context for `{model}`. Reload the model in {} with \
             a larger context length, or pick a model with a bigger window.",
            config.label
        ),
    })
}

// ---------------------------------------------------------------------------
// Request translation
// ---------------------------------------------------------------------------

/// The text of an Anthropic content value (string or block array).
pub fn content_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|item| match item.get("type").and_then(Value::as_str) {
                Some("text") => item.get("text").and_then(Value::as_str).map(str::to_string),
                Some("tool_result") => {
                    Some(content_text(item.get("content").unwrap_or(&Value::Null)))
                }
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// An Anthropic image block as a URL (`data:` for base64 sources).
pub fn image_url(block: &Value) -> Option<String> {
    let source = block.get("source")?;
    match source.get("type").and_then(Value::as_str) {
        Some("base64") => Some(format!(
            "data:{};base64,{}",
            source
                .get("media_type")
                .and_then(Value::as_str)
                .unwrap_or("image/png"),
            source.get("data").and_then(Value::as_str)?
        )),
        Some("url") => source
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => None,
    }
}

/// Images inside a `tool_result` block's content.
fn tool_result_images(block: &Value) -> Vec<String> {
    block
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("image"))
        .filter_map(image_url)
        .collect()
}

fn tool_result_output(block: &Value) -> String {
    let text = content_text(block.get("content").unwrap_or(&Value::Null));
    if block.get("is_error").and_then(Value::as_bool) == Some(true) {
        format!("Error: {text}")
    } else {
        text
    }
}

fn blocks(content: &Value) -> Vec<Value> {
    match content {
        Value::Array(items) => items.clone(),
        Value::String(s) => vec![json!({"type": "text", "text": s})],
        Value::Null => Vec::new(),
        other => vec![json!({"type": "text", "text": other.to_string()})],
    }
}

fn system_text(req: &Value) -> Option<String> {
    req.get("system")
        .map(content_text)
        .filter(|s| !s.trim().is_empty())
}

/// Anthropic `tool_choice` → OpenAI (`auto` / `required` / `none` / one
/// named function). `chat` selects the Chat Completions object shape.
fn tool_choice(req: &Value, chat: bool) -> Option<Value> {
    let choice = req.get("tool_choice")?;
    Some(match choice.get("type").and_then(Value::as_str)? {
        "auto" => json!("auto"),
        "any" => json!("required"),
        "none" => json!("none"),
        "tool" => {
            let name = choice.get("name").and_then(Value::as_str)?;
            if chat {
                json!({"type": "function", "function": {"name": name}})
            } else {
                json!({"type": "function", "name": name})
            }
        }
        _ => return None,
    })
}

fn tools(req: &Value, chat: bool) -> Vec<Value> {
    req.get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tool| {
            let name = tool.get("name")?.as_str()?;
            let description = tool
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let parameters = tool
                .get("input_schema")
                .cloned()
                .unwrap_or_else(|| json!({"type": "object"}));
            Some(if chat {
                json!({"type": "function", "function": {
                    "name": name, "description": description, "parameters": parameters,
                }})
            } else {
                json!({
                    "type": "function", "name": name,
                    "description": description, "parameters": parameters,
                })
            })
        })
        .collect()
}

fn tool_use_arguments(block: &Value) -> String {
    block
        .get("input")
        .map(Value::to_string)
        .unwrap_or_else(|| "{}".to_string())
}

fn str_field<'a>(block: &'a Value, key: &str, fallback: &'a str) -> &'a str {
    block.get(key).and_then(Value::as_str).unwrap_or(fallback)
}

/// Copy the sampling knobs both APIs share.
fn copy_sampling(req: &Value, out: &mut Map<String, Value>) {
    for key in ["temperature", "top_p"] {
        if let Some(v) = req.get(key).filter(|v| v.is_number()) {
            out.insert(key.to_string(), v.clone());
        }
    }
}

/// `POST /v1/responses` body for an Anthropic Messages request.
pub fn responses_request(req: &Value, model: &str, stream: bool) -> Value {
    let mut input = Vec::new();
    for message in req
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let role = str_field(message, "role", "user");
        let content = message.get("content").unwrap_or(&Value::Null);
        if role == "assistant" {
            let mut text = Vec::new();
            let mut calls = Vec::new();
            for block in blocks(content) {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        let t = str_field(&block, "text", "");
                        if !t.is_empty() {
                            text.push(t.to_string());
                        }
                    }
                    Some("tool_use") => calls.push(json!({
                        "type": "function_call",
                        "call_id": str_field(&block, "id", "call"),
                        "name": str_field(&block, "name", "tool"),
                        "arguments": tool_use_arguments(&block),
                    })),
                    _ => {}
                }
            }
            if !text.is_empty() {
                input.push(json!({
                    "type": "message", "role": "assistant",
                    "content": [{"type": "output_text", "text": text.join("\n")}],
                }));
            }
            input.extend(calls);
            continue;
        }
        // User turn: text and images build one message; each tool result
        // becomes a `function_call_output` (its images follow as a message).
        let mut parts: Vec<Value> = Vec::new();
        let flush = |parts: &mut Vec<Value>, input: &mut Vec<Value>| {
            if !parts.is_empty() {
                input.push(json!({"role": "user", "content": std::mem::take(parts)}));
            }
        };
        for block in blocks(content) {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let t = str_field(&block, "text", "");
                    if !t.is_empty() {
                        parts.push(json!({"type": "input_text", "text": t}));
                    }
                }
                Some("image") => {
                    if let Some(url) = image_url(&block) {
                        parts.push(json!({"type": "input_image", "image_url": url}));
                    }
                }
                Some("tool_result") => {
                    flush(&mut parts, &mut input);
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": str_field(&block, "tool_use_id", "call"),
                        "output": tool_result_output(&block),
                    }));
                    for url in tool_result_images(&block) {
                        parts.push(json!({"type": "input_image", "image_url": url}));
                    }
                }
                _ => {}
            }
        }
        flush(&mut parts, &mut input);
    }
    let mut out = Map::new();
    out.insert("model".into(), json!(model));
    if let Some(system) = system_text(req) {
        out.insert("instructions".into(), json!(system));
    }
    out.insert("input".into(), Value::Array(input));
    let tools = tools(req, false);
    if !tools.is_empty() {
        out.insert("tools".into(), Value::Array(tools));
        if let Some(choice) = tool_choice(req, false) {
            out.insert("tool_choice".into(), choice);
        }
    }
    out.insert(
        "max_output_tokens".into(),
        req.get("max_tokens").cloned().unwrap_or(json!(4096)),
    );
    copy_sampling(req, &mut out);
    out.insert("store".into(), json!(false));
    if stream {
        out.insert("stream".into(), json!(true));
    }
    Value::Object(out)
}

/// `POST /v1/chat/completions` body for an Anthropic Messages request.
pub fn chat_request(req: &Value, model: &str, stream: bool) -> Value {
    let mut messages = Vec::new();
    if let Some(system) = system_text(req) {
        messages.push(json!({"role": "system", "content": system}));
    }
    for message in req
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let role = str_field(message, "role", "user");
        let content = message.get("content").unwrap_or(&Value::Null);
        if role == "assistant" {
            let mut text = Vec::new();
            let mut calls = Vec::new();
            for block in blocks(content) {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => text.push(str_field(&block, "text", "").to_string()),
                    Some("tool_use") => calls.push(json!({
                        "id": str_field(&block, "id", "call"),
                        "type": "function",
                        "function": {
                            "name": str_field(&block, "name", "tool"),
                            "arguments": tool_use_arguments(&block),
                        },
                    })),
                    _ => {}
                }
            }
            let text = text.join("");
            let mut m = json!({"role": "assistant", "content": if text.is_empty() { Value::Null } else { json!(text) }});
            if !calls.is_empty() {
                m["tool_calls"] = Value::Array(calls);
            }
            messages.push(m);
            continue;
        }
        let mut parts: Vec<Value> = Vec::new();
        let flush = |parts: &mut Vec<Value>, messages: &mut Vec<Value>| {
            if parts.is_empty() {
                return;
            }
            let parts = std::mem::take(parts);
            let all_text = parts.iter().all(|p| p["type"] == "text");
            let content = if all_text {
                json!(
                    parts
                        .iter()
                        .filter_map(|p| p["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            } else {
                Value::Array(parts)
            };
            messages.push(json!({"role": "user", "content": content}));
        };
        let mut deferred_images: Vec<Value> = Vec::new();
        for block in blocks(content) {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if !deferred_images.is_empty() {
                        parts.append(&mut deferred_images);
                    }
                    let t = str_field(&block, "text", "");
                    if !t.is_empty() {
                        parts.push(json!({"type": "text", "text": t}));
                    }
                }
                Some("image") => {
                    if !deferred_images.is_empty() {
                        parts.append(&mut deferred_images);
                    }
                    if let Some(url) = image_url(&block) {
                        parts.push(json!({"type": "image_url", "image_url": {"url": url}}));
                    }
                }
                Some("tool_result") => {
                    flush(&mut parts, &mut messages);
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": str_field(&block, "tool_use_id", "call"),
                        "content": tool_result_output(&block),
                    }));
                    // Defer tool-result images until after all contiguous
                    // `tool_result` blocks so we never interleave a `user`
                    // message between consecutive `role: "tool"` replies.
                    for url in tool_result_images(&block) {
                        deferred_images
                            .push(json!({"type": "image_url", "image_url": {"url": url}}));
                    }
                }
                _ => {}
            }
        }
        if !deferred_images.is_empty() {
            parts.append(&mut deferred_images);
        }
        flush(&mut parts, &mut messages);
    }
    let mut out = Map::new();
    out.insert("model".into(), json!(model));
    out.insert("messages".into(), Value::Array(messages));
    let tools = tools(req, true);
    if !tools.is_empty() {
        out.insert("tools".into(), Value::Array(tools));
        if let Some(choice) = tool_choice(req, true) {
            out.insert("tool_choice".into(), choice);
        }
    }
    if let Some(max) = req.get("max_tokens") {
        out.insert("max_tokens".into(), max.clone());
    }
    if let Some(stop) = req.get("stop_sequences").filter(|v| v.is_array()) {
        out.insert("stop".into(), stop.clone());
    }
    copy_sampling(req, &mut out);
    if stream {
        out.insert("stream".into(), json!(true));
        out.insert("stream_options".into(), json!({"include_usage": true}));
    }
    Value::Object(out)
}

/// The upstream body for `upstream`.
pub fn upstream_request(upstream: Upstream, req: &Value, model: &str, stream: bool) -> Value {
    match upstream {
        Upstream::Responses => responses_request(req, model, stream),
        Upstream::ChatCompletions => chat_request(req, model, stream),
    }
}

// ---------------------------------------------------------------------------
// Usage + stop reasons
// ---------------------------------------------------------------------------

/// Token counts in Anthropic's shape (`input_tokens` excludes cache reads).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
}

impl Usage {
    /// From a Responses (`input_tokens`) or Chat (`prompt_tokens`) usage object.
    pub fn from_openai(usage: &Value) -> Option<Self> {
        if !usage.is_object() {
            return None;
        }
        let n = |ptr: &str| usage.pointer(ptr).and_then(Value::as_u64);
        let input = n("/input_tokens")
            .or_else(|| n("/prompt_tokens"))
            .unwrap_or(0);
        let output = n("/output_tokens")
            .or_else(|| n("/completion_tokens"))
            .unwrap_or(0);
        let cached = n("/input_tokens_details/cached_tokens")
            .or_else(|| n("/prompt_tokens_details/cached_tokens"))
            .unwrap_or(0)
            .min(input);
        Some(Self {
            input: input - cached,
            output,
            cache_read: cached,
        })
    }

    pub fn to_json(self) -> Value {
        json!({
            "input_tokens": self.input,
            "output_tokens": self.output,
            "cache_read_input_tokens": self.cache_read,
            "cache_creation_input_tokens": 0,
        })
    }
}

/// Chat Completions `finish_reason` → Anthropic `stop_reason`.
pub fn chat_stop_reason(finish: &str) -> &'static str {
    match finish {
        "length" => "max_tokens",
        "tool_calls" | "function_call" => "tool_use",
        _ => "end_turn",
    }
}

/// A finished Responses object's stop reason (`incomplete` on the token cap).
fn responses_stop_reason(response: &Value, saw_tool: bool) -> &'static str {
    if response
        .pointer("/incomplete_details/reason")
        .and_then(Value::as_str)
        == Some("max_output_tokens")
    {
        "max_tokens"
    } else if saw_tool {
        "tool_use"
    } else {
        "end_turn"
    }
}

fn parse_args(raw: Option<&str>) -> Value {
    raw.filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or_else(|| json!({}))
}

fn message(id: &str, model: &str, content: Vec<Value>, stop: &str, usage: Usage) -> Value {
    let content = if content.is_empty() {
        vec![json!({"type": "text", "text": ""})]
    } else {
        content
    };
    json!({
        "id": id,
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": content,
        "stop_reason": stop,
        "stop_sequence": null,
        "usage": usage.to_json(),
    })
}

fn message_id(raw: Option<&str>) -> String {
    match raw.filter(|s| !s.is_empty()) {
        Some(id) if id.starts_with("msg_") => id.to_string(),
        Some(id) => format!("msg_{id}"),
        None => "msg_claudette_gateway".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Non-streaming responses
// ---------------------------------------------------------------------------

/// A finished Responses object → an Anthropic message.
pub fn message_from_responses(model: &str, value: &Value) -> Value {
    let mut content = Vec::new();
    let mut saw_tool = false;
    for item in value
        .get("output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match item.get("type").and_then(Value::as_str) {
            Some("message") => {
                for part in item
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(text) = part.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        content.push(json!({"type": "text", "text": text}));
                    }
                }
            }
            Some("function_call") => {
                saw_tool = true;
                content.push(json!({
                    "type": "tool_use",
                    "id": item.get("call_id").or_else(|| item.get("id")).and_then(Value::as_str).unwrap_or("call"),
                    "name": str_field(item, "name", "tool"),
                    "input": parse_args(item.get("arguments").and_then(Value::as_str)),
                }));
            }
            _ => {}
        }
    }
    if !content.iter().any(|c| c["type"] == "text")
        && let Some(text) = value
            .get("output_text")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
    {
        content.insert(0, json!({"type": "text", "text": text}));
    }
    let usage = value
        .get("usage")
        .and_then(Usage::from_openai)
        .unwrap_or_default();
    message(
        &message_id(value.get("id").and_then(Value::as_str)),
        model,
        content,
        responses_stop_reason(value, saw_tool),
        usage,
    )
}

/// A finished Chat Completions object → an Anthropic message.
pub fn message_from_chat(model: &str, value: &Value) -> Value {
    let choice = value.pointer("/choices/0").unwrap_or(&Value::Null);
    let msg = choice.get("message").unwrap_or(&Value::Null);
    let mut content = Vec::new();
    if let Some(text) = msg
        .get("content")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    {
        content.push(json!({"type": "text", "text": text}));
    }
    for call in msg
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        content.push(json!({
            "type": "tool_use",
            "id": str_field(call, "id", "call"),
            "name": call.pointer("/function/name").and_then(Value::as_str).unwrap_or("tool"),
            "input": parse_args(call.pointer("/function/arguments").and_then(Value::as_str)),
        }));
    }
    let saw_tool = content.iter().any(|c| c["type"] == "tool_use");
    let stop = match choice.get("finish_reason").and_then(Value::as_str) {
        _ if saw_tool => "tool_use",
        Some(f) => chat_stop_reason(f),
        None => "end_turn",
    };
    let usage = value
        .get("usage")
        .and_then(Usage::from_openai)
        .unwrap_or_default();
    message(
        &message_id(value.get("id").and_then(Value::as_str)),
        model,
        content,
        stop,
        usage,
    )
}

pub fn message_from_upstream(upstream: Upstream, model: &str, value: &Value) -> Value {
    match upstream {
        Upstream::Responses => message_from_responses(model, value),
        Upstream::ChatCompletions => message_from_chat(model, value),
    }
}

// ---------------------------------------------------------------------------
// Streaming
// ---------------------------------------------------------------------------

/// Splits an upstream `text/event-stream` into `data:` payloads.
#[derive(Debug, Default)]
pub struct SseParser {
    buf: Vec<u8>,
    data: String,
}

impl SseParser {
    /// Feed bytes; returns every event payload completed by them.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                if !self.data.is_empty() {
                    out.push(std::mem::take(&mut self.data));
                }
            } else if let Some(data) = line.strip_prefix("data:") {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
            }
        }
        out
    }

    /// The last event when the stream ended without a blank line.
    pub fn finish(&mut self) -> Option<String> {
        let tail = String::from_utf8_lossy(&std::mem::take(&mut self.buf)).to_string();
        if let Some(data) = tail.trim_end().strip_prefix("data:") {
            if !self.data.is_empty() {
                self.data.push('\n');
            }
            self.data.push_str(data.trim_start());
        }
        (!self.data.is_empty()).then(|| std::mem::take(&mut self.data))
    }
}

/// One Anthropic SSE frame.
pub fn sse_frame(event: &Value) -> String {
    let kind = event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("message");
    format!("event: {kind}\ndata: {event}\n\n")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    Text(usize),
    Tool(usize),
}

#[derive(Debug, Default)]
struct ToolState {
    index: usize,
    streamed_args: bool,
}

/// A Responses or Chat Completions tool call being accumulated from stream fragments.
#[derive(Debug, Default)]
struct PendingTool {
    id: Option<String>,
    name: Option<String>,
    args: String,
    saw_done: bool,
}

/// Turns upstream stream events (Responses or Chat Completions) into the
/// Anthropic event sequence: `message_start`, sequential
/// `content_block_start` / `_delta` / `_stop`, `message_delta` (stop
/// reason, usage) and `message_stop`.
#[derive(Debug)]
pub struct StreamTranslator {
    upstream: Upstream,
    model: String,
    id: Option<String>,
    started: bool,
    finished: bool,
    next_index: usize,
    open: Option<Open>,
    /// Upstream tool key (Responses `output_index`, Chat `tool_calls[].index`).
    tools: HashMap<u64, ToolState>,
    /// Tool calls buffered by upstream index until stream completion (both
    /// Chat Completions and Responses API), so interleaved parallel tool calls
    /// never drop late argument deltas and are validated as JSON objects
    /// before emission.
    pending_tools: BTreeMap<u64, PendingTool>,
    /// Monotonic key allocator for Chat Completions tool calls that omit
    /// `index` and introduce a distinct `id`.
    next_anon_tool_key: u64,
    stop: Option<&'static str>,
    usage: Usage,
}

impl StreamTranslator {
    pub fn new(upstream: Upstream, model: &str) -> Self {
        Self {
            upstream,
            model: model.to_string(),
            id: None,
            started: false,
            finished: false,
            next_index: 0,
            open: None,
            tools: HashMap::new(),
            pending_tools: BTreeMap::new(),
            next_anon_tool_key: 1 << 32,
            stop: None,
            usage: Usage::default(),
        }
    }

    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Whether clean HTTP EOF is an acceptable completion point (Chat
    /// Completions streams that sent `finish_reason` but omitted `[DONE]`).
    /// Responses API requires an explicit `response.completed` / `incomplete`
    /// terminal event.
    pub fn can_finish_on_eof(&self) -> bool {
        self.finished || (self.upstream == Upstream::ChatCompletions && self.stop.is_some())
    }

    fn start(&mut self, out: &mut Vec<Value>) {
        if self.started {
            return;
        }
        self.started = true;
        out.push(json!({
            "type": "message_start",
            "message": {
                "id": message_id(self.id.as_deref()),
                "type": "message",
                "role": "assistant",
                "model": self.model,
                "content": [],
                "stop_reason": null,
                "stop_sequence": null,
                "usage": Usage::default().to_json(),
            },
        }));
    }

    fn close(&mut self, out: &mut Vec<Value>) {
        if let Some(Open::Text(i) | Open::Tool(i)) = self.open.take() {
            out.push(json!({"type": "content_block_stop", "index": i}));
        }
    }

    fn text(&mut self, delta: &str, out: &mut Vec<Value>) {
        if delta.is_empty() {
            return;
        }
        self.start(out);
        let index = match self.open {
            Some(Open::Text(i)) => i,
            _ => {
                self.close(out);
                let i = self.next_index;
                self.next_index += 1;
                out.push(json!({
                    "type": "content_block_start", "index": i,
                    "content_block": {"type": "text", "text": ""},
                }));
                self.open = Some(Open::Text(i));
                i
            }
        };
        out.push(json!({
            "type": "content_block_delta", "index": index,
            "delta": {"type": "text_delta", "text": delta},
        }));
    }

    fn tool_start(&mut self, key: u64, id: &str, name: &str, out: &mut Vec<Value>) {
        if self.tools.contains_key(&key) {
            return;
        }
        self.start(out);
        self.close(out);
        let index = self.next_index;
        self.next_index += 1;
        out.push(json!({
            "type": "content_block_start", "index": index,
            "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}},
        }));
        self.tools.insert(
            key,
            ToolState {
                index,
                streamed_args: false,
            },
        );
        self.open = Some(Open::Tool(index));
    }

    fn tool_args(&mut self, key: u64, delta: &str, out: &mut Vec<Value>) {
        if delta.is_empty() {
            return;
        }
        let Some(tool) = self.tools.get_mut(&key) else {
            return;
        };
        // Blocks are strictly sequential in Anthropic's stream: arguments
        // for a block that has already closed cannot be delivered.
        if self.open != Some(Open::Tool(tool.index)) {
            tracing::warn!(target: "claudette::backend", "gateway: late tool-call arguments dropped");
            return;
        }
        tool.streamed_args = true;
        out.push(json!({
            "type": "content_block_delta", "index": tool.index,
            "delta": {"type": "input_json_delta", "partial_json": delta},
        }));
    }

    /// Validate and emit every buffered tool call as its own sequential block,
    /// in upstream index order, each carrying its full validated JSON object
    /// arguments. Fails closed if any call is missing its id/name or has
    /// truncated/non-object JSON arguments.
    fn flush_pending_tools(&mut self, out: &mut Vec<Value>) -> Result<(), GatewayError> {
        let pending = std::mem::take(&mut self.pending_tools);
        // Validate every buffered call before emitting any block.
        let mut validated = Vec::with_capacity(pending.len());
        for (key, tool) in pending {
            let id = tool.id.filter(|s| !s.trim().is_empty()).ok_or_else(|| {
                GatewayError::internal(format!(
                    "incomplete tool call at index {key}: missing call id"
                ))
            })?;
            let name = tool.name.filter(|s| !s.trim().is_empty()).ok_or_else(|| {
                GatewayError::internal(format!(
                    "incomplete tool call at index {key}: missing tool name"
                ))
            })?;
            let trimmed = tool.args.trim();
            let args = if trimmed.is_empty() {
                "{}".to_string()
            } else {
                let parsed: Value = serde_json::from_str(trimmed).map_err(|e| {
                    GatewayError::internal(format!(
                        "incomplete or invalid JSON arguments for tool `{name}`: {e}"
                    ))
                })?;
                if !parsed.is_object() {
                    return Err(GatewayError::internal(format!(
                        "tool `{name}` arguments must be a JSON object"
                    )));
                }
                trimmed.to_string()
            };
            validated.push((key, id, name, args));
        }
        for (key, id, name, args) in validated {
            self.tool_start(key, &id, &name, out);
            self.tool_args(key, &args, out);
            self.close(out);
        }
        Ok(())
    }

    /// Close the message (idempotent). Validates buffered tool calls before
    /// emitting `message_delta` / `message_stop`.
    pub fn finish(&mut self, out: &mut Vec<Value>) -> Result<(), GatewayError> {
        if self.finished {
            return Ok(());
        }
        self.start(out);
        self.flush_pending_tools(out)?;
        self.close(out);
        self.finished = true;
        let stop = match self.stop {
            Some("max_tokens") => "max_tokens",
            _ if !self.tools.is_empty() => "tool_use",
            Some(s) => s,
            None => "end_turn",
        };
        out.push(json!({
            "type": "message_delta",
            "delta": {"stop_reason": stop, "stop_sequence": null},
            "usage": self.usage.to_json(),
        }));
        out.push(json!({"type": "message_stop"}));
        Ok(())
    }

    /// Translate one upstream `data:` payload.
    pub fn push(&mut self, data: &str) -> Result<Vec<Value>, GatewayError> {
        let mut out = Vec::new();
        if self.finished {
            return Ok(out);
        }
        let data = data.trim();
        if data == "[DONE]" {
            self.finish(&mut out)?;
            return Ok(out);
        }
        if data.is_empty() {
            return Ok(out);
        }
        let event: Value = serde_json::from_str(data)
            .map_err(|e| GatewayError::internal(format!("Invalid upstream stream event: {e}")))?;
        match self.upstream {
            Upstream::Responses => self.push_responses(&event, &mut out)?,
            Upstream::ChatCompletions => self.push_chat(&event, &mut out)?,
        }
        Ok(out)
    }

    fn push_responses(&mut self, event: &Value, out: &mut Vec<Value>) -> Result<(), GatewayError> {
        let index = event
            .get("output_index")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        match event.get("type").and_then(Value::as_str) {
            Some("response.created") => {
                if self.id.is_none() {
                    self.id = event
                        .pointer("/response/id")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                self.start(out);
            }
            Some("response.output_text.delta") => {
                self.text(str_field(event, "delta", ""), out);
            }
            Some("response.output_item.added") => {
                let item = event.get("item").unwrap_or(&Value::Null);
                if item.get("type").and_then(Value::as_str) == Some("function_call") {
                    self.start(out);
                    let entry = self.pending_tools.entry(index).or_default();
                    if let Some(id) = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        entry.id.get_or_insert_with(|| id.to_string());
                    }
                    if let Some(name) = item
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        entry.name.get_or_insert_with(|| name.to_string());
                    }
                    if let Some(args) = item
                        .get("arguments")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        entry.args.push_str(args);
                    }
                }
            }
            Some("response.function_call_arguments.delta") => {
                let delta = str_field(event, "delta", "");
                if !delta.is_empty() {
                    self.start(out);
                    let entry = self.pending_tools.entry(index).or_default();
                    if !entry.saw_done {
                        entry.args.push_str(delta);
                    }
                }
            }
            Some("response.output_item.done") => {
                let item = event.get("item").unwrap_or(&Value::Null);
                if item.get("type").and_then(Value::as_str) == Some("function_call") {
                    self.start(out);
                    let entry = self.pending_tools.entry(index).or_default();
                    if let Some(id) = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        entry.id.get_or_insert_with(|| id.to_string());
                    }
                    if let Some(name) = item
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        entry.name.get_or_insert_with(|| name.to_string());
                    }
                    // Servers that skip argument deltas send them whole here.
                    if entry.args.is_empty()
                        && let Some(args) = item.get("arguments").and_then(Value::as_str)
                    {
                        entry.args.push_str(args);
                    }
                    entry.saw_done = true;
                }
            }
            Some("response.completed" | "response.incomplete") => {
                let response = event.get("response").unwrap_or(&Value::Null);
                if let Some(usage) = response.get("usage").and_then(Usage::from_openai) {
                    self.usage = usage;
                }
                let has_tools = !self.tools.is_empty() || !self.pending_tools.is_empty();
                self.stop = Some(responses_stop_reason(response, has_tools));
                self.finish(out)?;
            }
            Some("response.failed" | "error") => {
                let message = event
                    .pointer("/response/error/message")
                    .or_else(|| event.pointer("/error/message"))
                    .or_else(|| event.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("upstream response failed");
                return Err(GatewayError::internal(message.to_string()));
            }
            _ => {}
        }
        Ok(())
    }

    fn push_chat(&mut self, event: &Value, out: &mut Vec<Value>) -> Result<(), GatewayError> {
        if let Some(err) = event.get("error") {
            let message = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("upstream stream error");
            return Err(GatewayError::internal(message.to_string()));
        }
        if self.id.is_none() {
            self.id = event.get("id").and_then(Value::as_str).map(str::to_string);
        }
        self.start(out);
        if let Some(choice) = event.pointer("/choices/0") {
            let delta = choice.get("delta").unwrap_or(&Value::Null);
            if let Some(text) = delta.get("content").and_then(Value::as_str) {
                self.text(text, out);
            }
            for (pos, call) in delta
                .get("tool_calls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
            {
                let id_opt = call
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let key = match call.get("index").and_then(Value::as_u64) {
                    Some(idx) => idx,
                    None => {
                        let base = pos as u64;
                        let collides = id_opt.is_some_and(|new_id| {
                            self.pending_tools
                                .get(&base)
                                .and_then(|t| t.id.as_deref())
                                .is_some_and(|old_id| old_id != new_id)
                        });
                        if collides {
                            let k = self.next_anon_tool_key;
                            self.next_anon_tool_key += 1;
                            k
                        } else {
                            base
                        }
                    }
                };
                let pending = self.pending_tools.entry(key).or_default();
                if let Some(id) = id_opt {
                    pending.id.get_or_insert_with(|| id.to_string());
                }
                if let Some(name) = call.pointer("/function/name").and_then(Value::as_str)
                    && !name.is_empty()
                {
                    pending.name.get_or_insert_with(|| name.to_string());
                }
                if let Some(args) = call.pointer("/function/arguments").and_then(Value::as_str) {
                    pending.args.push_str(args);
                }
            }
            if let Some(finish) = choice.get("finish_reason").and_then(Value::as_str) {
                self.stop = Some(chat_stop_reason(finish));
            }
        }
        if let Some(usage) = event.get("usage").and_then(Usage::from_openai) {
            self.usage = usage;
        }
        Ok(())
    }
}

/// An Anthropic message rebuilt from its own stream events (used to check
/// the stream translation against the non-streaming one).
#[cfg(test)]
pub fn fold_events(events: &[Value]) -> Value {
    let mut msg = Value::Null;
    let mut partial: HashMap<u64, String> = HashMap::new();
    for e in events {
        match e.get("type").and_then(Value::as_str) {
            Some("message_start") => msg = e["message"].clone(),
            Some("content_block_start") => {
                if let Some(content) = msg["content"].as_array_mut() {
                    content.push(e["content_block"].clone());
                }
            }
            Some("content_block_delta") => {
                let i = e["index"].as_u64().unwrap_or(0);
                let d = &e["delta"];
                if let Some(t) = d.get("text").and_then(Value::as_str)
                    && let Some(block) = msg["content"].get_mut(i as usize)
                {
                    let prev = block["text"].as_str().unwrap_or("").to_string();
                    block["text"] = json!(prev + t);
                } else if let Some(p) = d.get("partial_json").and_then(Value::as_str) {
                    partial.entry(i).or_default().push_str(p);
                }
            }
            Some("content_block_stop") => {
                let i = e["index"].as_u64().unwrap_or(0);
                if let Some(raw) = partial.remove(&i)
                    && let Some(block) = msg["content"].get_mut(i as usize)
                {
                    block["input"] = parse_args(Some(&raw));
                }
            }
            Some("message_delta") => {
                msg["stop_reason"] = e["delta"]["stop_reason"].clone();
                msg["usage"] = e["usage"].clone();
            }
            _ => {}
        }
    }
    msg
}
