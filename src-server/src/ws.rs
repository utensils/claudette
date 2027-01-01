use std::collections::{HashMap, VecDeque};
use std::io::Write as IoWrite;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use claudette::agent::PersistentSession;
use claudette::claude_help::ClaudeFlagDef;
use claudette::env_provider::EnvCache;
use claudette::env_provider::types::EnvMap;
use claudette::model::capabilities;
use claudette::plugin_runtime::PluginRegistry;
use claudette::remote_access::{self, CallerContext};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::sync::{RwLock, broadcast};
use tokio_rustls::server::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use crate::handler;
use crate::host::RpcHost;
use crate::pairing::Pairing;

/// Server-side application state — mirrors src-tauri's AppState but without Tauri dependencies.
pub struct ServerState {
    pub db_path: PathBuf,
    pub worktree_base_dir: RwLock<PathBuf>,
    pub agents: RwLock<HashMap<String, AgentSessionState>>,
    pub ptys: RwLock<HashMap<u64, PtyHandle>>,
    pub next_pty_id: AtomicU64,
    /// Plugin registry for env-provider (and SCM) dispatch. `None` when
    /// the host opted out of plugin discovery — the handler falls back to
    /// a no-op resolution path so existing tests (and bare deployments
    /// without bundled plugins) keep working.
    pub plugins: Option<RwLock<PluginRegistry>>,
    /// mtime-keyed env cache shared across all env-provider resolutions.
    /// Wrapped in an `Arc` to match the Tauri-side `AppState` shape and
    /// keep ownership cheap when the handler hands a reference into
    /// `resolve_with_registry`.
    pub env_cache: Arc<EnvCache>,
    /// Cached `claude --help` parse, populated lazily on the first
    /// `send_chat_message` call and reused on subsequent turns. Mirrors
    /// the Tauri `AppState::claude_flag_defs` cache; the server doesn't
    /// run an explicit boot-time discovery task because there's no UI
    /// surface here that needs the flags eagerly. `None` means "not yet
    /// attempted"; `Some(Ok(_))` / `Some(Err(_))` cache the result so
    /// repeated turns don't re-spawn `claude --help`.
    pub claude_flag_defs: RwLock<Option<Result<Vec<ClaudeFlagDef>, String>>>,
    /// Server-pushed events (`{"event", "payload"}` envelopes). Every
    /// authenticated connection subscribes, so activity started from one
    /// client (desktop, phone) is visible on all of them.
    pub events: broadcast::Sender<serde_json::Value>,
    /// Each chat's plan mode and model as its last turn here ran with them,
    /// reported on `get_chat_snapshot`. In memory.
    pub turn_settings: claudette::chat_turn_settings::TurnSettingsBook,
    /// Messages taken from a queue whose send has not settled yet.
    pub(crate) sending: crate::queued::Sending,
    /// Who is in which workspace (#1127), published on [`Self::events`].
    pub presence: Arc<claudette::presence::PresenceHub>,
}

/// Capacity of [`ServerState::events`]. Agent streams are bursty; a
/// connection that falls further behind than this skips events (logged)
/// rather than stalling every other client.
const EVENT_CHANNEL_CAPACITY: usize = 4096;

pub struct AgentSessionState {
    /// The workspace this session belongs to.
    pub workspace_id: String,
    /// Claude CLI `--resume` UUID for this agent session. This is the CLI
    /// session ID; the `chat_sessions.id` that keys `ServerState.agents`
    /// is referred to as `chat_session_id` to keep the two distinct.
    pub session_id: String,
    pub turn_count: u32,
    pub active_pid: Option<u32>,
    pub custom_instructions: Option<String>,
    /// Env baked into the agent's spawn at the start of this session.
    /// Subsequent turns compare freshly-resolved env against this
    /// snapshot; on drift, the session is evicted so the next turn
    /// respawns with the new env. Mirrors `AppState::session_resolved_env`
    /// on the Tauri side.
    pub session_resolved_env: EnvMap,
    /// Long-lived Claude CLI subprocess. Established lazily on the first
    /// `send_chat_message` call and reused for every subsequent turn so the
    /// CLI's stdin stays open for `control_response` writes (which is what
    /// makes `AskUserQuestion` / `ExitPlanMode` answerable over WSS — a
    /// one-shot `claude --print` has `stdin = null` and can't be answered).
    /// `None` means "no live session yet" or "session torn down".
    pub persistent_session: Option<Arc<PersistentSession>>,
    /// Outstanding `can_use_tool` requests observed in the agent stream,
    /// keyed by `tool_use_id`. Filled when the CLI emits a `ControlRequest`,
    /// drained by `submit_agent_answer` / `submit_plan_approval` /
    /// `submit_agent_approval`. Mirrors the desktop's
    /// `AgentSessionState::pending_permissions`.
    pub pending_permissions: HashMap<String, PendingPermission>,
    /// Queue of additional user messages submitted while a turn is in flight.
    /// `steer_queued_chat_message` appends here; the head is dispatched as
    /// the next turn when the current one ends (`Result` / `ProcessExited`).
    pub pending_message_queue: VecDeque<QueuedMessage>,
    /// Who sends the queue now (`crate::queued`): set while messages wait after
    /// a turn.
    pub queue_ticket: Option<u64>,
    /// Spawn-time agent flags of `persistent_session` (see
    /// `handler::spawn_signature`); a change restarts the CLI.
    pub spawn_signature: String,
    /// Spawn-time allowed-tools list used by `build_permission_response` for
    /// non-interactive `can_use_tool` requests (including idle subagents).
    pub session_allowed_tools: Vec<String>,
    /// Spawn-time plan-mode flag for `build_permission_response`.
    pub session_plan_mode: bool,
    /// Set once `ExitPlanMode` is observed so subsequent tool calls in the
    /// same subprocess aren't denied as still in plan mode.
    pub session_exited_plan: bool,
}

/// Snapshot of a `can_use_tool` request waiting for a client response.
#[derive(Debug, Clone)]
pub struct PendingPermission {
    pub child_owned: bool,
    pub request_id: String,
    pub tool_name: String,
    pub original_input: serde_json::Value,
}

/// User message that arrived while a turn was in flight, waiting to be
/// dispatched as the next turn (or steered into the current one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedMessage {
    pub content: String,
    /// Client's id for the message, so the persisted row matches its
    /// optimistic copy.
    pub message_id: Option<String>,
    pub mentioned_files: Vec<String>,
}

pub struct PtyHandle {
    pub writer: Mutex<Box<dyn IoWrite + Send>>,
    pub master: Mutex<Box<dyn portable_pty::MasterPty + Send>>,
    pub child: Mutex<Box<dyn portable_pty::Child + Send>>,
}

/// A presence hub that publishes on `events`.
fn presence_hub(
    events: &broadcast::Sender<serde_json::Value>,
) -> Arc<claudette::presence::PresenceHub> {
    let events = events.clone();
    claudette::presence::PresenceHub::new(move |presence| {
        let _ = events.send(serde_json::json!({
            "event": claudette::presence::PRESENCE_EVENT,
            "payload": presence,
        }));
    })
}

impl ServerState {
    /// Construct a `ServerState` without plugin discovery. Used by tests
    /// that don't exercise the env-provider path; production callers
    /// should use `new_with_plugins`.
    pub fn new(db_path: PathBuf, worktree_base_dir: PathBuf) -> Self {
        let events = broadcast::channel(EVENT_CHANNEL_CAPACITY).0;
        Self {
            db_path,
            worktree_base_dir: RwLock::new(worktree_base_dir),
            agents: RwLock::new(HashMap::new()),
            ptys: RwLock::new(HashMap::new()),
            next_pty_id: AtomicU64::new(1),
            plugins: None,
            env_cache: Arc::new(EnvCache::new()),
            claude_flag_defs: RwLock::new(None),
            presence: presence_hub(&events),
            events,
            turn_settings: Default::default(),
            sending: Default::default(),
        }
    }

    /// Construct a `ServerState` with a discovered plugin registry, so
    /// agents launched via the remote server pick up `.envrc` / mise /
    /// dotenv / nix-devshell env activation the same way the Tauri path
    /// does.
    pub fn new_with_plugins(
        db_path: PathBuf,
        worktree_base_dir: PathBuf,
        plugins: PluginRegistry,
    ) -> Self {
        let events = broadcast::channel(EVENT_CHANNEL_CAPACITY).0;
        Self {
            db_path,
            worktree_base_dir: RwLock::new(worktree_base_dir),
            agents: RwLock::new(HashMap::new()),
            ptys: RwLock::new(HashMap::new()),
            next_pty_id: AtomicU64::new(1),
            plugins: Some(RwLock::new(plugins)),
            env_cache: Arc::new(EnvCache::new()),
            claude_flag_defs: RwLock::new(None),
            presence: presence_hub(&events),
            events,
            turn_settings: Default::default(),
            sending: Default::default(),
        }
    }

    /// Broadcast an `{"event", "payload"}` envelope to every connected
    /// client. A send with no subscribers is not an error.
    pub fn emit(&self, envelope: serde_json::Value) {
        let _ = self.events.send(envelope);
    }

    pub fn next_pty_id(&self) -> u64 {
        self.next_pty_id.fetch_add(1, Ordering::Relaxed)
    }
}

/// Type alias for the writer half of a WebSocket connection.
pub type Writer = tokio::sync::Mutex<
    futures_util::stream::SplitSink<WebSocketStream<TlsStream<TcpStream>>, Message>,
>;

pub async fn send_message(writer: &Writer, value: &serde_json::Value) {
    let text = serde_json::to_string(value).unwrap_or_default();
    let mut w = writer.lock().await;
    let _ = w.send(Message::Text(text.into())).await;
}

async fn close_socket(writer: &Writer) {
    let mut w = writer.lock().await;
    let _ = w.send(Message::Close(None)).await;
    let _ = w.close().await;
}

/// Record terminals a connection opens (`spawn_pty`) and closes
/// (`close_pty`) so the rest can be closed when it disconnects.
fn track_connection_ptys(
    opened: &Mutex<std::collections::HashSet<u64>>,
    method: &str,
    closing_pty: Option<u64>,
    result: Option<&serde_json::Value>,
) {
    let Ok(mut set) = opened.lock() else { return };
    match (method, result) {
        ("spawn_pty", Some(value)) => {
            if let Some(pty_id) = value.get("pty_id").and_then(|v| v.as_u64()) {
                set.insert(pty_id);
            }
        }
        ("close_pty", _) => {
            if let Some(pty_id) = closing_pty {
                set.remove(&pty_id);
            }
        }
        _ => {}
    }
}

/// Everything a connection task shares with the server that spawned it.
#[derive(Clone)]
pub struct ConnectionContext {
    pub host: Arc<dyn RpcHost>,
    /// Pairing state (`server.toml`). Every connection listens for
    /// revocations there, so revoking a session (or changing its role)
    /// ends all connections authenticated with that token. `None` on the
    /// relay-mode listener, which pairs nobody and accepts no session
    /// tokens.
    pub pairing: Option<Arc<Pairing>>,
    /// Direct upgrades of relayed sessions (`relay/PROTOCOL.md` §11.2).
    /// `None`: a `relay_upgrade` is refused like any unknown credential,
    /// as an older server does.
    pub relay: Option<Arc<crate::relay_direct::RelayUpgrades>>,
    pub shutdown: tokio::sync::watch::Receiver<bool>,
}

/// How long a new connection gets to finish the TLS + WebSocket handshakes
/// and authenticate before it is dropped.
const AUTH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

const MAX_AUTH_ATTEMPTS: u32 = 3;

pub(crate) type Reader = futures_util::stream::SplitStream<WebSocketStream<TlsStream<TcpStream>>>;

/// Resolves once the server is told to stop (or its handle is dropped).
pub(crate) async fn stopped(shutdown: &mut tokio::sync::watch::Receiver<bool>) {
    // Map to `()` so the non-`Send` watch guard isn't held across awaits.
    let _ = shutdown.wait_for(|stop| *stop).await.map(|_| ());
}

/// Serve one TCP connection: TLS and WebSocket handshakes, authentication,
/// then the command loop.
///
/// Shutdown is observed at every phase, not just after authentication. The
/// server waits for every connection task to end before
/// [`crate::ServerHandle::stop_and_wait`] returns, so once it does, no
/// connection still holds (and can save) the pre-stop pairing config.
pub async fn handle_connection(
    ctx: ConnectionContext,
    acceptor: tokio_rustls::TlsAcceptor,
    stream: TcpStream,
    addr: SocketAddr,
) {
    let mut shutdown = ctx.shutdown.clone();
    let established = tokio::select! {
        result = tokio::time::timeout(AUTH_DEADLINE, establish(&ctx, acceptor, stream, addr)) => {
            match result {
                Ok(Some(established)) => established,
                Ok(None) => return,
                Err(_) => {
                    tracing::warn!(target: "claudette::ws", peer = %addr, "authentication timed out");
                    return;
                }
            }
        }
        _ = stopped(&mut shutdown) => return,
    };
    match established {
        Authenticated::Paired(established) => serve_authenticated(ctx, established, addr).await,
        Authenticated::Relay {
            start,
            read,
            writer,
        } => {
            crate::relay_direct::serve_direct(ctx.host, start, read, writer, ctx.shutdown, addr)
                .await
        }
    }
}

/// How a connection authenticated.
enum Authenticated {
    /// A paired device (session or pairing token).
    Paired(Established),
    /// A relayed session that moved here (§11.2).
    Relay {
        start: crate::relay_direct::DirectStart,
        read: Reader,
        writer: Arc<Writer>,
    },
}

/// The answer when a session could not be checked because the server can't
/// read its config. Clients, older ones included, take "Authentication
/// failed" to mean the device must pair again and stop reconnecting; any
/// other message they retry, so this must not contain it.
pub const SESSION_UNCHECKED: &str =
    "The server can't read its list of paired devices right now. Try again in a moment.";

struct Established {
    pairing: Arc<Pairing>,
    read: Reader,
    writer: Arc<Writer>,
    /// The session token this connection authenticated as (or was issued),
    /// so `revoke_session` knows what to forget.
    session_token: String,
    /// Who the session is and what role it holds, read once at
    /// authentication. Every request is checked against it.
    caller: CallerContext,
}

/// Handshake and authenticate. `None` means the connection was dropped.
///
/// Can be cancelled at every await. A config change that has begun by then
/// still runs to its end on its blocking thread, holding the pairing lock:
/// it is saved whole or not at all, and the server takes it over at its next
/// sync. A pairing saved that way leaves a device whose token nobody got.
async fn establish(
    ctx: &ConnectionContext,
    acceptor: tokio_rustls::TlsAcceptor,
    stream: TcpStream,
    addr: SocketAddr,
) -> Option<Authenticated> {
    let tls_stream = match acceptor.accept(stream).await {
        Ok(tls) => tls,
        Err(e) => {
            tracing::warn!(target: "claudette::ws", peer = %addr, error = %e, "TLS handshake failed");
            return None;
        }
    };
    let ws_stream = match tokio_tungstenite::accept_async(tls_stream).await {
        Ok(ws) => ws,
        Err(e) => {
            tracing::warn!(target: "claudette::ws", peer = %addr, error = %e, "WebSocket handshake failed");
            return None;
        }
    };

    tracing::info!(target: "claudette::ws", peer = %addr, "new connection");

    let (write, mut read) = ws_stream.split();
    let writer = Arc::new(tokio::sync::Mutex::new(write));

    let mut auth_attempts = 0;
    while auth_attempts < MAX_AUTH_ATTEMPTS {
        let msg = match read.next().await {
            Some(Ok(Message::Text(text))) => text,
            Some(Ok(Message::Close(_))) | None => {
                tracing::info!(target: "claudette::ws", peer = %addr, "connection closed during auth");
                return None;
            }
            _ => continue,
        };

        let request: serde_json::Value = match serde_json::from_str(&msg) {
            Ok(v) => v,
            Err(e) => {
                let err = serde_json::json!({
                    "id": null,
                    "error": {"code": -32700, "message": format!("Parse error: {e}")}
                });
                send_message(&writer, &err).await;
                continue;
            }
        };

        let id = request
            .get("id")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let method = request.get("method").and_then(|m| m.as_str()).unwrap_or("");

        if method != "authenticate" {
            let err = serde_json::json!({
                "id": id,
                "error": {"code": -1, "message": "Must authenticate first"}
            });
            send_message(&writer, &err).await;
            auth_attempts += 1;
            continue;
        }

        let params = request.get("params").cloned().unwrap_or_default();

        // A relayed session moving here (§11.2). Additive: the token
        // paths below are unchanged, and without a relay context this
        // parameter is ignored like any unknown one.
        if let (Some(relay), Some(upgrade)) = (&ctx.relay, params.get("relay_upgrade")) {
            match relay.accept(&ctx.host, upgrade).await {
                Ok(start) => {
                    let resp = serde_json::json!({
                        "id": id,
                        "result": start.result(),
                    });
                    send_message(&writer, &resp).await;
                    return Some(Authenticated::Relay {
                        start,
                        read,
                        writer,
                    });
                }
                Err(refusal) => {
                    tracing::info!(target: "claudette::ws", peer = %addr, %refusal, "direct upgrade refused");
                }
            }
        }

        // Try session token first, then pairing token.
        let mut unchecked = false;
        let mut session = None;
        if let Some(pairing) = &ctx.pairing
            && let Some(session_token) = params.get("session_token").and_then(|t| t.as_str())
        {
            match pairing.authenticate_session(session_token).await {
                Ok(found) => session = found.map(|found| (pairing, session_token, found)),
                Err(error) => {
                    tracing::warn!(target: "claudette::ws", peer = %addr, %error, "could not check a session");
                    unchecked = true;
                }
            }
        }
        if let Some((pairing, session_token, (caller, server_name))) = session {
            let resp = serde_json::json!({
                "id": id,
                "result": {"server_name": server_name}
            });
            send_message(&writer, &resp).await;
            return Some(Authenticated::Paired(Established {
                pairing: Arc::clone(pairing),
                read,
                writer,
                session_token: session_token.to_string(),
                caller,
            }));
        }

        if let Some(pairing) = &ctx.pairing
            && let Some(pairing_token) = params.get("pairing_token").and_then(|t| t.as_str())
        {
            let client_name = params
                .get("client_name")
                .and_then(|n| n.as_str())
                .unwrap_or("Unknown client");

            // Single use: of several connections presenting the same
            // token, the first to get here pairs and the rest fail.
            if let Some((session_token, caller, server_name)) =
                pairing.pair(pairing_token, client_name).await
            {
                tracing::info!(
                    target: "claudette::ws",
                    peer = %addr,
                    session = %caller.session_id,
                    role = %caller.role,
                    "paired a new device"
                );
                let resp = serde_json::json!({
                    "id": id,
                    "result": {
                        "session_token": session_token,
                        "server_name": server_name
                    }
                });
                send_message(&writer, &resp).await;
                return Some(Authenticated::Paired(Established {
                    pairing: Arc::clone(pairing),
                    read,
                    writer,
                    session_token,
                    caller,
                }));
            }
        }

        auth_attempts += 1;
        let message = if unchecked {
            SESSION_UNCHECKED.to_string()
        } else {
            format!("Authentication failed ({auth_attempts}/{MAX_AUTH_ATTEMPTS})")
        };
        let err = serde_json::json!({
            "id": id,
            "error": { "code": -2, "message": message }
        });
        send_message(&writer, &err).await;
    }

    tracing::warn!(
        target: "claudette::ws",
        peer = %addr,
        attempts = MAX_AUTH_ATTEMPTS,
        "auth failed, dropping connection"
    );
    None
}

/// The command loop for an authenticated connection.
async fn serve_authenticated(ctx: ConnectionContext, established: Established, addr: SocketAddr) {
    let ConnectionContext {
        host, mut shutdown, ..
    } = ctx;
    let Established {
        pairing,
        mut read,
        writer,
        session_token,
        caller,
    } = established;
    let caller = Arc::new(caller);

    tracing::info!(target: "claudette::ws", peer = %addr, "authenticated connection");

    // Phase 2: Command loop. Subscribe before reading the first request so
    // no event emitted by that request can slip past this connection.
    let mut events = host.subscribe();
    let mut revoked = pairing.subscribe_revocations();
    let mut revocations_open = true;
    // A revocation (or role change) that landed between authenticating
    // and subscribing would otherwise be missed.
    if !pairing.still_valid(&session_token, caller.role).await {
        close_socket(&writer).await;
        return;
    }
    // Terminals opened by this connection, closed when it ends.
    let opened_ptys: std::sync::Arc<Mutex<std::collections::HashSet<u64>>> =
        std::sync::Arc::new(Mutex::new(std::collections::HashSet::new()));
    loop {
        // Biased: stopping and revocations (including role changes) win
        // over a request or event that is ready at the same time, so
        // nothing runs with a role that was already changed.
        let msg_result = tokio::select! {
            biased;
            _ = stopped(&mut shutdown) => {
                close_socket(&writer).await;
                break;
            }
            notice = revoked.recv(), if revocations_open => {
                let still_valid = match notice {
                    Ok(token) => token != session_token,
                    // Missed some: ask the config directly.
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        pairing.still_valid(&session_token, caller.role).await
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        revocations_open = false;
                        true
                    }
                };
                if still_valid {
                    continue;
                }
                tracing::info!(
                    target: "claudette::ws",
                    peer = %addr,
                    "session revoked or its role changed; closing connection"
                );
                close_socket(&writer).await;
                break;
            }
            msg = read.next() => match msg {
                Some(msg) => msg,
                None => break,
            },
            event = events.recv() => {
                match event {
                    // Each role sees only the events it may (terminal
                    // output needs Operator).
                    Ok(envelope) if remote_access::events::may_receive(caller.role, &envelope) => {
                        send_message(&writer, &envelope).await
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(
                            target: "claudette::ws",
                            peer = %addr,
                            skipped,
                            "client fell behind; events dropped"
                        );
                        // Tell the client so it can resync from snapshots.
                        send_message(
                            &writer,
                            &serde_json::json!({
                                "event": claudette::transport::EVENTS_DROPPED_EVENT,
                                "payload": { "skipped": skipped },
                            }),
                        )
                        .await;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
                continue;
            }
        };
        let text = match msg_result {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(_)) => {
                tracing::info!(target: "claudette::ws", peer = %addr, "connection closed");
                break;
            }
            Ok(Message::Ping(data)) => {
                let mut w = writer.lock().await;
                let _ = w.send(Message::Pong(data)).await;
                continue;
            }
            Err(e) => {
                tracing::warn!(target: "claudette::ws", peer = %addr, error = %e, "connection error");
                break;
            }
            _ => continue,
        };

        let request: serde_json::Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                let err = serde_json::json!({
                    "id": null,
                    "error": {"code": -32700, "message": format!("Parse error: {e}")}
                });
                send_message(&writer, &err).await;
                continue;
            }
        };

        // Connection-level: a client un-pairing itself. Handled here because
        // it touches auth state, not the host.
        if request.get("method").and_then(|m| m.as_str()) == Some("revoke_session") {
            let id = request
                .get("id")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            // Only ever this connection's own session, whatever the params
            // say; revoking also ends every other connection using it.
            match pairing.revoke_own_session(&session_token).await {
                Ok(revoked) => {
                    send_message(
                        &writer,
                        &handler::rpc_envelope(id, Ok(serde_json::json!({ "revoked": revoked }))),
                    )
                    .await;
                    tracing::info!(target: "claudette::ws", peer = %addr, "client revoked its session");
                    break;
                }
                // Not saved, so not revoked: say so and stay connected.
                Err(e) => {
                    send_message(&writer, &handler::rpc_envelope(id, Err(e.to_string()))).await;
                    continue;
                }
            }
        }

        let host = std::sync::Arc::clone(&host);
        let writer = std::sync::Arc::clone(&writer);
        let opened_ptys = std::sync::Arc::clone(&opened_ptys);
        let caller = Arc::clone(&caller);
        tokio::spawn(async move {
            let id = request
                .get("id")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let method = request.get("method").and_then(|m| m.as_str()).unwrap_or("");
            let params = request.get("params").cloned().unwrap_or_default();
            let closing_pty = (method == "close_pty")
                .then(|| params.get("pty_id").and_then(|v| v.as_u64()))
                .flatten();
            let call = match crate::host::authorize_call(&*host, &caller, method, params).await {
                Ok(call) => call,
                Err(denied) => {
                    tracing::info!(
                        target: "claudette::ws",
                        peer = %addr,
                        session = %caller.session_id,
                        method,
                        role = %caller.role,
                        "remote call refused"
                    );
                    let envelope = serde_json::json!({"id": id, "error": denied.rpc_error()});
                    send_message(&writer, &envelope).await;
                    return;
                }
            };
            let result = crate::host::dispatch_attributed(&*host, call).await;
            track_connection_ptys(&opened_ptys, method, closing_pty, result.as_ref().ok());
            let result = result.map(|v| capabilities::role::for_caller(&caller, method, v));
            send_message(&writer, &handler::rpc_envelope_with_data(id, result)).await;
        });
    }

    // Shells this client opened would otherwise outlive it: after a drop or
    // reconnect the client has forgotten their IDs and can't close them.
    let leftover: Vec<u64> = opened_ptys
        .lock()
        .map(|mut set| set.drain().collect())
        .unwrap_or_default();
    // Only a caller allowed `spawn_pty` can have opened any, and it may
    // close them too.
    for pty_id in leftover {
        if let Ok(call) = remote_access::authorize(
            &caller,
            "close_pty",
            serde_json::json!({ "pty_id": pty_id }),
        ) {
            let _ = host.dispatch(call).await;
        }
    }

    host.caller_left(&caller);
    tracing::info!(target: "claudette::ws", peer = %addr, "disconnected");
}
