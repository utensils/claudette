//! The local IPC server the `claudette` CLI drives (the client is
//! `src-cli/src/{discovery,ipc}.rs`).
//!
//! Same wire protocol: an `interprocess` local socket (a 0600 Unix socket
//! under `${TMPDIR}/cclt-<uid>/`, or a per-user named pipe on Windows),
//! one JSON request per line, `{"token", "id", "method", "params"}`, a
//! bearer token compared on every request, and `claudette::rpc` responses.
//! The CLI finds the socket through the discovery file `app.json`.
//!
//! Isolation: a shell started with `--data-dir` / `CLAUDETTE_DATA_DIR`, or
//! one that finds a live GUI already advertised in the shared discovery
//! file, never touches that file. It writes its own `egui-ipc.json` inside
//! its data directory instead, so a test instance can never steal the
//! user's running app from the CLI. `--no-ipc` turns the server off.
//!
//! Reads go straight to SQLite on the worker runtime. Methods that change
//! what the window shows (select a workspace, send a message, open
//! Settings) are handed to the UI thread ([`UiRequest`]) and answered from
//! there; workspace create / archive run the same core paths as the
//! sidebar (`backend::data`, `backend::lifecycle`) with emitting
//! [`OpsHooks`](claudette::ops::OpsHooks).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use claudette::db::Database;
use claudette::model::{AgentStatus, AttentionKind, ChatSession};
use claudette::rpc::{Capabilities, RpcRequest, RpcResponse};
use interprocess::local_socket::tokio::{Stream, prelude::*};
#[cfg(unix)]
use interprocess::local_socket::{GenericFilePath, ToFsName};
#[cfg(windows)]
use interprocess::local_socket::{GenericNamespaced, ToNsName};
use interprocess::local_socket::{ListenerOptions, Name};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;

use super::{
    ipc_agents, ipc_child_runs, ipc_docs, ipc_factory, ipc_interact, ipc_plugins, ipc_routines,
    ipc_snapshot,
};
use crate::backend::Worker;
use crate::backend::factory::live::agent_calls;
use crate::backend::{code_trust, setup};

pub const PROTOCOL_NAME: &str = "claudette-ipc";
pub const PROTOCOL_VERSION: u32 = 1;
const APP_INFO_FILENAME: &str = "app.json";
const STATE_SUBDIR: &str = "Claudette";
/// The per-data-dir discovery file of an isolated instance.
pub const ISOLATED_INFO_FILENAME: &str = "egui-ipc.json";
const MAX_REQUEST_BYTES: u64 = 1024 * 1024;

/// Ceiling for a line that starts with the right token:
/// `doc.publish` carries up to 5 MB of
/// HTML, about 30 MB once JSON escapes it. Anything else stays at
/// [`MAX_REQUEST_BYTES`].
pub(crate) const MAX_AUTHENTICATED_REQUEST_BYTES: u64 = 32 * 1024 * 1024;
/// How long a UI-thread method waits for the window before giving up.
const UI_TIMEOUT: Duration = Duration::from_secs(10);

/// The methods `ipc.rs` serves itself (sorted, with every group's, in
/// `capabilities`). `list_sessions` and `send_message` are aliases of the
/// desktop names; the rest of the desktop's list lives with its group
/// (`ipc_agents`, `ipc_snapshot`, `ipc_interact`, `ipc_routines`, `ipc_docs`,
/// `ipc_child_runs`, `ipc_plugins`, `ipc_factory`).
pub const METHODS: &[&str] = &[
    "capabilities",
    "version",
    "ping",
    "status",
    "list_repositories",
    "list_workspaces",
    "list_chat_sessions",
    "list_sessions",
    "get_chat_session",
    "create_chat_session",
    "create_workspace",
    "create_review_workspace",
    "archive_workspace",
    "allow_workspace_code",
    "workspace_code_head",
    "select_workspace",
    "send_chat_message",
    "send_message",
    "stop_agent",
    "open_settings",
];

/// `app.json` (`AppInfo` in `app_info.rs` / `discovery.rs`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppInfo {
    pub pid: u32,
    pub socket: String,
    pub token: String,
    pub app_version: String,
    pub started_at: String,
}

/// `${data_local_dir}/Claudette/app.json`, the file the CLI reads.
pub fn shared_info_path() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(STATE_SUBDIR)
        .join(APP_INFO_FILENAME)
}

/// Where this instance advertises itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discovery {
    /// The CLI's shared discovery file.
    Shared(PathBuf),
    /// Inside this instance's data directory only.
    Isolated(PathBuf),
}

impl Discovery {
    pub fn path(&self) -> &Path {
        match self {
            Discovery::Shared(p) | Discovery::Isolated(p) => p,
        }
    }
}

/// Pick the discovery file. `isolated`: a `--data-dir` / env override is
/// in effect. `live_owner`: the pid in the shared file, when that process
/// is still alive and is not this one.
pub fn choose_discovery(
    isolated: bool,
    data_dir: &Path,
    shared: &Path,
    live_owner: Option<u32>,
) -> Discovery {
    if isolated || live_owner.is_some() {
        Discovery::Isolated(data_dir.join(ISOLATED_INFO_FILENAME))
    } else {
        Discovery::Shared(shared.to_path_buf())
    }
}

/// Where this instance advertises, or `Err(pid)` when the chosen file is
/// already held by another live instance. That happens when two instances share
/// one data dir. The second one then serves no CLI rather than stealing
/// the first one's discovery file.
pub fn resolve_discovery(isolated: bool, data_dir: &Path, shared: &Path) -> Result<Discovery, u32> {
    let shared_owner = live_owner(shared);
    let discovery = choose_discovery(isolated, data_dir, shared, shared_owner);
    match &discovery {
        Discovery::Isolated(p) => match live_owner(p) {
            Some(pid) => Err(pid),
            None => Ok(discovery),
        },
        Discovery::Shared(_) => Ok(discovery),
    }
}

/// The live pid advertised in a discovery file, if any (and not us).
pub fn live_owner(path: &Path) -> Option<u32> {
    let bytes = std::fs::read(path).ok()?;
    let info: AppInfo = serde_json::from_slice(&bytes).ok()?;
    (info.pid != std::process::id() && pid_alive(info.pid)).then_some(info.pid)
}

#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    let Ok(p) = i32::try_from(pid) else {
        return false;
    };
    // SAFETY: kill(p, 0) with strictly positive `p` only checks existence.
    p > 0 && unsafe { libc::kill(p, 0) == 0 }
}

#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: OpenProcess with a non-zero PID either returns a valid handle or
    // NULL on failure; we always close a valid handle.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut code: u32 = 0;
    // SAFETY: `handle` is valid and `code` is a writable u32.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
    // SAFETY: `handle` is valid and owned by us.
    unsafe {
        CloseHandle(handle);
    }
    ok != 0 && code as i32 == STILL_ACTIVE
}

#[cfg(not(any(unix, windows)))]
fn pid_alive(_pid: u32) -> bool {
    false
}

/// A 256-bit bearer token from the OS CSPRNG (two v4 UUIDs, hex).
fn generate_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// `make_socket_address`: a short path under `${TMPDIR}/cclt-<uid>/` so it
/// fits macOS's 104-byte `sun_path`; a namespaced pipe on Windows.
fn socket_address() -> Result<(String, Option<PathBuf>), String> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // SAFETY: getuid never fails.
        let uid = unsafe { libc::getuid() };
        let base = if cfg!(target_os = "linux") {
            std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(std::env::temp_dir)
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!("cclt-{uid}"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        let meta =
            std::fs::symlink_metadata(&dir).map_err(|e| format!("stat {}: {e}", dir.display()))?;
        if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != uid {
            return Err(format!(
                "refusing to use untrusted socket directory {}",
                dir.display()
            ));
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("chmod {}: {e}", dir.display()))?;
        let path = dir.join(format!("{}.sock", &id[..8]));
        let _ = std::fs::remove_file(&path);
        let s = path
            .to_str()
            .ok_or("socket path is not valid UTF-8")?
            .to_string();
        Ok((s, Some(path)))
    }
    #[cfg(windows)]
    {
        Ok((format!("claudette-cli-{id}"), None))
    }
}

pub(super) fn name_for(addr: &str) -> Result<Name<'static>, String> {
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
}

/// Write `info` atomically with 0600 permissions created from the start.
fn write_info(path: &Path, info: &AppInfo) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "json.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let bytes = serde_json::to_vec_pretty(info)?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    if let Err(e) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    drop(file);
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

// ------------------------------------------------------------ UI bridge

/// Live session state the UI publishes for `list_chat_sessions` /
/// `status` (`hydrate_session` in the desktop app).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveSnapshot {
    pub hydrated: bool,
    pub selected_workspace: Option<String>,
    /// Sessions with a turn in flight.
    pub running: Vec<String>,
    /// Sessions waiting on the user: `(session, is_plan_only)`.
    pub attention: Vec<(String, bool)>,
}

/// A method the UI thread answers.
#[derive(Debug, Clone, PartialEq)]
pub enum UiCall {
    SelectWorkspace {
        workspace_id: String,
    },
    SendMessage {
        workspace_id: String,
        /// An agent shell's call (`caller_session_id`), never the owner's.
        from_agent: bool,
        send: Box<super::ipc_send::SendParams>,
        /// Specific `Runtime::send_acks` entry registered by the IPC caller.
        send_ack_id: Option<u64>,
    },
    StopAgent {
        chat_session_id: String,
        /// An agent shell's call (`caller_session_id`), never the owner's.
        from_agent: bool,
    },
    OpenSettings {
        section: Option<String>,
    },
}

pub struct UiRequest {
    pub call: UiCall,
    pub reply: oneshot::Sender<Result<Value, String>>,
}

/// How requests reach the UI thread (the app's OS channel).
pub type UiSink = Arc<dyn Fn(UiRequest) + Send + Sync>;

/// Everything a connection handler needs.
#[derive(Clone)]
pub struct Ctx {
    pub token: String,
    pub worker: Worker,
    pub snapshot: Arc<Mutex<LiveSnapshot>>,
    pub ui: UiSink,
}

// ------------------------------------------------------------ server

/// The running server; drop to stop it, remove the socket and retract the
/// discovery file (only if it still names this process).
pub struct IpcServer {
    pub socket: String,
    pub discovery: Discovery,
    cancel: Option<oneshot::Sender<()>>,
    socket_file: Option<PathBuf>,
}

impl IpcServer {
    pub fn start(
        rt: &tokio::runtime::Handle,
        ctx_parts: (Worker, Arc<Mutex<LiveSnapshot>>, UiSink),
        discovery: Discovery,
    ) -> Result<Self, String> {
        let token = generate_token();
        let (socket, socket_file) = socket_address()?;
        let name = name_for(&socket)?;
        let listener = {
            let _guard = rt.enter();
            ListenerOptions::new()
                .name(name)
                .create_tokio()
                .map_err(|e| format!("bind socket {socket}: {e}"))?
        };
        #[cfg(unix)]
        if let Some(p) = &socket_file {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
        }
        let info = AppInfo {
            pid: std::process::id(),
            socket: socket.clone(),
            token: token.clone(),
            app_version: crate::app::VERSION.to_string(),
            started_at: chrono::Utc::now().to_rfc3339(),
        };
        write_info(discovery.path(), &info)
            .map_err(|e| format!("write {}: {e}", discovery.path().display()))?;
        let (worker, snapshot, ui) = ctx_parts;
        let ctx = Ctx {
            token,
            worker,
            snapshot,
            ui,
        };
        let (cancel, mut cancel_rx) = oneshot::channel::<()>();
        rt.spawn(async move {
            loop {
                let conn = tokio::select! {
                    _ = &mut cancel_rx => return,
                    r = listener.accept() => match r {
                        Ok(c) => c,
                        Err(_) => return,
                    },
                };
                let ctx = ctx.clone();
                crate::backend::spawn_detached(async move {
                    let _ = handle_connection(conn, ctx).await;
                });
            }
        });
        tracing::info!(
            target: "claudette::egui",
            socket = %socket,
            discovery = %discovery.path().display(),
            "CLI IPC server listening"
        );
        Ok(Self {
            socket,
            discovery,
            cancel: Some(cancel),
            socket_file,
        })
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        if let Some(c) = self.cancel.take() {
            let _ = c.send(());
        }
        if let Some(p) = self.socket_file.take() {
            let _ = std::fs::remove_file(p);
        }
        let path = self.discovery.path();
        let ours = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<AppInfo>(&b).ok())
            .is_some_and(|i| i.pid == std::process::id());
        if ours {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[derive(Debug, Deserialize)]
struct TokenedRequest {
    token: String,
    #[serde(flatten)]
    request: RpcRequest,
}

/// What [`read_request_line`] found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RequestLine {
    Closed,
    Line,
    /// Over the ceiling that applies to this line.
    TooLong(u64),
}

/// Read one request line. The CLI writes the token as the first field, so
/// only a line that starts with `{"token":"<expected>"` (compared in
/// constant time) may grow past [`MAX_REQUEST_BYTES`], up to
/// [`MAX_AUTHENTICATED_REQUEST_BYTES`].
pub(crate) async fn read_request_line<R>(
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
        let head = line.get(..prefix.len()).unwrap_or_default();
        if !ct_eq_bytes(head, prefix.as_bytes()) {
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

async fn handle_connection(conn: Stream, ctx: Ctx) -> std::io::Result<()> {
    let mut reader = BufReader::new(&conn);
    let mut writer = &conn;
    let mut line = Vec::new();
    loop {
        let read = read_request_line(&mut reader, &mut line, &ctx.token).await?;
        let (response, too_long) = match read {
            RequestLine::Closed => return Ok(()),
            RequestLine::TooLong(cap) => (
                RpcResponse::err(Value::Null, format!("request exceeds {cap}-byte limit")),
                true,
            ),
            RequestLine::Line => (respond(&ctx, &line).await, false),
        };
        let mut bytes = serde_json::to_vec(&response).unwrap_or_else(|_| b"{}".to_vec());
        bytes.push(b'\n');
        writer.write_all(&bytes).await?;
        writer.flush().await?;
        if too_long {
            return Ok(());
        }
    }
}

/// Constant-time token comparison.
fn ct_eq(a: &str, b: &str) -> bool {
    ct_eq_bytes(a.as_bytes(), b.as_bytes())
}

fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Authenticate and dispatch one request line.
pub async fn respond(ctx: &Ctx, line: &[u8]) -> RpcResponse {
    match serde_json::from_slice::<TokenedRequest>(line.trim_ascii()) {
        Err(e) => RpcResponse::err(Value::Null, format!("bad request: {e}")),
        Ok(req) if !ct_eq(&req.token, &ctx.token) => {
            RpcResponse::err(req.request.id, "unauthorized")
        }
        Ok(req) => {
            let id = req.request.id.clone();
            if let Some(resp) =
                ipc_factory::respond(ctx, id.clone(), &req.request.method, &req.request.params)
                    .await
            {
                return resp;
            }
            match dispatch(ctx, &req.request.method, &req.request.params).await {
                Ok(v) => RpcResponse::ok(id, v),
                Err(e) => RpcResponse::err(id, e),
            }
        }
    }
}

/// A paired remote device's call (`dispatch_remote`): factory
/// methods keep their `{code, message}` error, `doc.*` is refused and
/// hidden from `capabilities` (documents are local-CLI only).
pub async fn respond_remote(
    ctx: &Ctx,
    method: &str,
    p: &Value,
) -> Result<Value, claudette::rpc::RpcError> {
    let plain = |message: String| claudette::rpc::RpcError {
        code: -1,
        message,
        data: None,
    };
    if is_document_method(method) {
        return Err(plain(format!(
            "{method} is only available to the local CLI; documents cannot be used from a \
             paired remote device"
        )));
    }
    // A paired device must not drive this machine's window.
    if is_local_ui_method(method) {
        return Err(plain(format!(
            "{method} is only available to the local CLI; it drives this machine's window"
        )));
    }
    if let Some(resp) = ipc_factory::respond(ctx, Value::Null, method, p).await {
        return match (resp.result, resp.error) {
            (_, Some(e)) => Err(e),
            (r, None) => Ok(r.unwrap_or(Value::Null)),
        };
    }
    // Someone clicked there. Every other caller is asked about in the app.
    if method == "allow_workspace_code" {
        let allowed = async {
            let id = need_string(p, "workspace_id")?;
            let head_sha = need_string(p, "head_sha")?;
            code_trust::allow(&ctx.worker, &id, &head_sha).await
        };
        let changed = allowed.await.map_err(plain)?;
        return Ok(json!({ "changed": changed }));
    }
    let mut value = dispatch(ctx, method, p).await.map_err(plain)?;
    if method == "capabilities"
        && let Some(methods) = value.get_mut("methods").and_then(Value::as_array_mut)
    {
        methods.retain(|m| {
            !m.as_str()
                .is_some_and(|m| is_document_method(m) || is_local_ui_method(m))
        });
    }
    Ok(value)
}

/// `doc.*`, which paired remote devices cannot call.
pub fn is_document_method(method: &str) -> bool {
    method.starts_with("doc.")
}

/// Methods that only move this machine's window (select a workspace, open
/// Settings): local CLI only, never a paired device.
pub const LOCAL_UI_METHODS: &[&str] = &["select_workspace", "open_settings"];

pub fn is_local_ui_method(method: &str) -> bool {
    LOCAL_UI_METHODS.contains(&method)
}

/// How a method is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Answered from constants.
    Static,
    /// SQLite on the worker runtime.
    Db,
    /// Core ops with emitting hooks (create / archive).
    Ops,
    /// The UI thread.
    Ui,
    /// Agent, session, directory and cleanup methods (`ipc_agents`,
    /// `ipc_snapshot`, `ipc_interact`).
    Agents,
    /// `schedule_wakeup` and `routine.*` (`ipc_routines`).
    Routines,
    /// `doc.*` (`ipc_docs`).
    Docs,
    /// `child_run.*` (`ipc_child_runs`).
    ChildRuns,
    /// `plugin.*` and `scm.detect_provider` (`ipc_plugins`).
    Plugins,
    /// `factory.*` (`ipc_factory`).
    Factory,
    Unknown,
}

/// Every method this shell serves, group by group.
pub fn all_methods() -> impl Iterator<Item = &'static str> {
    METHODS
        .iter()
        .chain(ipc_agents::METHODS)
        .chain(ipc_snapshot::METHODS)
        .chain(ipc_interact::METHODS)
        .chain(ipc_routines::METHODS)
        .chain(ipc_docs::METHODS)
        .chain(ipc_child_runs::METHODS)
        .chain(ipc_plugins::METHODS)
        .chain(ipc_factory::METHODS)
        .copied()
}

pub fn route(method: &str) -> Route {
    match method {
        "capabilities" | "version" | "ping" => Route::Static,
        "status"
        | "list_repositories"
        | "list_workspaces"
        | "list_chat_sessions"
        | "list_sessions"
        | "get_chat_session"
        | "create_chat_session" => Route::Db,
        "create_workspace"
        | "create_review_workspace"
        | "archive_workspace"
        | "allow_workspace_code"
        | "workspace_code_head" => Route::Ops,
        "select_workspace" | "send_chat_message" | "send_message" | "stop_agent"
        | "open_settings" => Route::Ui,
        m if ipc_agents::METHODS.contains(&m)
            || ipc_snapshot::METHODS.contains(&m)
            || ipc_interact::METHODS.contains(&m) =>
        {
            Route::Agents
        }
        m if ipc_routines::METHODS.contains(&m) => Route::Routines,
        m if ipc_docs::METHODS.contains(&m) => Route::Docs,
        m if ipc_child_runs::METHODS.contains(&m) => Route::ChildRuns,
        m if ipc_plugins::METHODS.contains(&m) => Route::Plugins,
        m if ipc_factory::METHODS.contains(&m) => Route::Factory,
        _ => Route::Unknown,
    }
}

fn str_param<'a>(p: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| p.get(*k).and_then(Value::as_str))
}

pub(super) fn need_string(p: &Value, key: &str) -> Result<String, String> {
    p.get(key)
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| format!("missing {key}"))
}

/// `param_chat_session_id`: `chat_session_id`, else `session_id`.
pub(super) fn session_id_param(p: &Value) -> Result<String, String> {
    str_param(p, &["chat_session_id", "session_id"])
        .map(String::from)
        .ok_or_else(|| "missing session_id".to_string())
}

fn need<'a>(p: &'a Value, keys: &[&str]) -> Result<&'a str, String> {
    str_param(p, keys).ok_or_else(|| format!("missing {}", keys[0]))
}

/// `hydrate_session`: live status from the UI snapshot.
pub fn hydrate(mut s: ChatSession, snap: &LiveSnapshot) -> ChatSession {
    if snap.running.contains(&s.id) {
        s.agent_status = AgentStatus::Running;
    } else if matches!(s.agent_status, AgentStatus::Running) {
        // A row left "Running" by a process this shell no longer owns.
        s.agent_status = AgentStatus::Idle;
    }
    if let Some((_, plan_only)) = snap.attention.iter().find(|(id, _)| *id == s.id) {
        s.needs_attention = true;
        s.attention_kind = Some(if *plan_only {
            AttentionKind::Plan
        } else {
            AttentionKind::Ask
        });
    }
    s
}

pub(super) async fn db<T, F>(ctx: &Ctx, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Database) -> Result<T, String> + Send + 'static,
{
    crate::backend::with_db(&ctx.worker, f).await
}

pub(super) fn to_value<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

async fn ui(ctx: &Ctx, call: UiCall) -> Result<Value, String> {
    let (tx, rx) = oneshot::channel();
    (ctx.ui)(UiRequest { call, reply: tx });
    match tokio::time::timeout(UI_TIMEOUT, rx).await {
        Ok(Ok(r)) => r,
        Ok(Err(_)) => Err("the Claudette window closed before answering".into()),
        Err(_) => Err("the Claudette window did not respond in time".into()),
    }
}

pub fn capabilities() -> Capabilities {
    let mut methods: Vec<String> = all_methods().map(str::to_string).collect();
    methods.sort();
    Capabilities {
        protocol: PROTOCOL_NAME.to_string(),
        version: PROTOCOL_VERSION,
        app_version: crate::app::VERSION.to_string(),
        methods,
    }
}

async fn dispatch(ctx: &Ctx, method: &str, p: &Value) -> Result<Value, String> {
    if route(method) == Route::Unknown {
        return Err(format!("Unknown method: {method}"));
    }
    let delegated = match route(method) {
        Route::Agents => match ipc_agents::dispatch(ctx, method, p).await {
            Some(r) => Some(r),
            None => match ipc_snapshot::dispatch(ctx, method, p).await {
                Some(r) => Some(r),
                None => ipc_interact::dispatch(ctx, method, p).await,
            },
        },
        Route::Routines => ipc_routines::dispatch(ctx, method, p).await,
        Route::Docs => ipc_docs::dispatch(ctx, method, p).await,
        Route::ChildRuns => ipc_child_runs::dispatch(ctx, method, p).await,
        Route::Plugins => ipc_plugins::dispatch(ctx, method, p).await,
        Route::Factory => ipc_factory::dispatch(ctx, method, p).await,
        _ => None,
    };
    if let Some(result) = delegated {
        return result;
    }
    if !matches!(
        route(method),
        Route::Static | Route::Db | Route::Ops | Route::Ui
    ) {
        return Err(format!("Unknown method: {method}"));
    }
    let snap = || ctx.snapshot.lock().map(|s| s.clone()).unwrap_or_default();
    match method {
        "capabilities" => to_value(capabilities()),
        "version" => Ok(json!({ "version": crate::app::VERSION })),
        "ping" => Ok(json!({ "pong": true, "pid": std::process::id(), "app": "claudette-egui" })),
        "status" => {
            let s = snap();
            Ok(json!({
                "app": "claudette-egui",
                "version": crate::app::VERSION,
                "pid": std::process::id(),
                "hydrated": s.hydrated,
                "selected_workspace": s.selected_workspace,
                "running": s.running.len(),
                "needs_attention": s.attention.len(),
            }))
        }
        "list_repositories" => {
            db(ctx, |db| {
                db.list_repositories()
                    .map_err(|e| e.to_string())
                    .and_then(to_value)
            })
            .await
        }
        "list_workspaces" => {
            db(ctx, |db| {
                db.list_workspaces()
                    .map_err(|e| e.to_string())
                    .and_then(to_value)
            })
            .await
        }
        "list_chat_sessions" | "list_sessions" => {
            let ws = need(p, &["workspace_id"])?.to_string();
            let archived = p
                .get("include_archived")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let s = snap();
            db(ctx, move |db| {
                let list = db
                    .list_chat_sessions_for_workspace(&ws, archived)
                    .map_err(|e| e.to_string())?;
                to_value(list.into_iter().map(|c| hydrate(c, &s)).collect::<Vec<_>>())
            })
            .await
        }
        "get_chat_session" => {
            let id = need(p, &["chat_session_id", "session_id"])?.to_string();
            let s = snap();
            db(ctx, move |db| {
                let c = db
                    .get_chat_session(&id)
                    .map_err(|e| e.to_string())?
                    .ok_or("Session not found")?;
                to_value(hydrate(c, &s))
            })
            .await
        }
        "create_chat_session" => {
            let ws = need(p, &["workspace_id"])?.to_string();
            let session = db(ctx, move |db| {
                db.create_chat_session(&ws).map_err(|e| e.to_string())
            })
            .await?;
            // Added to the tab strip without leaving the tab in use.
            ctx.worker
                .emitter
                .emit(crate::backend::Event::Scheduler(Box::new(
                    crate::backend::scheduler::SchedUpdate::SessionAdded(Box::new(session.clone())),
                )));
            to_value(session)
        }
        "create_workspace" => {
            let repo = need(p, &["repo_id"])?.to_string();
            let name = need(p, &["name"])?.to_string();
            let flag = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
            let input_values: Option<std::collections::HashMap<String, String>> =
                match p.get("input_values") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(
                        serde_json::from_value(v.clone())
                            .map_err(|e| format!("invalid input_values: {e}"))?,
                    ),
                };
            crate::backend::data::create_workspace_for_ipc(
                &ctx.worker,
                repo,
                name,
                flag("skip_setup"),
                flag("preserve_name"),
                input_values,
            )
            .await
        }
        "create_review_workspace" => crate::backend::review::create_for_ipc(&ctx.worker, p).await,
        // Anything can connect to the local socket, an agent in the untrusted
        // workspace included, so the user is asked.
        "allow_workspace_code" => {
            let id = need_string(p, "workspace_id")?;
            let changed = code_trust::ask(&ctx.worker, &id).await?;
            Ok(json!({ "changed": changed }))
        }
        "workspace_code_head" => {
            let id = need_string(p, "workspace_id")?;
            let head = code_trust::head(&ctx.worker, &id).await?;
            Ok(json!({ "head_sha": head }))
        }
        "archive_workspace" => {
            let ws = need(p, &["workspace_id"])?.to_string();
            let delete_branch = p.get("delete_branch").and_then(Value::as_bool);
            let skip_archive_script = p
                .get("skip_archive_script")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            setup::stop_waiting(&ctx.worker, &ws).await;
            crate::backend::lifecycle::archive_for_ipc(
                &ctx.worker,
                ws,
                delete_branch,
                skip_archive_script,
            )
            .await
        }
        "select_workspace" => {
            let workspace_id = need(p, &["workspace_id", "id"])?.to_string();
            ui(ctx, UiCall::SelectWorkspace { workspace_id }).await
        }
        "send_chat_message" | "send_message" => {
            let send = super::ipc_send::parse(p)?;
            let id = send.chat_session_id.clone();
            let session_for_ack = id.clone();
            let workspace_id = db(ctx, move |db| {
                db.get_chat_session(&id)
                    .map_err(|e| e.to_string())?
                    .map(|c| c.workspace_id)
                    .ok_or_else(|| "Session not found".to_string())
            })
            .await?;
            setup::stop_waiting(&ctx.worker, &workspace_id).await;
            let from_agent = agent_calls::from_an_agent(p);
            let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
            let accept_id = ctx
                .worker
                .runtime
                .register_send_ack(&session_for_ack, ack_tx);
            let mut res = match ui(
                ctx,
                UiCall::SendMessage {
                    workspace_id,
                    from_agent,
                    send: Box::new(send),
                    send_ack_id: Some(accept_id),
                },
            )
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    ctx.worker
                        .runtime
                        .cancel_send_ack(&session_for_ack, accept_id);
                    return Err(e);
                }
            };
            let dispatched = res
                .as_object_mut()
                .and_then(|o| o.remove("dispatched"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let queued = res.get("queued").and_then(Value::as_bool).unwrap_or(false);
            if dispatched && !queued {
                match tokio::time::timeout(std::time::Duration::from_secs(60), ack_rx).await {
                    Ok(Ok(Ok(()))) => Ok(res),
                    Ok(Ok(Err(e))) => Err(e),
                    Ok(Err(_)) => Err("The agent turn ended before it started".to_string()),
                    Err(_) => {
                        ctx.worker
                            .runtime
                            .cancel_send_ack(&session_for_ack, accept_id);
                        Err("Timed out waiting for agent turn acceptance".to_string())
                    }
                }
            } else {
                ctx.worker
                    .runtime
                    .cancel_send_ack(&session_for_ack, accept_id);
                Ok(res)
            }
        }
        "stop_agent" => {
            let chat_session_id = need(p, &["session_id", "chat_session_id"])?.to_string();
            let from_agent = agent_calls::from_an_agent(p);
            ui(
                ctx,
                UiCall::StopAgent {
                    chat_session_id,
                    from_agent,
                },
            )
            .await
        }
        "open_settings" => {
            let section = str_param(p, &["section"]).map(str::to_string);
            ui(ctx, UiCall::OpenSettings { section }).await
        }
        other => Err(format!("Unknown method: {other}")),
    }
}

#[cfg(test)]
#[path = "ipc_tests.rs"]
mod tests;
