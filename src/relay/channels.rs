//! A small Phoenix Channels v2 client (`relay/PROTOCOL.md` §7.1, §7.2;
//! B10) on the workspace's tokio-tungstenite stack.
//!
//! One background task owns the socket. It:
//! - authenticates every connection attempt through [`SocketAuth`] (a
//!   fresh nonce each time) and puts the access token in
//!   `Sec-WebSocket-Protocol` exactly as Phoenix's JS client does;
//! - joins topics, rejoins them after a reconnect or a `phx_error`, and
//!   forgets them on `phx_close` or a join error;
//! - matches `phx_reply` frames to pushes by `ref`, with a timeout;
//! - sends a heartbeat every 30 s and treats a missed heartbeat reply as
//!   a dead socket;
//! - reconnects with full-jitter exponential backoff (1 s to 60 s), and
//!   only about every 15 minutes while the relay keeps refusing the
//!   socket for the same reason (`refusals`);
//! - drops frames whose `join_ref` belongs to an earlier join of a topic.
//!
//! Frames over 1 MiB are refused by the WebSocket layer.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::{
    self, Message, client::ClientRequestBuilder, http::Uri, protocol::WebSocketConfig,
};

use super::error::{ErrorCode, RelayError, RemoteError};
use super::http::Secret;
use super::refusals::{self, Refusals};

/// Phoenix serializer version in the socket URL (`vsn=2.0.0`).
pub const PHOENIX_VSN: &str = "2.0.0";

/// Timings and limits. The defaults are the protocol's (§7.1, §15);
/// tests shorten them.
#[derive(Debug, Clone)]
pub struct ChannelsConfig {
    pub heartbeat: Duration,
    pub reply_timeout: Duration,
    pub connect_timeout: Duration,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// About how long to wait between attempts while the relay keeps
    /// refusing the socket (`refusals`).
    pub refused_retry: Duration,
    pub max_frame_bytes: usize,
}

impl Default for ChannelsConfig {
    fn default() -> Self {
        Self {
            heartbeat: Duration::from_secs(30),
            reply_timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(15),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            refused_retry: Duration::from_secs(15 * 60),
            max_frame_bytes: 1_048_576,
        }
    }
}

/// Where and how to open one socket.
#[derive(Debug, Clone)]
pub struct SocketTarget {
    /// Full `wss://.../socket/v1/websocket?vsn=2.0.0&device_id=..&nonce=..&sig=..`.
    pub url: String,
    pub token: Secret,
}

/// Why an attempt could not be prepared or was refused.
#[derive(Debug, Clone)]
pub enum AuthFailure {
    /// Back off and try again.
    Retry(String),
    /// The relay refused this device's proof where it hands out tokens
    /// (§5.4). As [`Self::Retry`], and it counts like the same refusal of
    /// the socket (`refusals`).
    Refused { status: u16, code: ErrorCode },
    /// Stop reconnecting (for example `device_revoked`).
    Fatal(RelayError),
}

/// Authenticates each connection attempt (§7.2).
// async_trait's expansion marks the boxed futures `#[must_use]`, which
// clippy flags as `double_must_use` (same as `crate::transport`).
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait SocketAuth: Send + Sync {
    /// Build the target for one attempt: fetch a fresh nonce and sign it.
    /// `attempt` is 0 for the first connect and counts failures since the
    /// last socket whose topics all joined.
    async fn prepare(&self, attempt: u32) -> Result<SocketTarget, AuthFailure>;

    /// The relay refused the upgrade with an HTTP status and (§7.2) an
    /// error code. Decide whether to retry.
    async fn rejected(&self, status: u16, code: Option<ErrorCode>, token: &Secret) -> AuthFailure;
}

/// Capacity of the socket event channel.
pub const EVENT_BUFFER: usize = 4096;

/// The socket's state.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ConnectionState {
    Connecting,
    Connected,
    Reconnecting {
        attempt: u32,
        delay_ms: u64,
    },
    /// The relay refused the socket, or the tokens for it, with this same
    /// code (for example
    /// `signature_invalid`) many times in a row
    /// (`refusals::MAX_SAME_REFUSALS`). The next attempt comes after a long
    /// delay, and this stays the state while it runs. Nothing local is
    /// wrong as far as this device can tell: its keys, tokens and pins
    /// stay, and starting the client again tries again at once.
    Refused {
        code: String,
        delay_ms: u64,
    },
    Stopped(StopReason),
}

/// Whether a socket is open and, if not, the close code the relay gave.
/// Unlike [`ConnectionState`] it keeps the code until a socket opens again,
/// so a session can tell why its device lost the relay (§6.5, §11.5). A
/// code is only the relay's word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketLink {
    Open,
    /// `None`: no socket opened yet, or it went away without a code.
    Down(Option<u16>),
    /// The relay refused to open one because this device is revoked
    /// ([`StopReason::DeviceRevoked`]). The client has stopped.
    Refused,
}

/// A device's control socket, as its open sessions follow it.
#[derive(Debug, Clone)]
pub struct ControlLink {
    pub socket: watch::Receiver<SocketLink>,
    /// The user is signing this device out here, or removing the relay
    /// from it: what the relay then says about a revocation is no news.
    pub leaving: Arc<AtomicBool>,
}

impl ControlLink {
    /// This device starts to leave the relay by its user's choice. Holds
    /// until a socket opens again.
    pub fn set_leaving(&self) {
        self.leaving.store(true, Ordering::SeqCst);
    }

    /// Leaving failed. While the socket is down the relay may still have
    /// acted on it, so the mark then stays.
    pub fn leaving_failed(&self) {
        if *self.socket.borrow() == SocketLink::Open {
            self.leaving.store(false, Ordering::SeqCst);
        }
    }

    pub fn is_leaving(&self) -> bool {
        self.leaving.load(Ordering::SeqCst)
    }
}

/// Why the socket task stopped for good. Typed so callers can tell their
/// own shutdown from a relay that refuses this device.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum StopReason {
    /// [`ChannelsClient::shutdown`] or the client was dropped.
    ShutDown,
    /// The relay revoked this device (`device_revoked`).
    DeviceRevoked,
    /// The device is not enrolled.
    NotEnrolled,
    /// No usable tokens and no way to renew them.
    SignInRequired,
    /// The relay speaks no protocol version this client does.
    Incompatible,
    /// Any other fatal socket-auth failure.
    Other { message: String },
}

impl StopReason {
    /// The stop reason for a fatal socket-auth error.
    pub fn from_error(e: &RelayError) -> Self {
        match e {
            RelayError::DeviceRevoked => Self::DeviceRevoked,
            RelayError::NotEnrolled => Self::NotEnrolled,
            RelayError::SignInRequired => Self::SignInRequired,
            RelayError::Incompatible { .. } => Self::Incompatible,
            other => Self::Other {
                message: other.to_string(),
            },
        }
    }
}

impl std::fmt::Display for StopReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ShutDown => f.write_str("shut down"),
            Self::DeviceRevoked => f.write_str("this device was revoked from its account"),
            Self::NotEnrolled => f.write_str("this device is not enrolled with the relay"),
            Self::SignInRequired => f.write_str("the relay needs a new sign-in"),
            Self::Incompatible => f.write_str("the relay speaks a newer protocol"),
            Self::Other { message } => f.write_str(message),
        }
    }
}

/// What the socket task reports.
#[derive(Debug, Clone, PartialEq)]
pub enum ChannelEvent {
    /// A socket opened. Registered topics are being rejoined.
    Connected,
    /// The socket closed; it will reconnect unless stopped.
    Disconnected,
    /// A topic was (re)joined.
    Joined { topic: String, response: Value },
    /// A join failed; the topic is forgotten.
    JoinFailed { topic: String, error: RemoteError },
    /// The relay closed a topic (`phx_close`); it is forgotten.
    TopicClosed { topic: String },
    /// A relay push or broadcast on a joined topic.
    Message {
        topic: String,
        event: String,
        payload: Value,
    },
}

enum Cmd {
    Join {
        topic: String,
        payload: Value,
        reply: oneshot::Sender<Result<Value, RelayError>>,
    },
    Leave {
        topic: String,
    },
    Push {
        topic: String,
        event: String,
        payload: Value,
        reply: oneshot::Sender<Result<Value, RelayError>>,
    },
    Shutdown,
}

/// Handle to the socket task. Dropping it stops the task.
pub struct ChannelsClient {
    cmd_tx: mpsc::UnboundedSender<Cmd>,
    events: broadcast::Sender<ChannelEvent>,
    state: watch::Receiver<ConnectionState>,
    link: ControlLink,
    task: Option<tokio::task::JoinHandle<()>>,
    reply_timeout: Duration,
}

impl Drop for ChannelsClient {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl ChannelsClient {
    /// Start the socket task. It connects at once.
    pub fn start(config: ChannelsConfig, auth: Arc<dyn SocketAuth>) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        // Large enough that a burst of offers and pipe tickets is not dropped
        // while the consumer resyncs; a lag is still reported, never silent.
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let (state_tx, state) = watch::channel(ConnectionState::Connecting);
        let (link_tx, socket) = watch::channel(SocketLink::Down(None));
        let leaving = Arc::new(AtomicBool::new(false));
        let reply_timeout = config.reply_timeout;
        let runner = Runner {
            config,
            auth,
            cmd_rx,
            events: events.clone(),
            state: state_tx,
            link: link_tx,
            leaving: Arc::clone(&leaving),
            topics: HashMap::new(),
            pending: HashMap::new(),
            next_ref: 0,
            stop: None,
            attempt: 0,
        };
        let task = tokio::spawn(runner.run());
        Self {
            cmd_tx,
            events,
            state,
            link: ControlLink { socket, leaving },
            task: Some(task),
            reply_timeout,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ChannelEvent> {
        self.events.subscribe()
    }

    pub fn state(&self) -> watch::Receiver<ConnectionState> {
        self.state.clone()
    }

    /// Whether the socket is open, the last close code if not, and whether
    /// this device is leaving.
    pub fn link(&self) -> ControlLink {
        self.link.clone()
    }

    /// Join `topic` and keep it joined across reconnects. Returns the
    /// first join reply; if the socket is down, the topic stays
    /// registered, this returns [`RelayError::NotConnected`], and a later
    /// [`ChannelEvent::Joined`] reports the join.
    pub async fn join(&self, topic: &str, payload: Value) -> Result<Value, RelayError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(Cmd::Join {
                topic: topic.to_string(),
                payload,
                reply,
            })
            .map_err(|_| RelayError::Closed)?;
        rx.await.map_err(|_| RelayError::Closed)?
    }

    /// Leave `topic` and stop rejoining it.
    pub fn leave(&self, topic: &str) -> Result<(), RelayError> {
        self.cmd_tx
            .send(Cmd::Leave {
                topic: topic.to_string(),
            })
            .map_err(|_| RelayError::Closed)
    }

    /// Push `event` on a joined `topic` and wait for its reply. An `error`
    /// reply is [`RelayError::Remote`] with the relay's code.
    pub async fn push(
        &self,
        topic: &str,
        event: &str,
        payload: Value,
    ) -> Result<Value, RelayError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(Cmd::Push {
                topic: topic.to_string(),
                event: event.to_string(),
                payload,
                reply,
            })
            .map_err(|_| RelayError::Closed)?;
        // The task enforces the reply timeout; this is a backstop.
        match tokio::time::timeout(self.reply_timeout * 2, rx).await {
            Ok(r) => r.map_err(|_| RelayError::Closed)?,
            Err(_) => Err(RelayError::Timeout),
        }
    }

    /// Close the socket and stop the task.
    pub async fn shutdown(mut self) {
        let _ = self.cmd_tx.send(Cmd::Shutdown);
        if let Some(task) = self.task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
        }
    }
}

/// Full-jitter exponential backoff: uniform in `[0, min(max, min * 2^n)]`.
pub fn backoff_delay(cfg: &ChannelsConfig, attempt: u32) -> Duration {
    let base = cfg.backoff_min.as_millis() as u64;
    let cap = cfg.backoff_max.as_millis() as u64;
    let ceiling = base.saturating_mul(1u64 << attempt.min(20)).min(cap).max(1);
    Duration::from_millis(rand::thread_rng().gen_range(0..=ceiling))
}

/// The `Sec-WebSocket-Protocol` entry carrying the token (§7.2):
/// `base64url.bearer.phx.` + standard base64 (`+/`), no padding.
pub fn bearer_subprotocol(token: &Secret) -> String {
    format!(
        "base64url.bearer.phx.{}",
        STANDARD_NO_PAD.encode(token.expose().as_bytes())
    )
}

/// TLS for `wss://`: rustls with aws-lc-rs set explicitly (no process
/// default provider is needed) and the platform verifier, which trusts
/// the same roots as the relay HTTP client (`reqwest`).
pub fn tls_config() -> Result<Arc<rustls::ClientConfig>, String> {
    use rustls_platform_verifier::BuilderVerifierExt;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_platform_verifier()
        .map_err(|e| e.to_string())?
        .with_no_client_auth();
    Ok(Arc::new(config))
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

enum ConnectError {
    Rejected { status: u16, body: Option<Vec<u8>> },
    Other(String),
}

async fn connect_ws(target: &SocketTarget, cfg: &ChannelsConfig) -> Result<Ws, ConnectError> {
    let uri: Uri = target
        .url
        .parse()
        .map_err(|e| ConnectError::Other(format!("bad socket URL: {e}")))?;
    let request = ClientRequestBuilder::new(uri)
        .with_sub_protocol("phoenix")
        .with_sub_protocol(bearer_subprotocol(&target.token));
    let ws_config = WebSocketConfig::default()
        .max_message_size(Some(cfg.max_frame_bytes))
        .max_frame_size(Some(cfg.max_frame_bytes));
    let connector = if target.url.starts_with("wss://") {
        Some(tokio_tungstenite::Connector::Rustls(
            tls_config().map_err(ConnectError::Other)?,
        ))
    } else {
        Some(tokio_tungstenite::Connector::Plain)
    };
    let attempt =
        tokio_tungstenite::connect_async_tls_with_config(request, Some(ws_config), true, connector);
    match tokio::time::timeout(cfg.connect_timeout, attempt).await {
        Err(_) => Err(ConnectError::Other("timed out connecting".into())),
        Ok(Ok((ws, _resp))) => Ok(ws),
        Ok(Err(tungstenite::Error::Http(resp))) => Err(ConnectError::Rejected {
            status: resp.status().as_u16(),
            body: resp.into_body(),
        }),
        Ok(Err(e)) => Err(ConnectError::Other(e.to_string())),
    }
}

/// Parse a Phoenix error body `{"error": {"code": ...}}` (§7.2).
fn rejection_code(body: Option<&[u8]>) -> Option<ErrorCode> {
    let v: Value = serde_json::from_slice(body?).ok()?;
    Some(ErrorCode::parse(v.pointer("/error/code")?.as_str()?))
}

struct Topic {
    payload: Value,
    join_ref: Option<String>,
    joined: bool,
    waiter: Option<oneshot::Sender<Result<Value, RelayError>>>,
    rejoin_at: Option<Instant>,
    rejoin_attempt: u32,
}

enum PendingKind {
    Push(oneshot::Sender<Result<Value, RelayError>>),
    Join,
    Leave,
}

struct Pending {
    topic: String,
    deadline: Instant,
    kind: PendingKind,
}

struct Runner {
    config: ChannelsConfig,
    auth: Arc<dyn SocketAuth>,
    cmd_rx: mpsc::UnboundedReceiver<Cmd>,
    events: broadcast::Sender<ChannelEvent>,
    state: watch::Sender<ConnectionState>,
    link: watch::Sender<SocketLink>,
    leaving: Arc<AtomicBool>,
    topics: HashMap<String, Topic>,
    pending: HashMap<String, Pending>,
    next_ref: u64,
    stop: Option<StopReason>,
    /// Failures since a socket last had every topic joined. A socket that
    /// only opened does not count: a relay that cannot check a join closes
    /// it again with `1013` (§7.3), over and over while its database is down.
    attempt: u32,
}

/// Why `serve` returned.
enum Ended {
    Dropped(String),
    Shutdown,
}

fn remote(code: &str, message: &str) -> RemoteError {
    RemoteError {
        status: None,
        code: ErrorCode::parse(code),
        message: message.to_string(),
        retry_after: None,
    }
}

fn reply_error(response: &Value) -> RemoteError {
    let code = response
        .get("code")
        .or_else(|| response.get("reason"))
        .and_then(Value::as_str)
        .unwrap_or("error");
    let message = response
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("");
    RemoteError {
        retry_after: response.get("retry_after").and_then(Value::as_u64),
        ..remote(code, message)
    }
}

impl Runner {
    fn emit(&self, e: ChannelEvent) {
        let _ = self.events.send(e);
    }

    fn make_ref(&mut self) -> String {
        self.next_ref += 1;
        self.next_ref.to_string()
    }

    async fn run(mut self) {
        let mut streak = Refusals::default();
        while self.stop.is_none() {
            // A slow retry does not hide why the client is offline.
            if streak.persistent().is_none() {
                let _ = self.state.send(ConnectionState::Connecting);
            }
            let target = match self.auth.prepare(self.attempt).await {
                Ok(t) => Some(t),
                Err(AuthFailure::Fatal(e)) => {
                    self.stop = Some(StopReason::from_error(&e));
                    None
                }
                Err(AuthFailure::Retry(why)) => {
                    tracing::debug!(target: "claudette::relay", %why, "socket auth not ready");
                    streak.reset();
                    None
                }
                Err(AuthFailure::Refused { status, code }) => {
                    tracing::info!(target: "claudette::relay", status, code = code.as_str(), "relay refused tokens");
                    streak.refused(status, Some(code));
                    None
                }
            };
            if let Some(target) = target {
                let config = self.config.clone();
                let connect_target = target.clone();
                let connect = async move { connect_ws(&connect_target, &config).await };
                tokio::pin!(connect);
                let result = loop {
                    tokio::select! {
                        r = &mut connect => break Some(r),
                        cmd = self.cmd_rx.recv() => {
                            if !self.offline_cmd(cmd) { break None; }
                        }
                    }
                };
                match result {
                    None => break,
                    Some(Ok(ws)) => {
                        streak.reset();
                        let _ = self.state.send(ConnectionState::Connected);
                        self.leaving.store(false, Ordering::SeqCst);
                        self.link.send_replace(SocketLink::Open);
                        let ended = self.serve(ws).await;
                        self.after_disconnect();
                        match ended {
                            Ended::Shutdown => break,
                            Ended::Dropped(why) => {
                                tracing::info!(target: "claudette::relay", %why, "relay socket closed");
                                self.emit(ChannelEvent::Disconnected);
                            }
                        }
                    }
                    Some(Err(ConnectError::Rejected { status, body })) => {
                        let code = rejection_code(body.as_deref());
                        match self
                            .auth
                            .rejected(status, code.clone(), &target.token)
                            .await
                        {
                            AuthFailure::Fatal(e) => self.stop = Some(StopReason::from_error(&e)),
                            AuthFailure::Retry(why) => {
                                tracing::info!(target: "claudette::relay", status, %why, "relay refused socket");
                                streak.refused(status, code);
                            }
                            AuthFailure::Refused { status, code } => {
                                tracing::info!(target: "claudette::relay", status, code = code.as_str(), "relay refused the socket and then new tokens");
                                streak.refused(status, Some(code));
                            }
                        }
                    }
                    Some(Err(ConnectError::Other(why))) => {
                        tracing::info!(target: "claudette::relay", %why, "relay socket connect failed");
                        streak.reset();
                    }
                }
            }
            if self.stop.is_some() {
                break;
            }
            // The counter is 0 after a socket that joined its topics, so the
            // first retry after such a drop waits at most backoff_min.
            let code = streak.persistent().map(|c| c.as_str().to_string());
            let delay = match code {
                Some(_) => refusals::slow_delay(self.config.refused_retry),
                None => backoff_delay(&self.config, self.attempt),
            };
            let delay_ms = delay.as_millis() as u64;
            self.attempt = self.attempt.saturating_add(1);
            let _ = self.state.send(match code {
                Some(code) => {
                    tracing::warn!(target: "claudette::relay", %code, delay_ms, "the relay keeps refusing this device's socket; retrying slowly");
                    ConnectionState::Refused { code, delay_ms }
                }
                None => ConnectionState::Reconnecting {
                    attempt: self.attempt,
                    delay_ms,
                },
            });
            let sleep = tokio::time::sleep(delay);
            tokio::pin!(sleep);
            loop {
                tokio::select! {
                    _ = &mut sleep => break,
                    cmd = self.cmd_rx.recv() => {
                        if !self.offline_cmd(cmd) { self.stop.get_or_insert(StopReason::ShutDown); break; }
                    }
                }
            }
        }
        let reason = self.stop.clone().unwrap_or(StopReason::ShutDown);
        self.fail_all(|| RelayError::Closed);
        if reason == StopReason::DeviceRevoked {
            self.link.send_replace(SocketLink::Refused);
        }
        let _ = self.state.send(ConnectionState::Stopped(reason));
    }

    /// Handle a command while no socket is open. Returns false on shutdown.
    fn offline_cmd(&mut self, cmd: Option<Cmd>) -> bool {
        match cmd {
            None | Some(Cmd::Shutdown) => {
                self.stop.get_or_insert(StopReason::ShutDown);
                false
            }
            Some(Cmd::Join {
                topic,
                payload,
                reply,
            }) => {
                self.register(topic, payload, None);
                let _ = reply.send(Err(RelayError::NotConnected));
                true
            }
            Some(Cmd::Leave { topic }) => {
                self.topics.remove(&topic);
                true
            }
            Some(Cmd::Push { reply, .. }) => {
                let _ = reply.send(Err(RelayError::NotConnected));
                true
            }
        }
    }

    fn register(
        &mut self,
        topic: String,
        payload: Value,
        waiter: Option<oneshot::Sender<Result<Value, RelayError>>>,
    ) {
        let entry = self.topics.entry(topic).or_insert(Topic {
            payload: Value::Null,
            join_ref: None,
            joined: false,
            waiter: None,
            rejoin_at: None,
            rejoin_attempt: 0,
        });
        entry.payload = payload;
        if let Some(old) = entry.waiter.take() {
            let _ = old.send(Err(RelayError::Closed));
        }
        entry.waiter = waiter;
    }

    fn after_disconnect(&mut self) {
        // A close code `serve` recorded stays.
        self.link.send_if_modified(|l| {
            let open = *l == SocketLink::Open;
            if open {
                *l = SocketLink::Down(None);
            }
            open
        });
        self.fail_all(|| RelayError::NotConnected);
        for t in self.topics.values_mut() {
            t.joined = false;
            t.join_ref = None;
            t.rejoin_at = None;
        }
    }

    fn fail_all(&mut self, err: impl Fn() -> RelayError) {
        for (_, p) in self.pending.drain() {
            if let PendingKind::Push(tx) = p.kind {
                let _ = tx.send(Err(err()));
            }
        }
        for t in self.topics.values_mut() {
            if let Some(w) = t.waiter.take() {
                let _ = w.send(Err(err()));
            }
        }
    }

    async fn send_frame(
        sink: &mut futures_util::stream::SplitSink<Ws, Message>,
        frame: Value,
    ) -> Result<(), String> {
        sink.send(Message::Text(frame.to_string().into()))
            .await
            .map_err(|e| e.to_string())
    }

    async fn send_join(
        &mut self,
        sink: &mut futures_util::stream::SplitSink<Ws, Message>,
        topic: &str,
    ) -> Result<(), String> {
        let join_ref = self.make_ref();
        let Some(t) = self.topics.get_mut(topic) else {
            return Ok(());
        };
        t.join_ref = Some(join_ref.clone());
        t.joined = false;
        t.rejoin_at = None;
        let payload = t.payload.clone();
        self.pending.insert(
            join_ref.clone(),
            Pending {
                topic: topic.to_string(),
                deadline: Instant::now() + self.config.reply_timeout,
                kind: PendingKind::Join,
            },
        );
        // A join's ref is its join_ref.
        Self::send_frame(
            sink,
            json!([join_ref, join_ref, topic, "phx_join", payload]),
        )
        .await
    }

    async fn serve(&mut self, ws: Ws) -> Ended {
        let (mut sink, mut stream) = ws.split();
        self.emit(ChannelEvent::Connected);
        let topics: Vec<String> = self.topics.keys().cloned().collect();
        for topic in topics {
            if let Err(e) = self.send_join(&mut sink, &topic).await {
                return Ended::Dropped(e);
            }
        }
        let mut heartbeat = tokio::time::interval(self.config.heartbeat);
        // After a stall, wait a full period rather than firing the missed
        // ticks back to back (which would leave no time for a reply).
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        heartbeat.tick().await;
        let mut heartbeat_pending: Option<String> = None;
        // A heartbeat is missed only when its reply is `reply_timeout`
        // overdue, never merely because the next tick came first.
        let mut heartbeat_deadline = Instant::now();
        let mut sweep = tokio::time::interval(Duration::from_millis(100));
        loop {
            if self.topics.values().all(|t| t.joined) {
                self.attempt = 0;
            }
            tokio::select! {
                cmd = self.cmd_rx.recv() => match cmd {
                    None | Some(Cmd::Shutdown) => {
                        let _ = sink.send(Message::Close(None)).await;
                        self.stop.get_or_insert(StopReason::ShutDown);
                        return Ended::Shutdown;
                    }
                    Some(Cmd::Join { topic, payload, reply }) => {
                        self.register(topic.clone(), payload, Some(reply));
                        if let Err(e) = self.send_join(&mut sink, &topic).await {
                            return Ended::Dropped(e);
                        }
                    }
                    Some(Cmd::Leave { topic }) => {
                        if let Some(t) = self.topics.remove(&topic)
                            && let Some(join_ref) = t.join_ref
                        {
                            let r = self.make_ref();
                            self.pending.insert(r.clone(), Pending {
                                topic: topic.clone(),
                                deadline: Instant::now() + self.config.reply_timeout,
                                kind: PendingKind::Leave,
                            });
                            if let Err(e) = Self::send_frame(
                                &mut sink, json!([join_ref, r, topic, "phx_leave", {}]),
                            ).await {
                                return Ended::Dropped(e);
                            }
                        }
                    }
                    Some(Cmd::Push { topic, event, payload, reply }) => {
                        let join_ref = match self.topics.get(&topic) {
                            Some(t) if t.joined => t.join_ref.clone(),
                            _ => {
                                let _ = reply.send(Err(RelayError::NotConnected));
                                continue;
                            }
                        };
                        let r = self.make_ref();
                        self.pending.insert(r.clone(), Pending {
                            topic: topic.clone(),
                            deadline: Instant::now() + self.config.reply_timeout,
                            kind: PendingKind::Push(reply),
                        });
                        if let Err(e) = Self::send_frame(
                            &mut sink, json!([join_ref, r, topic, event, payload]),
                        ).await {
                            return Ended::Dropped(e);
                        }
                    }
                },
                msg = stream.next() => match msg {
                    Some(Ok(Message::Text(text))) => {
                        self.handle_frame(&text, &mut heartbeat_pending);
                    }
                    Some(Ok(Message::Close(frame))) => {
                        let code = frame.map(|f| u16::from(f.code));
                        self.link.send_replace(SocketLink::Down(code));
                        return Ended::Dropped("closed by relay".into());
                    }
                    None => return Ended::Dropped("closed by relay".into()),
                    Some(Err(e)) => return Ended::Dropped(e.to_string()),
                    // Binary frames are not used on the control socket;
                    // pings are answered by tungstenite.
                    Some(Ok(_)) => {}
                },
                _ = heartbeat.tick() => {
                    if heartbeat_pending.is_some() {
                        // Still waiting; the sweep enforces the deadline.
                        continue;
                    }
                    let r = self.make_ref();
                    heartbeat_pending = Some(r.clone());
                    heartbeat_deadline = Instant::now() + self.config.reply_timeout;
                    if let Err(e) = Self::send_frame(
                        &mut sink, json!([null, r, "phoenix", "heartbeat", {}]),
                    ).await {
                        return Ended::Dropped(e);
                    }
                }
                _ = sweep.tick() => {
                    if heartbeat_pending.is_some() && Instant::now() >= heartbeat_deadline {
                        return Ended::Dropped("heartbeat not answered".into());
                    }
                    if let Err(e) = self.sweep(&mut sink).await {
                        return Ended::Dropped(e);
                    }
                }
            }
        }
    }

    /// Expire overdue replies and send due rejoins.
    async fn sweep(
        &mut self,
        sink: &mut futures_util::stream::SplitSink<Ws, Message>,
    ) -> Result<(), String> {
        let now = Instant::now();
        let overdue: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, p)| p.deadline <= now)
            .map(|(r, _)| r.clone())
            .collect();
        for r in overdue {
            let Some(p) = self.pending.remove(&r) else {
                continue;
            };
            match p.kind {
                PendingKind::Push(tx) => {
                    let _ = tx.send(Err(RelayError::Timeout));
                }
                PendingKind::Join => {
                    if let Some(t) = self.topics.get_mut(&p.topic)
                        && t.join_ref.as_deref() == Some(r.as_str())
                    {
                        if let Some(w) = t.waiter.take() {
                            let _ = w.send(Err(RelayError::Timeout));
                        }
                        t.join_ref = None;
                        t.rejoin_attempt = t.rejoin_attempt.saturating_add(1);
                        t.rejoin_at = Some(now + backoff_delay(&self.config, t.rejoin_attempt));
                    }
                }
                PendingKind::Leave => {}
            }
        }
        let due: Vec<String> = self
            .topics
            .iter()
            .filter(|(_, t)| t.rejoin_at.is_some_and(|at| at <= now))
            .map(|(k, _)| k.clone())
            .collect();
        for topic in due {
            self.send_join(sink, &topic).await?;
        }
        Ok(())
    }

    fn handle_frame(&mut self, text: &str, heartbeat_pending: &mut Option<String>) {
        let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(text) else {
            tracing::debug!(target: "claudette::relay", "ignoring a malformed Channels frame");
            return;
        };
        let [join_ref, msg_ref, topic, event, payload]: [Value; 5] = match parts.try_into() {
            Ok(a) => a,
            Err(_) => return,
        };
        let (Some(topic), Some(event)) = (topic.as_str(), event.as_str()) else {
            return;
        };
        let join_ref = join_ref.as_str().map(str::to_string);
        let msg_ref = msg_ref.as_str().map(str::to_string);

        if event == "phx_reply" {
            let Some(r) = msg_ref else { return };
            if topic == "phoenix" {
                if heartbeat_pending.as_deref() == Some(r.as_str()) {
                    *heartbeat_pending = None;
                }
                return;
            }
            self.handle_reply(topic, &r, &payload);
            return;
        }

        let Some(t) = self.topics.get_mut(topic) else {
            return;
        };
        // A push for an earlier join of this topic (before a rejoin) is
        // stale. Broadcasts carry a null join_ref and are accepted.
        if join_ref.is_some() && join_ref != t.join_ref {
            return;
        }
        match event {
            "phx_error" => {
                t.joined = false;
                t.join_ref = None;
                t.rejoin_attempt = t.rejoin_attempt.saturating_add(1);
                t.rejoin_at = Some(Instant::now() + backoff_delay(&self.config, t.rejoin_attempt));
                let topic = topic.to_string();
                self.fail_pushes_for(&topic);
            }
            "phx_close" => {
                let topic = topic.to_string();
                self.topics.remove(&topic);
                self.fail_pushes_for(&topic);
                self.emit(ChannelEvent::TopicClosed { topic });
            }
            _ => {
                if !t.joined {
                    return;
                }
                self.emit(ChannelEvent::Message {
                    topic: topic.to_string(),
                    event: event.to_string(),
                    payload,
                });
            }
        }
    }

    fn fail_pushes_for(&mut self, topic: &str) {
        let refs: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, p)| p.topic == topic && matches!(p.kind, PendingKind::Push(_)))
            .map(|(r, _)| r.clone())
            .collect();
        for r in refs {
            if let Some(Pending {
                kind: PendingKind::Push(tx),
                ..
            }) = self.pending.remove(&r)
            {
                let _ = tx.send(Err(RelayError::NotConnected));
            }
        }
    }

    fn handle_reply(&mut self, topic: &str, r: &str, payload: &Value) {
        let Some(p) = self.pending.get(r) else {
            return;
        };
        if p.topic != topic {
            return;
        }
        let p = self.pending.remove(r).expect("present");
        let ok = payload.get("status").and_then(Value::as_str) == Some("ok");
        let response = payload.get("response").cloned().unwrap_or(json!({}));
        match p.kind {
            PendingKind::Push(tx) => {
                let _ = tx.send(if ok {
                    Ok(response)
                } else {
                    Err(RelayError::Remote(reply_error(&response)))
                });
            }
            PendingKind::Leave => {}
            PendingKind::Join => {
                let Some(t) = self.topics.get_mut(topic) else {
                    return;
                };
                if t.join_ref.as_deref() != Some(r) {
                    return;
                }
                if ok {
                    t.joined = true;
                    t.rejoin_attempt = 0;
                    if let Some(w) = t.waiter.take() {
                        let _ = w.send(Ok(response.clone()));
                    }
                    self.emit(ChannelEvent::Joined {
                        topic: topic.to_string(),
                        response,
                    });
                } else {
                    let error = reply_error(&response);
                    if let Some(mut t) = self.topics.remove(topic)
                        && let Some(w) = t.waiter.take()
                    {
                        let _ = w.send(Err(RelayError::Remote(error.clone())));
                    }
                    self.emit(ChannelEvent::JoinFailed {
                        topic: topic.to_string(),
                        error,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bearer_subprotocol_uses_standard_base64_without_padding() {
        // "cra_?>" contains bytes whose standard base64 has '+' or '/'.
        let t = Secret::new("cra_>>>?");
        let p = bearer_subprotocol(&t);
        assert_eq!(p, "base64url.bearer.phx.Y3JhXz4+Pj8");
        assert!(!p.ends_with('='));
    }

    #[test]
    fn backoff_is_capped_and_jittered() {
        let cfg = ChannelsConfig::default();
        for attempt in 0..40 {
            assert!(backoff_delay(&cfg, attempt) <= cfg.backoff_max);
        }
        assert!(backoff_delay(&cfg, 0) <= cfg.backoff_min);
    }

    #[test]
    fn tls_config_builds_without_a_process_default_provider() {
        // No network: building the verifier only loads platform roots.
        tls_config().expect("TLS config");
    }
}
