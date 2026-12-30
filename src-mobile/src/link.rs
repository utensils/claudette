//! The life of one supervised connection (#1181): connect, notice a dropped
//! socket, reconnect with capped exponential backoff and jitter, stop for
//! good on an authentication failure, and check the link at once when the
//! app comes back to the foreground.
//!
//! One [`Supervisor`] task per connection id is the only thing that ever
//! connects it, so a resume, a timer and a second tap can never open two
//! sockets or start two event forwarders. Everything with side effects is
//! injected ([`Connector`], [`LinkSink`], [`Clock`], jitter) so the rules are
//! tested with a fake transport and a paused clock.
//!
//! What the webview sees:
//! - [`STATE_EVENT`] with a [`ConnectionStatus`] on every state change, and
//!   [`crate::state::ConnectionManager::statuses`] for a cold UI start.
//! - [`RESUMED_EVENT`] with `{ "connection_id" }` once after each successful
//!   reconnect, so the UI refetches its snapshot.
//!
//! No token, fingerprint, host or connect error text is ever put into a
//! state, an event or a log line here: failures are reported as
//! [`AuthFailure`] codes and "unreachable".

use std::sync::Arc;
use std::time::Duration;

use claudette::transport::{ServerEvent, Transport};
use serde::Serialize;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;

use crate::relay_link::SessionEnd;
use crate::state::{Connection, ConnectionManager, Route};

/// Tauri event emitted on every state change of a supervised connection or
/// a relayed session ([`crate::relay_link`]).
pub const STATE_EVENT: &str = "connection-state";
/// Tauri event emitted once per connection after each successful reconnect.
pub const RESUMED_EVENT: &str = "connection-resumed";

/// Where a supervised connection or a relayed session is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LinkState {
    /// First connect in progress.
    Connecting,
    Connected,
    /// The link dropped; attempt `attempt` runs at `next_retry_at` (Unix
    /// milliseconds) unless the app is foregrounded first.
    Reconnecting {
        attempt: u32,
        next_retry_at: i64,
    },
    /// Still retrying, but the backoff has reached its cap: the link has been
    /// down since `since` (Unix milliseconds).
    Offline {
        since: i64,
        attempt: u32,
        next_retry_at: i64,
    },
    /// The server refused this phone; nothing retries until it pairs again.
    AuthFailed {
        reason: AuthFailure,
    },
    /// A relayed session is over; nothing retries until the user opens the
    /// machine again. `None`: the other side gave a reason this build does
    /// not know.
    Ended {
        reason: Option<SessionEnd>,
    },
}

/// Why a connection stopped for good. Codes only, never server text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthFailure {
    /// The server rejected the session (revoked or unknown).
    Rejected,
    /// The server's certificate is not the one pinned at pairing.
    CertificateChanged,
    /// This phone no longer holds the session for this server (for example
    /// after restoring a backup onto a new phone).
    CredentialsMissing,
}

impl AuthFailure {
    /// What the user is told. Fixed text: nothing secret can end up in it.
    pub fn message(self) -> &'static str {
        match self {
            Self::Rejected => {
                "The server no longer accepts this phone's pairing. Pair with it again."
            }
            Self::CertificateChanged => {
                "The server's certificate changed since this phone paired with it. If you \
                 reinstalled the server, pair with it again."
            }
            Self::CredentialsMissing => {
                "This phone no longer has the credentials for this server. Pair with it again."
            }
        }
    }
}

/// What the UI is told about one connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectionStatus {
    pub connection_id: String,
    #[serde(flatten)]
    pub state: LinkState,
    /// When data (an event or an RPC reply) last arrived, Unix milliseconds.
    pub last_data_at: Option<i64>,
}

/// Why [`ConnectionManager::supervise`] did not leave a supervised link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuperviseError {
    /// The server refused this phone; reported as `auth_failed`.
    Auth(AuthFailure),
    /// The connection was forgotten (before or while it was connecting);
    /// nothing supervises it.
    Forgotten,
}

impl SuperviseError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Auth(f) => f.message(),
            Self::Forgotten => "This server was removed from this phone.",
        }
    }
}

/// Why a connect attempt failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectError {
    /// Do not retry.
    Auth(AuthFailure),
    /// Network, timeout, server down: retry with backoff.
    Unreachable,
}

impl ConnectError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Auth(f) => f.message(),
            Self::Unreachable => {
                "Could not reach the server. Check that it is running and reachable from this \
                 phone, then try again."
            }
        }
    }
}

/// Opens a fresh, authenticated transport for one connection.
// async_trait's expansion marks the boxed future `#[must_use]`, which clippy
// flags as `double_must_use` (as on `claudette::transport::Transport`).
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait Connector: Send + Sync + 'static {
    async fn connect(&self) -> Result<Arc<dyn Transport>, ConnectError>;
}

/// Where a supervisor reports to (the webview in the app, a recorder in
/// tests).
pub trait LinkSink: Send + Sync + 'static {
    fn state(&self, status: &ConnectionStatus);
    fn resumed(&self, connection_id: &str);
    fn event(&self, connection_id: &str, event: ServerEvent);
}

/// Wall-clock milliseconds for the timestamps the UI shows. Waiting uses
/// tokio's clock, so tests pause and advance time.
pub trait Clock: Send + Sync + 'static {
    fn now_ms(&self) -> i64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        chrono::Utc::now().timestamp_millis()
    }
}

/// A uniformly distributed value in `[0, 1)`.
pub type Jitter = Arc<dyn Fn() -> f64 + Send + Sync>;

/// Jitter from the OS random source (through `uuid`, already a dependency).
pub fn random_jitter() -> Jitter {
    Arc::new(|| {
        let bits = (uuid::Uuid::new_v4().as_u128() >> 75) as u64; // 53 random bits
        bits as f64 / (1u64 << 53) as f64
    })
}

/// Reconnect timing.
#[derive(Debug, Clone, Copy)]
pub struct Backoff {
    /// Delay before the second reconnect attempt (the first runs at once).
    pub base: Duration,
    /// No delay is longer than this.
    pub cap: Duration,
    /// A link must stay up this long before the schedule resets. One that
    /// drops sooner (a server that authenticates and then closes) counts as
    /// a failed attempt, so it cannot cause a tight reconnect loop.
    pub stable_after: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            base: Duration::from_secs(1),
            cap: Duration::from_secs(30),
            stable_after: Duration::from_secs(10),
        }
    }
}

impl Backoff {
    /// The delay before reconnect attempt `attempt` (1-based): none for the
    /// first, then `base * 2^(attempt - 2)` capped at `cap`, of which a
    /// random upper half is kept ("equal jitter": never under half, so
    /// phones that lost the same server spread out without hammering it).
    pub fn delay(&self, attempt: u32, jitter: f64) -> Duration {
        if attempt <= 1 {
            return Duration::ZERO;
        }
        let full = self.full_delay(attempt);
        full / 2 + full.mul_f64(jitter.clamp(0.0, 1.0) / 2.0)
    }

    /// Whether the un-jittered delay for `attempt` has reached the cap, which
    /// is when the state reads offline instead of reconnecting.
    pub fn at_cap(&self, attempt: u32) -> bool {
        attempt > 1 && self.full_delay(attempt) >= self.cap
    }

    fn full_delay(&self, attempt: u32) -> Duration {
        let exp = attempt.saturating_sub(2).min(30);
        self.base.saturating_mul(1u32 << exp).min(self.cap)
    }
}

/// How long a resume check waits for any reply before calling the link
/// dead. Short: after iOS suspends the app a socket can look open while
/// nothing answers, and the regular request timeout is ten minutes.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Everything a supervisor needs besides the connection itself.
#[derive(Clone)]
pub struct LinkEnv {
    pub sink: Arc<dyn LinkSink>,
    pub clock: Arc<dyn Clock>,
    pub jitter: Jitter,
    pub backoff: Backoff,
    pub probe_timeout: Duration,
}

impl LinkEnv {
    pub fn new(sink: Arc<dyn LinkSink>) -> Self {
        Self {
            sink,
            clock: Arc::new(SystemClock),
            jitter: random_jitter(),
            backoff: Backoff::default(),
            probe_timeout: PROBE_TIMEOUT,
        }
    }
}

/// What a supervised connection is: its id and how the UI names it.
#[derive(Clone)]
pub struct LinkSpec {
    pub id: String,
    pub route: Route,
    pub server_name: String,
}

/// The connect loop of one connection. Started by
/// [`ConnectionManager::supervise`]; stopped (aborted, then awaited) by
/// [`ConnectionManager::remove`] or by supervising the same id again.
pub(crate) struct Supervisor {
    pub spec: LinkSpec,
    pub connector: Arc<dyn Connector>,
    pub env: LinkEnv,
    pub manager: ConnectionManager,
    /// This supervisor's claim on the id (see `ConnectionManager`).
    pub generation: u64,
    pub kick: Arc<Notify>,
    /// Told once the first connect has settled: `Ok` with the state it left
    /// (connected, or reconnecting after a network failure, which keeps
    /// retrying), or the auth failure that ended it.
    pub first: Option<oneshot::Sender<Result<ConnectionStatus, AuthFailure>>>,
    /// An already-authenticated transport to start from (a fresh pairing).
    pub initial: Option<Arc<dyn Transport>>,
}

impl Supervisor {
    fn set(&self, state: LinkState) {
        if let Some(status) = self
            .manager
            .set_link_state(&self.spec.id, self.generation, state)
        {
            self.env.sink.state(&status);
        }
    }

    /// Tell the caller of [`ConnectionManager::supervise`] how the first
    /// connect settled, once.
    fn settle_first(&mut self, outcome: Result<(), AuthFailure>) {
        if let Some(tx) = self.first.take() {
            let status = self
                .manager
                .link_status(&self.spec.id)
                .unwrap_or(ConnectionStatus {
                    connection_id: self.spec.id.clone(),
                    state: LinkState::Connecting,
                    last_data_at: None,
                });
            let _ = tx.send(outcome.map(|()| status));
        }
    }

    pub(crate) async fn run(mut self) {
        // Failed attempts since the link was last stable.
        let mut failures: u32 = 0;
        let mut down_since: Option<i64> = None;
        // Any attempt before this one (failed or not): a later success is a
        // reconnect and emits `connection-resumed`.
        let mut attempted = false;
        let mut next = self.initial.take();
        if next.is_none() {
            self.set(LinkState::Connecting);
        }
        loop {
            let result = match next.take() {
                Some(t) => Ok(t),
                None => self.connector.connect().await,
            };
            let was_attempted = std::mem::replace(&mut attempted, true);
            match result {
                Ok(transport) => {
                    self.install(Arc::clone(&transport)).await;
                    self.set(LinkState::Connected);
                    if was_attempted {
                        self.env.sink.resumed(&self.spec.id);
                    }
                    self.settle_first(Ok(()));
                    let up_at = tokio::time::Instant::now();
                    until_lost(&transport, &self.kick, self.env.probe_timeout).await;
                    // Stop forwarding before anything else, so the dead
                    // transport can never deliver an event after the next
                    // one is installed.
                    self.manager.detach(&self.spec.id, self.generation).await;
                    close_within(transport.as_ref()).await;
                    tracing::info!(target: "claudette::mobile", connection_id = %self.spec.id, "connection lost; reconnecting");
                    let lost_at = self.env.clock.now_ms();
                    if up_at.elapsed() >= self.env.backoff.stable_after {
                        // A stable link ends the earlier outage: this one
                        // starts now.
                        failures = 0;
                        down_since = None;
                        down_since.get_or_insert(lost_at);
                        self.set(LinkState::Reconnecting {
                            attempt: 1,
                            next_retry_at: self.env.clock.now_ms(),
                        });
                    } else {
                        // Up too briefly to count: back off as for a failure.
                        self.back_off(&mut failures, &mut down_since).await;
                    }
                }
                Err(ConnectError::Auth(reason)) => {
                    tracing::warn!(target: "claudette::mobile", connection_id = %self.spec.id, ?reason, "connect refused; not retrying");
                    self.set(LinkState::AuthFailed { reason });
                    self.settle_first(Err(reason));
                    return;
                }
                Err(ConnectError::Unreachable) => {
                    self.back_off(&mut failures, &mut down_since).await;
                }
            }
        }
    }

    /// Record one more failure, report reconnecting (or offline once the
    /// backoff is capped), and wait until the next attempt is due or a
    /// foreground resume cuts the wait short.
    async fn back_off(&mut self, failures: &mut u32, down_since: &mut Option<i64>) {
        *failures += 1;
        let attempt = *failures + 1;
        let delay = self.env.backoff.delay(attempt, (self.env.jitter)());
        let now = self.env.clock.now_ms();
        let next_retry_at = now + delay.as_millis() as i64;
        let since = *down_since.get_or_insert(now);
        self.set(if self.env.backoff.at_cap(attempt) {
            LinkState::Offline {
                since,
                attempt,
                next_retry_at,
            }
        } else {
            LinkState::Reconnecting {
                attempt,
                next_retry_at,
            }
        });
        // A first connect that failed for a network reason is supervised
        // like a dropped link; its caller learns it is reconnecting.
        self.settle_first(Ok(()));
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            _ = self.kick.notified() => {}
        }
    }

    /// Register `transport` with one new event forwarder. The previous entry
    /// (and its forwarder) was already detached when the link dropped.
    async fn install(&self, transport: Arc<dyn Transport>) {
        let forwarder = spawn_forwarder(
            self.spec.id.clone(),
            Arc::clone(&transport),
            Arc::clone(&self.env.sink),
            Arc::clone(&self.env.clock),
            self.manager.clone(),
        );
        // Built before the lock is awaited: if this task is aborted while
        // waiting, dropping `conn` aborts the forwarder instead of leaking it.
        let conn = Connection {
            id: self.spec.id.clone(),
            route: self.spec.route.clone(),
            server_name: self.spec.server_name.clone(),
            transport,
            event_forwarder: Some(forwarder),
        };
        self.manager.install(self.generation, conn).await;
    }
}

/// Returns when the link is gone: the socket closed, or a foreground resume
/// (`kick`) found it unresponsive.
pub(crate) async fn until_lost(
    transport: &Arc<dyn Transport>,
    kick: &Notify,
    probe_timeout: Duration,
) {
    let mut closed = transport.closed();
    loop {
        if *closed.borrow() {
            return;
        }
        tokio::select! {
            changed = closed.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            _ = kick.notified() => {
                if !probe(transport.as_ref(), probe_timeout).await {
                    return;
                }
            }
        }
    }
}

/// Close `transport`, giving up after [`CLOSE_TIMEOUT`]: a dead socket can
/// block the close frame, and the caller is the only task that reconnects.
pub async fn close_within(transport: &dyn Transport) {
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, transport.close()).await;
}

const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// The server's code for a refused `authenticate` (`src-server/src/ws.rs`).
const AUTH_FAILED_CODE: i64 = -2;

/// Authenticate a fresh transport with a saved session token. A refusal
/// (`code: -2`) is [`AuthFailure::Rejected`]; anything else that is not a
/// result (a dropped socket, the transport's own `-3`) is worth a retry.
/// Closes the transport on failure.
pub async fn authenticate_session(
    transport: &dyn Transport,
    session_token: &str,
) -> Result<(), ConnectError> {
    let request = serde_json::json!({
        "method": "authenticate",
        "params": { "session_token": session_token },
    });
    let outcome = match transport.send(request).await {
        Ok(reply) => match reply.get("error") {
            None if reply.get("result").is_some() => Ok(()),
            Some(e) if e.get("code").and_then(|c| c.as_i64()) == Some(AUTH_FAILED_CODE) => {
                Err(ConnectError::Auth(AuthFailure::Rejected))
            }
            _ => Err(ConnectError::Unreachable),
        },
        Err(_) => Err(ConnectError::Unreachable),
    };
    if outcome.is_err() {
        close_within(transport).await;
    }
    outcome
}

/// Whether the server answers at all within `timeout`. Any reply counts,
/// an error envelope included (an unknown method still proves the link is
/// up), except the transport's own "closed before the server responded".
pub async fn probe(transport: &dyn Transport, timeout: Duration) -> bool {
    if !transport.is_connected() {
        return false;
    }
    let request = serde_json::json!({ "method": "version", "params": {} });
    match tokio::time::timeout(timeout, transport.send(request)).await {
        Ok(Ok(reply)) => !is_connection_closed_reply(&reply),
        _ => false,
    }
}

/// The envelope `WebSocketTransport` hands pending requests when the socket
/// closes under them (`code: -3`).
pub fn is_connection_closed_reply(reply: &serde_json::Value) -> bool {
    reply
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(|c| c.as_i64())
        == Some(-3)
}

/// The event forwarder of one connection: re-emits each server event and
/// records when data last arrived.
pub(crate) fn spawn_forwarder(
    id: String,
    transport: Arc<dyn Transport>,
    sink: Arc<dyn LinkSink>,
    clock: Arc<dyn Clock>,
    manager: ConnectionManager,
) -> JoinHandle<()> {
    // Subscribe before spawning, so no event between install and the task's
    // first poll is missed.
    let mut rx = transport.event_stream();
    drop(transport);
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    manager.touch(&id, clock.now_ms());
                    sink.event(&id, event);
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!(target: "claudette::mobile", dropped = n, "event stream lag; receiver dropped events");
                }
            }
        }
    })
}

#[cfg(test)]
#[path = "link/tests.rs"]
mod tests;
