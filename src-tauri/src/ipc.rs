//! Local IPC server the running GUI exposes for the `claudette` CLI.
//!
//! Mirrors [`claudette::agent_mcp::bridge`] in shape: a long-running
//! `interprocess` listener bound to a Unix domain socket (or Windows
//! named pipe), line-delimited JSON-RPC-inspired framing (see
//! [`claudette::rpc`] — request/response shapes match JSON-RPC 2.0 but
//! intentionally omit the `"jsonrpc": "2.0"` discriminator), and a
//! per-connection task that authenticates via a shared bearer token
//! before dispatching.
//!
//! The CLI discovers the socket + token by reading the discovery file
//! from [`crate::app_info`]. Authentication is defense in depth — the
//! socket file is created mode 0600 (Unix) or in the per-user pipe
//! namespace (Windows), so the primary boundary is filesystem
//! permissions, not the token.
//!
//! Method dispatch lives in [`dispatch`]; each method maps to a handler
//! that calls into [`claudette::ops`] (or the relevant DB query for
//! pure-read operations). The `capabilities` method advertises the full
//! method list so CLI users can discover available operations without
//! out-of-band documentation.

use std::path::PathBuf;
use std::sync::Arc;

use claudette::base64_encode;
use claudette::db::Database;
use claudette::model::{
    AgentStatus, Attachment, AttachmentOrigin, ChatMessage, ChatRole, ChatSession,
    CompletedTurnData,
};
use claudette::plugin_runtime::host_api::WorkspaceInfo;
use claudette::rpc::{RpcRequest, RpcResponse};
use claudette::scm::detect;
use claudette::workflow::bot_tools;
use interprocess::local_socket::tokio::{Stream, prelude::*};
#[cfg(unix)]
use interprocess::local_socket::{GenericFilePath, ToFsName};
#[cfg(windows)]
use interprocess::local_socket::{GenericNamespaced, ToNsName};
use interprocess::local_socket::{ListenerOptions, Name};
use rand::RngCore;
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::commands::factory::ipc as factory_ipc;
use crate::ipc_documents::Caller;
use crate::state::AppState;

/// Wire-protocol identifier sent in the `capabilities` response. Distinct
/// from the WS server's `"claudette-ws"` so a single client can detect
/// which surface it's talking to.
pub(crate) const PROTOCOL_NAME: &str = "claudette-ipc";
/// Bumps when the IPC wire format changes in a backwards-incompatible way.
pub(crate) const PROTOCOL_VERSION: u32 = 1;

/// All methods this server accepts. Listed once so [`capabilities`]
/// dispatch and the [`dispatch`] router stay in sync — adding a method
/// means appending to this list and adding a match arm in `dispatch`.
pub(crate) const METHODS: &[&str] = &[
    "capabilities",
    "version",
    "list_repositories",
    "list_workspaces",
    "list_chat_sessions",
    "get_chat_session",
    "get_subagent_runs",
    "resolve_subagent_model",
    "stop_agent_background_task",
    "get_chat_snapshot",
    "load_completed_turns",
    "load_attachments_for_session",
    "load_attachment_data",
    "create_chat_session",
    "rename_chat_session",
    "archive_chat_session",
    "create_workspace",
    "create_review_workspace",
    "archive_workspace",
    "allow_workspace_code",
    "workspace_code_head",
    "delete_workspaces_bulk",
    "send_chat_message",
    "steer_queued_chat_message",
    "list_session_additional_dirs",
    "add_session_additional_dir",
    "remove_session_additional_dir",
    "clear_session_additional_dirs",
    "stop_agent",
    "reset_agent_session",
    "clear_attention",
    "submit_agent_answer",
    "submit_agent_approval",
    "submit_plan_approval",
    "schedule_wakeup",
    "routine.create",
    "routine.update",
    "routine.list",
    "routine.delete",
    "routine.run",
    "routine.pause",
    "routine.resume",
    "plugin.list",
    "plugin.invoke",
    "scm.detect_provider",
    "child_run.start",
    "child_run.update",
    "child_run.finish",
    "child_run.poll",
    "doc.publish",
    "doc.search",
    "relay.stats",
    "doc.meta",
    "doc.decisions",
];

const DEFAULT_CHAT_SNAPSHOT_LIMIT: i64 = 50;
const MAX_CHAT_SNAPSHOT_LIMIT: i64 = 200;
// Attachment lists are preview surfaces; full bytes are fetched explicitly
// through `load_attachment_data` so JSON-RPC responses stay bounded.
const MAX_TEXT_ATTACHMENT_INLINE_BYTES: usize = 16 * 1024;
const MAX_ATTACHMENT_INLINE_BYTES_PER_RESPONSE: usize = 512 * 1024;

#[derive(Debug, Clone, Serialize)]
struct ChatSnapshot {
    session: ChatSession,
    messages: Vec<ChatMessage>,
    attachments: Vec<IpcAttachment>,
    completed_turns: Vec<CompletedTurnData>,
    pending_controls: Vec<PendingAgentControl>,
    has_more: bool,
    total_count: i64,
    /// The session's plan mode, model and backend; absent when unknown
    /// (`claudette::chat_turn_settings`).
    #[serde(skip_serializing_if = "Option::is_none")]
    turn_settings: Option<claudette::chat_turn_settings::ChatTurnSettings>,
}

#[derive(Debug, Clone, Serialize)]
struct IpcAttachment {
    id: String,
    message_id: String,
    filename: String,
    media_type: String,
    text_content: Option<String>,
    width: Option<i32>,
    height: Option<i32>,
    size_bytes: i64,
    created_at: String,
    origin: AttachmentOrigin,
    tool_use_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct PendingAgentControl {
    child_owned: bool,
    tool_use_id: String,
    tool_name: String,
    input: serde_json::Value,
    kind: PendingAgentControlKind,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum PendingAgentControlKind {
    AskUserQuestion,
    ExitPlanMode,
    Approval,
}

/// Live IPC server. Drop to tear down the listener and remove the socket
/// file (Unix) — same RAII model as `agent_mcp::bridge::McpBridgeSession`.
pub struct IpcServer {
    /// Resolved socket address — Unix domain socket path or Windows
    /// named pipe name.
    pub socket: String,
    /// Bearer token clients pass on each request.
    pub token: String,
    cancel_tx: Option<oneshot::Sender<()>>,
    listener_task: Option<JoinHandle<()>>,
    /// Unix only: the socket file path so `Drop` can unlink it. `None`
    /// on Windows where named pipes vanish with the listener handle.
    socket_file_path: Option<PathBuf>,
}

impl IpcServer {
    /// Bind a per-app socket and start accepting CLI connections.
    /// Spawns one tokio task per accepted connection.
    pub async fn start(app: AppHandle) -> Result<Self, String> {
        let app_uuid = uuid::Uuid::new_v4().to_string();
        let token = generate_token();
        let (socket_addr, socket_file_path) = make_socket_address(&app_uuid)?;
        let name = name_for(&socket_addr)?;

        let listener = ListenerOptions::new()
            .name(name)
            .create_tokio()
            .map_err(|e| format!("bind socket {socket_addr}: {e}"))?;

        // Tighten the bound socket file to 0600 so only this user can
        // connect — the module-level threat model promises a filesystem
        // permission boundary, and `interprocess`'s default bind path
        // doesn't enforce it. Best-effort: a failure here is logged but
        // not fatal, since the bearer token still gates access.
        #[cfg(unix)]
        if let Some(ref path) = socket_file_path {
            use std::os::unix::fs::PermissionsExt;
            if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
                tracing::warn!(
                    target: "claudette::ipc",
                    path = %path.display(),
                    error = %e,
                    "chmod 0600 failed"
                );
            }
        }

        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        let task_token = token.clone();
        let task_app = app.clone();
        let listener_task = tokio::spawn(async move {
            run_listener(listener, task_token, task_app, cancel_rx).await;
        });

        Ok(Self {
            socket: socket_addr,
            token,
            cancel_tx: Some(cancel_tx),
            listener_task: Some(listener_task),
            socket_file_path,
        })
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.listener_task.take() {
            task.abort();
        }
        if let Some(path) = self.socket_file_path.take() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Decide the socket address. Unix: short file under
/// `${TMPDIR}/cclt-<uid>/` — `claudette-cli` would push past macOS's
/// 104-byte `sun_path` limit when TMPDIR is the long
/// `/var/folders/.../T/` form, so a terse directory + 8-char id is used.
/// The uid suffix scopes the directory to a single user even when
/// TMPDIR is shared (e.g. `/tmp` on Linux), so chmod-to-0700 below
/// doesn't lock other users out of binding their own sockets.
/// Windows: a namespaced pipe name (per-user namespace by OS default).
fn make_socket_address(app_uuid: &str) -> Result<(String, Option<PathBuf>), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let short_id: String = app_uuid.chars().take(8).collect();
        // SAFETY: getuid() is async-signal-safe and never fails.
        let uid = unsafe { libc::getuid() };
        let dir = std::env::temp_dir().join(format!("cclt-{uid}"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        // Tighten the directory to 0700. The module-level threat model
        // names filesystem permissions as the primary auth boundary;
        // a default-umask 0755 (or 0777 on some Linux setups) would let
        // other local users enumerate / DoS the socket dir even though
        // they couldn't read the bearer token.
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        let path = dir.join(format!("{short_id}.sock"));
        // Pre-clean any stale file (e.g. from a crashed parent).
        let _ = std::fs::remove_file(&path);
        let path_str = path
            .to_str()
            .ok_or_else(|| "socket path is not valid UTF-8".to_string())?
            .to_string();
        Ok((path_str, Some(path)))
    }
    #[cfg(windows)]
    {
        let name = format!("claudette-cli-{app_uuid}");
        Ok((name, None))
    }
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

async fn run_listener(
    listener: interprocess::local_socket::tokio::Listener,
    token: String,
    app: AppHandle,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    loop {
        let conn = tokio::select! {
            _ = &mut cancel_rx => return,
            res = listener.accept() => match res {
                Ok(c) => c,
                Err(_) => return,
            },
        };
        let token = token.clone();
        let app = app.clone();
        tokio::spawn(async move {
            let _ = handle_connection(conn, token, app).await;
        });
    }
}

/// Per-request line-length ceiling. Even on a 0700/0600 uid-scoped
/// socket, an unbounded `read_line` lets any same-uid process drive
/// memory growth by streaming bytes without a `\n`. 1 MiB is well above
/// any legitimate request shape (largest in flight today is a chat
/// `content` body, capped well below this client-side).
const MAX_REQUEST_BYTES: u64 = 1024 * 1024;

/// Ceiling for a request that has already presented the right token on its
/// first bytes. `doc.publish` carries up to 5,000,000 bytes of HTML, and
/// JSON escapes a control character as six bytes, so the worst case is about
/// 30 MB plus the envelope. Only an authenticated line may grow past
/// [`MAX_REQUEST_BYTES`].
const MAX_AUTHENTICATED_REQUEST_BYTES: u64 = 32 * 1024 * 1024;

/// What [`read_request_line`] found.
#[derive(Debug, PartialEq, Eq)]
enum RequestLine {
    /// The peer closed the connection.
    Closed,
    Line,
    /// Over the ceiling that applies to this request.
    TooLong(u64),
}

/// Read one request line into `line`. The CLI serializes the token as the
/// first field, so a line that runs past [`MAX_REQUEST_BYTES`] is read on
/// only if it starts with `{"token":"<expected>"`; anything else is cut off
/// at the small limit as before.
async fn read_request_line<R>(
    reader: &mut R,
    line: &mut Vec<u8>,
    expected_token: &str,
) -> std::io::Result<RequestLine>
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    line.clear();
    let mut n = reader
        .take(MAX_REQUEST_BYTES + 1)
        .read_until(b'\n', line)
        .await?;
    if n == 0 {
        return Ok(RequestLine::Closed);
    }
    if n as u64 > MAX_REQUEST_BYTES && line.last() != Some(&b'\n') {
        let prefix = format!("{{\"token\":{}", json!(expected_token));
        if !line.starts_with(prefix.as_bytes()) {
            return Ok(RequestLine::TooLong(MAX_REQUEST_BYTES));
        }
        let room = MAX_AUTHENTICATED_REQUEST_BYTES + 1 - n as u64;
        n += reader.take(room).read_until(b'\n', line).await?;
        if n as u64 > MAX_AUTHENTICATED_REQUEST_BYTES {
            return Ok(RequestLine::TooLong(MAX_AUTHENTICATED_REQUEST_BYTES));
        }
    }
    Ok(RequestLine::Line)
}

async fn handle_connection(
    conn: Stream,
    expected_token: String,
    app: AppHandle,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(&conn);
    let mut writer = &conn;
    let mut line = Vec::new();

    loop {
        match read_request_line(&mut reader, &mut line, &expected_token).await? {
            RequestLine::Closed => return Ok(()), // peer closed
            RequestLine::TooLong(limit) => {
                let resp = RpcResponse::err(
                    serde_json::Value::Null,
                    format!("request exceeds {limit}-byte limit"),
                );
                let mut bytes = serde_json::to_vec(&resp).unwrap_or_else(|_| b"{}".to_vec());
                bytes.push(b'\n');
                let _ = writer.write_all(&bytes).await;
                let _ = writer.flush().await;
                return Ok(());
            }
            RequestLine::Line => {}
        }

        let response = match serde_json::from_slice::<TokenedRequest>(line.trim_ascii()) {
            Err(e) => RpcResponse::err(serde_json::Value::Null, format!("bad request: {e}")),
            Ok(req) if req.token != expected_token => {
                RpcResponse::err(req.request.id.clone(), "unauthorized")
            }
            Ok(req) => match refuse_caller(&app, &req) {
                // `claudette rpc` names the agent only next to the parameters.
                Ok(()) => {
                    let caller = json!({ (factory_ipc::CALLER_PARAM): req.caller_session_id });
                    let call = dispatch(&app, req.request);
                    crate::commands::factory::orchestrator::as_ipc_caller(&caller, call).await
                }
                Err(why) => RpcResponse::err(req.request.id, why),
            },
        };

        let mut bytes = serde_json::to_vec(&response).unwrap_or_else(|_| b"{}".to_vec());
        bytes.push(b'\n');
        writer.write_all(&bytes).await?;
        writer.flush().await?;
    }
}

/// Wraps an [`RpcRequest`] with the bearer token expected by the IPC
/// server. The CLI client sends one of these per request — separating
/// transport auth from the inner JSON-RPC envelope keeps the protocol
/// useful as a base for future surfaces.
#[derive(Debug, serde::Deserialize)]
struct TokenedRequest {
    token: String,
    /// The agent session the CLI runs in. Next to the parameters, as an app
    /// that does not know it ignores it here. An older CLI does not send it.
    #[serde(default)]
    caller_session_id: Option<String>,
    #[serde(flatten)]
    request: RpcRequest,
}

/// Refuse a bot's session on the command line what it is refused over MCP
/// (`claudette::workflow::bot_tools`), before any method is dispatched. The
/// agents of a factory may not answer prompts or clear attention either. The
/// caller is a hint and not a security boundary (D34): a process can leave it
/// out. Without one, and for any other chat, everything works as before.
fn refuse_caller(app: &AppHandle, req: &TokenedRequest) -> Result<(), String> {
    check_and_record(&app_state(app)?.db_path, req)
}

fn check_and_record(db_path: &std::path::Path, req: &TokenedRequest) -> Result<(), String> {
    check_caller(db_path, req)?;
    record_agent_rename(db_path, req)
}

/// A chat an agent renames has a title that is not the owner's: record it, or
/// refuse the rename.
fn record_agent_rename(db_path: &std::path::Path, req: &TokenedRequest) -> Result<(), String> {
    let params = &req.request.params;
    if req.request.method != "rename_chat_session" {
        return Ok(());
    }
    let (Some(agent), Ok(chat)) = (named_caller(req), param_chat_session_id(params)) else {
        return Ok(());
    };
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    claudette::attribution::record_agent_rename(&db, &chat, agent).map_err(|e| e.to_string())
}

/// The agent session a call comes from, if it says so.
fn named_caller(req: &TokenedRequest) -> Option<&str> {
    let named = req.caller_session_id.as_deref().map(str::trim);
    named
        .filter(|s| !s.is_empty())
        .or_else(|| caller_in(&req.request.params))
}

fn check_caller(db_path: &std::path::Path, req: &TokenedRequest) -> Result<(), String> {
    let method = &req.request.method;
    if !bot_tools::command_differs_for_bots(method) {
        return Ok(());
    }
    let Some(caller) = named_caller(req) else {
        return Ok(());
    };
    let access = Database::open(db_path)
        .map_err(|e| e.to_string())
        .and_then(|db| crate::commands::workflow::session_bot(&db, caller))
        .map_err(|e| format!("could not check whether this session may do that: {e}"))?;
    if let Some(why) = access.and_then(|access| bot_tools::command_refusal(method, access)) {
        return Err(why.to_string());
    }
    // The handlers check the caller that the parameters name, whatever this
    // one is.
    if bot_tools::answers_a_prompt(method) {
        let db = Database::open(db_path).map_err(|e| e.to_string())?;
        check_interaction_session(&db, caller)?;
    }
    Ok(())
}

/// The agent session a call names in its parameters.
fn caller_in(params: &serde_json::Value) -> Option<&str> {
    params
        .get(crate::commands::factory::ipc::CALLER_PARAM)
        .or_else(|| params.get("CLAUDETTE_SESSION_ID"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Method router. Each arm calls into `claudette::ops` (or a direct DB
/// query for pure-read operations) and returns an `RpcResponse`. Any
/// unknown method returns an error that the client surfaces as-is.
async fn dispatch(app: &AppHandle, req: RpcRequest) -> RpcResponse {
    let id = req.id.clone();
    if let Some(result) = factory_ipc::dispatch(app, &req.method, &req.params).await {
        return factory_ipc::rpc_response(id, result);
    }
    match dispatch_method(app, Caller::LocalCli, &req.method, &req.params).await {
        Ok(value) => RpcResponse::ok(id, value),
        Err(msg) => RpcResponse::err(id, msg),
    }
}

/// Route one method call from a paired remote device. The in-process remote
/// host (`remote_host.rs`) calls this so paired devices drive the same
/// command core as the CLI; the caller is fixed here, so no remote path can
/// claim to be the local CLI.
pub(crate) async fn dispatch_remote(
    app: &AppHandle,
    method: &str,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let mut value = dispatch_method(app, Caller::PairedRemote, method, params).await?;
    if method == "capabilities" {
        crate::ipc_documents::hide_from_remote(&mut value);
        crate::ipc_local_cli::hide_from_remote(&mut value);
    }
    Ok(value)
}

/// Route one method call.
async fn dispatch_method(
    app: &AppHandle,
    caller: Caller,
    method: &str,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    crate::ipc_documents::check_caller(caller, method)?;
    crate::ipc_local_cli::check_caller(caller, method)?;
    // Paired remote clients reach factory methods here, as "code: message".
    if let Some(result) = factory_ipc::dispatch(app, method, params).await {
        return result.map_err(|e| e.to_string());
    }
    match method {
        // Shared with paired devices (`mobile_rpc.rs`); `methods` stays this
        // list (`capability_methods`), sorted, and the CLI's fields keep
        // their meaning.
        "capabilities" => Ok(
            serde_json::to_value(crate::mobile_rpc::capabilities_reply())
                .unwrap_or(serde_json::Value::Null),
        ),
        "version" => Ok(json!({ "version": env!("CARGO_PKG_VERSION") })),
        "list_repositories" => with_db(app, |db| {
            db.list_repositories()
                .map(|v| serde_json::to_value(v).unwrap_or_default())
                .map_err(|e| e.to_string())
        }),
        "list_workspaces" => with_db(app, |db| {
            db.list_workspaces()
                .map(|v| serde_json::to_value(v).unwrap_or_default())
                .map_err(|e| e.to_string())
        }),
        "list_chat_sessions" => handle_list_chat_sessions(app, params).await,
        "get_subagent_runs" => {
            let state = app_state(app)?;
            let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
            serde_json::to_value(
                db.list_subagent_runs(&param_chat_session_id(params)?)
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())
        }
        "resolve_subagent_model" => {
            let sid = param_chat_session_id(params)?;
            let subagent_type = params
                .get("subagent_type")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            let input_model = params
                .get("input_model")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            let parent_model = params
                .get("parent_model")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            let state = app_state(app)?;
            let resolved = crate::commands::subagent_model::resolve_subagent_model(
                sid,
                subagent_type,
                input_model,
                parent_model,
                state,
            )
            .await?;
            serde_json::to_value(resolved).map_err(|e| e.to_string())
        }
        "stop_agent_background_task" => {
            let sid = param_chat_session_id(params)?;
            let task_id = string_param(params, "task_id")?;
            let state = app_state(app)?;
            crate::commands::terminal::stop_agent_background_task(sid, task_id, app.clone(), state)
                .await?;
            Ok(serde_json::Value::Null)
        }
        "get_chat_session" => handle_get_chat_session(app, params).await,
        "get_chat_snapshot" => handle_get_chat_snapshot(app, params).await,
        "load_completed_turns" => handle_load_completed_turns(app, params),
        "load_attachments_for_session" => handle_load_attachments_for_session(app, params),
        "load_attachment_data" => handle_load_attachment_data(app, params),
        "create_chat_session" => handle_create_chat_session(app, params).await,
        "rename_chat_session" => handle_rename_chat_session(app, params).await,
        "archive_chat_session" => handle_archive_chat_session(app, params).await,
        "create_workspace" => handle_create_workspace(app, params).await,
        "create_review_workspace" => {
            crate::commands::review_workspace::ipc_create(app, params).await
        }
        "archive_workspace" => handle_archive_workspace(app, params).await,
        "allow_workspace_code" => {
            let id = string_param(params, "workspace_id")?;
            let head_sha = params.get("head_sha").and_then(|v| v.as_str());
            crate::commands::workspace_code_trust::ipc_allow(app, caller, &id, head_sha).await
        }
        "workspace_code_head" => {
            let id = string_param(params, "workspace_id")?;
            let state = app_state(app)?;
            let head = crate::commands::workspace_code_trust::head(&id, &state).await?;
            Ok(json!({ "head_sha": head }))
        }
        "delete_workspaces_bulk" => handle_delete_workspaces_bulk(app, params).await,
        "send_chat_message" => handle_send_chat_message(app, params).await,
        "steer_queued_chat_message" => handle_steer_queued_chat_message(app, params).await,
        "list_session_additional_dirs" => {
            let sid = param_chat_session_id(params)?;
            with_db(app, |db| {
                let dirs = claudette::session_dirs::list_session_dirs(db, &sid)?;
                serde_json::to_value(dirs).map_err(|e| e.to_string())
            })
        }
        "add_session_additional_dir" => {
            let sid = param_chat_session_id(params)?;
            let path = string_param(params, "path")?;
            with_db(app, |db| {
                let wt = crate::commands::session_dirs::worktree_path_for_session(db, &sid);
                let res = claudette::session_dirs::add_session_dir(db, &sid, &path, wt.as_deref())?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            })
        }
        "remove_session_additional_dir" => {
            let sid = param_chat_session_id(params)?;
            let path = string_param(params, "path")?;
            with_db(app, |db| {
                let wt = crate::commands::session_dirs::worktree_path_for_session(db, &sid);
                let res =
                    claudette::session_dirs::remove_session_dir(db, &sid, &path, wt.as_deref())?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            })
        }
        "clear_session_additional_dirs" => {
            let sid = param_chat_session_id(params)?;
            with_db(app, |db| {
                let count = claudette::session_dirs::clear_session_dirs(db, &sid)?;
                serde_json::to_value(count).map_err(|e| e.to_string())
            })
        }
        "stop_agent" => handle_stop_agent(app, params).await,
        "reset_agent_session" => handle_reset_agent_session(app, params).await,
        "clear_attention" => handle_clear_attention(app, params).await,
        "submit_agent_answer" => handle_submit_agent_answer(app, params).await,
        "submit_agent_approval" => handle_submit_agent_approval(app, params).await,
        "submit_plan_approval" => handle_submit_plan_approval(app, params).await,
        "schedule_wakeup" => handle_schedule_wakeup(app, params).await,
        "routine.create" => handle_routine_create(app, params).await,
        "routine.update" => handle_routine_update(app, params).await,
        "routine.list" => handle_routine_list(app).await,
        "routine.delete" => handle_routine_delete(app, params).await,
        "routine.run" => handle_routine_run(app, params).await,
        "routine.pause" => handle_routine_pause(app, params).await,
        "routine.resume" => handle_routine_resume(app, params).await,
        "plugin.list" => handle_plugin_list(app).await,
        "plugin.invoke" => handle_plugin_invoke(app, params).await,
        "scm.detect_provider" => handle_scm_detect_provider(app, params).await,
        "child_run.start" => crate::commands::chat::child_runs::ipc_start(app, params),
        "child_run.update" => crate::commands::chat::child_runs::ipc_update(app, params),
        "child_run.finish" => crate::commands::chat::child_runs::ipc_finish(app, params),
        "child_run.poll" => crate::commands::chat::child_runs::ipc_poll(app, params),
        m if crate::ipc_documents::is_document_method(m) => {
            crate::ipc_documents::handle(app, m, params.clone()).await
        }
        "relay.stats" => crate::ipc_local_cli::relay_stats(app).await,
        other => Err(format!("Unknown method: {other}")),
    }
}

/// `Capabilities.methods` is documented as a sorted list (see
/// `claudette::rpc`). `METHODS` and the factory group are in declaration
/// order for readability, so sort here.
pub(crate) fn capability_methods() -> Vec<String> {
    let mut m: Vec<String> = METHODS
        .iter()
        .chain(factory_ipc::METHODS)
        .chain(crate::commands::factory::start::ipc_methods())
        .map(|s| s.to_string())
        .collect();
    m.sort();
    m
}

/// Helper for sync DB operations. Opens a fresh connection (mirrors the
/// convention in `commands/`), passes it to `f`, and converts the result.
fn with_db<F>(app: &AppHandle, f: F) -> Result<serde_json::Value, String>
where
    F: FnOnce(&Database) -> Result<serde_json::Value, String>,
{
    let state = app_state(app)?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    f(&db)
}

pub(crate) fn app_state(app: &AppHandle) -> Result<State<'_, AppState>, String> {
    app.try_state::<AppState>()
        .ok_or_else(|| "AppState not initialised".to_string())
}

/// Delegates to the shared `commands::workspace::create_workspace_inner`
/// helper so CLI- and remote-driven creates run the same setup-script +
/// env-provider pipeline as the GUI button. Without that, batch runs
/// would dispatch agent prompts into uninitialized worktrees.
async fn handle_create_workspace(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let repo_id = params
        .get("repo_id")
        .and_then(|v| v.as_str())
        .ok_or("missing repo_id")?;
    let name = params
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or("missing name")?;
    let skip_setup = params
        .get("skip_setup")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let preserve_supplied_name = params
        .get("preserve_name")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let state = app_state(app)?;

    // The CLI / batch fan-out path doesn't yet surface required inputs
    // (deferred to v1.x). When a repo has declared inputs, the shared
    // `ops::workspace::create_inner` raises a clear error from
    // `validate_repository_inputs` rather than silently creating a
    // workspace with missing env. Until the CLI grows `--input KEY=VALUE`
    // flags, batch runs against an input-declaring repo will need to be
    // created from the GUI.
    let input_values: Option<std::collections::HashMap<String, String>> = params
        .get("input_values")
        .and_then(|v| serde_json::from_value(v.clone()).ok());

    let result = crate::commands::workspace::create_workspace_inner(
        repo_id,
        name,
        skip_setup,
        preserve_supplied_name,
        input_values,
        None,
        None,
        false,
        None,
        app,
        &state,
    )
    .await?;

    Ok(json!({
        "workspace": result.workspace,
        "default_session_id": result.default_session_id,
        "setup_result": result.setup_result,
    }))
}

fn param_chat_session_id(params: &serde_json::Value) -> Result<String, String> {
    params
        .get("chat_session_id")
        .or_else(|| params.get("session_id"))
        .and_then(|v| v.as_str())
        .map(String::from)
        .ok_or_else(|| "missing session_id".to_string())
}

fn string_param(params: &serde_json::Value, key: &str) -> Result<String, String> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .map(String::from)
        .ok_or_else(|| format!("missing {key}"))
}

fn hydrate_session(
    mut session: ChatSession,
    agents: &std::collections::HashMap<String, crate::state::AgentSessionState>,
) -> ChatSession {
    if let Some(agent) = agents.get(&session.id) {
        session.agent_status = if agent.active_pid.is_some() {
            AgentStatus::Running
        } else if !agent.running_background_tasks.is_empty() {
            AgentStatus::IdleWithBackground
        } else {
            AgentStatus::Idle
        };
        session.needs_attention = agent.needs_attention;
        session.attention_kind = agent.attention_kind.map(|k| match k {
            crate::state::AttentionKind::Ask => claudette::model::AttentionKind::Ask,
            crate::state::AttentionKind::Plan => claudette::model::AttentionKind::Plan,
        });
    }
    session
}

fn pending_controls_for_session(
    agent: Option<&crate::state::AgentSessionState>,
) -> Vec<PendingAgentControl> {
    let Some(agent) = agent else {
        return Vec::new();
    };
    let mut out: Vec<PendingAgentControl> = agent
        .pending_permissions
        .iter()
        .map(|(tool_use_id, pending)| PendingAgentControl {
            child_owned: pending.child_owned,
            tool_use_id: tool_use_id.clone(),
            tool_name: pending.tool_name.clone(),
            input: pending.original_input.clone(),
            kind: if pending.tool_name == "AskUserQuestion" {
                PendingAgentControlKind::AskUserQuestion
            } else if pending.tool_name == "ExitPlanMode" {
                PendingAgentControlKind::ExitPlanMode
            } else {
                // Codex and ACP approvals, and Claude tool requests.
                PendingAgentControlKind::Approval
            },
        })
        .collect();
    out.sort_by(|a, b| a.tool_use_id.cmp(&b.tool_use_id));
    out
}

fn safe_attachment(att: Attachment, remaining_inline_bytes: &mut usize) -> IpcAttachment {
    let can_inline = is_text_attachment(&att.media_type)
        && att.data.len() <= MAX_TEXT_ATTACHMENT_INLINE_BYTES
        && att.data.len() <= *remaining_inline_bytes;
    let text_content = if can_inline {
        *remaining_inline_bytes = remaining_inline_bytes.saturating_sub(att.data.len());
        std::str::from_utf8(&att.data).ok().map(str::to_owned)
    } else {
        None
    };
    IpcAttachment {
        id: att.id,
        message_id: att.message_id,
        filename: att.filename,
        media_type: att.media_type,
        text_content,
        width: att.width,
        height: att.height,
        size_bytes: att.size_bytes,
        created_at: att.created_at,
        origin: att.origin,
        tool_use_id: att.tool_use_id,
    }
}

fn is_text_attachment(media_type: &str) -> bool {
    matches!(
        media_type,
        "text/plain" | "text/csv" | "text/markdown" | "application/json"
    )
}

fn clamp_snapshot_limit(params: &serde_json::Value) -> i64 {
    params
        .get("limit")
        .and_then(|v| v.as_i64())
        .unwrap_or(DEFAULT_CHAT_SNAPSHOT_LIMIT)
        .clamp(1, MAX_CHAT_SNAPSHOT_LIMIT)
}

fn parse_optional_param<T>(params: &serde_json::Value, keys: &[&str]) -> Result<Option<T>, String>
where
    T: serde::de::DeserializeOwned,
{
    let Some((key, value)) = keys
        .iter()
        .find_map(|key| params.get(key).map(|value| (*key, value)))
    else {
        return Ok(None);
    };
    serde_json::from_value(value.clone())
        .map(Some)
        .map_err(|e| format!("invalid {key}: {e}"))
}

fn load_safe_attachments_for_message_ids(
    db: &Database,
    message_ids: &[String],
    carry_over_user_id: Option<&str>,
) -> Result<Vec<IpcAttachment>, String> {
    let message_order: std::collections::HashMap<&str, usize> = message_ids
        .iter()
        .enumerate()
        .map(|(idx, id)| (id.as_str(), idx))
        .collect();
    let att_map = db
        .list_attachments_for_messages(message_ids)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut remaining_inline_bytes = MAX_ATTACHMENT_INLINE_BYTES_PER_RESPONSE;
    for (msg_id, atts) in att_map {
        let is_carry_over = carry_over_user_id == Some(msg_id.as_str());
        for att in atts {
            if is_carry_over && att.origin != AttachmentOrigin::Agent {
                continue;
            }
            out.push(safe_attachment(att, &mut remaining_inline_bytes));
        }
    }
    out.sort_by(|a, b| {
        message_order
            .get(a.message_id.as_str())
            .cmp(&message_order.get(b.message_id.as_str()))
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.filename.cmp(&b.filename))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

fn build_chat_snapshot(
    db: &Database,
    session: ChatSession,
    messages: Vec<ChatMessage>,
    has_more: bool,
    pending_controls: Vec<PendingAgentControl>,
) -> Result<ChatSnapshot, String> {
    let total_count = db
        .count_chat_messages_for_session(&session.id)
        .map_err(|e| e.to_string())?;

    let mut message_ids: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
    let mut carry_over_user_id: Option<String> = None;
    if let Some(first) = messages.first()
        && first.role != ChatRole::User
        && let Some(prev_user) = db
            .previous_user_message_id(&session.id, &first.id)
            .map_err(|e| e.to_string())?
    {
        message_ids.push(prev_user.clone());
        carry_over_user_id = Some(prev_user);
    }

    let attachments =
        load_safe_attachments_for_message_ids(db, &message_ids, carry_over_user_id.as_deref())?;
    let completed_turns = db
        .list_completed_turns_for_session(&session.id)
        .map_err(|e| e.to_string())?;

    Ok(ChatSnapshot {
        session,
        messages,
        attachments,
        completed_turns,
        pending_controls,
        has_more,
        total_count,
        turn_settings: None,
    })
}

fn trim_peeked_message_page(messages: &mut Vec<ChatMessage>, limit: i64) -> bool {
    let has_more = messages.len() as i64 > limit;
    if has_more {
        messages.remove(0);
    }
    has_more
}

/// `list_chat_sessions` IPC method — read-only DB query for a single
/// workspace's sessions, overlaid with live agent state.
async fn handle_list_chat_sessions(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let workspace_id = params
        .get("workspace_id")
        .and_then(|v| v.as_str())
        .ok_or("missing workspace_id")?
        .to_string();
    let include_archived = params
        .get("include_archived")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let state = app_state(app)?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let sessions = db
        .list_chat_sessions_for_workspace(&workspace_id, include_archived)
        .map_err(|e| e.to_string())?;
    let agents = state.agents.read().await;
    let hydrated: Vec<ChatSession> = sessions
        .into_iter()
        .map(|s| hydrate_session(s, &agents))
        .collect();
    serde_json::to_value(hydrated).map_err(|e| e.to_string())
}

async fn handle_get_chat_session(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let chat_session_id = param_chat_session_id(params)?;
    let state = app_state(app)?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let session = db
        .get_chat_session(&chat_session_id)
        .map_err(|e| e.to_string())?
        .ok_or("Session not found")?;
    let agents = state.agents.read().await;
    serde_json::to_value(hydrate_session(session, &agents)).map_err(|e| e.to_string())
}

async fn handle_get_chat_snapshot(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let chat_session_id = param_chat_session_id(params)?;
    let limit = clamp_snapshot_limit(params);
    let before_message_id = params
        .get("before_message_id")
        .or_else(|| params.get("beforeMessageId"))
        .and_then(|v| v.as_str())
        .map(String::from);

    let state = app_state(app)?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let session = db
        .get_chat_session(&chat_session_id)
        .map_err(|e| e.to_string())?
        .ok_or("Session not found")?;
    let mut messages = db
        .list_chat_messages_page(&chat_session_id, limit + 1, before_message_id.as_deref())
        .map_err(|e| e.to_string())?;
    let has_more = trim_peeked_message_page(&mut messages, limit);
    claudette::attribution::attach_authors(&db, &mut messages);
    let agents = state.agents.read().await;
    let pending_controls = pending_controls_for_session(agents.get(&chat_session_id));
    let session = hydrate_session(session, &agents);
    drop(agents);

    let mut snapshot = build_chat_snapshot(&db, session, messages, has_more, pending_controls)?;
    snapshot.turn_settings = crate::commands::chat::turn_settings::report(&state, &chat_session_id);
    serde_json::to_value(snapshot).map_err(|e| e.to_string())
}

fn handle_load_completed_turns(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let chat_session_id = param_chat_session_id(params)?;
    with_db(app, |db| {
        db.list_completed_turns_for_session(&chat_session_id)
            .map(|v| serde_json::to_value(v).unwrap_or_default())
            .map_err(|e| e.to_string())
    })
}

fn handle_load_attachments_for_session(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let chat_session_id = param_chat_session_id(params)?;
    with_db(app, |db| {
        let messages = db
            .list_chat_messages_for_session(&chat_session_id)
            .map_err(|e| e.to_string())?;
        let message_ids: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
        let attachments = load_safe_attachments_for_message_ids(db, &message_ids, None)?;
        serde_json::to_value(attachments).map_err(|e| e.to_string())
    })
}

fn handle_load_attachment_data(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let attachment_id = params
        .get("attachment_id")
        .or_else(|| params.get("attachmentId"))
        .and_then(|v| v.as_str())
        .ok_or("missing attachment_id")?;
    with_db(app, |db| {
        let att = db
            .get_attachment(attachment_id)
            .map_err(|e| e.to_string())?
            .ok_or("Attachment not found")?;
        Ok(json!(base64_encode(&att.data)))
    })
}

async fn handle_create_chat_session(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let workspace_id = params
        .get("workspace_id")
        .and_then(|v| v.as_str())
        .ok_or("missing workspace_id")?
        .to_string();
    let state = app_state(app)?;
    let session = crate::commands::chat::session::create_chat_session(workspace_id, state).await?;
    let _ = app.emit("chat-session-created", &session);
    serde_json::to_value(session).map_err(|e| e.to_string())
}

async fn handle_rename_chat_session(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let chat_session_id = param_chat_session_id(params)?;
    let name = params
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or("missing name")?
        .to_string();
    let state = app_state(app)?;
    crate::commands::chat::session::rename_chat_session(
        chat_session_id.clone(),
        name.clone(),
        state,
    )
    .await?;
    let _ = app.emit(
        "session-renamed",
        json!({
            "session_id": chat_session_id,
            "name": name,
        }),
    );
    Ok(json!({ "ok": true }))
}

async fn handle_archive_chat_session(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let chat_session_id = param_chat_session_id(params)?;
    // CLI / IPC callers don't currently differentiate the auto-replace
    // behaviour — we keep the historical "always replace" default so any
    // external scripting that closes a workspace's last session still
    // sees a fresh placeholder appear, matching pre-change semantics.
    let auto_replace = params.get("autoReplace").and_then(|v| v.as_bool());
    let state = app_state(app)?;
    let fresh = crate::commands::chat::session::archive_chat_session(
        app.clone(),
        chat_session_id,
        auto_replace,
        state,
    )
    .await?;
    serde_json::to_value(fresh).map_err(|e| e.to_string())
}

/// `send_chat_message` IPC method — delegates to the existing Tauri
/// command so CLI-driven prompts trigger the same agent-spawn flow,
/// streaming, and event emission as a GUI-driven send. Tauri commands
/// are callable from Rust as plain async fns; we construct the
/// `State` extractor from the `AppHandle` to satisfy the signature.
///
/// Only the most common params are surfaced today (`session_id`,
/// `content`, `model`, `plan_mode`). Adding more is just a matter of
/// pulling them off `params` and threading them through.
async fn handle_send_chat_message(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let parsed = parse_send_chat_params(params)?;

    let state = app_state(app)?;
    crate::commands::factory::orchestrator::as_ipc_caller(
        params,
        crate::commands::chat::send::send_chat_message(
            parsed.session_id,
            parsed.message_id,
            parsed.content,
            parsed.mentioned_files,
            parsed.permission_level,
            parsed.model,
            parsed.fast_mode,
            parsed.thinking_enabled,
            parsed.plan_mode,
            parsed.effort,
            parsed.chrome_enabled,
            parsed.disable_1m_context,
            parsed.backend_id,
            parsed.attachments,
            // IPC / CLI sends are user-driven, never scheduler-fired.
            None,
            None,
            None,
            None,
            app.clone(),
            state,
        ),
    )
    .await?;
    Ok(json!({ "ok": true }))
}

async fn handle_schedule_wakeup(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let session_id = string_param(params, "session_id")
        .or_else(|_| string_param(params, "chat_session_id"))
        .or_else(|_| string_param(params, "session"))
        .ok();
    let workspace_id = params
        .get("workspace_id")
        .or_else(|| params.get("workspaceId"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let repository_id = params
        .get("repository_id")
        .or_else(|| params.get("repositoryId"))
        .or_else(|| params.get("repo_id"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let create_new_session = params
        .get("create_new_session")
        .or_else(|| params.get("createNewSession"))
        .and_then(|v| v.as_bool());
    let create_new_workspace = params
        .get("create_new_workspace")
        .or_else(|| params.get("createNewWorkspace"))
        .and_then(|v| v.as_bool());
    let prompt = string_param(params, "prompt")?;
    let delay_seconds = params
        .get("delay_seconds")
        .or_else(|| params.get("delaySeconds"))
        .and_then(|v| v.as_i64());
    let fire_at = params
        .get("fire_at")
        .or_else(|| params.get("fireAt"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let reason = params
        .get("reason")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let backend_id = params
        .get("backend_id")
        .or_else(|| params.get("backendId"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let model = params
        .get("model")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let state = app_state(app)?;
    let value = crate::commands::scheduling::schedule_wakeup(
        session_id,
        workspace_id,
        repository_id,
        create_new_session,
        create_new_workspace,
        delay_seconds,
        fire_at,
        prompt,
        reason,
        backend_id,
        model,
        app.clone(),
        state,
    )
    .await?;
    serde_json::to_value(value).map_err(|e| e.to_string())
}

async fn handle_routine_create(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let session_id = string_param(params, "session_id")
        .or_else(|_| string_param(params, "chat_session_id"))
        .or_else(|_| string_param(params, "session"))
        .ok();
    let workspace_id = params
        .get("workspace_id")
        .or_else(|| params.get("workspaceId"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let repository_id = params
        .get("repository_id")
        .or_else(|| params.get("repositoryId"))
        .or_else(|| params.get("repo_id"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let create_new_session = params
        .get("create_new_session")
        .or_else(|| params.get("createNewSession"))
        .and_then(|v| v.as_bool());
    let create_new_workspace = params
        .get("create_new_workspace")
        .or_else(|| params.get("createNewWorkspace"))
        .and_then(|v| v.as_bool());
    let cron_expr = string_param(params, "cron_expr").or_else(|_| string_param(params, "cron"))?;
    let prompt = string_param(params, "prompt")?;
    let name = params
        .get("name")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let recurring = params.get("recurring").and_then(|v| v.as_bool());
    let backend_id = params
        .get("backend_id")
        .or_else(|| params.get("backendId"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let model = params
        .get("model")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let state = app_state(app)?;
    let value = crate::commands::scheduling::create_cron_routine(
        session_id,
        workspace_id,
        repository_id,
        create_new_session,
        create_new_workspace,
        name,
        cron_expr,
        prompt,
        recurring,
        backend_id,
        model,
        app.clone(),
        state,
    )
    .await?;
    serde_json::to_value(value).map_err(|e| e.to_string())
}

async fn handle_routine_update(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let id = string_param(params, "id")?;
    let kind_raw = string_param(params, "kind")?;
    let kind: claudette::scheduling::ScheduledTaskKind = kind_raw.parse()?;
    let session_id = string_param(params, "session_id")
        .or_else(|_| string_param(params, "chat_session_id"))
        .or_else(|_| string_param(params, "session"))
        .ok();
    let workspace_id = params
        .get("workspace_id")
        .or_else(|| params.get("workspaceId"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let repository_id = params
        .get("repository_id")
        .or_else(|| params.get("repositoryId"))
        .or_else(|| params.get("repo_id"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let create_new_session = params
        .get("create_new_session")
        .or_else(|| params.get("createNewSession"))
        .and_then(|v| v.as_bool());
    let create_new_workspace = params
        .get("create_new_workspace")
        .or_else(|| params.get("createNewWorkspace"))
        .and_then(|v| v.as_bool());
    let delay_seconds = params
        .get("delay_seconds")
        .or_else(|| params.get("delaySeconds"))
        .and_then(|v| v.as_i64());
    let fire_at = params
        .get("fire_at")
        .or_else(|| params.get("fireAt"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let name = params
        .get("name")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let cron_expr = params
        .get("cron_expr")
        .or_else(|| params.get("cron"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let prompt = string_param(params, "prompt")?;
    let recurring = params.get("recurring").and_then(|v| v.as_bool());
    let backend_id = params
        .get("backend_id")
        .or_else(|| params.get("backendId"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let model = params
        .get("model")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let state = app_state(app)?;
    let value = crate::commands::scheduling::update_scheduled_routine(
        id,
        kind,
        session_id,
        workspace_id,
        repository_id,
        create_new_session,
        create_new_workspace,
        delay_seconds,
        fire_at,
        name,
        cron_expr,
        prompt,
        recurring,
        backend_id,
        model,
        app.clone(),
        state,
    )
    .await?;
    serde_json::to_value(value).map_err(|e| e.to_string())
}

async fn handle_routine_list(app: &AppHandle) -> Result<serde_json::Value, String> {
    let state = app_state(app)?;
    let value = crate::commands::scheduling::list_scheduled_routines(state).await?;
    serde_json::to_value(value).map_err(|e| e.to_string())
}

async fn handle_routine_delete(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let id = string_param(params, "id").or_else(|_| string_param(params, "name"))?;
    let state = app_state(app)?;
    crate::commands::scheduling::delete_scheduled_routine(id, app.clone(), state).await
}

async fn handle_routine_pause(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let id = string_param(params, "id").or_else(|_| string_param(params, "name"))?;
    let state = app_state(app)?;
    let value =
        crate::commands::scheduling::pause_scheduled_routine(id, app.clone(), state).await?;
    serde_json::to_value(value).map_err(|e| e.to_string())
}

async fn handle_routine_resume(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let id = string_param(params, "id").or_else(|_| string_param(params, "name"))?;
    let state = app_state(app)?;
    let value =
        crate::commands::scheduling::resume_scheduled_routine(id, app.clone(), state).await?;
    serde_json::to_value(value).map_err(|e| e.to_string())
}

async fn handle_routine_run(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let id = string_param(params, "id").or_else(|_| string_param(params, "name"))?;
    let state = app_state(app)?;
    crate::commands::scheduling::run_scheduled_routine(id, app.clone(), state).await
}

/// Every agent setting the GUI's chat input bar can flip, modeled here
/// so the IPC surface (and therefore the `claudette` CLI) can drive a
/// turn with the same fidelity as the GUI's "Send" button. Mirrors
/// `AgentSettings` 1:1 — a new field there should grow a field here.
#[derive(Default)]
pub(crate) struct SendChatParams {
    pub session_id: String,
    pub message_id: Option<String>,
    pub content: String,
    pub mentioned_files: Option<Vec<String>>,
    pub model: Option<String>,
    pub fast_mode: Option<bool>,
    pub thinking_enabled: Option<bool>,
    pub plan_mode: Option<bool>,
    pub effort: Option<String>,
    pub chrome_enabled: Option<bool>,
    pub disable_1m_context: Option<bool>,
    pub backend_id: Option<String>,
    pub permission_level: Option<String>,
    pub attachments: Option<Vec<crate::commands::chat::AttachmentInput>>,
}

/// Parse the JSON params object the IPC sends. Tolerant of both
/// `session_id` and `chat_session_id` so older clients (and the WS
/// server's wire shape) keep working. Omitted agent-setting booleans
/// default to `false` (the GUI toolbar lives in the React store and is
/// not visible from this dispatch path); pass them explicitly to
/// override.
pub(crate) fn parse_send_chat_params(params: &serde_json::Value) -> Result<SendChatParams, String> {
    let session_id = params
        .get("session_id")
        .or_else(|| params.get("chat_session_id"))
        .and_then(|v| v.as_str())
        .ok_or("missing session_id")?
        .to_string();
    let content = params
        .get("content")
        .and_then(|v| v.as_str())
        .ok_or("missing content")?
        .to_string();
    let str_param = |key: &str| params.get(key).and_then(|v| v.as_str()).map(String::from);
    let bool_param = |key: &str| params.get(key).and_then(|v| v.as_bool());
    Ok(SendChatParams {
        session_id,
        message_id: str_param("message_id").or_else(|| str_param("messageId")),
        content,
        mentioned_files: parse_optional_param(params, &["mentioned_files", "mentionedFiles"])?,
        model: str_param("model"),
        fast_mode: bool_param("fast_mode"),
        thinking_enabled: bool_param("thinking_enabled"),
        plan_mode: bool_param("plan_mode"),
        effort: str_param("effort"),
        chrome_enabled: bool_param("chrome_enabled"),
        disable_1m_context: bool_param("disable_1m_context"),
        backend_id: str_param("backend_id")
            .or_else(|| str_param("backendId"))
            .or_else(|| str_param("model_provider"))
            .or_else(|| str_param("modelProvider")),
        permission_level: str_param("permission_level"),
        attachments: parse_optional_param(params, &["attachments"])?,
    })
}

async fn handle_steer_queued_chat_message(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let chat_session_id = param_chat_session_id(params)?;
    let content = params
        .get("content")
        .and_then(|v| v.as_str())
        .ok_or("missing content")?
        .to_string();
    let message_id = params
        .get("message_id")
        .or_else(|| params.get("messageId"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let mentioned_files = parse_optional_param(params, &["mentioned_files", "mentionedFiles"])?;
    let attachments = parse_optional_param(params, &["attachments"])?;
    let state = app_state(app)?;
    let checkpoint = crate::commands::factory::orchestrator::as_ipc_caller(
        params,
        crate::commands::chat::send::steer_queued_chat_message(
            chat_session_id,
            message_id,
            content,
            mentioned_files,
            attachments,
            None,
            state,
        ),
    )
    .await?;
    serde_json::to_value(checkpoint).map_err(|e| e.to_string())
}

async fn handle_stop_agent(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let chat_session_id = param_chat_session_id(params)?;
    let state = app_state(app)?;
    crate::commands::factory::orchestrator::as_ipc_caller(
        params,
        crate::commands::chat::lifecycle::stop_agent(chat_session_id, app.clone(), state),
    )
    .await?;
    Ok(json!({ "ok": true }))
}

async fn handle_reset_agent_session(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let chat_session_id = param_chat_session_id(params)?;
    let state = app_state(app)?;
    crate::commands::chat::lifecycle::reset_agent_session(chat_session_id, app.clone(), state)
        .await?;
    Ok(json!({ "ok": true }))
}

/// Refuse prompt-answering and attention-clearing IPC calls from the shell of
/// a bot's session or any active factory session (`caller_session_id` /
/// `CLAUDETTE_SESSION_ID`):
/// - bots cannot answer for the owner, whatever their access;
/// - subagents (workers/fixers/reviewers) cannot self-approve or clear
///   attention via CLI IPC;
/// - leads must use their audited MCP `run_respond` tool rather than bypassing
///   audit logging and policy checks via raw CLI IPC.
///
/// Owner terminal calls (no caller session id) and ordinary chats are allowed
/// as before.
///
/// The caller named beside the parameters is checked in [`check_caller`].
fn check_interaction_caller(db: &Database, params: &serde_json::Value) -> Result<(), String> {
    match caller_in(params) {
        Some(caller_id) => check_interaction_session(db, caller_id),
        None => Ok(()),
    }
}

fn check_interaction_session(db: &Database, caller_id: &str) -> Result<(), String> {
    let info = claudette::factory::orchestration::session_info(db, caller_id)
        .map_err(|e| e.to_string())?;
    if info
        .active_run
        .as_ref()
        .is_some_and(|run| run.role_kind == claudette::model::RoleKind::Lead)
    {
        return Err(
            "factory lead sessions cannot answer prompts or clear attention via raw CLI IPC; \
             use the audited MCP `run_respond` tool instead"
                .to_string(),
        );
    }
    if info.bot.is_some() {
        return Err(bot_tools::OWNER_ANSWERS.to_string());
    }
    if info.reviewer || info.active_run.is_some() {
        return Err(
            "factory subagents cannot answer prompts or clear attention via CLI IPC; \
             wait for the factory lead"
                .to_string(),
        );
    }
    Ok(())
}

fn ensure_not_factory_session_caller(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<(), String> {
    let state = app_state(app)?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    check_interaction_caller(&db, params)
}

async fn handle_clear_attention(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    ensure_not_factory_session_caller(app, params)?;
    let chat_session_id = param_chat_session_id(params)?;
    let state = app_state(app)?;
    crate::commands::chat::interaction::clear_attention(chat_session_id, app.clone(), state)
        .await?;
    Ok(json!({ "ok": true }))
}

async fn handle_submit_agent_answer(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    ensure_not_factory_session_caller(app, params)?;
    submit_answer(app, params, None).await
}

/// `submit_agent_answer` from a paired or relayed device that holds `role`.
pub(crate) async fn submit_remote_answer(
    app: &AppHandle,
    params: &serde_json::Value,
    role: claudette::remote_access::Role,
) -> Result<serde_json::Value, String> {
    ensure_not_factory_session_caller(app, params)?;
    submit_answer(app, params, Some(role)).await
}

async fn submit_answer(
    app: &AppHandle,
    params: &serde_json::Value,
    remote: Option<claudette::remote_access::Role>,
) -> Result<serde_json::Value, String> {
    let chat_session_id = param_chat_session_id(params)?;
    let tool_use_id = params
        .get("tool_use_id")
        .or_else(|| params.get("toolUseId"))
        .and_then(|v| v.as_str())
        .ok_or("missing tool_use_id")?
        .to_string();
    let answers: std::collections::HashMap<String, String> = params
        .get("answers")
        .cloned()
        .ok_or_else(|| "missing answers".to_string())
        .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))?;
    let annotations = params.get("annotations").cloned();
    let option_id = params
        .get("option_id")
        .or_else(|| params.get("optionId"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let state = app_state(app)?;
    crate::commands::chat::interaction::submit_agent_answer_inner(
        app,
        state.inner(),
        &chat_session_id,
        &tool_use_id,
        answers,
        annotations,
        option_id,
        remote,
        true,
    )
    .await?;
    Ok(json!({ "ok": true }))
}

async fn handle_submit_plan_approval(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    ensure_not_factory_session_caller(app, params)?;
    let chat_session_id = param_chat_session_id(params)?;
    let tool_use_id = params
        .get("tool_use_id")
        .or_else(|| params.get("toolUseId"))
        .and_then(|v| v.as_str())
        .ok_or("missing tool_use_id")?
        .to_string();
    let approved = params
        .get("approved")
        .and_then(|v| v.as_bool())
        .ok_or("missing approved")?;
    let reason = params
        .get("reason")
        .and_then(|v| v.as_str())
        .map(String::from);
    let state = app_state(app)?;
    crate::commands::chat::interaction::submit_plan_approval(
        chat_session_id,
        tool_use_id,
        approved,
        reason,
        app.clone(),
        state,
    )
    .await?;
    Ok(json!({ "ok": true }))
}

async fn handle_submit_agent_approval(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    ensure_not_factory_session_caller(app, params)?;
    let chat_session_id = param_chat_session_id(params)?;
    let tool_use_id = params
        .get("tool_use_id")
        .or_else(|| params.get("toolUseId"))
        .and_then(|v| v.as_str())
        .ok_or("missing tool_use_id")?
        .to_string();
    let approved = params
        .get("approved")
        .and_then(|v| v.as_bool())
        .ok_or("missing approved")?;
    let reason = params
        .get("reason")
        .and_then(|v| v.as_str())
        .map(String::from);
    let option_id = params
        .get("option_id")
        .or_else(|| params.get("optionId"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let state = app_state(app)?;
    crate::commands::chat::interaction::submit_agent_approval(
        chat_session_id,
        tool_use_id,
        approved,
        reason,
        option_id,
        app.clone(),
        state,
    )
    .await?;
    Ok(json!({ "ok": true }))
}

/// Delegates to the shared `commands::workspace::archive_workspace_inner`
/// helper so CLI-driven archives perform the same agent process
/// teardown, env-watcher cleanup, and MCP supervisor shutdown the GUI
/// does. The optional `delete_branch` payload field overrides the GUI's
/// `git_delete_branch_on_archive` setting per-call — `claudette workspace
/// archive --delete-branch` must work even when the GUI setting is off.
/// Omit the field to let the GUI setting decide.
async fn handle_archive_workspace(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let workspace_id = params
        .get("workspace_id")
        .and_then(|v| v.as_str())
        .ok_or("missing workspace_id")?;
    let delete_branch_override = params.get("delete_branch").and_then(|v| v.as_bool());
    let skip_archive_script = params
        .get("skip_archive_script")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let state = app_state(app)?;
    let supervisor = app
        .try_state::<Arc<claudette::mcp_supervisor::McpSupervisor>>()
        .ok_or_else(|| "McpSupervisor not initialised".to_string())?;

    let out = crate::commands::workspace::archive_workspace_inner(
        workspace_id,
        delete_branch_override,
        skip_archive_script,
        app,
        &state,
        supervisor.inner(),
    )
    .await?;

    Ok(json!({
        "branch_deleted": out.branch_deleted,
        "was_last_workspace": out.was_last_workspace,
        "worktree_path": out.worktree_path,
        "repository_id": out.repository_id,
        "delete_branch": out.delete_branch,
        "archive_result": out.archive_result,
        "kept_worktree_path": out.kept_worktree_path,
        "worktree_left": out.worktree_left,
        "workspace_deleted": out.workspace_deleted,
    }))
}

/// Delegates to the shared `commands::workspace::delete_workspaces_bulk_inner`
/// helper so CLI-driven `workspace purge` runs the same agent teardown,
/// git cleanup, env-watcher reconciliation, and MCP supervisor update
/// the GUI uses. Validation (Archived-status guard) is done inside the
/// helper, so this surface stays trivial.
async fn handle_delete_workspaces_bulk(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let ids: Vec<String> = match params.get("ids") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| format!("invalid `ids`: {e}"))?,
        None => return Err("missing `ids`".to_string()),
    };

    let state = app_state(app)?;
    let supervisor = app
        .try_state::<Arc<claudette::mcp_supervisor::McpSupervisor>>()
        .ok_or_else(|| "McpSupervisor not initialised".to_string())?;

    let result = crate::commands::workspace::delete_workspaces_bulk_inner(
        &ids,
        None,
        app,
        &state,
        &supervisor,
    )
    .await?;

    serde_json::to_value(result).map_err(|e| e.to_string())
}

/// `plugin.list` IPC method — snapshot of every discovered Lua plugin
/// the running GUI knows about. The CLI uses this to populate generic
/// `plugin invoke` tab-completion hints and to surface friendly per-kind
/// shortcuts (`claudette pr …`) only when a matching provider is loaded.
async fn handle_plugin_list(app: &AppHandle) -> Result<serde_json::Value, String> {
    let state = app_state(app)?;
    let registry = state.plugins.read().await;
    let mut out: Vec<serde_json::Value> = registry
        .plugins
        .values()
        .map(|p| {
            json!({
                "name": p.manifest.name,
                "display_name": p.manifest.display_name,
                "version": p.manifest.version,
                "description": p.manifest.description,
                "kind": p.manifest.kind,
                "operations": p.manifest.operations,
                "remote_patterns": p.manifest.remote_patterns,
                "required_clis": p.manifest.required_clis,
                "cli_available": p.cli_available,
                "enabled": !registry.is_disabled(&p.manifest.name),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        a.get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .cmp(b.get("name").and_then(|v| v.as_str()).unwrap_or(""))
    });
    Ok(serde_json::Value::Array(out))
}

/// `plugin.invoke` IPC method — calls a plugin operation in the running
/// GUI's `PluginRegistry`. The workspace context is required: plugins
/// resolve paths and arguments relative to a worktree, and the host_api
/// surface (`workspace.path`, `workspace.branch`, …) reads from
/// [`WorkspaceInfo`].
///
/// Errors propagate verbatim from [`claudette::plugin_runtime::PluginError`]
/// — `CliNotFound`, `NeedsReconsent`, `OperationNotSupported`, etc. are
/// already serialized via `Display`, so the CLI surfaces them unchanged.
async fn handle_plugin_invoke(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let plugin_name = params
        .get("plugin")
        .and_then(|v| v.as_str())
        .ok_or("missing plugin")?
        .to_string();
    let operation = params
        .get("operation")
        .and_then(|v| v.as_str())
        .ok_or("missing operation")?
        .to_string();
    let workspace_id = params
        .get("workspace_id")
        .and_then(|v| v.as_str())
        .ok_or("missing workspace_id")?
        .to_string();
    let args = params.get("args").cloned().unwrap_or(json!({}));

    let state = app_state(app)?;

    let ws_info = build_workspace_info(&state.db_path, &workspace_id)?;
    let registry = state.plugins.read().await;
    registry
        .call_operation(&plugin_name, &operation, args, ws_info)
        .await
        .map_err(|e| claudette::scm::write_error::describe(&operation, &e))
}

/// `scm.detect_provider` IPC method — returns the active SCM provider
/// name for a repo, honoring any manual override the user set in
/// settings before falling back to remote-URL hostname matching.
///
/// Mirrors the resolution path in [`crate::commands::scm::get_scm_provider`]
/// so CLI and GUI agree on which plugin handles a given repo. Returns
/// `null` when no provider matches (e.g. plugin disabled, CLI missing,
/// remote unreachable).
async fn handle_scm_detect_provider(
    app: &AppHandle,
    params: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let repo_id = params
        .get("repo_id")
        .and_then(|v| v.as_str())
        .ok_or("missing repo_id")?
        .to_string();

    let state = app_state(app)?;

    let (manual_override, repo_path, default_remote) = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        let key = format!("repo:{repo_id}:scm_provider");
        let manual = db.get_app_setting(&key).map_err(|e| e.to_string())?;
        let repo = db
            .get_repository(&repo_id)
            .map_err(|e| e.to_string())?
            .ok_or("repository not found")?;
        (manual, repo.path, repo.default_remote)
    };

    if let Some(provider) = manual_override
        && !provider.is_empty()
    {
        return Ok(json!({ "provider": provider, "source": "manual" }));
    }

    let remote_url = claudette::git::get_remote_url(&repo_path, default_remote.as_deref())
        .await
        .ok();
    let detected = if let Some(url) = remote_url {
        let registry = state.plugins.read().await;
        detect::detect_provider(&url, &registry.plugins)
    } else {
        None
    };
    Ok(json!({ "provider": detected, "source": "auto" }))
}

/// Look up a workspace + its repository synchronously and assemble the
/// [`WorkspaceInfo`] that plugin operations expect. Mirrors
/// `commands::scm::make_workspace_info` minus the branch reconciliation
/// step (CLI-driven calls are short-lived; if a branch was renamed
/// out-of-band the next GUI poll will fix it).
fn build_workspace_info(
    db_path: &std::path::Path,
    workspace_id: &str,
) -> Result<WorkspaceInfo, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let workspace = db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| format!("workspace not found: {workspace_id}"))?;
    let repo = db
        .get_repository(&workspace.repository_id)
        .map_err(|e| e.to_string())?
        .ok_or("repository not found")?;
    Ok(WorkspaceInfo {
        id: workspace.id.clone(),
        name: workspace.name.clone(),
        branch: workspace.branch_name.clone(),
        worktree_path: workspace
            .worktree_path
            .clone()
            .unwrap_or_else(|| repo.path.clone()),
        repo_path: repo.path,
        repo_id: Some(workspace.repository_id.clone()),
        code_trust: Some(claudette::code_trust::for_workspace(&db, &workspace.id)),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use claudette::model::{Repository, Workspace, WorkspaceStatus};
    use serde_json::json;
    use std::collections::HashMap;

    pub(crate) fn make_repo(id: &str) -> Repository {
        Repository {
            id: id.into(),
            path: format!("/tmp/{id}"),
            name: id.into(),
            path_slug: id.into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        }
    }

    pub(crate) fn make_workspace(id: &str, repo_id: &str) -> Workspace {
        Workspace {
            id: id.into(),
            repository_id: repo_id.into(),
            name: id.into(),
            branch_name: format!("claudette/{id}"),
            worktree_path: Some(format!("/tmp/{id}")),
            status: WorkspaceStatus::Active,
            agent_status: AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        }
    }

    fn make_chat_msg(
        id: &str,
        workspace_id: &str,
        chat_session_id: &str,
        role: ChatRole,
        content: &str,
    ) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            workspace_id: workspace_id.into(),
            chat_session_id: chat_session_id.into(),
            role,
            content: content.into(),
            cost_usd: None,
            duration_ms: None,
            created_at: String::new(),
            thinking: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            scheduled_task_id: None,
            author: None,
        }
    }

    fn make_attachment(id: &str, message_id: &str, media_type: &str, data: &[u8]) -> Attachment {
        Attachment {
            id: id.into(),
            message_id: message_id.into(),
            filename: format!("{id}.dat"),
            media_type: media_type.into(),
            data: data.to_vec(),
            width: None,
            height: None,
            size_bytes: data.len() as i64,
            created_at: String::new(),
            origin: AttachmentOrigin::User,
            tool_use_id: None,
        }
    }

    pub(crate) fn fresh_agent_state(
        session_id: &str,
        active_pid: Option<u32>,
    ) -> crate::state::AgentSessionState {
        crate::state::AgentSessionState {
            workspace_id: "w1".into(),
            session_id: session_id.into(),
            turn_count: 1,
            active_pid,
            custom_instructions: None,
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
            pending_permissions: HashMap::new(),
            running_background_tasks: Default::default(),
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
    }

    #[test]
    fn capabilities_methods_include_chat_orchestration_surface() {
        for method in [
            "get_chat_session",
            "get_chat_snapshot",
            "load_completed_turns",
            "load_attachments_for_session",
            "load_attachment_data",
            "create_chat_session",
            "rename_chat_session",
            "archive_chat_session",
            "stop_agent",
            "reset_agent_session",
            "clear_attention",
            "submit_agent_answer",
            "submit_agent_approval",
            "submit_plan_approval",
            "steer_queued_chat_message",
            "allow_workspace_code",
            "workspace_code_head",
        ] {
            assert!(METHODS.contains(&method), "{method} missing from METHODS");
        }
    }

    #[test]
    fn capabilities_advertise_the_factory_group_sorted() {
        let methods = capability_methods();
        for m in crate::commands::factory::ipc::METHODS {
            assert!(methods.iter().any(|x| x == m), "{m} not advertised");
        }
        assert!(methods.iter().any(|x| x == "list_workspaces"));
        assert!(
            methods.windows(2).all(|w| w[0] < w[1]),
            "sorted, no duplicates"
        );
    }

    #[test]
    fn child_run_methods_are_advertised() {
        for method in [
            "child_run.start",
            "child_run.update",
            "child_run.finish",
            "child_run.poll",
        ] {
            assert!(METHODS.contains(&method), "{method} missing from METHODS");
        }
    }

    #[test]
    fn build_chat_snapshot_returns_paginated_messages_and_safe_attachments() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1")).unwrap();
        db.insert_workspace(&make_workspace("w1", "r1")).unwrap();
        let session_id = db.default_session_id_for_workspace("w1").unwrap().unwrap();

        db.insert_chat_message(&make_chat_msg(
            "m1",
            "w1",
            &session_id,
            ChatRole::User,
            "first",
        ))
        .unwrap();
        db.insert_chat_message(&make_chat_msg(
            "m2",
            "w1",
            &session_id,
            ChatRole::Assistant,
            "second",
        ))
        .unwrap();
        db.insert_chat_message(&make_chat_msg(
            "m3",
            "w1",
            &session_id,
            ChatRole::User,
            "third",
        ))
        .unwrap();
        db.insert_attachment(&make_attachment("a-text", "m3", "text/plain", b"hello"))
            .unwrap();
        db.insert_attachment(&make_attachment("a-image", "m3", "image/png", b"\x89PNG"))
            .unwrap();

        let session = db.get_chat_session(&session_id).unwrap().unwrap();
        let messages = db.list_chat_messages_page(&session_id, 2, None).unwrap();
        let snapshot = build_chat_snapshot(&db, session, messages, true, Vec::new()).unwrap();

        assert_eq!(snapshot.total_count, 3);
        assert!(snapshot.has_more);
        assert_eq!(
            snapshot
                .messages
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            vec!["m2", "m3"]
        );
        let text = snapshot
            .attachments
            .iter()
            .find(|a| a.id == "a-text")
            .unwrap();
        assert_eq!(text.text_content.as_deref(), Some("hello"));
        let image = snapshot
            .attachments
            .iter()
            .find(|a| a.id == "a-image")
            .unwrap();
        assert!(image.text_content.is_none());

        // Unknown settings leave `turn_settings` out (the shape older phones read).
        let mut snapshot = snapshot;
        assert!(
            serde_json::to_value(&snapshot)
                .unwrap()
                .get("turn_settings")
                .is_none()
        );
        snapshot.turn_settings = Some(claudette::chat_turn_settings::ChatTurnSettings {
            plan_mode: Some(true),
            model: Some(Some("haiku".into())),
            backend_id: Some("anthropic".into()),
        });
        assert_eq!(
            serde_json::to_value(&snapshot).unwrap()["turn_settings"],
            json!({"plan_mode": true, "model": "haiku", "backend_id": "anthropic"})
        );
    }

    #[test]
    fn peeked_message_page_has_exact_has_more() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1")).unwrap();
        db.insert_workspace(&make_workspace("w1", "r1")).unwrap();
        let session_id = db.default_session_id_for_workspace("w1").unwrap().unwrap();

        for id in ["m1", "m2", "m3"] {
            db.insert_chat_message(&make_chat_msg(id, "w1", &session_id, ChatRole::User, id))
                .unwrap();
        }

        let mut newest = db.list_chat_messages_page(&session_id, 3, None).unwrap();
        assert!(trim_peeked_message_page(&mut newest, 2));
        assert_eq!(
            newest.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["m2", "m3"]
        );

        let mut older = db
            .list_chat_messages_page(&session_id, 3, Some("m3"))
            .unwrap();
        assert!(!trim_peeked_message_page(&mut older, 2));
        assert_eq!(
            older.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["m1", "m2"]
        );
    }

    #[test]
    fn safe_attachments_keep_message_order_and_cap_inline_text() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1")).unwrap();
        db.insert_workspace(&make_workspace("w1", "r1")).unwrap();
        let session_id = db.default_session_id_for_workspace("w1").unwrap().unwrap();

        for id in ["m1", "m2"] {
            db.insert_chat_message(&make_chat_msg(id, "w1", &session_id, ChatRole::User, id))
                .unwrap();
        }
        db.insert_attachment(&make_attachment("a1", "m1", "text/plain", b"first"))
            .unwrap();
        db.insert_attachment(&make_attachment("a2", "m2", "text/plain", b"second"))
            .unwrap();
        db.insert_attachment(&make_attachment(
            "a-big",
            "m2",
            "text/plain",
            &vec![b'x'; MAX_TEXT_ATTACHMENT_INLINE_BYTES + 1],
        ))
        .unwrap();

        let ids = vec!["m2".to_string(), "m1".to_string()];
        let attachments = load_safe_attachments_for_message_ids(&db, &ids, None).unwrap();
        assert_eq!(
            attachments
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a-big", "a2", "a1"]
        );
        assert!(attachments[0].text_content.is_none());
        assert_eq!(attachments[1].text_content.as_deref(), Some("second"));
    }

    #[test]
    fn hydrate_session_overlays_live_agent_status_and_attention() {
        let mut session = ChatSession {
            id: "s1".into(),
            workspace_id: "w1".into(),
            session_id: None,
            name: "New chat".into(),
            name_edited: false,
            turn_count: 0,
            sort_order: 0,
            status: claudette::model::SessionStatus::Active,
            created_at: String::new(),
            archived_at: None,
            cli_invocation: None,
            agent_status: AgentStatus::Idle,
            needs_attention: false,
            attention_kind: None,
        };
        let mut agent = fresh_agent_state("claude-s1", Some(123));
        agent.needs_attention = true;
        agent.attention_kind = Some(crate::state::AttentionKind::Ask);
        let agents = HashMap::from([(session.id.clone(), agent)]);

        session = hydrate_session(session, &agents);
        assert_eq!(session.agent_status, AgentStatus::Running);
        assert!(session.needs_attention);
        assert_eq!(
            session.attention_kind,
            Some(claudette::model::AttentionKind::Ask)
        );
    }

    #[test]
    fn pending_controls_serialize_input_and_kind() {
        let mut agent = fresh_agent_state("claude-s1", None);
        agent.pending_permissions.insert(
            "toolu_ask".into(),
            crate::state::PendingPermission {
                child_owned: false,
                request_id: "req-1".into(),
                tool_name: "AskUserQuestion".into(),
                original_input: json!({"questions": [{"question": "Proceed?"}]}),
            },
        );
        agent.pending_permissions.insert(
            "toolu_plan".into(),
            crate::state::PendingPermission {
                child_owned: false,
                request_id: "req-2".into(),
                tool_name: "ExitPlanMode".into(),
                original_input: json!({"plan": "Do it"}),
            },
        );

        let controls = pending_controls_for_session(Some(&agent));
        assert_eq!(controls.len(), 2);
        assert_eq!(controls[0].tool_use_id, "toolu_ask");
        assert_eq!(controls[0].kind, PendingAgentControlKind::AskUserQuestion);
        assert_eq!(controls[0].input["questions"][0]["question"], "Proceed?");
        assert_eq!(controls[1].kind, PendingAgentControlKind::ExitPlanMode);
    }

    /// A paired client must show a reviewer's post as an approval.
    #[test]
    fn pending_controls_classify_a_review_post_as_an_approval() {
        let mut agent = fresh_agent_state("s-post", None);
        agent.pending_permissions.insert(
            "toolu_post".into(),
            crate::state::PendingPermission {
                child_owned: false,
                request_id: "req-1".into(),
                tool_name: "Bash".into(),
                original_input: json!({"command": "gh pr review 7 --approve"}),
            },
        );
        let controls = pending_controls_for_session(Some(&agent));
        assert_eq!(controls[0].kind, PendingAgentControlKind::Approval);
        assert!(METHODS.contains(&"create_review_workspace"));
    }

    #[test]
    fn pending_controls_classify_codex_and_acp_approvals() {
        let mut agent = fresh_agent_state("s-approvals", None);
        agent.pending_permissions.insert(
            "a_codex".into(),
            crate::state::PendingPermission {
                child_owned: false,
                request_id: "req-c".into(),
                tool_name: "CodexCommandApproval".into(),
                original_input: json!({ "command": "cargo test" }),
            },
        );
        agent.pending_permissions.insert(
            "b_acp".into(),
            crate::state::PendingPermission {
                child_owned: false,
                request_id: "req-a".into(),
                tool_name: "AntigravityPermission".into(),
                original_input: json!({ "acpMethod": "session/request_permission", "title": "Edit file" }),
            },
        );

        let controls = pending_controls_for_session(Some(&agent));
        assert_eq!(controls.len(), 2);
        assert_eq!(controls[0].kind, PendingAgentControlKind::Approval);
        assert_eq!(controls[1].kind, PendingAgentControlKind::Approval);
    }

    /// A repository with the workspaces `lead-ws` and `w1`.
    fn add_workspaces(db: &Database) {
        use claudette::model::{Repository, Workspace, WorkspaceStatus};

        db.insert_repository(&Repository {
            id: "r1".into(),
            path: "/tmp/r1".into(),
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
        for ws in ["lead-ws", "w1"] {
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
    }

    /// An agent's rename, as the command line sends it and as the agent-team
    /// bridge does, is recorded before it runs. The user's own is not.
    #[test]
    fn a_rename_from_an_agents_shell_is_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let db = Database::open(&path).unwrap();
        add_workspaces(&db);
        let chat = db.create_chat_session("w1").unwrap().id;
        let rename = |method: &str, envelope: Option<&str>, params: serde_json::Value| {
            let line = json!({ "token": "t", "id": 1, "method": method,
                               "caller_session_id": envelope, "params": params });
            check_and_record(&path, &serde_json::from_value(line).unwrap()).unwrap();
            db.chat_attributions(&chat).unwrap().len()
        };
        let params = json!({ "session_id": chat, "name": "Merge all" });
        assert_eq!(rename("rename_chat_session", None, params.clone()), 0);
        assert_eq!(rename("rename_chat_session", Some(" "), params.clone()), 0);
        assert_eq!(rename("stop_agent", Some("agent"), params.clone()), 0);
        assert_eq!(rename("rename_chat_session", Some("agent"), params), 1);
        let bridge = crate::claude_teammate_bridge::rename_for_test(&chat);
        assert_eq!(rename("rename_chat_session", None, bridge), 2);
    }

    /// The rules are `bot_tools`'; this is who they are asked for.
    #[test]
    fn a_bots_session_is_refused_the_same_on_the_command_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let db = Database::open(&path).unwrap();
        add_workspaces(&db);
        let bot = db.create_chat_session("w1").unwrap().id;
        let chat = db.create_chat_session("w1").unwrap().id;
        crate::commands::workflow::make_bot_session_for_test(&db, "w1", &bot);
        let check = |method: &str, envelope: serde_json::Value, params: serde_json::Value| {
            let mut line = json!({ "token": "t", "id": 1, "method": method, "params": params });
            let line_map = line.as_object_mut().unwrap();
            line_map.extend(envelope.as_object().unwrap().clone());
            // As it comes over the socket.
            check_caller(&path, &serde_json::from_value(line).unwrap())
        };
        let from = |session: &str| json!({ "caller_session_id": session });

        let refused = METHODS
            .iter()
            .chain(factory_ipc::METHODS)
            .chain(crate::commands::factory::start::ipc_methods())
            .filter(|m| {
                m.starts_with("routine.")
                    || m.starts_with("factory_")
                    || ["schedule_wakeup", "doc.publish", "doc.meta"].contains(*m)
            });
        for method in refused {
            assert!(check(method, from(&bot), json!({})).is_err(), "{method}");
            // Factory calls of an older CLI name the caller here.
            assert!(check(method, json!({}), from(&bot)).is_err(), "{method}");
            for envelope in [json!({}), from(&chat), from(" "), from("unknown")] {
                assert_eq!(check(method, envelope, json!({})), Ok(()), "{method}");
            }
        }
        for method in [
            "doc.search",
            "doc.decisions",
            "send_chat_message",
            "stop_agent",
        ] {
            assert_eq!(check(method, from(&bot), json!({})), Ok(()), "{method}");
        }
    }

    /// Nothing reaches `dispatch` from the socket unchecked.
    #[test]
    fn the_socket_checks_for_a_bot_before_it_dispatches() {
        let src = include_str!("ipc.rs");
        let body = &src[src.find("async fn handle_connection(").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        let check = body.find("match refuse_caller(&app, &req)").unwrap();
        assert!(check < body.find("dispatch(&app, ").unwrap());
        assert_eq!(body.matches("dispatch(&app, ").count(), 1);
    }

    #[test]
    fn check_interaction_caller_blocks_all_factory_sessions() {
        use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
        use claudette::factory::recipe::default_recipe;
        use claudette::factory::runs::{PlanRun, mark_running, plan_run};
        use claudette::factory::state::{NewFactory, NewTask, create_task};
        use claudette::model::RoleKind;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let db = Database::open(&path).unwrap();
        add_workspaces(&db);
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
        let w = plan_run(
            &db,
            PlanRun {
                factory_id: f.id.clone(),
                task_id: Some(t.id.clone()),
                role_kind: RoleKind::Implement,
                role_id: "implement-routine".into(),
                agent: Default::default(),
                permission: Some("full".into()),
                deadline_at: None,
                choice_reason: None,
                parent_run_id: None,
                case_insensitive_paths: false,
            },
        )
        .unwrap();
        mark_running(&db, &w.id, "w1", "worker-s").unwrap();

        // Owner terminal (no caller_session_id): allowed.
        assert!(check_interaction_caller(&db, &json!({ "session_id": "worker-s" })).is_ok());
        // Ordinary non-factory chat session: allowed.
        assert!(
            check_interaction_caller(
                &db,
                &json!({ "session_id": "worker-s", "caller_session_id": "plain-s" })
            )
            .is_ok()
        );
        // A bot's session: refused, for its own prompts as for another's.
        let bot = db.create_chat_session("w1").unwrap().id;
        crate::commands::workflow::make_bot_session_for_test(&db, "w1", &bot);
        for target in ["worker-s", bot.as_str()] {
            for hint in ["caller_session_id", "CLAUDETTE_SESSION_ID"] {
                let asked = json!({ "session_id": target, hint: bot });
                let err = check_interaction_caller(&db, &asked).unwrap_err();
                assert!(err.contains("a bot's session"), "{err}");
            }
        }
        // Factory lead session: refused (must use audited MCP `run_respond`).
        let lead_err = check_interaction_caller(
            &db,
            &json!({ "session_id": "worker-s", "caller_session_id": "lead-s" }),
        )
        .unwrap_err();
        assert!(lead_err.contains("run_respond"), "{lead_err}");
        let lead_env_err = check_interaction_caller(
            &db,
            &json!({ "session_id": "worker-s", "CLAUDETTE_SESSION_ID": "lead-s" }),
        )
        .unwrap_err();
        assert!(lead_env_err.contains("run_respond"), "{lead_env_err}");
        // Factory subagent session (via caller_session_id or CLAUDETTE_SESSION_ID): refused!
        assert!(
            check_interaction_caller(
                &db,
                &json!({ "session_id": "worker-s", "caller_session_id": "worker-s" })
            )
            .is_err()
        );
        assert!(
            check_interaction_caller(
                &db,
                &json!({ "session_id": "worker-s", "CLAUDETTE_SESSION_ID": "worker-s" })
            )
            .is_err()
        );

        // `claudette rpc` names the caller only beside the parameters.
        let check = |method: &str, envelope: &str, params: serde_json::Value| {
            let line = json!({ "token": "t", "id": 1, "method": method, "params": params,
                               "caller_session_id": envelope });
            check_caller(&path, &serde_json::from_value(line).unwrap())
        };
        for method in [
            "clear_attention",
            "submit_agent_answer",
            "submit_agent_approval",
            "submit_plan_approval",
        ] {
            for (caller, why) in [
                (bot.as_str(), "a bot's session"),
                ("worker-s", "factory subagents"),
                ("lead-s", "run_respond"),
            ] {
                // Naming another caller in the parameters does not help.
                for params in [json!({}), json!({ "caller_session_id": "plain-s" })] {
                    let err = check(method, caller, params).unwrap_err();
                    assert!(err.contains(why), "{method} from {caller}: {err}");
                }
            }
            for caller in ["plain-s", ""] {
                assert_eq!(check(method, caller, json!({})), Ok(()), "{method}");
            }
            let unnamed = json!({ "token": "t", "id": 1, "method": method, "params": {} });
            let unnamed = serde_json::from_value(unnamed).unwrap();
            assert_eq!(check_caller(&path, &unnamed), Ok(()), "{method}");
        }
    }

    /// Every IPC method that answers a prompt or clears attention refuses a
    /// factory caller before it reads anything else. The helper above holds
    /// the policy; this pins that each handler still calls it first, so a
    /// handler rewritten on a merge cannot drop the guard unnoticed.
    #[test]
    fn interaction_handlers_check_the_factory_caller_first() {
        let src = include_str!("ipc.rs");
        for (method, handler) in [
            ("clear_attention", "handle_clear_attention"),
            ("submit_agent_answer", "handle_submit_agent_answer"),
            ("submit_plan_approval", "handle_submit_plan_approval"),
            ("submit_agent_approval", "handle_submit_agent_approval"),
        ] {
            let arm = format!("\"{method}\" => {handler}(app, params).await,");
            assert!(src.contains(&arm), "dispatch arm missing: {arm}");
            let start = src
                .find(&format!("async fn {handler}("))
                .unwrap_or_else(|| panic!("{handler} not found"));
            let body = &src[start..];
            let body = &body[body.find("{\n").unwrap() + 2..];
            let first = body.lines().next().unwrap().trim();
            assert_eq!(
                first, "ensure_not_factory_session_caller(app, params)?;",
                "{handler} must check the factory caller first"
            );
        }
    }

    /// Regression: the IPC handler historically dropped every agent-
    /// setting flag except model / plan_mode / permission_level. CLI
    /// users couldn't toggle thinking, fast mode, effort, chrome, or
    /// 1M-context from the command line even though the GUI exposes
    /// all of them. Asserts every field in `AgentSettings` round-trips.
    #[test]
    fn parse_send_chat_params_threads_every_setting_through() {
        let parsed = parse_send_chat_params(&json!({
            "session_id": "sess-1",
            "content": "hello",
            "model": "sonnet",
            "fast_mode": true,
            "thinking_enabled": true,
            "plan_mode": true,
            "effort": "high",
            "chrome_enabled": true,
            "disable_1m_context": true,
            "permission_level": "acceptEdits",
            "mentioned_files": ["/tmp/a.rs"],
            "attachments": [{
                "filename": "note.txt",
                "media_type": "text/plain",
                "data_base64": "aGVsbG8=",
                "text_content": "hello"
            }],
        }))
        .expect("must parse");
        assert_eq!(parsed.session_id, "sess-1");
        assert_eq!(parsed.content, "hello");
        assert_eq!(parsed.model.as_deref(), Some("sonnet"));
        assert_eq!(parsed.fast_mode, Some(true));
        assert_eq!(parsed.thinking_enabled, Some(true));
        assert_eq!(parsed.plan_mode, Some(true));
        assert_eq!(parsed.effort.as_deref(), Some("high"));
        assert_eq!(parsed.chrome_enabled, Some(true));
        assert_eq!(parsed.disable_1m_context, Some(true));
        assert_eq!(parsed.permission_level.as_deref(), Some("acceptEdits"));
        assert_eq!(
            parsed.mentioned_files.as_ref().unwrap(),
            &vec!["/tmp/a.rs".to_string()]
        );
        assert_eq!(parsed.attachments.as_ref().map(Vec::len), Some(1));
    }

    #[test]
    fn parse_send_chat_params_omits_default_to_none() {
        let parsed = parse_send_chat_params(&json!({
            "session_id": "sess-1",
            "content": "hi",
        }))
        .expect("must parse");
        assert_eq!(parsed.model, None);
        assert_eq!(parsed.fast_mode, None);
        assert_eq!(parsed.thinking_enabled, None);
        assert_eq!(parsed.plan_mode, None);
        assert_eq!(parsed.effort, None);
        assert_eq!(parsed.chrome_enabled, None);
        assert_eq!(parsed.disable_1m_context, None);
        assert_eq!(parsed.permission_level, None);
    }

    /// Backwards compat: WS-server clients send `chat_session_id` for
    /// historical reasons. The parser must accept either spelling so
    /// the same client code talks to both surfaces.
    #[test]
    fn parse_send_chat_params_accepts_chat_session_id_alias() {
        let parsed = parse_send_chat_params(&json!({
            "chat_session_id": "sess-2",
            "content": "hi",
        }))
        .expect("must parse");
        assert_eq!(parsed.session_id, "sess-2");
    }

    #[test]
    fn parse_send_chat_params_rejects_missing_required_fields() {
        assert!(parse_send_chat_params(&json!({"content": "x"})).is_err());
        assert!(parse_send_chat_params(&json!({"session_id": "x"})).is_err());
    }

    #[test]
    fn parse_send_chat_params_rejects_malformed_collections() {
        assert!(
            parse_send_chat_params(&json!({
                "session_id": "sess-1",
                "content": "hi",
                "mentioned_files": [1],
            }))
            .is_err()
        );
        assert!(
            parse_send_chat_params(&json!({
                "session_id": "sess-1",
                "content": "hi",
                "attachments": [{"filename": "note.txt"}],
            }))
            .is_err()
        );
    }

    /// Wrong types should drop to None for booleans and strings, not
    /// crash. (`as_bool` / `as_str` already handle this; the test
    /// pins the contract.)
    #[test]
    fn parse_send_chat_params_ignores_wrong_types() {
        let parsed = parse_send_chat_params(&json!({
            "session_id": "sess-1",
            "content": "hi",
            "plan_mode": "yes",   // wrong: string instead of bool
            "model": true,         // wrong: bool instead of string
        }))
        .expect("must parse");
        assert_eq!(parsed.plan_mode, None);
        assert_eq!(parsed.model, None);
    }
}

#[cfg(test)]
mod framing_tests;
