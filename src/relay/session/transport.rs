//! [`RelayTransport`]: the guest's [`Transport`] over a relayed session.
//!
//! It carries the unchanged JSON-RPC envelope (§10.4) and behaves like
//! [`crate::transport::ws::WebSocketTransport`]: request ids, a request
//! backstop, events on a broadcast channel, the `-3` error for requests
//! outstanding when the session ends, and a `closed` watch.
//!
//! The host's `session_ended` and `role_changed` controls are surfaced as
//! the events a direct transport carries for them (§11.5), so a client
//! handles both transports alike. When the relay closed the pipe because
//! this device was revoked, the host's reason cannot arrive; the transport
//! then raises the same event itself, with the reason `own_access` derives
//! (#1148). Every client reads the end reason here and nowhere else.
//!
//! **Direct upgrade (§11.2, §11.3).** When the host sends
//! `direct_candidates` inside Noise and this guest allows direct
//! connections, the transport probes the candidates with the certificate
//! fingerprint pinned and authenticates the winner with a signed proof
//! ([`super::direct`]). On success it cuts over:
//!
//! - new requests go to the direct socket; responses to requests sent on
//!   the pipe still arrive on the pipe;
//! - events from the direct socket are buffered (up to
//!   [`GUEST_EVENT_BUFFER`]) until the pipe's `transport_moved`, so they
//!   follow the pipe's last event in order. If the pipe ends first, the
//!   gap is reported as `server-events-dropped` and the buffer is
//!   delivered;
//! - the pipe is closed once `transport_moved` arrived and no pipe request
//!   is outstanding, or after `cutover_drain` (plus one `request` timeout
//!   while requests are still outstanding then).
//!
//! Any failure leaves the session on the pipe. [`Transport::closed`] and
//! [`Transport::is_connected`] describe the logical session: it closes
//! when the transport carrying it does.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot, watch};
use uuid::Uuid;

use super::direct::{
    DIRECT_CANDIDATES, DirectCandidates, GUEST_EVENT_BUFFER, TRANSPORT_MOVED, TransportPath,
    Upgraded, upgrade,
};
use super::engine::{Inbound, SecureChannel};
use super::own_access::OwnAccessWatch;
use super::{ROLE_CHANGED_EVENT, SESSION_ENDED_EVENT, SessionTimings};
use crate::device_identity::DeviceIdentity;
use crate::relay::path_stats::{PathMeter, PathStatsRecorder, RelayPathKind};
use crate::remote_access::Role;
use crate::transport::ws::WebSocketTransport;
use crate::transport::{EVENTS_DROPPED_EVENT, ServerEvent, Transport};

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

/// What a guest needs to upgrade: its identity (to sign the proof) and
/// the host it is connected to.
pub(crate) struct GuestDirect {
    pub identity: Arc<DeviceIdentity>,
    pub host_device_id: [u8; 32],
}

/// Where the cutover stands, as the pipe reader sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cutover {
    /// The pipe is open and has not said `transport_moved`.
    Waiting,
    /// The pipe carried `transport_moved`: it has no more events.
    Moved,
    /// The pipe ended without `transport_moved`: events may be missing.
    PipeLost,
}

#[derive(Default)]
struct Route {
    pipe_open: bool,
    direct: Option<Arc<WebSocketTransport>>,
    closed: bool,
}

/// State shared by the transport and its tasks.
struct Shared {
    channel: SecureChannel,
    /// Requests sent on the pipe.
    pending: Pending,
    pipe_connected: AtomicBool,
    event_tx: broadcast::Sender<ServerEvent>,
    route: std::sync::Mutex<Route>,
    closed_tx: watch::Sender<bool>,
    role_tx: watch::Sender<Option<Role>>,
    ended_reason: std::sync::Mutex<Option<String>>,
    path_tx: watch::Sender<TransportPath>,
    cutover: watch::Sender<Cutover>,
    session_id: Uuid,
    timings: SessionTimings,
    tasks: std::sync::Mutex<Vec<tokio::task::AbortHandle>>,
    /// A direct upgrade is being attempted.
    attempting: AtomicBool,
    /// Which path the session runs on, for how long, and its bytes
    /// (#1130).
    meter: Arc<PathMeter>,
}

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Shared {
    fn direct(&self) -> Option<Arc<WebSocketTransport>> {
        lock(&self.route).direct.clone()
    }

    /// The logical session is over: say so once.
    fn finish(&self) {
        {
            let mut r = lock(&self.route);
            if r.closed {
                return;
            }
            r.closed = true;
        }
        self.meter.close();
        let _ = self.closed_tx.send(true);
    }

    fn set_ended(&self, reason: &str) {
        *lock(&self.ended_reason) = Some(reason.to_string());
    }

    /// The session ended for `reason`: keep it and raise the event.
    fn announce_end(&self, reason: &str) {
        self.set_ended(reason);
        let _ = self.event_tx.send(ServerEvent {
            event: SESSION_ENDED_EVENT.into(),
            payload: json!({"reason": reason}),
        });
    }

    /// No reason yet and not closed on this side.
    fn end_unexplained(&self) -> bool {
        !lock(&self.route).closed && lock(&self.ended_reason).is_none()
    }

    /// The pipe that carried the session is gone. If the host did not say
    /// why, ask what the relay said about this device's own access.
    async fn explain_pipe_end(&self, access: &mut OwnAccessWatch) {
        if !self.end_unexplained() {
            return;
        }
        let Some(pipe) = self.channel.ended().borrow().clone() else {
            return;
        };
        let reason = access.end_reason(&pipe, self.timings.revoked_settle).await;
        if let Some(reason) = reason
            && self.end_unexplained()
        {
            self.announce_end(reason);
        }
    }

    /// Deliver an event, applying the session notices a direct transport
    /// carries as events (§11.5).
    fn deliver(&self, event: ServerEvent) {
        match event.event.as_str() {
            SESSION_ENDED_EVENT => {
                let reason = event
                    .payload
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("ended_by_host");
                self.set_ended(reason);
            }
            ROLE_CHANGED_EVENT => {
                if let Some(r) = event
                    .payload
                    .get("role")
                    .and_then(Value::as_str)
                    .and_then(|r| r.parse::<Role>().ok())
                {
                    // A direct socket restates the role when it starts:
                    // only a real change wakes the watchers.
                    self.role_tx.send_if_modified(|cur| {
                        let changed = *cur != Some(r);
                        *cur = Some(r);
                        changed
                    });
                }
            }
            _ => {}
        }
        let _ = self.event_tx.send(event);
    }

    fn report_dropped(&self, skipped: u64) {
        let _ = self.event_tx.send(ServerEvent {
            event: EVENTS_DROPPED_EVENT.into(),
            payload: json!({ "skipped": skipped }),
        });
    }

    /// Close the pipe once it has nothing left to carry: the session moved
    /// and every request sent on it was answered (§11.3 step 4).
    async fn close_pipe_if_drained(&self) {
        if *self.cutover.borrow() != Cutover::Moved || self.direct().is_none() {
            return;
        }
        if self.pending.lock().await.is_empty() {
            self.channel.close().await;
        }
    }

    /// The host moved the session (`transport_moved`) but this side holds
    /// no direct socket and is not getting one: the pipe carries no more
    /// events. Close it, so the session closes and the caller resumes
    /// (§11.4) instead of waiting out the host's drain window.
    async fn abandon_if_moved_without_direct(&self) {
        if *self.cutover.borrow() == Cutover::Moved
            && self.direct().is_none()
            && !self.attempting.load(Ordering::SeqCst)
        {
            tracing::info!(target: "claudette::relay", session = %self.session_id, "the host moved the session but the direct socket was lost; closing to resume");
            self.channel.close().await;
        }
    }

    fn track(&self, task: &tokio::task::JoinHandle<()>) {
        lock(&self.tasks).push(task.abort_handle());
    }
}

/// A guest's connection to a host through the relay.
pub struct RelayTransport {
    shared: Arc<Shared>,
    next_id: AtomicU64,
    closed_rx: watch::Receiver<bool>,
    resumed: bool,
    server_name: String,
    role: watch::Receiver<Option<Role>>,
    path: watch::Receiver<TransportPath>,
    host_offers_direct: bool,
}

impl Drop for RelayTransport {
    fn drop(&mut self) {
        self.shared.meter.close();
        for t in lock(&self.shared.tasks).drain(..) {
            t.abort();
        }
        // A direct socket's reader outlives the transport object; close it
        // so the host sees the guest leave now (and starts the grace
        // period) instead of at the liveness timeout.
        if let Some(ws) = self.shared.direct()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move {
                let _ = ws.close().await;
            });
        }
    }
}

impl std::fmt::Debug for RelayTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayTransport")
            .field("session_id", &self.shared.session_id)
            .field("server_name", &self.server_name)
            .field("path", &*self.path.borrow())
            .finish_non_exhaustive()
    }
}

impl RelayTransport {
    /// Wrap a session whose hellos were exchanged. `host_hello` is the
    /// host's hello. With `direct`, the transport upgrades when the host
    /// sends candidates.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        channel: SecureChannel,
        inbound: mpsc::Receiver<Inbound>,
        host_hello: &Value,
        session_id: Uuid,
        timings: SessionTimings,
        direct: Option<GuestDirect>,
        meter: Arc<PathMeter>,
        access: OwnAccessWatch,
    ) -> Self {
        meter.enter(RelayPathKind::Pipe);
        let (event_tx, _) = broadcast::channel(256);
        let (closed_tx, closed_rx) = watch::channel(false);
        let role = host_hello
            .get("role")
            .and_then(Value::as_str)
            .and_then(|r| r.parse::<Role>().ok());
        let (role_tx, role_rx) = watch::channel(role);
        let (path_tx, path_rx) = watch::channel(TransportPath::Pipe);
        let shared = Arc::new(Shared {
            channel,
            pending: Arc::new(Mutex::new(HashMap::new())),
            pipe_connected: AtomicBool::new(true),
            event_tx,
            route: std::sync::Mutex::new(Route {
                pipe_open: true,
                ..Route::default()
            }),
            closed_tx,
            role_tx,
            ended_reason: std::sync::Mutex::new(None),
            path_tx,
            cutover: watch::channel(Cutover::Waiting).0,
            session_id,
            timings,
            tasks: std::sync::Mutex::new(Vec::new()),
            attempting: AtomicBool::new(false),
            meter,
        });
        let upgrades = direct.map(|d| {
            let (tx, rx) = mpsc::channel(1);
            let task = tokio::spawn(upgrader(Arc::clone(&shared), d, rx));
            shared.track(&task);
            tx
        });
        let reader = tokio::spawn(read_loop(Arc::clone(&shared), inbound, upgrades, access));
        shared.track(&reader);
        Self {
            shared,
            next_id: AtomicU64::new(1),
            closed_rx,
            resumed: host_hello.get("resumed").and_then(Value::as_bool) == Some(true),
            server_name: host_hello
                .get("server_name")
                .and_then(Value::as_str)
                .unwrap_or("Unknown")
                .to_string(),
            role: role_rx,
            path: path_rx,
            host_offers_direct: super::direct::hello_has(host_hello, super::direct::DIRECT_WSS),
        }
    }

    /// The logical session id: pass it as `resume_session_id` to resume
    /// within the host's grace period after this transport drops.
    pub fn session_id(&self) -> Uuid {
        self.shared.session_id
    }

    /// Whether the host resumed an existing logical session.
    pub fn resumed(&self) -> bool {
        self.resumed
    }

    /// The host's self-asserted name (for logs; show the verified device
    /// name from the log instead).
    pub fn server_name(&self) -> &str {
        &self.server_name
    }

    /// The role the host says this device holds (informational; the host
    /// enforces it).
    pub fn role(&self) -> watch::Receiver<Option<Role>> {
        self.role.clone()
    }

    /// As if the host's `session_ended` had just been read, with the pipe
    /// still to close.
    #[cfg(test)]
    pub(super) fn host_ended_for_test(&self, reason: &str) {
        self.shared.announce_end(reason);
    }

    /// Why the session ended (`end_reason`), once the host said so or the
    /// relay cut this device off as revoked (its word only: §6.5).
    pub fn ended_reason(&self) -> Option<String> {
        lock(&self.shared.ended_reason).clone()
    }

    /// Whether the host's hello offered direct connections (`direct_wss`,
    /// §11). Advisory: the upgrade still needs the guest and relay to
    /// agree.
    pub fn host_offers_direct(&self) -> bool {
        self.host_offers_direct
    }

    /// The transport new requests go on: the relay pipe, or direct WSS
    /// after an upgrade.
    pub fn path(&self) -> watch::Receiver<TransportPath> {
        self.path.clone()
    }

    /// Keep this session's path counters through `recorder` (#1130),
    /// including what was counted since it connected.
    pub fn record_paths(&self, recorder: &PathStatsRecorder) {
        self.shared.meter.record_to(recorder);
    }

    /// The session's path counters.
    pub fn path_meter(&self) -> &Arc<PathMeter> {
        &self.shared.meter
    }
}

async fn read_loop(
    shared: Arc<Shared>,
    mut inbound: mpsc::Receiver<Inbound>,
    upgrades: Option<mpsc::Sender<Value>>,
    mut access: OwnAccessWatch,
) {
    while let Some(msg) = inbound.recv().await {
        match msg {
            Inbound::Message(value) => {
                if let Some(id) = value.get("id").filter(|v| !v.is_null()) {
                    if let Some(id) = id.as_u64()
                        && let Some(tx) = shared.pending.lock().await.remove(&id)
                    {
                        let _ = tx.send(value);
                    }
                    shared.close_pipe_if_drained().await;
                } else if value.get("event").is_some()
                    && let Ok(event) = serde_json::from_value::<ServerEvent>(value)
                {
                    let _ = shared.event_tx.send(event);
                }
            }
            Inbound::Control(c) => match c.get("type").and_then(Value::as_str) {
                Some("role_changed") => {
                    let role = c.get("role").and_then(Value::as_str).unwrap_or_default();
                    if let Ok(r) = role.parse::<Role>() {
                        let _ = shared.role_tx.send(Some(r));
                    }
                    let _ = shared.event_tx.send(ServerEvent {
                        event: ROLE_CHANGED_EVENT.into(),
                        payload: json!({"role": role}),
                    });
                }
                Some("session_ended") => {
                    let reason = c
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("ended_by_host");
                    shared.announce_end(reason);
                    shared.channel.close().await;
                }
                Some(DIRECT_CANDIDATES) => {
                    // Every offer received counts, before the probe
                    // throttle drops any (the host counts each it sends).
                    shared.meter.upgrade_offered();
                    // Only the latest offer matters; one being probed
                    // already holds the slot.
                    if let Some(tx) = &upgrades {
                        let _ = tx.try_send(c);
                    }
                }
                Some(TRANSPORT_MOVED) => {
                    shared.cutover.send_replace(Cutover::Moved);
                    shared.close_pipe_if_drained().await;
                    shared.abandon_if_moved_without_direct().await;
                }
                Some("error") => {
                    let code = c.get("code").and_then(Value::as_str).unwrap_or("");
                    tracing::warn!(target: "claudette::relay", code, "host reported a session error");
                }
                // `iroh_candidates` (phase 4) and unknown types are
                // ignored.
                _ => {}
            },
        }
    }
    shared.pipe_connected.store(false, Ordering::Relaxed);
    let mut pending = shared.pending.lock().await;
    for (_, tx) in pending.drain() {
        let _ = tx.send(json!({
            "error": {
                "code": -3,
                "message": "Connection closed before the server responded; \
                            the request may still have completed"
            }
        }));
    }
    drop(pending);
    shared.cutover.send_if_modified(|c| {
        let lost = *c == Cutover::Waiting;
        if lost {
            *c = Cutover::PipeLost;
        }
        lost
    });
    let on_pipe = {
        let mut r = lock(&shared.route);
        r.pipe_open = false;
        r.direct.is_none()
    };
    if on_pipe {
        // Before `finish`: a client may stop reading events at `closed`.
        shared.explain_pipe_end(&mut access).await;
        shared.finish();
    }
}

/// Probe each `direct_candidates` the host sends, at most once per
/// `probe_interval` (§11.4), until one upgrade succeeds.
async fn upgrader(shared: Arc<Shared>, direct: GuestDirect, mut offers: mpsc::Receiver<Value>) {
    let mut last: Option<tokio::time::Instant> = None;
    while let Some(control) = offers.recv().await {
        {
            let r = lock(&shared.route);
            if r.closed || !r.pipe_open || r.direct.is_some() {
                continue;
            }
        }
        if last.is_some_and(|t| t.elapsed() < shared.timings.probe_interval) {
            continue;
        }
        let offer = match DirectCandidates::parse(&control) {
            Ok(o) => o,
            Err(e) => {
                tracing::info!(target: "claudette::relay", error = %e, "ignoring malformed direct candidates");
                continue;
            }
        };
        last = Some(tokio::time::Instant::now());
        shared.attempting.store(true, Ordering::SeqCst);
        shared.meter.upgrade_attempted();
        let attempt = upgrade(
            &direct.identity,
            &direct.host_device_id,
            shared.session_id,
            &offer,
            &shared.timings,
        )
        .await;
        let committed = match attempt {
            Ok(upgraded) => commit(&shared, upgraded).await,
            Err(e) => {
                tracing::info!(target: "claudette::relay", session = %shared.session_id, error = %e, "no direct path; staying on the relay");
                false
            }
        };
        shared.attempting.store(false, Ordering::SeqCst);
        if !committed {
            // Stays on the pipe. Only the outcome is kept: an error can
            // name a host and port.
            shared.meter.upgrade_failed();
        }
        if committed {
            tracing::info!(target: "claudette::relay", session = %shared.session_id, "relayed session moved to a direct connection");
            return;
        }
        shared.abandon_if_moved_without_direct().await;
    }
}

/// Make an authenticated direct socket the session's transport. `false`
/// when the session ended meanwhile (the socket is closed).
async fn commit(shared: &Arc<Shared>, upgraded: Upgraded) -> bool {
    let Upgraded { transport, events } = upgraded;
    let ws = Arc::new(transport);
    let taken = {
        let mut r = lock(&shared.route);
        if r.closed || !r.pipe_open {
            false
        } else {
            r.direct = Some(Arc::clone(&ws));
            true
        }
    };
    if !taken {
        let _ = ws.close().await;
        return false;
    }
    let _ = shared.path_tx.send(TransportPath::Direct);
    ws.count_bytes(shared.meter.bytes(RelayPathKind::Direct));
    shared.meter.upgrade_succeeded(RelayPathKind::Direct);
    let pump_task = tokio::spawn(pump(Arc::clone(shared), Arc::clone(&ws), events));
    shared.track(&pump_task);
    // The pipe closes once drained. Past the drain window, requests still
    // outstanding get one request timeout more (as on the host); whatever
    // is left then fails with -3.
    let drain = {
        let shared = Arc::clone(shared);
        tokio::spawn(async move {
            tokio::time::sleep(shared.timings.cutover_drain).await;
            if !shared.pending.lock().await.is_empty() {
                tokio::time::sleep(shared.timings.request).await;
            }
            shared.channel.close().await;
        })
    };
    shared.track(&drain);
    shared.close_pipe_if_drained().await;
    true
}

/// Carry the direct socket's events: buffered until the pipe has said
/// `transport_moved` (or ended), then live (§11.3 step 3).
async fn pump(
    shared: Arc<Shared>,
    ws: Arc<WebSocketTransport>,
    mut events: broadcast::Receiver<ServerEvent>,
) {
    let mut cutover = shared.cutover.subscribe();
    let mut closed = ws.closed();
    let mut buffer: VecDeque<ServerEvent> = VecDeque::new();
    let mut missed: u64 = 0;
    let mut live = false;
    let flush = |buffer: &mut VecDeque<ServerEvent>, missed: &mut u64| {
        if *missed > 0 {
            shared.report_dropped(*missed);
            *missed = 0;
        }
        for e in buffer.drain(..) {
            shared.deliver(e);
        }
    };
    loop {
        if !live {
            let state = *cutover.borrow_and_update();
            if state != Cutover::Waiting {
                if state == Cutover::PipeLost {
                    // Events between the pipe's last frame and the
                    // cutover may be gone: resync from snapshots.
                    missed = missed.max(1);
                }
                flush(&mut buffer, &mut missed);
                live = true;
            }
        }
        tokio::select! {
            biased;
            event = events.recv() => match event {
                Ok(e) if live => shared.deliver(e),
                Ok(e) => {
                    if buffer.len() < GUEST_EVENT_BUFFER {
                        buffer.push_back(e);
                    } else {
                        missed += 1;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    if live {
                        shared.report_dropped(n);
                    } else {
                        missed += n;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            changed = cutover.changed(), if !live => {
                if changed.is_err() {
                    break;
                }
            }
            _ = async { closed.wait_for(|c| *c).await.map(|_| ()) } => {
                // What arrived before the close still counts.
                while let Ok(e) = events.try_recv() {
                    buffer.push_back(e);
                }
                break;
            }
        }
    }
    if !live {
        // The direct socket ended before the pipe moved: whatever the
        // pipe missed is unknown.
        missed = missed.max(1);
    }
    flush(&mut buffer, &mut missed);
    shared.channel.close().await;
    shared.finish();
}

#[async_trait::async_trait]
impl Transport for RelayTransport {
    async fn send(&self, request: Value) -> Result<Value, String> {
        if let Some(direct) = self.shared.direct() {
            return direct.send(request).await;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut req = request;
        if let Some(obj) = req.as_object_mut() {
            obj.insert("id".to_string(), json!(id));
        }
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.shared.pending.lock().await;
            // A cutover that committed since the check above closes the
            // pipe once `pending` is empty: go direct instead.
            if let Some(direct) = self.shared.direct() {
                drop(pending);
                let mut req = req;
                if let Some(obj) = req.as_object_mut() {
                    obj.remove("id");
                }
                return direct.send(req).await;
            }
            // Under the lock the reader drains with, after clearing
            // `pipe_connected`: a request is either drained or refused.
            if !self.shared.pipe_connected.load(Ordering::Relaxed) {
                return Err("Connection closed".to_string());
            }
            pending.insert(id, tx);
        }
        if let Err(e) = self.shared.channel.send_json(&req).await {
            self.shared.pending.lock().await.remove(&id);
            return Err(format!("Failed to send: {e}"));
        }
        match tokio::time::timeout(self.shared.timings.request, rx).await {
            Ok(response) => response.map_err(|_| "Response channel closed".to_string()),
            Err(_) => {
                self.shared.pending.lock().await.remove(&id);
                Err(format!(
                    "No response from the server within {}s; it may still have \
                     completed the request",
                    self.shared.timings.request.as_secs()
                ))
            }
        }
    }

    fn event_stream(&self) -> broadcast::Receiver<ServerEvent> {
        self.shared.event_tx.subscribe()
    }

    async fn close(&self) -> Result<(), String> {
        self.shared.channel.close().await;
        if let Some(direct) = self.shared.direct() {
            let _ = direct.close().await;
        }
        self.shared.pipe_connected.store(false, Ordering::Relaxed);
        self.shared.finish();
        Ok(())
    }

    fn is_connected(&self) -> bool {
        !*self.closed_rx.borrow()
    }

    fn closed(&self) -> watch::Receiver<bool> {
        self.closed_rx.clone()
    }
}
