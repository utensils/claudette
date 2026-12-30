//! Stdio MCP server. Runs as a grandchild of the Tauri parent: the parent
//! tells the Claude CLI (via `--mcp-config`) to spawn `claudette-tauri
//! --agent-mcp`, and the CLI hands stdin/stdout to that grandchild as the
//! MCP transport. The grandchild authenticates back to the parent over a
//! local socket whose address + token come in via env vars.
//!
//! Wire format: line-delimited JSON-RPC 2.0 (one request per line on stdin,
//! one response per line on stdout). Notifications (no `id`) get no reply.

use std::io;

use interprocess::local_socket::tokio::{Stream, prelude::*};
use interprocess::local_socket::{GenericFilePath, GenericNamespaced, Name};

#[cfg(unix)]
#[allow(dead_code)]
const _UNUSED_ON_UNIX: Option<GenericNamespaced> = None;
#[cfg(windows)]
#[allow(dead_code)]
const _UNUSED_ON_WINDOWS: Option<GenericFilePath> = None;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::agent_mcp::protocol::{
    BridgePayload, BridgeRequest, BridgeResponse, JsonRpcRequest, JsonRpcResponse,
    MCP_PROTOCOL_VERSION, error_codes,
};
use crate::agent_mcp::resources;
use crate::agent_mcp::tools::send_to_user::{
    ALLOWED_DOCUMENT_TYPES, ALLOWED_IMAGE_TYPES, allowed_text_types,
};
use crate::agent_mcp::tools::{documents, factory, factory_proposal, interaction, progress};

pub const ENV_SOCKET_ADDR: &str = "CLAUDETTE_MCP_SOCKET";
/// Full bridge token. Set only in the MCP server's `--mcp-config` env block,
/// never on the agent process env (every Bash child would inherit it).
pub const ENV_TOKEN: &str = "CLAUDETTE_MCP_TOKEN";
/// Hook-only bridge credential, set on the agent process env so Claude Code
/// hook commands can post `HookEvent`s. The bridge rejects it for anything
/// else.
pub const ENV_HOOK_TOKEN: &str = "CLAUDETTE_HOOK_TOKEN";
/// Set to `"true"` by the parent when the experimental "Claudette MCP" feature
/// is on. The grandchild has no DB access, so this env var is how it learns
/// whether to advertise + accept the interaction tools (`ask_user`,
/// `request_review`, `present_conclusion`). Absent / any other value = off.
pub const ENV_INTERACTION_ENABLED: &str = "CLAUDETTE_MCP_INTERACTION";
/// Set to `"true"` by the parent when documents are enabled at launch
/// (`documents::settings::documents_enabled`). The grandchild lists the
/// `doc_*` tools only then; the parent checks the setting again on every
/// call. Absent / any other value = off.
pub const ENV_DOCUMENTS_ENABLED: &str = "CLAUDETTE_MCP_DOCUMENTS";
/// Set to `"true"` by the parent when rich blocks are enabled at launch
/// ([`crate::agent_mcp::rich_blocks_enabled`]). The grandchild lists and serves
/// the `claudette://rich-blocks` resource only then. Absent / any other value
/// = off.
pub const ENV_RICH_BLOCKS_ENABLED: &str = "CLAUDETTE_MCP_RICH_BLOCKS";
/// Set to `"true"` by the parent when running a Claudette Chat (app-level)
/// session. In this mode the server advertises and forwards `claudette_*`
/// configuration/orchestration tools via the parent bridge instead of
/// workspace tools. Absent / any other value = off.
pub const ENV_APP_CHAT_MODE: &str = "CLAUDETTE_MCP_APP_CHAT";
pub const SEND_TO_USER_TOOL_NAME: &str = "send_to_user";
pub const SCHEDULE_WAKEUP_TOOL_NAME: &str = "ScheduleWakeup";
pub const CRON_CREATE_TOOL_NAME: &str = "CronCreate";
pub const CRON_LIST_TOOL_NAME: &str = "CronList";
pub const CRON_DELETE_TOOL_NAME: &str = "CronDelete";
pub const MONITOR_TOOL_NAME: &str = "Monitor";
pub const ASK_USER_TOOL_NAME: &str = "ask_user";
pub const REQUEST_REVIEW_TOOL_NAME: &str = "request_review";
pub const PRESENT_CONCLUSION_TOOL_NAME: &str = "present_conclusion";
pub const SERVER_NAME: &str = "claudette";

/// What the stdio server reads from its env (the `--mcp-config` env block,
/// see [`super::launch::server_entry`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    pub socket_addr: String,
    pub token: String,
    pub interaction_enabled: bool,
    pub documents_enabled: bool,
    pub rich_blocks_enabled: bool,
    pub app_chat_mode: bool,
}

impl ServerConfig {
    /// Read the config through `lookup` (the process env in the app). The
    /// socket and token are required, so a misconfigured spawn fails loud.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> io::Result<Self> {
        let required =
            |key: &str| lookup(key).ok_or_else(|| io::Error::other(format!("{key} not set")));
        let on = |key: &str| lookup(key).as_deref() == Some("true");
        Ok(Self {
            socket_addr: required(ENV_SOCKET_ADDR)?,
            token: required(ENV_TOKEN)?,
            interaction_enabled: on(ENV_INTERACTION_ENABLED),
            documents_enabled: on(ENV_DOCUMENTS_ENABLED),
            rich_blocks_enabled: on(ENV_RICH_BLOCKS_ENABLED),
            app_chat_mode: on(ENV_APP_CHAT_MODE),
        })
    }
}

/// Run the stdio MCP server until stdin EOFs, configured from the process
/// env ([`ServerConfig::from_lookup`]).
pub async fn run_stdio() -> io::Result<()> {
    let config = ServerConfig::from_lookup(|key| std::env::var(key).ok())?;
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    serve(BufReader::new(stdin), &mut stdout, &config).await
}

/// Generic server loop, parameterised over the IO so we can unit-test it
/// against in-memory pipes.
pub async fn serve<R, W>(mut reader: R, writer: &mut W, config: &ServerConfig) -> io::Result<()>
where
    R: AsyncBufReadExt + Unpin,
    W: AsyncWriteExt + Unpin,
{
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            return Ok(());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match serde_json::from_str::<JsonRpcRequest>(trimmed) {
            Err(e) => Some(JsonRpcResponse::error(
                Value::Null,
                error_codes::PARSE_ERROR,
                format!("parse error: {e}"),
            )),
            Ok(req) => handle_request(req, config).await,
        };

        if let Some(resp) = response {
            let mut bytes = serde_json::to_vec(&resp)
                .map_err(|e| io::Error::other(format!("serialize response: {e}")))?;
            bytes.push(b'\n');
            writer.write_all(&bytes).await?;
            writer.flush().await?;
        }
    }
}

async fn handle_request(req: JsonRpcRequest, config: &ServerConfig) -> Option<JsonRpcResponse> {
    // Notifications carry no id and expect no response.
    let id = req.id.clone()?;

    match req.method.as_str() {
        "initialize" => Some(JsonRpcResponse::success(
            id,
            initialize_result(
                config.app_chat_mode,
                config.interaction_enabled,
                config.rich_blocks_enabled,
            ),
        )),
        "tools/list" => {
            let result = if config.app_chat_mode {
                app_chat_tools_list_result(config).await
            } else {
                let mut result =
                    tools_list_result(config.interaction_enabled, config.documents_enabled);
                append_factory_tools(&mut result, &config.socket_addr, &config.token).await;
                result
            };
            Some(JsonRpcResponse::success(id, result))
        }
        "tools/call" => Some(handle_tools_call(id, req.params, config).await),
        "resources/list" => Some(JsonRpcResponse::success(
            id,
            resources::list_result(config.rich_blocks_enabled),
        )),
        "resources/templates/list" => Some(JsonRpcResponse::success(
            id,
            resources::templates_list_result(),
        )),
        "resources/read" => Some(resources::read(
            id,
            req.params.as_ref(),
            config.rich_blocks_enabled,
        )),
        _ => Some(JsonRpcResponse::error(
            id,
            error_codes::METHOD_NOT_FOUND,
            format!("method not found: {}", req.method),
        )),
    }
}

fn initialize_result(
    app_chat_mode: bool,
    interaction_enabled: bool,
    rich_blocks_enabled: bool,
) -> Value {
    let instructions = if app_chat_mode {
        let mut s = "The Claudette MCP server exposes Claudette's app-level configuration \
            and orchestration tools (`claudette_*`) for Claudette Chat. Use these tools to \
            inspect context, repositories, workspaces, routines, factories, recipe templates, \
            and settings; create workspaces or send prompts; create and manage scheduled \
            routines; update safe app settings; validate and simulate Lua factory workflow \
            policies (`claudette_validate_workflow`); save recipe templates; and propose \
            factories (`claudette_propose_factory`). Always validate Lua workflows before \
            saving or proposing them."
            .to_string();
        if interaction_enabled {
            s.push_str(
                " Use `ask_user` to ask clarifying questions and `request_review` to get the \
                user's verdict on a consequential plan.",
            );
        }
        s
    } else {
        // The `instructions` field is the spec-blessed channel for telling the
        // host (and through it, the model) when this server is relevant. It
        // complements the per-tool description rather than duplicating it: the
        // tool description covers *how* to call `send_to_user`, this paragraph
        // covers *when* the whole server is the right tool to reach for.
        let mut instructions = "The Claudette MCP server lets the agent deliver a \
            file inline in the user's chat surface and gives agents native \
            scheduling tools. Use `send_to_user` for deliverable artifacts. \
            Do NOT use it for arbitrary binaries, archives, or oversized \
            files; for those, tell the user the absolute path on disk. \
            Use `ScheduleWakeup` for one-shot delayed re-entry, `CronCreate`, \
            `CronList`, and `CronDelete` for recurring routines, and `Monitor` \
            to subscribe to background task output without polling."
            .to_string();
        instructions.push(' ');
        instructions.push_str(progress::GUIDANCE);
        // Only advertise the interaction tools when the experimental feature is on
        // — otherwise they aren't in `tools/list` and steering toward them would
        // point the model at tools it can't call.
        if interaction_enabled {
            instructions.push_str(
                " For interaction with the user, prefer these Claudette-native tools \
                over plain chat text (and over harness-specific controls when \
                present): `ask_user` to ask one or more questions and wait for the \
                answer, `request_review` to have the user approve / deny / suggest \
                changes to a plan or decision and wait for their verdict, and \
                `present_conclusion` to deliver a final summary of completed work \
                (it is recorded in the transcript).",
            );
        }
        instructions
    };
    // `resources` only while rich blocks are on (the one resource is
    // `claudette://rich-blocks`), so a session with them off initializes
    // exactly as before the resource existed.
    let mut capabilities = json!({ "tools": {} });
    if rich_blocks_enabled {
        capabilities["resources"] = json!({});
    }
    json!({
        "protocolVersion": MCP_PROTOCOL_VERSION,
        "capabilities": capabilities,
        "serverInfo": {
            "name": SERVER_NAME,
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": instructions,
    })
}

fn ask_user_tool_definition() -> Value {
    json!({
        "name": ASK_USER_TOOL_NAME,
        "description": "REQUIRED way to ask the user a question in Claudette. Ask one or more \
                       questions and BLOCK until they answer. Use this instead of asking in \
                       plain chat text, and instead of any native/built-in question tool \
                       (e.g. AskUserQuestion) — `mcp__claudette__ask_user` is the correct \
                       tool here. Renders as interactive option buttons in the Claudette \
                       chat surface (the user can also type a freeform answer). Returns the \
                       user's answers keyed by question text.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "questions": {
                    "type": "array",
                    "description": "1–4 questions to ask.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "question": { "type": "string", "description": "The full question text." },
                            "header": { "type": "string", "description": "Short label/chip for the question (optional)." },
                            "multiSelect": { "type": "boolean", "description": "Allow selecting multiple options (optional)." },
                            "options": {
                                "type": "array",
                                "description": "Up to 8 choices (optional). An 'Other'/freeform path always exists.",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "label": { "type": "string", "description": "The choice the user sees." },
                                        "description": { "type": "string", "description": "Optional explanation of the choice." }
                                    },
                                    "required": ["label"]
                                }
                            }
                        },
                        "required": ["question"]
                    }
                }
            },
            "required": ["questions"]
        }
    })
}

fn request_review_tool_definition() -> Value {
    json!({
        "name": REQUEST_REVIEW_TOOL_NAME,
        "description": "REQUIRED way to get the user's sign-off on a plan or decision in \
                       Claudette. Ask the user to review and BLOCK until they respond with a \
                       verdict: approve, deny, or suggest changes (with an optional note). \
                       Call `mcp__claudette__request_review` (not plain chat) before acting \
                       on a plan or any consequential, hard-to-reverse decision. Returns the \
                       verdict and any note the user left.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "summary": { "type": "string", "description": "The plan or decision to review, as concise markdown." },
                "detail": { "type": "string", "description": "Optional additional detail / rationale shown below the summary." }
            },
            "required": ["summary"]
        }
    })
}

async fn app_chat_tools_list_result(config: &ServerConfig) -> Value {
    let req = BridgeRequest {
        token: config.token.clone(),
        payload: BridgePayload::AppChatToolList,
    };
    let mut tools = match tokio::time::timeout(
        FACTORY_LIST_TIMEOUT,
        send_to_bridge(&config.socket_addr, &req),
    )
    .await
    {
        Ok(Ok(BridgeResponse {
            ok: true,
            data: Some(Value::Array(list)),
            ..
        })) => list,
        _ => Vec::new(),
    };
    if config.interaction_enabled {
        tools.push(ask_user_tool_definition());
        tools.push(request_review_tool_definition());
    }
    json!({ "tools": tools })
}

fn tools_list_result(interaction_enabled: bool, documents_enabled: bool) -> Value {
    let allowed_types: Vec<&str> = ALLOWED_IMAGE_TYPES
        .iter()
        .chain(ALLOWED_DOCUMENT_TYPES.iter())
        .copied()
        .chain(allowed_text_types())
        .collect();

    let mut result = json!({
        "tools": [{
            "name": SEND_TO_USER_TOOL_NAME,
            "description": "Deliver a file to the user inline in the Claudette chat surface. \
                           Supported types: images (PNG/JPEG/GIF/WebP/SVG), PDF, plain text, \
                           CSV, JSON, and Markdown. Each type has its own size cap; the call \
                           is rejected for oversized or unsupported types. The file must \
                           already exist on disk — pass its absolute path. Renders inline \
                           with a type-aware preview; the user can click to enlarge or \
                           download. For anything outside the supported set (binaries, \
                           archives, oversized files), do NOT call this tool — instead, \
                           tell the user the absolute path on disk so they can open it \
                           manually.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": {
                        "type": "string",
                        "description": "Absolute path to the file on the local filesystem."
                    },
                    "media_type": {
                        "type": "string",
                        "description": "MIME type of the file.",
                        "enum": allowed_types,
                    },
                    "caption": {
                        "type": "string",
                        "description": "Optional caption shown alongside the attachment."
                    }
                },
                "required": ["file_path", "media_type"]
            }
        }, {
            "name": SCHEDULE_WAKEUP_TOOL_NAME,
            "description": "Schedule a one-shot native Claudette wakeup for this chat session. \
                           Provide either delaySeconds or fireAt. When it fires, Claudette \
                           persists a user-visible scheduled prompt and re-enters the agent.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "delaySeconds": { "type": "integer", "description": "Positive delay in seconds." },
                    "fireAt": { "type": "string", "description": "RFC3339 UTC/local timestamp to fire at." },
                    "prompt": { "type": "string", "description": "Prompt to send when the wakeup fires." },
                    "reason": { "type": "string", "description": "Optional short reason shown in the wakeup context." }
                },
                "required": ["prompt"]
            }
        }, {
            "name": CRON_CREATE_TOOL_NAME,
            "description": "Create a native Claudette scheduled routine using a standard 5-field cron expression in local time.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Optional stable name for manual run/delete." },
                    "cron": { "type": "string", "description": "Standard 5-field cron: minute hour day-of-month month day-of-week." },
                    "prompt": { "type": "string", "description": "Prompt to send each time the routine fires." },
                    "recurring": { "type": "boolean", "description": "true by default. false fires once at the next match then disables itself." }
                },
                "required": ["cron", "prompt"]
            }
        }, {
            "name": CRON_LIST_TOOL_NAME,
            "description": "List native Claudette scheduled wakeups and routines.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }, {
            "name": CRON_DELETE_TOOL_NAME,
            "description": "Delete a native Claudette scheduled routine by id or name.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Routine id or name." }
                },
                "required": ["id"]
            }
        }, {
            "name": MONITOR_TOOL_NAME,
            "description": "Subscribe this chat session to future output lines from a background task \
                           (Bash run_in_background, a backgrounded Agent/subagent, or a Workflow). \
                           The task id comes from the originating tool result or task notification.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "description": "Background task id or originating tool_use_id." },
                    "until": { "type": "string", "description": "Optional condition the agent is waiting for." }
                },
                "required": ["task_id"]
            }
        }, progress::definition(), ask_user_tool_definition(), request_review_tool_definition(), {
            "name": PRESENT_CONCLUSION_TOOL_NAME,
            "description": "Call `mcp__claudette__present_conclusion` when you finish a unit of \
                           work to present a final summary. Recorded in the transcript and \
                           surfaced to the user as a conclusion card. Does NOT block — use it as \
                           you wrap up, not to ask a question. List any produced files in \
                           `artifacts` (deliver them separately with send_to_user if the user \
                           should see them inline).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "Markdown summary of what was done." },
                    "title": { "type": "string", "description": "Optional short headline for the conclusion card." },
                    "artifacts": {
                        "type": "array",
                        "description": "Optional list of file paths produced by the work.",
                        "items": { "type": "string" }
                    }
                },
                "required": ["summary"]
            }
        }]
    });

    // Hide the interaction tools entirely when the experimental "Claudette MCP"
    // feature is off, so the model never sees — or tries to call — ask_user /
    // request_review / present_conclusion. Mirrors the env gate the grandchild
    // was launched with; the base attachment + scheduling tools always remain.
    if !interaction_enabled && let Some(tools) = result["tools"].as_array_mut() {
        tools.retain(|t| {
            !matches!(
                t["name"].as_str(),
                Some(ASK_USER_TOOL_NAME | REQUEST_REVIEW_TOOL_NAME | PRESENT_CONCLUSION_TOOL_NAME)
            )
        });
    }
    // The `doc_*` tools only when documents were enabled at launch.
    if documents_enabled && let Some(tools) = result["tools"].as_array_mut() {
        tools.extend(documents::definitions());
    }
    result
}

async fn handle_tools_call(
    id: Value,
    params: Option<Value>,
    config: &ServerConfig,
) -> JsonRpcResponse {
    let (socket_addr, token) = (config.socket_addr.as_str(), config.token.as_str());
    let params = match params {
        Some(p) => p,
        None => {
            return JsonRpcResponse::error(
                id,
                error_codes::INVALID_PARAMS,
                "missing params for tools/call",
            );
        }
    };

    let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or(Value::Null);
    if config.app_chat_mode {
        match name {
            ASK_USER_TOOL_NAME if config.interaction_enabled => {
                return handle_ask_user_tool(id, args, socket_addr, token).await;
            }
            REQUEST_REVIEW_TOOL_NAME if config.interaction_enabled => {
                return handle_request_review_tool(id, args, socket_addr, token).await;
            }
            ASK_USER_TOOL_NAME | REQUEST_REVIEW_TOOL_NAME | PRESENT_CONCLUSION_TOOL_NAME => {
                return JsonRpcResponse::error(
                    id,
                    error_codes::METHOD_NOT_FOUND,
                    format!("no tool named {name:?}"),
                );
            }
            _ if crate::app_chat::tools::is_app_chat_tool(name) || !name.is_empty() => {
                return handle_app_chat_tool(id, name, args, socket_addr, token).await;
            }
            _ => {
                return JsonRpcResponse::error(
                    id,
                    error_codes::METHOD_NOT_FOUND,
                    format!("no tool named {name:?}"),
                );
            }
        }
    }
    // Defense in depth: the interaction tools aren't advertised when the
    // experimental feature is off, but a stale/cached agent could still call
    // one. Reject with method-not-found so it's treated as a non-existent tool.
    let is_interaction_tool = matches!(
        name,
        ASK_USER_TOOL_NAME | REQUEST_REVIEW_TOOL_NAME | PRESENT_CONCLUSION_TOOL_NAME
    );
    if is_interaction_tool && !config.interaction_enabled {
        return JsonRpcResponse::error(
            id,
            error_codes::METHOD_NOT_FOUND,
            format!("no tool named {name:?}"),
        );
    }
    // Same for the document tools, which are hidden while documents are off.
    if documents::is_document_tool(name) {
        if !config.documents_enabled {
            return documents::reply::disabled(id);
        }
        return documents::reply::call(id, name, args, socket_addr, token).await;
    }
    // Factory tools are always forwarded, listed or not: the parent decides
    // from the session, and a caller that may not use one gets a clear
    // `{code, message}` error rather than "no such tool".
    if factory::is_factory_tool(name) {
        return handle_factory_tool(id, name, args, socket_addr, token).await;
    }
    // Like the factory tools, forwarded whether listed or not: the parent
    // decides from the session.
    if name == factory_proposal::NAME {
        let payload = BridgePayload::ProposeFactory { arguments: args };
        return forward_coded_tool(id, payload, socket_addr, token).await;
    }
    match name {
        SEND_TO_USER_TOOL_NAME => handle_send_to_user_tool(id, args, socket_addr, token).await,
        SCHEDULE_WAKEUP_TOOL_NAME => {
            handle_schedule_wakeup_tool(id, args, socket_addr, token).await
        }
        CRON_CREATE_TOOL_NAME => handle_cron_create_tool(id, args, socket_addr, token).await,
        CRON_LIST_TOOL_NAME => {
            handle_simple_bridge_tool(id, BridgePayload::CronList, socket_addr, token).await
        }
        CRON_DELETE_TOOL_NAME => handle_cron_delete_tool(id, args, socket_addr, token).await,
        MONITOR_TOOL_NAME => handle_monitor_tool(id, args, socket_addr, token).await,
        progress::NAME => {
            let report: progress::ProgressReport = match serde_json::from_value(args) {
                Ok(report) => report,
                Err(e) => return generic_tool_error_result(id, &e.to_string()),
            };
            if let Err(e) = report.validate() {
                return generic_tool_error_result(id, e);
            }
            handle_simple_bridge_tool(
                id,
                BridgePayload::ReportAgentProgress { report },
                socket_addr,
                token,
            )
            .await
        }
        ASK_USER_TOOL_NAME => handle_ask_user_tool(id, args, socket_addr, token).await,
        REQUEST_REVIEW_TOOL_NAME => handle_request_review_tool(id, args, socket_addr, token).await,
        PRESENT_CONCLUSION_TOOL_NAME => {
            handle_present_conclusion_tool(id, args, socket_addr, token).await
        }
        _ => JsonRpcResponse::error(
            id,
            error_codes::METHOD_NOT_FOUND,
            format!("no tool named {name:?}"),
        ),
    }
}

async fn handle_send_to_user_tool(
    id: Value,
    args: Value,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let file_path = match args.get("file_path").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => {
            return tool_error_result(id, "file_path is required");
        }
    };
    let media_type = match args.get("media_type").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => {
            return tool_error_result(id, "media_type is required");
        }
    };
    let caption = args
        .get("caption")
        .and_then(|v| v.as_str())
        .map(String::from);

    let bridge_req = BridgeRequest {
        token: token.to_string(),
        payload: BridgePayload::SendAttachment {
            file_path: file_path.clone(),
            media_type: media_type.clone(),
            caption: caption.clone(),
        },
    };

    match send_to_bridge(socket_addr, &bridge_req).await {
        Ok(BridgeResponse {
            ok: true,
            attachment_id: Some(att_id),
            ..
        }) => tool_success_result(id, att_id, &file_path, caption.as_deref()),
        Ok(BridgeResponse {
            error: Some(msg), ..
        }) => tool_error_result(id, &msg),
        Ok(_) => tool_error_result(id, "bridge returned malformed response"),
        Err(e) => tool_error_result(id, &format!("bridge IPC failed: {e}")),
    }
}

async fn handle_schedule_wakeup_tool(
    id: Value,
    args: Value,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let prompt = match args.get("prompt").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => return tool_error_result(id, "prompt is required"),
    };
    let payload = BridgePayload::ScheduleWakeup {
        delay_seconds: args
            .get("delaySeconds")
            .or_else(|| args.get("delay_seconds"))
            .and_then(|v| v.as_i64()),
        fire_at: args
            .get("fireAt")
            .or_else(|| args.get("fire_at"))
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned),
        prompt,
        reason: args
            .get("reason")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned),
    };
    handle_simple_bridge_tool(id, payload, socket_addr, token).await
}

async fn handle_cron_create_tool(
    id: Value,
    args: Value,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let cron_expr = match args
        .get("cron")
        .or_else(|| args.get("cron_expr"))
        .and_then(|v| v.as_str())
    {
        Some(s) => s.to_string(),
        None => return tool_error_result(id, "cron is required"),
    };
    let prompt = match args.get("prompt").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => return tool_error_result(id, "prompt is required"),
    };
    let payload = BridgePayload::CronCreate {
        name: args
            .get("name")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned),
        cron_expr,
        prompt,
        recurring: args
            .get("recurring")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
    };
    handle_simple_bridge_tool(id, payload, socket_addr, token).await
}

async fn handle_cron_delete_tool(
    id: Value,
    args: Value,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let id_or_name = match args
        .get("id")
        .or_else(|| args.get("name"))
        .and_then(|v| v.as_str())
    {
        Some(s) => s.to_string(),
        None => return tool_error_result(id, "id is required"),
    };
    handle_simple_bridge_tool(
        id,
        BridgePayload::CronDelete { id: id_or_name },
        socket_addr,
        token,
    )
    .await
}

async fn handle_monitor_tool(
    id: Value,
    args: Value,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let task_id = match args
        .get("task_id")
        .or_else(|| args.get("taskId"))
        .and_then(|v| v.as_str())
    {
        Some(s) => s.to_string(),
        None => return tool_error_result(id, "task_id is required"),
    };
    handle_simple_bridge_tool(
        id,
        BridgePayload::Monitor {
            task_id,
            until: args
                .get("until")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
        },
        socket_addr,
        token,
    )
    .await
}

async fn handle_ask_user_tool(
    id: Value,
    args: Value,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let questions = match args.get("questions") {
        Some(q) => q.clone(),
        None => return generic_tool_error_result(id, "questions is required"),
    };
    let questions = match interaction::validate_questions(&questions) {
        Ok(q) => q,
        Err(e) => return generic_tool_error_result(id, &e),
    };
    handle_simple_bridge_tool(id, BridgePayload::AskUser { questions }, socket_addr, token).await
}

async fn handle_request_review_tool(
    id: Value,
    args: Value,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let summary = match args.get("summary").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => return generic_tool_error_result(id, "summary is required"),
    };
    if let Err(e) = interaction::validate_summary(&summary, "summary") {
        return generic_tool_error_result(id, &e);
    }
    let detail = args
        .get("detail")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    handle_simple_bridge_tool(
        id,
        BridgePayload::RequestReview {
            summary,
            detail,
            options: None,
        },
        socket_addr,
        token,
    )
    .await
}

async fn handle_present_conclusion_tool(
    id: Value,
    args: Value,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let summary = match args.get("summary").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => return generic_tool_error_result(id, "summary is required"),
    };
    if let Err(e) = interaction::validate_summary(&summary, "summary") {
        return generic_tool_error_result(id, &e);
    }
    let title = args
        .get("title")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let artifacts = args.get("artifacts").and_then(|v| v.as_array()).map(|arr| {
        arr.iter()
            .filter_map(|v| v.as_str().map(ToOwned::to_owned))
            .collect::<Vec<_>>()
    });
    handle_simple_bridge_tool(
        id,
        BridgePayload::PresentConclusion {
            title,
            summary,
            artifacts,
        },
        socket_addr,
        token,
    )
    .await
}

/// How long `tools/list` waits for the parent to say which factory tools
/// the session gets. Every session's `tools/list` asks, so a slow or stuck
/// parent must never hold up (or empty) the ordinary tools.
pub(crate) const FACTORY_LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Set once the grandchild has logged a failed factory-tool listing.
static FACTORY_LIST_FAILURE_LOGGED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Add the factory tools this session may use to a `tools/list` result.
/// The grandchild has no database, so it asks the parent, which decides
/// from the bridge's session. A timeout or any failure lists none (logged
/// once to stderr, which the harness keeps): an ordinary session, or a
/// broken bridge, sees no factory tools and keeps every other tool.
async fn append_factory_tools(result: &mut Value, socket_addr: &str, token: &str) {
    let req = BridgeRequest {
        token: token.to_string(),
        payload: BridgePayload::FactoryToolList,
    };
    let extra =
        match tokio::time::timeout(FACTORY_LIST_TIMEOUT, send_to_bridge(socket_addr, &req)).await {
            Ok(Ok(BridgeResponse {
                ok: true,
                data: Some(Value::Array(extra)),
                ..
            })) => extra,
            other => {
                let why = match other {
                    Err(_) => "timed out".to_string(),
                    Ok(Err(e)) => e.to_string(),
                    Ok(Ok(resp)) => resp.error.unwrap_or_else(|| "malformed reply".into()),
                };
                if !FACTORY_LIST_FAILURE_LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    eprintln!("claudette agent-mcp: factory tools not listed: {why}");
                }
                return;
            }
        };
    if let Some(tools) = result["tools"].as_array_mut() {
        tools.extend(extra);
    }
}

/// Forward a Claudette Chat (`claudette_*`) tool call to the parent bridge.
async fn handle_app_chat_tool(
    id: Value,
    name: &str,
    args: Value,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let bridge_req = BridgeRequest {
        token: token.to_string(),
        payload: BridgePayload::AppChatTool {
            name: name.to_string(),
            arguments: args,
        },
    };
    match send_to_bridge(socket_addr, &bridge_req).await {
        Ok(BridgeResponse {
            ok: true,
            message,
            data,
            ..
        }) => {
            let text = match (message.filter(|m| !m.is_empty()), data) {
                (Some(msg), Some(val)) => format!(
                    "{msg}\n{}",
                    serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string())
                ),
                (Some(msg), None) => msg,
                (None, Some(val)) => {
                    serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string())
                }
                (None, None) => "ok".to_string(),
            };
            JsonRpcResponse::success(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": false,
                }),
            )
        }
        Ok(BridgeResponse {
            error: Some(msg), ..
        }) => generic_tool_error_result(id, &msg),
        Ok(_) => generic_tool_error_result(id, "bridge returned malformed response"),
        Err(e) => generic_tool_error_result(id, &format!("bridge IPC failed: {e}")),
    }
}

/// Forward a factory tool call to the parent. The result is compact JSON
/// text; an error is the JSON text `{"code", "message"}`.
async fn handle_factory_tool(
    id: Value,
    name: &str,
    args: Value,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let payload = BridgePayload::FactoryTool {
        name: name.to_string(),
        arguments: args,
    };
    forward_coded_tool(id, payload, socket_addr, token).await
}

/// Send `payload` to the parent and render its answer the factory way:
/// compact JSON on success, the JSON text `{"code", "message"}` on error.
async fn forward_coded_tool(
    id: Value,
    payload: BridgePayload,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let req = BridgeRequest {
        token: token.to_string(),
        payload,
    };
    let (text, is_error) = match send_to_bridge(socket_addr, &req).await {
        Ok(BridgeResponse { ok: true, data, .. }) => {
            (data.unwrap_or(Value::Null).to_string(), false)
        }
        Ok(BridgeResponse {
            error: Some(msg), ..
        }) => (msg, true),
        Ok(_) => (
            factory::ToolError::new("bridge_failed", "bridge returned malformed response")
                .to_json_string(),
            true,
        ),
        Err(e) => (
            factory::ToolError::new("bridge_failed", format!("bridge IPC failed: {e}"))
                .to_json_string(),
            true,
        ),
    };
    JsonRpcResponse::success(
        id,
        json!({
            "content": [{ "type": "text", "text": text }],
            "isError": is_error,
        }),
    )
}

async fn handle_simple_bridge_tool(
    id: Value,
    payload: BridgePayload,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let bridge_req = BridgeRequest {
        token: token.to_string(),
        payload,
    };
    match send_to_bridge(socket_addr, &bridge_req).await {
        Ok(BridgeResponse {
            ok: true,
            message,
            data,
            ..
        }) => generic_tool_success_result(id, message.unwrap_or_else(|| "ok".to_string()), data),
        Ok(BridgeResponse {
            error: Some(msg), ..
        }) => generic_tool_error_result(id, &msg),
        Ok(_) => generic_tool_error_result(id, "bridge returned malformed response"),
        Err(e) => generic_tool_error_result(id, &format!("bridge IPC failed: {e}")),
    }
}

fn tool_success_result(
    id: Value,
    attachment_id: String,
    file_path: &str,
    caption: Option<&str>,
) -> JsonRpcResponse {
    let filename = std::path::Path::new(file_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(file_path);
    let mut text = format!("Delivered {filename} to the user inline (id: {attachment_id}).");
    if let Some(c) = caption {
        text.push_str(&format!(" Caption: {c}"));
    }
    JsonRpcResponse::success(
        id,
        json!({
            "content": [{ "type": "text", "text": text }],
            "isError": false,
        }),
    )
}

fn tool_error_result(id: Value, message: &str) -> JsonRpcResponse {
    JsonRpcResponse::success(
        id,
        json!({
            "content": [{ "type": "text", "text": format!("send_to_user failed: {message}") }],
            "isError": true,
        }),
    )
}

/// Tool-result error without the `send_to_user`-specific prefix. Used by every
/// tool that routes through [`handle_simple_bridge_tool`] (cron, scheduling,
/// monitor, ask/review/conclude) so the message the model sees isn't mislabeled.
fn generic_tool_error_result(id: Value, message: &str) -> JsonRpcResponse {
    JsonRpcResponse::success(
        id,
        json!({
            "content": [{ "type": "text", "text": message }],
            "isError": true,
        }),
    )
}

fn generic_tool_success_result(id: Value, message: String, data: Option<Value>) -> JsonRpcResponse {
    let text = if let Some(data) = data {
        format!(
            "{message}\n{}",
            serde_json::to_string_pretty(&data).unwrap_or(data.to_string())
        )
    } else {
        message
    };
    JsonRpcResponse::success(
        id,
        json!({
            "content": [{ "type": "text", "text": text }],
            "isError": false,
        }),
    )
}

/// Open a fresh connection to the parent for a single round trip. The
/// per-call connection is intentional — keeps state simple and means a
/// flaky parent doesn't poison subsequent calls.
pub(crate) async fn send_to_bridge(
    socket_addr: &str,
    req: &BridgeRequest,
) -> io::Result<BridgeResponse> {
    let name = name_for(socket_addr).map_err(io::Error::other)?;
    let conn = Stream::connect(name).await?;
    let mut reader = BufReader::new(&conn);
    let mut writer = &conn;
    let mut bytes = serde_json::to_vec(req)
        .map_err(|e| io::Error::other(format!("serialize bridge request: {e}")))?;
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await?;

    let mut line = String::new();
    reader.read_line(&mut line).await?;
    serde_json::from_str(line.trim())
        .map_err(|e| io::Error::other(format!("parse bridge response: {e}")))
}

fn name_for(addr: &str) -> Result<Name<'static>, String> {
    let owned = addr.to_string();
    #[cfg(unix)]
    {
        owned
            .to_fs_name::<GenericFilePath>()
            .map_err(|e| format!("fs name {addr}: {e}"))
    }
    #[cfg(windows)]
    {
        owned
            .to_ns_name::<GenericNamespaced>()
            .map_err(|e| format!("ns name {addr}: {e}"))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = owned;
        Err("unsupported platform".into())
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_mcp::bridge::{McpBridgeSession, Sink};
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    /// Walk `serve` through a scripted set of input lines, collecting the
    /// JSON responses written back. The bridge connection is unused for
    /// inputs that don't reach `tools/call`.
    async fn drive_serve(
        input: &str,
        socket_addr: &str,
        token: &str,
        interaction_enabled: bool,
    ) -> Vec<Value> {
        let config = ServerConfig {
            socket_addr: socket_addr.to_string(),
            token: token.to_string(),
            interaction_enabled,
            documents_enabled: false,
            rich_blocks_enabled: true,
            app_chat_mode: false,
        };
        drive_serve_with(input, config).await
    }

    /// [`drive_serve`] with a full config.
    async fn drive_serve_with(input: &str, config: ServerConfig) -> Vec<Value> {
        let (mut client, server) = duplex(64 * 1024);
        let (mut server_out, mut client_out) = duplex(64 * 1024);

        // Feed input in a separate task.
        let inp = input.to_string();
        let writer_task = tokio::spawn(async move {
            client.write_all(inp.as_bytes()).await.unwrap();
            client.shutdown().await.unwrap();
        });

        let server_task = tokio::spawn(async move {
            let mut reader = BufReader::new(server);
            super::serve(&mut reader, &mut server_out, &config)
                .await
                .unwrap();
        });

        // Read all output.
        let mut buf = Vec::new();
        client_out.read_to_end(&mut buf).await.unwrap();
        let _ = writer_task.await;
        let _ = server_task.await;

        let s = String::from_utf8(buf).unwrap();
        s.lines()
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_str(l).expect("valid json"))
            .collect()
    }

    /// The resource requests a client makes, in order: initialize,
    /// resources/list, resources/read of the rich blocks URI, and
    /// resources/templates/list.
    async fn resource_round_trip(rich_blocks_enabled: bool) -> Vec<Value> {
        let input = [
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/list", "params": {} }),
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "resources/read",
                "params": { "uri": resources::RICH_BLOCKS_URI }
            }),
            json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/templates/list" }),
        ]
        .iter()
        .map(|r| format!("{r}\n"))
        .collect::<String>();
        let config = ServerConfig::from_lookup(|k| match k {
            ENV_SOCKET_ADDR => Some("ignored".into()),
            ENV_TOKEN => Some("ignored".into()),
            ENV_RICH_BLOCKS_ENABLED => Some(rich_blocks_enabled.to_string()),
            _ => None,
        })
        .unwrap();
        let resps = drive_serve_with(&input, config).await;
        assert_eq!(resps.len(), 4);
        resps
    }

    #[tokio::test]
    async fn rich_blocks_resource_is_listed_and_read_when_enabled() {
        let r = resource_round_trip(true).await;
        assert_eq!(
            r[0]["result"]["capabilities"],
            json!({ "tools": {}, "resources": {} })
        );
        let listed = r[1]["result"]["resources"].as_array().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["uri"], "claudette://rich-blocks");
        let contents = &r[2]["result"]["contents"][0];
        assert_eq!(contents["uri"], "claudette://rich-blocks");
        assert_eq!(contents["text"], resources::RICH_BLOCKS_RESOURCE);
        assert_eq!(r[3]["result"]["resourceTemplates"], json!([]));
    }

    #[tokio::test]
    async fn rich_blocks_resource_is_absent_when_disabled() {
        let r = resource_round_trip(false).await;
        // Capabilities exactly as before the resource existed.
        assert_eq!(r[0]["result"]["capabilities"], json!({ "tools": {} }));
        assert_eq!(r[1]["result"]["resources"], json!([]));
        assert!(r[2].get("result").is_none());
        assert_eq!(r[2]["error"]["code"], error_codes::RESOURCE_NOT_FOUND);
        assert_eq!(r[2]["error"]["data"]["uri"], "claudette://rich-blocks");
    }

    #[test]
    fn rich_blocks_env_is_off_unless_true() {
        let config = |v: Option<&str>| {
            ServerConfig::from_lookup(|k| match k {
                ENV_SOCKET_ADDR | ENV_TOKEN => Some("x".into()),
                ENV_RICH_BLOCKS_ENABLED => v.map(String::from),
                _ => None,
            })
            .unwrap()
            .rich_blocks_enabled
        };
        assert!(config(Some("true")));
        assert!(!config(Some("false")));
        assert!(!config(None));
    }

    #[tokio::test]
    async fn initialize_returns_protocol_version_and_capabilities() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {}
        });
        let input = format!("{req}\n");
        let resps = drive_serve(&input, "ignored", "ignored", true).await;
        assert_eq!(resps.len(), 1);
        let r = &resps[0];
        assert_eq!(r["id"], 1);
        assert_eq!(r["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);
        assert_eq!(r["result"]["serverInfo"]["name"], SERVER_NAME);
        assert!(r["result"]["capabilities"]["tools"].is_object());
        // The `instructions` field is what spec-compliant hosts surface to
        // the model so it knows when the whole server is relevant. Confirm
        // it ships and mentions both the affirmative use case and the
        // explicit "do not use for X" guard so future edits don't quietly
        // drop the latter.
        let instructions = r["result"]["instructions"]
            .as_str()
            .expect("instructions field is required");
        assert!(
            instructions.contains("send_to_user"),
            "instructions should mention send_to_user, got: {instructions}"
        );
        assert!(
            instructions.to_lowercase().contains("do not"),
            "instructions should describe when NOT to use, got: {instructions}"
        );
    }

    #[tokio::test]
    async fn tools_list_advertises_send_to_user() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
        });
        let input = format!("{req}\n");
        let resps = drive_serve(&input, "ignored", "ignored", true).await;
        let tools = &resps[0]["result"]["tools"];
        assert!(tools.is_array());
        let names: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(
            names.contains(&SEND_TO_USER_TOOL_NAME),
            "{names:?} should contain {SEND_TO_USER_TOOL_NAME}"
        );
        assert!(names.contains(&SCHEDULE_WAKEUP_TOOL_NAME));
        assert!(names.contains(&CRON_CREATE_TOOL_NAME));
        assert!(names.contains(&MONITOR_TOOL_NAME));
        assert!(names.contains(&progress::NAME));
        assert!(names.contains(&ASK_USER_TOOL_NAME));
        assert!(names.contains(&REQUEST_REVIEW_TOOL_NAME));
        assert!(names.contains(&PRESENT_CONCLUSION_TOOL_NAME));
    }

    #[tokio::test]
    async fn ask_user_rejects_missing_questions() {
        // Validation happens in the grandchild before any bridge round trip,
        // so a malformed call returns an isError result without a socket.
        let req = json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": { "name": ASK_USER_TOOL_NAME, "arguments": {} }
        });
        let input = format!("{req}\n");
        let resps = drive_serve(&input, "ignored", "ignored", true).await;
        assert_eq!(resps[0]["result"]["isError"], true);
        let text = resps[0]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("questions is required"), "got: {text}");
    }

    #[tokio::test]
    async fn request_review_rejects_empty_summary() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": { "name": REQUEST_REVIEW_TOOL_NAME, "arguments": { "summary": "  " } }
        });
        let input = format!("{req}\n");
        let resps = drive_serve(&input, "ignored", "ignored", true).await;
        assert_eq!(resps[0]["result"]["isError"], true);
    }

    #[tokio::test]
    async fn tools_list_hides_interaction_tools_when_disabled() {
        // The whole point of the experimental gate: with interaction OFF, the
        // 3 tools must not be advertised, but the base tools stay available.
        let req = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
        let input = format!("{req}\n");
        let resps = drive_serve(&input, "ignored", "ignored", false).await;
        let names: Vec<&str> = resps[0]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&SEND_TO_USER_TOOL_NAME));
        assert!(names.contains(&MONITOR_TOOL_NAME));
        assert!(names.contains(&progress::NAME));
        assert!(!names.contains(&ASK_USER_TOOL_NAME), "{names:?}");
        assert!(!names.contains(&REQUEST_REVIEW_TOOL_NAME), "{names:?}");
        assert!(!names.contains(&PRESENT_CONCLUSION_TOOL_NAME), "{names:?}");
    }

    #[tokio::test]
    async fn interaction_tool_rejected_when_disabled() {
        // Defense in depth: even if a stale agent calls ask_user with the
        // feature off, it's treated as a non-existent method.
        let req = json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": { "name": ASK_USER_TOOL_NAME, "arguments": { "questions": [] } }
        });
        let input = format!("{req}\n");
        let resps = drive_serve(&input, "ignored", "ignored", false).await;
        assert_eq!(resps[0]["error"]["code"], error_codes::METHOD_NOT_FOUND);
    }

    #[tokio::test]
    async fn initialize_omits_interaction_guidance_when_disabled() {
        let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
        let input = format!("{req}\n");
        let resps = drive_serve(&input, "ignored", "ignored", false).await;
        let instructions = resps[0]["result"]["instructions"].as_str().unwrap();
        // Base guidance present, interaction guidance absent.
        assert!(instructions.contains("send_to_user"));
        assert!(!instructions.contains("ask_user"), "got: {instructions}");
    }

    #[tokio::test]
    async fn unknown_method_returns_error() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "no/such/thing",
        });
        let input = format!("{req}\n");
        let resps = drive_serve(&input, "ignored", "ignored", true).await;
        assert_eq!(resps[0]["error"]["code"], error_codes::METHOD_NOT_FOUND);
    }

    #[tokio::test]
    async fn notification_receives_no_response() {
        let req = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
        });
        let input = format!("{req}\n");
        let resps = drive_serve(&input, "ignored", "ignored", true).await;
        assert!(resps.is_empty(), "notifications must not get a response");
    }

    #[tokio::test]
    async fn parse_error_returns_jsonrpc_parse_error() {
        let input = "not-json\n";
        let resps = drive_serve(input, "ignored", "ignored", true).await;
        assert_eq!(resps[0]["error"]["code"], error_codes::PARSE_ERROR);
    }

    // --- end-to-end with real bridge ---

    struct EchoSink {
        count: AtomicU32,
    }

    impl Sink for EchoSink {
        fn handle(
            &self,
            _payload: BridgePayload,
        ) -> Pin<Box<dyn Future<Output = BridgeResponse> + Send + '_>> {
            Box::pin(async move {
                self.count.fetch_add(1, Ordering::SeqCst);
                BridgeResponse::ok("att-from-bridge")
            })
        }
    }

    #[tokio::test]
    async fn progress_reports_only_send_annotations_for_the_authenticated_session() {
        let sink = Arc::new(EchoSink {
            count: AtomicU32::new(0),
        });
        let session = McpBridgeSession::start(Arc::clone(&sink)).await.unwrap();
        let bridge = session.handle();
        let call = |arguments| {
            format!(
                "{}\n",
                json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": progress::NAME, "arguments": arguments }
                })
            )
        };
        let valid = json!({ "run_id": "worker-1", "kind": "result", "summary": "Tests passed." });
        let result = drive_serve(
            &call(valid.clone()),
            &bridge.socket_addr,
            &bridge.token,
            false,
        )
        .await;
        assert_eq!(result[0]["result"]["isError"], false);

        for (key, value) in [
            ("kind", "completed"),
            ("summary", " "),
            ("session_id", "other"),
            ("harness", "codex"),
        ] {
            let mut invalid = valid.clone();
            invalid[key] = json!(value);
            let result =
                drive_serve(&call(invalid), &bridge.socket_addr, &bridge.token, false).await;
            assert_eq!(
                result[0]["result"]["isError"], true,
                "accepted {key}={value}"
            );
        }
        assert_eq!(sink.count.load(Ordering::SeqCst), 1);
    }

    /// A parent that grants `report_submit` (or nothing) and answers factory
    /// calls with a fixed result, recording what it was asked.
    struct FactorySink {
        grant: Vec<Value>,
        reply: BridgeResponse,
        calls: tokio::sync::Mutex<Vec<(String, Value)>>,
    }

    impl Sink for FactorySink {
        fn handle(
            &self,
            payload: BridgePayload,
        ) -> Pin<Box<dyn Future<Output = BridgeResponse> + Send + '_>> {
            Box::pin(async move {
                match payload {
                    BridgePayload::FactoryToolList => {
                        BridgeResponse::data("tools", Value::Array(self.grant.clone()))
                    }
                    BridgePayload::FactoryTool { name, arguments } => {
                        self.calls.lock().await.push((name, arguments));
                        self.reply.clone()
                    }
                    BridgePayload::ProposeFactory { arguments } => {
                        self.calls
                            .lock()
                            .await
                            .push((factory_proposal::NAME.to_string(), arguments));
                        self.reply.clone()
                    }
                    _ => BridgeResponse::err("unexpected"),
                }
            })
        }
    }

    fn factory_sink(grant: Vec<Value>, reply: BridgeResponse) -> Arc<FactorySink> {
        Arc::new(FactorySink {
            grant,
            reply,
            calls: Default::default(),
        })
    }

    fn listed(resps: &[Value]) -> Vec<String> {
        resps[0]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    }

    #[tokio::test]
    async fn tools_list_shows_only_the_factory_tools_the_parent_grants() {
        let list = format!(
            "{}\n",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })
        );
        let report = factory::definitions()
            .into_iter()
            .find(|d| d.name == factory::REPORT_SUBMIT)
            .unwrap()
            .listing();
        let sink = factory_sink(vec![report], BridgeResponse::message("unused"));
        let session = McpBridgeSession::start(sink).await.unwrap();
        let h = session.handle();
        let names = listed(&drive_serve(&list, &h.socket_addr, &h.token, false).await);
        assert!(names.contains(&factory::REPORT_SUBMIT.to_string()));
        assert!(names.contains(&SEND_TO_USER_TOOL_NAME.to_string()));
        assert!(!names.contains(&factory::RUN_SPAWN.to_string()));

        // An ordinary session: the parent grants nothing, nothing is added.
        let sink = factory_sink(Vec::new(), BridgeResponse::message("unused"));
        let session = McpBridgeSession::start(sink).await.unwrap();
        let h = session.handle();
        let names = listed(&drive_serve(&list, &h.socket_addr, &h.token, false).await);
        assert!(
            names.iter().all(|n| !factory::is_factory_tool(n)),
            "{names:?}"
        );

        // No parent at all: still no factory tools, and the list works.
        let names = listed(&drive_serve(&list, "ignored", "ignored", false).await);
        assert!(names.contains(&SEND_TO_USER_TOOL_NAME.to_string()));
        assert!(
            names.iter().all(|n| !factory::is_factory_tool(n)),
            "{names:?}"
        );
    }

    /// A parent that never answers a factory-tool listing.
    struct StuckSink;

    impl Sink for StuckSink {
        fn handle(
            &self,
            _payload: BridgePayload,
        ) -> Pin<Box<dyn Future<Output = BridgeResponse> + Send + '_>> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn a_stuck_parent_cannot_hang_or_empty_the_tool_list() {
        let session = McpBridgeSession::start(Arc::new(StuckSink)).await.unwrap();
        let h = session.handle();
        let list = format!(
            "{}\n",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })
        );
        let started = std::time::Instant::now();
        let resps = tokio::time::timeout(
            FACTORY_LIST_TIMEOUT + std::time::Duration::from_secs(5),
            drive_serve(&list, &h.socket_addr, &h.token, false),
        )
        .await
        .expect("tools/list must not hang on a stuck parent");
        assert!(started.elapsed() >= FACTORY_LIST_TIMEOUT);
        let names = listed(&resps);
        for tool in [
            SEND_TO_USER_TOOL_NAME,
            SCHEDULE_WAKEUP_TOOL_NAME,
            MONITOR_TOOL_NAME,
        ] {
            assert!(names.contains(&tool.to_string()), "{names:?}");
        }
        assert!(
            names.iter().all(|n| !factory::is_factory_tool(n)),
            "{names:?}"
        );
    }

    #[tokio::test]
    async fn factory_calls_are_forwarded_even_when_unlisted_and_errors_are_code_and_message() {
        let refusal = factory::ToolError::new("not_a_factory_lead", "not the lead");
        let sink = factory_sink(Vec::new(), BridgeResponse::err(refusal.to_json_string()));
        let session = McpBridgeSession::start(Arc::clone(&sink)).await.unwrap();
        let h = session.handle();
        let call = json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": factory::RUN_STOP, "arguments": { "run_id": "r1" } }
        });
        let resps = drive_serve(&format!("{call}\n"), &h.socket_addr, &h.token, false).await;
        assert_eq!(resps[0]["result"]["isError"], true);
        let text = resps[0]["result"]["content"][0]["text"].as_str().unwrap();
        let body: Value = serde_json::from_str(text).unwrap();
        assert_eq!(
            body,
            json!({ "code": "not_a_factory_lead", "message": "not the lead" })
        );
        assert_eq!(
            *sink.calls.lock().await,
            vec![(factory::RUN_STOP.to_string(), json!({ "run_id": "r1" }))]
        );

        // A broken bridge is an error in the same shape.
        let resps = drive_serve(&format!("{call}\n"), "ignored", "ignored", false).await;
        let text = resps[0]["result"]["content"][0]["text"].as_str().unwrap();
        let body: Value = serde_json::from_str(text).unwrap();
        assert_eq!(body["code"], "bridge_failed");
    }

    #[tokio::test]
    async fn a_granted_propose_factory_is_listed_as_the_parent_sent_it() {
        let list = format!(
            "{}\n",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })
        );
        let sink = factory_sink(
            vec![factory_proposal::definition()],
            BridgeResponse::message("unused"),
        );
        let session = McpBridgeSession::start(sink).await.unwrap();
        let h = session.handle();
        let names = listed(&drive_serve(&list, &h.socket_addr, &h.token, false).await);
        assert!(
            names.contains(&factory_proposal::NAME.to_string()),
            "{names:?}"
        );
        assert!(names.contains(&SEND_TO_USER_TOOL_NAME.to_string()));
    }

    #[tokio::test]
    async fn propose_factory_is_forwarded_as_its_own_payload_with_coded_errors() {
        let refusal = factory::ToolError::new("proposal_declined", "declined");
        let sink = factory_sink(Vec::new(), BridgeResponse::err(refusal.to_json_string()));
        let session = McpBridgeSession::start(Arc::clone(&sink)).await.unwrap();
        let h = session.handle();
        let args = json!({ "goal": "g", "tasks": [{ "title": "a" }], "reason": "r" });
        let call = json!({
            "jsonrpc": "2.0", "id": 6, "method": "tools/call",
            "params": { "name": factory_proposal::NAME, "arguments": args }
        });
        let resps = drive_serve(&format!("{call}\n"), &h.socket_addr, &h.token, false).await;
        assert_eq!(resps[0]["result"]["isError"], true);
        let text = resps[0]["result"]["content"][0]["text"].as_str().unwrap();
        let body: Value = serde_json::from_str(text).unwrap();
        assert_eq!(body["code"], "proposal_declined");
        assert_eq!(
            *sink.calls.lock().await,
            vec![(factory_proposal::NAME.to_string(), args)]
        );

        // Success is the parent's data as compact JSON.
        let sink = factory_sink(
            Vec::new(),
            BridgeResponse::data(
                "ignored",
                json!({ "message": factory_proposal::SHOWN_MESSAGE, "proposal_id": "p1" }),
            ),
        );
        let session = McpBridgeSession::start(sink).await.unwrap();
        let h = session.handle();
        let resps = drive_serve(&format!("{call}\n"), &h.socket_addr, &h.token, false).await;
        assert_eq!(resps[0]["result"]["isError"], false);
        let text = resps[0]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Nothing has started"), "{text}");
        assert!(text.contains("p1"), "{text}");
    }

    #[tokio::test]
    async fn factory_results_are_compact_json() {
        let sink = factory_sink(
            Vec::new(),
            BridgeResponse::data("ignored", json!({ "run_id": "r1", "status": "running" })),
        );
        let session = McpBridgeSession::start(sink).await.unwrap();
        let h = session.handle();
        let call = json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": { "name": factory::FACTORY_STATUS }
        });
        let resps = drive_serve(&format!("{call}\n"), &h.socket_addr, &h.token, false).await;
        assert_eq!(resps[0]["result"]["isError"], false);
        assert_eq!(
            resps[0]["result"]["content"][0]["text"],
            r#"{"run_id":"r1","status":"running"}"#
        );
    }

    #[tokio::test]
    async fn tools_call_send_to_user_round_trips_through_bridge() {
        let sink = Arc::new(EchoSink {
            count: AtomicU32::new(0),
        });
        let session = McpBridgeSession::start(Arc::clone(&sink)).await.unwrap();
        let handle = session.handle().clone();

        let req = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": SEND_TO_USER_TOOL_NAME,
                "arguments": {
                    "file_path": "/tmp/example.png",
                    "media_type": "image/png",
                    "caption": "the screenshot"
                }
            }
        });
        let input = format!("{req}\n");
        let resps = drive_serve(&input, &handle.socket_addr, &handle.token, true).await;
        assert_eq!(resps.len(), 1);
        let r = &resps[0];
        assert_eq!(r["id"], 7);
        assert_eq!(r["result"]["isError"], false);
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("att-from-bridge"), "got: {text}");
        assert!(text.contains("example.png"), "got: {text}");
        assert_eq!(sink.count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn tools_call_with_bad_token_returns_error_text() {
        // Bridge expects a different token than what the server sends.
        let sink = Arc::new(EchoSink {
            count: AtomicU32::new(0),
        });
        let session = McpBridgeSession::start(Arc::clone(&sink)).await.unwrap();
        let handle = session.handle().clone();

        let req = json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": SEND_TO_USER_TOOL_NAME,
                "arguments": {
                    "file_path": "/tmp/x.png",
                    "media_type": "image/png"
                }
            }
        });
        let input = format!("{req}\n");
        let resps = drive_serve(&input, &handle.socket_addr, "wrong-token", true).await;
        let r = &resps[0];
        assert_eq!(r["result"]["isError"], true);
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("unauthorized"), "got: {text}");
        assert_eq!(sink.count.load(Ordering::SeqCst), 0);
    }

    // --- app_chat_mode tests ---

    struct AppChatSink {
        tools: Vec<Value>,
        reply: BridgeResponse,
        calls: tokio::sync::Mutex<Vec<(String, Value)>>,
    }

    impl Sink for AppChatSink {
        fn handle(
            &self,
            payload: BridgePayload,
        ) -> Pin<Box<dyn Future<Output = BridgeResponse> + Send + '_>> {
            Box::pin(async move {
                match payload {
                    BridgePayload::AppChatToolList => {
                        BridgeResponse::data("tools", Value::Array(self.tools.clone()))
                    }
                    BridgePayload::AppChatTool { name, arguments } => {
                        self.calls.lock().await.push((name, arguments));
                        self.reply.clone()
                    }
                    BridgePayload::AskUser { .. } => {
                        BridgeResponse::data("answered", json!({ "q": "yes" }))
                    }
                    _ => BridgeResponse::err("unexpected payload"),
                }
            })
        }
    }

    fn app_chat_config(socket_addr: &str, token: &str, interaction_enabled: bool) -> ServerConfig {
        ServerConfig {
            socket_addr: socket_addr.to_string(),
            token: token.to_string(),
            interaction_enabled,
            documents_enabled: true,
            rich_blocks_enabled: false,
            app_chat_mode: true,
        }
    }

    #[tokio::test]
    async fn app_chat_mode_initialize_returns_tailored_instructions() {
        let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
        let input = format!("{req}\n");

        let without_interaction =
            drive_serve_with(&input, app_chat_config("ignored", "ignored", false)).await;
        let instr = without_interaction[0]["result"]["instructions"]
            .as_str()
            .unwrap();
        assert!(instr.contains("claudette_*"), "{instr}");
        assert!(instr.contains("claudette_validate_workflow"), "{instr}");
        assert!(instr.contains("claudette_propose_factory"), "{instr}");
        assert!(!instr.contains("send_to_user"), "{instr}");
        assert!(!instr.contains("ask_user"), "{instr}");

        let with_interaction =
            drive_serve_with(&input, app_chat_config("ignored", "ignored", true)).await;
        let instr_i = with_interaction[0]["result"]["instructions"]
            .as_str()
            .unwrap();
        assert!(instr_i.contains("ask_user"), "{instr_i}");
        assert!(instr_i.contains("request_review"), "{instr_i}");
    }

    #[tokio::test]
    async fn app_chat_mode_tools_list_queries_bridge_and_omits_workspace_tools() {
        let sink = Arc::new(AppChatSink {
            tools: crate::app_chat::tools::tool_definitions(),
            reply: BridgeResponse::message("unused"),
            calls: Default::default(),
        });
        let session = McpBridgeSession::start(sink).await.unwrap();
        let h = session.handle();
        let list = format!(
            "{}\n",
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })
        );

        // Without interaction: only the bridge-provided app-chat tools.
        let resps = drive_serve_with(&list, app_chat_config(&h.socket_addr, &h.token, false)).await;
        let names = listed(&resps);
        assert_eq!(names.len(), crate::app_chat::tools::ALL_TOOL_NAMES.len());
        for expected in crate::app_chat::tools::ALL_TOOL_NAMES {
            assert!(
                names.contains(&(*expected).to_string()),
                "missing {expected}"
            );
        }
        assert!(!names.contains(&SEND_TO_USER_TOOL_NAME.to_string()));
        assert!(!names.contains(&SCHEDULE_WAKEUP_TOOL_NAME.to_string()));
        assert!(!names.contains(&ASK_USER_TOOL_NAME.to_string()));

        // With interaction: also includes ask_user and request_review, never present_conclusion.
        let resps_i =
            drive_serve_with(&list, app_chat_config(&h.socket_addr, &h.token, true)).await;
        let names_i = listed(&resps_i);
        assert!(names_i.contains(&ASK_USER_TOOL_NAME.to_string()));
        assert!(names_i.contains(&REQUEST_REVIEW_TOOL_NAME.to_string()));
        assert!(!names_i.contains(&PRESENT_CONCLUSION_TOOL_NAME.to_string()));
    }

    #[tokio::test]
    async fn app_chat_mode_forwards_tool_calls_and_normal_mode_rejects_them() {
        let sink = Arc::new(AppChatSink {
            tools: crate::app_chat::tools::tool_definitions(),
            reply: BridgeResponse::data(
                "Updated theme_mode",
                json!({ "key": "theme_mode", "value": "light" }),
            ),
            calls: Default::default(),
        });
        let session = McpBridgeSession::start(Arc::clone(&sink)).await.unwrap();
        let h = session.handle();
        let call = format!(
            "{}\n",
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": crate::app_chat::tools::UPDATE_SETTING,
                    "arguments": { "key": "theme_mode", "value": "light" }
                }
            })
        );

        let resps = drive_serve_with(&call, app_chat_config(&h.socket_addr, &h.token, false)).await;
        assert_eq!(resps[0]["result"]["isError"], false);
        let text = resps[0]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Updated theme_mode"), "{text}");
        assert!(text.contains("\"light\""), "{text}");
        assert_eq!(
            *sink.calls.lock().await,
            vec![(
                crate::app_chat::tools::UPDATE_SETTING.to_string(),
                json!({ "key": "theme_mode", "value": "light" })
            )]
        );

        // Normal mode (app_chat_mode = false) must NOT accept app-chat tools.
        let normal = drive_serve(&call, &h.socket_addr, &h.token, true).await;
        assert_eq!(normal[0]["error"]["code"], error_codes::METHOD_NOT_FOUND);
    }

    /// No agent tool publishes a page or private link, or touches the relay
    /// (D79): with every optional group on, and in Claudette Chat, no tool
    /// name mentions either.
    #[test]
    fn no_tool_publishes_pages_or_reaches_the_relay() {
        let result = tools_list_result(true, true);
        let mut tools = result["tools"].as_array().unwrap().clone();
        tools.extend(crate::app_chat::tools::tool_definitions());
        for tool in &tools {
            let name = tool["name"].as_str().unwrap().to_ascii_lowercase();
            assert!(
                !name.contains("relay") && !name.contains("page") && !name.contains("link"),
                "{name}"
            );
        }
    }
}
