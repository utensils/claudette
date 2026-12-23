//! "Share this machine": the in-process WSS host.
//!
//! The transport, pairing and TLS come from `claudette-server`; requests are
//! served by this app, so
//! paired clients drive the same agent sessions the window shows instead of
//! a second runtime. Method names and snake_case params match the standalone
//! server. The methods below are answered here; everything else goes
//! through the CLI IPC router as a paired-remote caller
//! (`os::ipc::respond_remote`), which refuses `doc.*`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};
use tokio::sync::broadcast;

use claudette::db::Database;
use claudette::rpc::RpcError;
use claudette_server::RpcHost;

use crate::backend::Worker;
use crate::os::ipc::{Ctx, LiveSnapshot, UiSink};
use crate::terminal::pty_session::PtySession;

/// The UI bridge the IPC fallthrough needs, registered by the OS layer at
/// startup (whether or not the CLI socket itself is enabled).
static UI_BRIDGE: OnceLock<(Arc<Mutex<LiveSnapshot>>, UiSink)> = OnceLock::new();

pub fn set_ui_bridge(snapshot: Arc<Mutex<LiveSnapshot>>, ui: UiSink) {
    let _ = UI_BRIDGE.set((snapshot, ui));
}

/// Methods the host answers itself (the rest fall through to the IPC router).
pub const HOST_METHODS: &[&str] = &[
    "load_initial_data",
    "load_chat_history",
    "load_diff_files",
    "load_file_diff",
    "load_commit_file_diff",
    "read_plan_file",
    "prepare_cross_harness_migration",
    "restore_workspace",
    "list_chat_child_processes",
    "list_child_runs",
    "request_child_run_stop",
    "spawn_pty",
    "write_pty",
    "resize_pty",
    "close_pty",
];

pub struct EguiRpcHost {
    worker: Worker,
    /// A UI bridge of its own (tests); `None` uses [`UI_BRIDGE`].
    bridge: Option<(Arc<Mutex<LiveSnapshot>>, UiSink)>,
    events: broadcast::Sender<Value>,
    ptys: Arc<Mutex<HashMap<u64, PtySession>>>,
    next_pty: AtomicU64,
}

impl EguiRpcHost {
    /// Create the host and open the outbound bus ([`super::bus`]).
    pub fn attach(worker: Worker) -> Arc<Self> {
        Self::attach_with(worker, None)
    }

    pub fn attach_with(
        worker: Worker,
        bridge: Option<(Arc<Mutex<LiveSnapshot>>, UiSink)>,
    ) -> Arc<Self> {
        super::forward::set_db_path(Some(worker.db_path.clone()));
        Arc::new(Self {
            worker,
            bridge,
            events: super::bus::open(),
            ptys: Arc::default(),
            next_pty: AtomicU64::new(1),
        })
    }

    /// Stop forwarding and close every remote shell.
    pub fn detach(&self) {
        super::bus::close();
        super::forward::set_db_path(None);
        if let Ok(mut ptys) = self.ptys.lock() {
            ptys.clear();
        }
    }

    /// Authenticated connections right now: each one holds one subscription.
    pub fn connected_clients(&self) -> usize {
        self.events.receiver_count()
    }

    fn ctx(&self) -> Result<Ctx, String> {
        let (snapshot, ui) = self
            .bridge
            .clone()
            .or_else(|| UI_BRIDGE.get().cloned())
            .ok_or("the desktop window is not ready yet")?;
        Ok(Ctx {
            token: String::new(),
            worker: self.worker.clone(),
            snapshot,
            ui,
        })
    }

    async fn db<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Database) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        crate::backend::with_db(&self.worker, f).await
    }
}

pub(crate) fn str_param(params: &Value, key: &str) -> Result<String, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| format!("missing {key}"))
}

fn chat_session_param(params: &Value) -> Result<String, String> {
    str_param(params, "chat_session_id").or_else(|_| str_param(params, "session_id"))
}

fn u64_param(params: &Value, key: &str) -> Result<u64, String> {
    params
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing {key}"))
}

pub(crate) fn u16_param_or(params: &Value, key: &str, default: u16) -> u16 {
    params
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u16::try_from(n).ok())
        .unwrap_or(default)
}

fn to_value<T: serde::Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

/// The standalone server's `create_workspace` takes `repository_id`; the
/// IPC handlers take `repo_id`.
pub(crate) fn alias_create_workspace(method: &str, params: &mut Value) {
    if matches!(method, "create_workspace" | "create_review_workspace")
        && params.get("repo_id").is_none()
        && let Some(repo_id) = params.get("repository_id").cloned()
        && let Some(obj) = params.as_object_mut()
    {
        obj.insert("repo_id".into(), repo_id);
    }
}

#[async_trait::async_trait]
impl RpcHost for EguiRpcHost {
    async fn dispatch(&self, method: &str, params: Value) -> Result<Value, String> {
        self.dispatch_rpc(method, params)
            .await
            .map_err(|e| e.message)
    }

    /// Factory methods keep their `{code, message}` error (the IPC router
    /// tries them first).
    async fn dispatch_rpc(&self, method: &str, mut params: Value) -> Result<Value, RpcError> {
        let plain = |message: String| RpcError {
            code: -1,
            message,
            data: None,
        };
        if HOST_METHODS.contains(&method) {
            return self.serve(method, &params).await.map_err(plain);
        }
        alias_create_workspace(method, &mut params);
        let ctx = self.ctx().map_err(plain)?;
        crate::os::ipc::respond_remote(&ctx, method, &params).await
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events.subscribe()
    }
}

impl EguiRpcHost {
    async fn serve(&self, method: &str, params: &Value) -> Result<Value, String> {
        match method {
            "load_initial_data" => super::host_data::load_initial_data(&self.worker).await,
            "load_chat_history" => {
                let id = chat_session_param(params)?;
                self.db(move |db| {
                    let messages = db
                        .list_chat_messages_for_session(&id)
                        .map_err(|e| e.to_string())?;
                    to_value(messages)
                })
                .await
            }
            "load_diff_files" => {
                super::host_data::load_diff_files(&self.worker, str_param(params, "workspace_id")?)
                    .await
            }
            "load_file_diff" => {
                let worktree = str_param(params, "worktree_path")?;
                let merge_base = str_param(params, "merge_base")?;
                let file = str_param(params, "file_path")?;
                let layer = params.get("diff_layer").and_then(Value::as_str);
                let raw =
                    claudette::diff::file_diff_for_layer(&worktree, &merge_base, &file, layer)
                        .await
                        .map_err(|e| format!("{e:?}"))?;
                to_value(claudette::diff::parse_unified_diff(&raw, &file))
            }
            "load_commit_file_diff" => {
                let worktree = str_param(params, "worktree_path")?;
                let commit = str_param(params, "commit_hash")?;
                let file = str_param(params, "file_path")?;
                let raw = claudette::diff::commit_file_diff(&worktree, &commit, &file)
                    .await
                    .map_err(|e| format!("{e:?}"))?;
                to_value(claudette::diff::parse_unified_diff(&raw, &file))
            }
            // Nothing to queue: the next turn here sees the harness change
            // and carries the history over itself (`turn::migration`).
            "prepare_cross_harness_migration" => {
                let id = chat_session_param(params)?;
                self.db(move |db| {
                    db.get_chat_session(&id)
                        .map_err(|e| e.to_string())?
                        .ok_or("Chat session not found")?;
                    Ok(Value::Null)
                })
                .await
            }
            "read_plan_file" => super::host_data::read_plan_file(str_param(params, "path")?).await,
            "restore_workspace" => {
                let id = str_param(params, "workspace_id")?;
                let out = crate::backend::data::restore_workspace_result(&self.worker, id).await?;
                self.worker
                    .emitter
                    .emit(crate::backend::Event::WorkspaceRestored(Box::new(
                        out.workspace,
                    )));
                Ok(json!({ "worktree_path": out.worktree_path }))
            }
            "list_chat_child_processes" => Ok(crate::backend::subagents::paired_snapshot(
                &self.worker,
                &chat_session_param(params)?,
            )),
            "list_child_runs" => {
                let id = chat_session_param(params)?;
                let (path, exclusive) = (
                    self.worker.db_path.clone(),
                    crate::os::background::enabled(),
                );
                self.db(move |db| {
                    // Lost runs are reconciled (and broadcast) first.
                    if exclusive {
                        let lost =
                            crate::backend::startup::reconcile_child_runs(db, &path, Some(&id))
                                .map_err(|e| e.to_string())?;
                        for row in lost {
                            super::bus::publish(
                                super::bus::CHILD_RUN_UPDATED_EVENT,
                                serde_json::to_value(&row).unwrap_or(Value::Null),
                            );
                        }
                    }
                    claudette::child_run::remote::list(db, &id).map_err(|e| e.to_string())
                })
                .await
            }
            "request_child_run_stop" => {
                let session = chat_session_param(params)?;
                let id = str_param(params, "id")?;
                crate::backend::subagents::request_stop(&self.worker, session, id).await?;
                Ok(Value::Null)
            }
            "spawn_pty" => self.spawn_pty(params).await,
            "write_pty" => {
                let data: Vec<u8> = params
                    .get("data")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| format!("invalid data: {e}"))?
                    .unwrap_or_default();
                let id = u64_param(params, "pty_id")?;
                let mut ptys = self.ptys.lock().map_err(|e| e.to_string())?;
                ptys.get_mut(&id).ok_or("PTY not found")?.write(&data);
                Ok(Value::Null)
            }
            "resize_pty" => {
                let id = u64_param(params, "pty_id")?;
                let ptys = self.ptys.lock().map_err(|e| e.to_string())?;
                ptys.get(&id).ok_or("PTY not found")?.resize(
                    u16_param_or(params, "cols", 80),
                    u16_param_or(params, "rows", 24),
                    0,
                    0,
                );
                Ok(Value::Null)
            }
            "close_pty" => {
                let id = u64_param(params, "pty_id")?;
                // Dropping the session kills its process tree.
                let closed = self.ptys.lock().map_err(|e| e.to_string())?.remove(&id);
                drop(closed);
                Ok(Value::Null)
            }
            _ => Err(format!("Unknown method: {method}")),
        }
    }

    /// Open a shell in a workspace. Params: `workspace_id`, optional `cwd`
    /// (defaults to the worktree), `rows`, `cols`. Returns `{"pty_id"}`;
    /// output arrives as `pty-output` events, the end as `pty-exit`.
    async fn spawn_pty(&self, params: &Value) -> Result<Value, String> {
        let workspace_id = str_param(params, "workspace_id")?;
        let cwd = params
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from);
        let mut spec = super::host_data::pty_spec(&self.worker, workspace_id, cwd).await?;
        spec.cols = u16_param_or(params, "cols", 80);
        spec.rows = u16_param_or(params, "rows", 24);
        let session = PtySession::spawn(spec, egui::Context::default())?;
        let id = self.next_pty.fetch_add(1, Ordering::Relaxed);
        let first = {
            let mut ptys = self.ptys.lock().map_err(|e| e.to_string())?;
            let first = ptys.is_empty();
            ptys.insert(id, session);
            first
        };
        if first {
            crate::backend::spawn_detached(pump(Arc::downgrade(&self.ptys)));
        }
        Ok(json!({ "pty_id": id }))
    }
}

/// Forward remote shells' output until none is left (or the host is gone).
async fn pump(ptys: std::sync::Weak<Mutex<HashMap<u64, PtySession>>>) {
    // 4 KiB chunk cap per WebSocket event; draining up to 16
    // chunks per 16 ms tick keeps throughput responsive (~4 MB/s) without
    // letting a single burst pin gigabytes in the broadcast channel.
    const BUDGET: usize = 4 * 1024;
    const MAX_CHUNKS_PER_TICK: usize = 16;
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(16)).await;
        let Some(ptys) = ptys.upgrade() else { return };
        let mut out = Vec::new();
        let mut exited = Vec::new();
        {
            let Ok(mut map) = ptys.lock() else { return };
            if map.is_empty() {
                return;
            }
            for (&id, session) in map.iter_mut() {
                for _ in 0..MAX_CHUNKS_PER_TICK {
                    let (data, more) = session.drain(BUDGET);
                    if !data.is_empty() {
                        out.push((id, data));
                    }
                    if !more {
                        break;
                    }
                }
                if session.has_exited() {
                    exited.push(id);
                }
            }
            for id in &exited {
                map.remove(id);
            }
        }
        for (id, data) in out {
            super::bus::publish("pty-output", json!({ "pty_id": id, "data": data }));
        }
        for id in exited {
            super::bus::publish("pty-exit", json!({ "pty_id": id }));
        }
    }
}

/// The running share, if any.
pub struct LocalServer {
    /// The Bonjour advertisement (macOS; elsewhere the server advertises).
    #[cfg(target_os = "macos")]
    _advert: Option<super::mdns::bonjour::Advert>,
    pub connection_string: String,
    pub cert_fingerprint: String,
    pub server_name: String,
    pub port: u16,
    pub handle: claudette_server::ServerHandle,
    pub host: Arc<EguiRpcHost>,
}

static SERVER: tokio::sync::Mutex<Option<LocalServer>> = tokio::sync::Mutex::const_new(None);
/// Serializes `start`, `stop`, and `reset_pairing` so a concurrent Start
/// cannot race a Reset and resurrect old credentials.
static LIFECYCLE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What the Share modal shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostStatus {
    pub running: bool,
    pub connection_string: Option<String>,
    pub cert_fingerprint: Option<String>,
    pub server_name: Option<String>,
    pub port: Option<u16>,
    pub connected_clients: usize,
    /// Devices holding a session token (`server.toml` `[[sessions]]`).
    pub paired_devices: Vec<PairedDevice>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PairedDevice {
    pub name: String,
    pub last_seen: String,
}

fn paired_devices() -> Vec<PairedDevice> {
    let path = claudette_server::default_config_path();
    if !path.exists() {
        return Vec::new();
    }
    claudette_server::auth::ServerConfig::load_or_create(&path)
        .map(|c| {
            c.sessions
                .into_iter()
                .map(|s| PairedDevice {
                    name: s.name,
                    last_seen: s.last_seen,
                })
                .collect()
        })
        .unwrap_or_default()
}

pub async fn status() -> HostStatus {
    let server = SERVER.lock().await;
    let mut status = match server.as_ref() {
        Some(srv) => HostStatus {
            running: true,
            connection_string: Some(srv.connection_string.clone()),
            cert_fingerprint: Some(srv.cert_fingerprint.clone()),
            server_name: Some(srv.server_name.clone()),
            port: Some(srv.port),
            connected_clients: srv.host.connected_clients(),
            paired_devices: Vec::new(),
        },
        None => HostStatus::default(),
    };
    drop(server);
    status.paired_devices = crate::backend::blocking(paired_devices)
        .await
        .unwrap_or_default();
    status
}

/// `start_local_server`: idempotent; the lock is held for the whole start
/// so two clicks can't race.
pub async fn start(worker: &Worker) -> Result<HostStatus, String> {
    let _lifecycle = LIFECYCLE.lock().await;
    start_locked(worker).await
}

async fn start_locked(worker: &Worker) -> Result<HostStatus, String> {
    {
        let mut server = SERVER.lock().await;
        if server.is_none() {
            let host = EguiRpcHost::attach(worker.clone());
            let tls_dir = claudette_server::config_dir();
            let made = crate::backend::blocking(move || super::cert::ensure(&tls_dir)).await;
            if let Err(e) = made.map_err(|e| e.to_string()).and_then(|r| r) {
                host.detach();
                return Err(format!("Failed to create the TLS certificate: {e}"));
            }
            let mut options = claudette_server::ServerOptions {
                // macOS advertises through Bonjour below instead.
                no_mdns: cfg!(target_os = "macos"),
                ..Default::default()
            };
            if let Some(port) = super::mdns::loopback() {
                options.no_mdns = true;
                options.bind = "127.0.0.1".into();
                options.port = port;
            }
            let handle = match claudette_server::start(options, host.clone()).await {
                Ok(handle) => handle,
                Err(e) => {
                    host.detach();
                    return Err(crate::i18n::tf(
                        "sidebar",
                        "start_server_failed",
                        &[("error", &e)],
                    ));
                }
            };
            *server = Some(LocalServer {
                #[cfg(target_os = "macos")]
                _advert: advertise(&handle),
                connection_string: handle.connection_string.clone(),
                cert_fingerprint: handle.cert_fingerprint.clone(),
                server_name: handle.server_name.clone(),
                port: handle.port,
                handle,
                host,
            });
        }
    }
    Ok(status().await)
}

/// Advertise a started share over Bonjour, as the server's own `mdns-sd`
/// advertiser would (instance, TXT and port).
#[cfg(target_os = "macos")]
fn advertise(handle: &claudette_server::ServerHandle) -> Option<super::mdns::bonjour::Advert> {
    if super::mdns::off() {
        return None;
    }
    let hostname = gethostname::gethostname().to_string_lossy().to_string();
    let fp = &handle.cert_fingerprint[..handle.cert_fingerprint.len().min(16)];
    let txt = super::mdns::txt_entries(&handle.server_name, fp);
    super::mdns::bonjour::advertise(
        &super::mdns::instance_name(&handle.server_name, &hostname),
        handle.port,
        &txt,
    )
    .map_err(
        |e| tracing::warn!(target: "claudette::remote", error = %e, "Bonjour advertisement failed"),
    )
    .ok()
}

/// `stop_local_server`: waits for the port to free so sharing can restart.
pub async fn stop() {
    let _lifecycle = LIFECYCLE.lock().await;
    stop_locked().await;
}

async fn stop_locked() {
    let previous = SERVER.lock().await.take();
    if let Some(mut srv) = previous {
        srv.handle.stop_and_wait().await;
        srv.host.detach();
    }
}

/// `reset_local_server_pairing`: a new pairing token, every paired device
/// revoked; a running share restarts with the new token.
pub async fn reset_pairing(worker: &Worker) -> Result<HostStatus, String> {
    let _lifecycle = LIFECYCLE.lock().await;
    let was_running = SERVER.lock().await.is_some();
    stop_locked().await;
    crate::backend::blocking(|| {
        let path = claudette_server::default_config_path();
        let mut config = claudette_server::auth::ServerConfig::load_or_create(&path)
            .map_err(|e| e.to_string())?;
        config.regenerate_token();
        config.save(&path).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    if was_running {
        start_locked(worker).await
    } else {
        Ok(status().await)
    }
}
