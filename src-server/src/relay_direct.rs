//! Direct upgrades of relayed sessions on the host (`relay/PROTOCOL.md`
//! §11; issue #1120).
//!
//! - [`DirectListener`]: the WSS listener a relay host offers its guests.
//!   It runs in relay mode: no mDNS advertisement, no pairing, no session
//!   tokens and no `server.toml` edits; it accepts only `relay_upgrade`.
//!   It starts the first time a relayed session negotiates `direct_wss`,
//!   never at launch, so a relay host that nobody connects to binds
//!   nothing.
//! - [`RelayUpgrades`]: checks a `relay_upgrade` ([`verify_upgrade`]) and
//!   moves the session's event subscription from the pipe to the socket
//!   before the `authenticate` result goes out (§11.3 step 1).
//! - [`serve_direct`]: serves the socket as the same logical session, with
//!   the same role checks, event filter and terminals as on the pipe
//!   ([`crate::relay::serve_link`]). Session notices travel as events
//!   (`relay-session-ended`, `relay-role-changed`, §11.5).
//!
//! Upgrade tokens and candidate addresses are never logged.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use claudette::relay::path_stats::{PathBytes, RelayPathKind};
use claudette::relay::session::direct::{
    DirectContext, UpgradeRefusal, UpgradeRequest, verify_upgrade,
};
use claudette::relay::session::{
    Attachment, Candidate, DirectEndpoint, DirectOffer, LogicalSession, ROLE_CHANGED_EVENT,
    SESSION_ENDED_EVENT, SessionRegistry, TrySendError,
};
use claudette::remote_access::Role;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

use crate::host::RpcHost;
use crate::relay::{SessionLink, serve_link};
use crate::ws::{Reader, Writer};

/// How long an upgrade waits for the pipe to hand its event subscription
/// over. Past it the socket subscribes afresh and reports a gap.
const HANDOFF_WAIT: Duration = Duration::from_secs(5);
/// Messages queued for one direct socket before events count as dropped.
const OUTBOUND_QUEUE: usize = 256;
/// Requests read ahead of the serving loop.
const INBOUND_QUEUE: usize = 32;
/// How long a closing socket may take to flush.
const CLOSE_FLUSH: Duration = Duration::from_secs(2);

/// What the relay-mode listener needs to accept upgrades.
pub struct RelayUpgrades {
    ctx: DirectContext,
    /// Raw SHA-256 of this listener's certificate: the proof must sign it.
    fingerprint: [u8; 32],
    server_name: String,
}

impl RelayUpgrades {
    pub fn new(ctx: DirectContext, fingerprint: [u8; 32], server_name: String) -> Self {
        Self {
            ctx,
            fingerprint,
            server_name,
        }
    }

    /// Check a `relay_upgrade` and attach this socket to its session. The
    /// pipe has said `transport_moved` and handed its subscription over
    /// when this returns.
    pub(crate) async fn accept(
        &self,
        host: &Arc<dyn RpcHost>,
        params: &Value,
    ) -> Result<DirectStart, UpgradeRefusal> {
        let req = UpgradeRequest::parse(params)?;
        let session = verify_upgrade(&self.ctx, &self.fingerprint, &req)?;
        let (attachment, handoff) = self
            .ctx
            .registry
            .attach_direct(&session)
            .ok_or(UpgradeRefusal::SessionGone)?;
        // From here the session is attached to this socket: dropping this
        // future (the listener stopping, the auth deadline) must still
        // detach it, so it gets its grace period.
        let detach = DetachOnDrop {
            registry: Arc::clone(&self.ctx.registry),
            session: Arc::clone(&session),
            generation: attachment.generation,
        };
        let (events, dropped) = match handoff {
            Some(rx) => match tokio::time::timeout(HANDOFF_WAIT, rx).await {
                Ok(Ok(h)) => (h.events, h.dropped),
                // The pipe went away without handing over: a gap.
                _ => (host.subscribe(), 1),
            },
            // No transport was attached: events may have been missed.
            None => (host.subscribe(), 1),
        };
        tracing::info!(
            target: "claudette::relay",
            session = %session.id,
            device = %session.guest.device_name,
            "relayed session moved to a direct connection"
        );
        Ok(DirectStart {
            _detach: detach,
            session,
            attachment,
            events,
            dropped,
            server_name: self.server_name.clone(),
        })
    }
}

/// Detaches a direct transport from its session when dropped, however
/// its connection ends (served to the end, or cancelled between the
/// upgrade and serving), so the session always gets its grace period.
struct DetachOnDrop {
    registry: Arc<SessionRegistry>,
    session: Arc<LogicalSession>,
    generation: u64,
}

impl Drop for DetachOnDrop {
    fn drop(&mut self) {
        self.registry.detach(&self.session, self.generation);
    }
}

/// An accepted upgrade, ready to serve.
pub struct DirectStart {
    _detach: DetachOnDrop,
    session: Arc<LogicalSession>,
    attachment: Attachment,
    events: broadcast::Receiver<Value>,
    dropped: u64,
    server_name: String,
}

impl DirectStart {
    /// The `authenticate` result (§11.2).
    pub(crate) fn result(&self) -> Value {
        json!({
            "server_name": self.server_name,
            "session_id": self.session.id.to_string(),
            "resumed": true,
        })
    }
}

/// How a [`WsLink`] ends.
#[derive(Debug, Clone, Default)]
enum WsEnd {
    #[default]
    No,
    /// Flush what is queued, then close.
    Close,
    /// Drop what is queued and close.
    Abort,
    /// Send this as the last message (after what is queued, bounded), then
    /// close.
    Final(Value),
}

/// A direct socket as a [`SessionLink`]: a writer task drains a bounded
/// queue, so events never wait on a slow guest.
#[derive(Clone)]
struct WsLink {
    out: mpsc::Sender<Message>,
    end: Arc<watch::Sender<WsEnd>>,
    gone: watch::Receiver<bool>,
}

impl WsLink {
    fn finish(&self, how: WsEnd) {
        self.end.send_if_modified(|e| {
            let first = matches!(e, WsEnd::No);
            if first {
                *e = how;
            }
            first
        });
    }

    fn try_send(&self, value: &Value) -> Result<(), TrySendError> {
        let text = serde_json::to_string(value).unwrap_or_default();
        self.out
            .try_send(Message::Text(text.into()))
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => TrySendError::Full,
                mpsc::error::TrySendError::Closed(_) => {
                    TrySendError::Session(claudette::relay::session::SessionError::Closed)
                }
            })
    }
}

#[async_trait::async_trait]
impl SessionLink for WsLink {
    async fn respond(&self, value: &Value) {
        let text = serde_json::to_string(value).unwrap_or_default();
        let _ = self.out.send(Message::Text(text.into())).await;
    }

    fn try_event(&self, value: &Value) -> Result<(), TrySendError> {
        self.try_send(value)
    }

    fn try_role_notice(&self, role: Role) -> bool {
        self.try_send(&json!({"event": ROLE_CHANGED_EVENT, "payload": {"role": role.as_str()}}))
            .is_ok()
    }

    fn announce_role_at_start(&self) -> bool {
        true
    }

    fn end_with(&self, reason: &'static str) {
        self.finish(WsEnd::Final(json!({
            "event": SESSION_ENDED_EVENT,
            "payload": {"reason": claudette::relay::session::end_reason::wire(reason)},
        })));
    }

    fn announce_moved(&self) -> bool {
        // A direct socket that is replaced has no successor to point at.
        true
    }

    fn abort(&self) {
        self.finish(WsEnd::Abort);
    }

    async fn close(&self) {
        self.finish(WsEnd::Close);
    }

    async fn ended(&self) {
        let mut gone = self.gone.clone();
        let _ = gone.wait_for(|g| *g).await.map(|_| ());
    }
}

/// Send one message, counting its payload as the session's direct bytes
/// (#1130).
async fn write_all(writer: &Writer, msg: Message, bytes: &PathBytes) -> bool {
    if let Message::Text(t) = &msg {
        bytes.add_out(t.len());
    }
    writer.lock().await.send(msg).await.is_ok()
}

async fn write_loop(
    writer: Arc<Writer>,
    mut out: mpsc::Receiver<Message>,
    mut end: watch::Receiver<WsEnd>,
    gone: Arc<watch::Sender<bool>>,
    bytes: PathBytes,
) {
    loop {
        tokio::select! {
            biased;
            how = async { end.wait_for(|e| !matches!(e, WsEnd::No)).await.map(|h| h.clone()) } => {
                let how = how.unwrap_or(WsEnd::Abort);
                let _ = tokio::time::timeout(CLOSE_FLUSH, async {
                    if !matches!(how, WsEnd::Abort) {
                        while let Ok(msg) = out.try_recv() {
                            if !write_all(&writer, msg, &bytes).await {
                                return;
                            }
                        }
                    }
                    if let WsEnd::Final(v) = how {
                        let text = serde_json::to_string(&v).unwrap_or_default();
                        let _ = write_all(&writer, Message::Text(text.into()), &bytes).await;
                    }
                })
                .await;
                break;
            }
            msg = out.recv() => match msg {
                Some(m) => {
                    if !write_all(&writer, m, &bytes).await {
                        break;
                    }
                }
                None => break,
            },
        }
    }
    let _ = tokio::time::timeout(CLOSE_FLUSH, async {
        let mut w = writer.lock().await;
        let _ = w.send(Message::Close(None)).await;
        let _ = w.close().await;
    })
    .await;
    gone.send_replace(true);
}

async fn read_loop(
    mut read: Reader,
    requests: mpsc::Sender<Value>,
    out: mpsc::Sender<Message>,
    gone: Arc<watch::Sender<bool>>,
    bytes: PathBytes,
) {
    while let Some(msg) = read.next().await {
        if let Ok(Message::Text(text)) = &msg {
            bytes.add_in(text.len());
        }
        match msg {
            Ok(Message::Text(text)) => match serde_json::from_str::<Value>(&text) {
                Ok(request) => {
                    if requests.send(request).await.is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let err = json!({
                        "id": null,
                        "error": {"code": -32700, "message": format!("Parse error: {e}")}
                    });
                    let _ = out.try_send(Message::Text(err.to_string().into()));
                }
            },
            Ok(Message::Ping(data)) => {
                let _ = out.try_send(Message::Pong(data));
            }
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
    }
    gone.send_replace(true);
}

/// Serve an upgraded socket as its logical session until the socket
/// closes, the session ends or moves again, or the listener stops. The
/// session then starts its grace period (§11.4); its terminals are not
/// closed here.
pub(crate) async fn serve_direct(
    host: Arc<dyn RpcHost>,
    start: DirectStart,
    read: Reader,
    writer: Arc<Writer>,
    mut shutdown: watch::Receiver<bool>,
    addr: SocketAddr,
) {
    let DirectStart {
        _detach: detach,
        session,
        attachment,
        events,
        dropped,
        ..
    } = start;
    let (out_tx, out_rx) = mpsc::channel(OUTBOUND_QUEUE);
    let (req_tx, req_rx) = mpsc::channel(INBOUND_QUEUE);
    let (end_tx, end_rx) = watch::channel(WsEnd::No);
    let gone = Arc::new(watch::channel(false).0);
    let link = WsLink {
        out: out_tx.clone(),
        end: Arc::new(end_tx),
        gone: gone.subscribe(),
    };
    let bytes = session.path_meter().bytes(RelayPathKind::Direct);
    let writer_task = tokio::spawn(write_loop(
        writer,
        out_rx,
        end_rx,
        Arc::clone(&gone),
        bytes.clone(),
    ));
    let reader_task = tokio::spawn(read_loop(read, req_tx, out_tx, Arc::clone(&gone), bytes));
    tracing::info!(target: "claudette::ws", peer = %addr, session = %session.id, "serving a relayed session directly");
    tokio::select! {
        _ = serve_link(
            Arc::clone(&host),
            Arc::clone(&session),
            attachment,
            link.clone(),
            req_rx,
            events,
            dropped,
        ) => {}
        _ = crate::ws::stopped(&mut shutdown) => link.abort(),
    }
    let _ = tokio::time::timeout(CLOSE_FLUSH * 2, writer_task).await;
    reader_task.abort();
    drop(detach);
    tracing::info!(target: "claudette::ws", peer = %addr, session = %session.id, "direct connection closed");
}

/// Where a [`DirectListener`] binds and what it offers.
#[derive(Debug, Clone)]
pub struct DirectListenerConfig {
    /// `0` picks a free port for each address.
    pub port: u16,
    /// Where `cert.pem` / `key.pem` live (shared with "Share this
    /// machine", so both present the same certificate).
    pub tls_dir: PathBuf,
    /// Addresses to offer (and bind) instead of this machine's LAN
    /// addresses (tests).
    pub candidates: Option<Vec<IpAddr>>,
    /// How often a running listener checks whether it is still needed. It
    /// stops once no session holds a live upgrade token or a direct
    /// connection, and nothing was offered for this long.
    pub idle_check: Duration,
    /// Tests only: pause the idle task once, after it decided to stop and
    /// before it stops.
    #[doc(hidden)]
    pub idle_gate: Option<Arc<IdleGate>>,
}

/// A one-shot pause in the listener's idle stop, between its decision and
/// the shutdown (tests).
#[doc(hidden)]
#[derive(Debug)]
pub struct IdleGate {
    armed: std::sync::atomic::AtomicBool,
    reached: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
}

impl Default for IdleGate {
    fn default() -> Self {
        Self {
            armed: std::sync::atomic::AtomicBool::new(true),
            reached: tokio::sync::Semaphore::new(0),
            release: tokio::sync::Semaphore::new(0),
        }
    }
}

impl IdleGate {
    /// Resolves once the idle task has decided to stop and is paused.
    pub async fn reached(&self) {
        let _ = self.reached.acquire().await.map(|p| p.forget());
    }

    /// Let the paused idle task stop the listener.
    pub fn release(&self) {
        self.release.add_permits(1);
    }

    async fn pass(&self) {
        if self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.reached.add_permits(1);
            let _ = self.release.acquire().await.map(|p| p.forget());
        }
    }
}

impl Default for DirectListenerConfig {
    fn default() -> Self {
        Self {
            port: 0,
            tls_dir: crate::config_dir(),
            candidates: None,
            idle_check: Duration::from_secs(30),
            idle_gate: None,
        }
    }
}

struct Running {
    /// The addresses bound, each with its own port.
    bound: Vec<SocketAddr>,
    fingerprint: [u8; 32],
    shutdown: Arc<watch::Sender<bool>>,
    accept_tasks: Vec<tokio::task::JoinHandle<()>>,
    idle_task: tokio::task::JoinHandle<()>,
    conn: crate::ws::ConnectionContext,
    acceptor: tokio_rustls::TlsAcceptor,
    /// When the last offer went out. The idle task holds this lock from
    /// its check to its shutdown, and an offer stamps it under the lock,
    /// so an offer never goes out for a listener that is stopping.
    last_offer: Arc<tokio::sync::Mutex<tokio::time::Instant>>,
}

impl Running {
    fn stopped(&self) -> bool {
        *self.shutdown.borrow() || self.idle_task.is_finished()
    }

    /// Bind `ip` and accept on it. Only the addresses offered are bound,
    /// never the wildcard.
    async fn bind(&mut self, ip: IpAddr, port: u16) -> Result<(), String> {
        let listener = tokio::net::TcpListener::bind(SocketAddr::new(ip, port))
            .await
            .map_err(|e| format!("bind: {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        self.accept_tasks.push(tokio::spawn(crate::accept_loop(
            listener,
            self.acceptor.clone(),
            self.conn.clone(),
            self.shutdown.subscribe(),
        )));
        self.bound.push(addr);
        Ok(())
    }

    async fn stop(self) {
        self.shutdown.send_replace(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            for t in self.accept_tasks {
                let _ = t.await;
            }
        })
        .await;
        self.idle_task.abort();
    }
}

/// The relay-mode WSS listener, started on first use and stopped again
/// when idle.
pub struct DirectListener {
    host: Arc<dyn RpcHost>,
    server_name: String,
    config: DirectListenerConfig,
    running: tokio::sync::Mutex<Option<Running>>,
}

impl DirectListener {
    pub fn new(host: Arc<dyn RpcHost>, server_name: String, config: DirectListenerConfig) -> Self {
        Self {
            host,
            server_name,
            config,
            running: tokio::sync::Mutex::new(None),
        }
    }

    /// The first bound port while the listener runs.
    pub async fn port(&self) -> Option<u16> {
        self.addresses().await.first().map(SocketAddr::port)
    }

    /// The bound addresses while the listener runs.
    pub async fn addresses(&self) -> Vec<SocketAddr> {
        self.running
            .lock()
            .await
            .as_ref()
            .filter(|r| !r.stopped())
            .map(|r| r.bound.clone())
            .unwrap_or_default()
    }

    /// Stop listening and close every direct connection. Idempotent.
    pub async fn stop(&self) {
        let running = self.running.lock().await.take();
        if let Some(r) = running {
            r.stop().await;
        }
    }

    fn offered(&self) -> Vec<IpAddr> {
        // Read each time, so an offer after a network change carries the
        // current addresses.
        let mut ips = match &self.config.candidates {
            Some(fixed) => fixed.clone(),
            None => local_addresses(),
        };
        ips.truncate(claudette::relay::session::direct::MAX_CANDIDATES);
        ips
    }

    async fn start(&self, ctx: &DirectContext, ips: &[IpAddr]) -> Result<Running, String> {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let (tls, fingerprint) = crate::tls::load_or_generate_tls_pinned(&self.config.tls_dir)
            .map_err(|e| e.to_string())?;
        let (shutdown, shutdown_rx) = watch::channel(false);
        let shutdown = Arc::new(shutdown);
        let conn = crate::ws::ConnectionContext {
            host: Arc::clone(&self.host),
            pairing: None,
            relay: Some(Arc::new(RelayUpgrades::new(
                ctx.clone(),
                fingerprint,
                self.server_name.clone(),
            ))),
            shutdown: shutdown_rx.clone(),
        };
        let last_offer = Arc::new(tokio::sync::Mutex::new(tokio::time::Instant::now()));
        let idle_task = tokio::spawn(stop_when_idle(
            Arc::clone(&ctx.registry),
            Arc::clone(&last_offer),
            self.config.idle_check,
            Arc::clone(&shutdown),
            self.config.idle_gate.clone(),
        ));
        let mut running = Running {
            bound: Vec::new(),
            fingerprint,
            shutdown,
            accept_tasks: Vec::new(),
            idle_task,
            conn,
            acceptor: tokio_rustls::TlsAcceptor::from(tls),
            last_offer,
        };
        for ip in ips {
            if let Err(e) = running.bind(*ip, self.config.port).await {
                tracing::debug!(target: "claudette::relay", error = %e, "direct connections: an address could not be bound");
            }
        }
        if running.bound.is_empty() {
            running.stop().await;
            return Err("no address could be bound".into());
        }
        tracing::info!(target: "claudette::relay", addresses = running.bound.len(), "direct connections: listening");
        Ok(running)
    }
}

/// Stop the listener once nothing can use it: no live upgrade token, no
/// direct connection, and no offer within the last `every`.
async fn stop_when_idle(
    registry: Arc<SessionRegistry>,
    last_offer: Arc<tokio::sync::Mutex<tokio::time::Instant>>,
    every: Duration,
    shutdown: Arc<watch::Sender<bool>>,
    gate: Option<Arc<IdleGate>>,
) {
    let mut stop = shutdown.subscribe();
    loop {
        tokio::select! {
            _ = tokio::time::sleep(every) => {}
            _ = crate::ws::stopped(&mut stop) => return,
        }
        // Held from the check to the shutdown: an offer stamped after the
        // check waits here, then sees the listener stopped and restarts it.
        let offered = last_offer.lock().await;
        if offered.elapsed() < every
            || registry.upgrade_tokens().any_live()
            || registry.has_direct_attachment()
        {
            continue;
        }
        if let Some(gate) = &gate {
            gate.pass().await;
        }
        tracing::info!(target: "claudette::relay", "direct connections: idle, listener stopped");
        shutdown.send_replace(true);
        drop(offered);
        return;
    }
}

#[async_trait::async_trait]
impl DirectOffer for DirectListener {
    async fn endpoint(&self, ctx: &DirectContext) -> Option<DirectEndpoint> {
        let ips = self.offered();
        if ips.is_empty() {
            return None;
        }
        let mut running = self.running.lock().await;
        // Twice at most: a listener that stopped while this offer was
        // being stamped is started again once.
        let mut live = false;
        for _ in 0..2 {
            if running.as_ref().is_some_and(Running::stopped)
                && let Some(r) = running.take()
            {
                r.stop().await;
            }
            if running.is_none() {
                match self.start(ctx, &ips).await {
                    Ok(r) => *running = Some(r),
                    Err(e) => {
                        tracing::warn!(target: "claudette::relay", error = %e, "direct connections: listener did not start; sessions stay on the relay");
                        return None;
                    }
                }
            }
            let r = running.as_ref()?;
            // Stamped under the lock the idle task holds from its check to
            // its shutdown: either it sees this offer and keeps running,
            // or it has already stopped and this loop starts it again.
            let mut at = r.last_offer.lock().await;
            *at = tokio::time::Instant::now();
            if !r.stopped() {
                live = true;
                break;
            }
        }
        if !live {
            return None;
        }
        let r = running.as_mut()?;
        // An address that appeared since the listener started.
        for ip in &ips {
            if !r.bound.iter().any(|a| a.ip() == *ip)
                && let Err(e) = r.bind(*ip, self.config.port).await
            {
                tracing::debug!(target: "claudette::relay", error = %e, "direct connections: an address could not be bound");
            }
        }
        let candidates: Vec<Candidate> = ips
            .iter()
            .filter_map(|ip| r.bound.iter().find(|a| a.ip() == *ip))
            .map(|a| Candidate {
                host: a.ip().to_string(),
                port: a.port(),
            })
            .collect();
        if candidates.is_empty() {
            return None;
        }
        Some(DirectEndpoint {
            candidates,
            cert_fingerprint: r.fingerprint,
        })
    }
}

/// This machine's IPv4 LAN addresses, private ranges first. Loopback and
/// link-local addresses are left out: a guest on another machine cannot
/// use them. IPv6 is left out, like the "Share this machine" server.
/// Reading interfaces sends nothing on the network.
fn local_addresses() -> Vec<IpAddr> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut v4: Vec<Ipv4Addr> = ifaces
        .iter()
        .filter(|i| !i.is_loopback() && !i.is_link_local())
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) if !ip.is_unspecified() && !ip.is_multicast() => Some(ip),
            _ => None,
        })
        .collect();
    // Sorted fully so equal addresses are adjacent for `dedup`.
    v4.sort_by_key(|ip| (!ip.is_private(), *ip));
    v4.dedup();
    v4.into_iter().map(IpAddr::V4).collect()
}
