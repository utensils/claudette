//! Relayed sessions served through an [`RpcHost`] (`relay/PROTOCOL.md`
//! §10, §11; issue #1119).
//!
//! The session layer (Noise, logical sessions, the connect flows) lives in
//! [`claudette::relay::session`]. This module is the part that needs a
//! host: every request on a relayed session goes through the same
//! role checks as a paired WSS connection ([`crate::host::authorize_call`]), with the caller built
//! from the session's *current* role, and every event goes through the
//! same per-role filter. Events come from the host's own bus, which both
//! hosts already redact for remote clients (no shell environment, argv
//! stripped), so a relayed guest receives exactly what a paired one does.
//!
//! Terminals belong to the logical session, not the transport: they
//! survive a dropped pipe for the grace period and close when the session
//! ends ([`SessionServer::close_ptys`]).

use std::path::Path;
use std::sync::Arc;

use claudette::db::Database;
use claudette::model::capabilities;
use claudette::relay::grants::{GrantsAccess, PersonGrants};
use claudette::relay::push::{WAKE_MIN_INTERVAL, WakeSink, WakeWatcher, run_wake_watcher};
use claudette::relay::session::direct::TRANSPORT_MOVED;
use claudette::relay::session::{
    AcceptorConfig, AcceptorHandle, AttachSignal, Attachment, EventHandoff, Inbound,
    LogicalSession, SecureChannel, SessionServer, SessionTimings, Signaling, TrySendError,
    run_acceptor,
};
use claudette::relay::session::{GuestAccess, JoinApprovals};
use claudette::relay::{RelayClient, RelayDeps, RelayError, RelaySettings};
use claudette::remote_access::scope::Scope;
use claudette::remote_access::{self, CallerContext, Role};
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast, mpsc};

use crate::handler;
use crate::host::{RpcHost, authorize_session_call, scoped_result};
use crate::relay_direct::{DirectListener, DirectListenerConfig};

/// The error a host answers `authenticate` and `revoke_session` with
/// inside a relayed session: the Noise session is the authentication, and
/// a guest ends it by closing the pipe (§10.4).
pub const NOT_ON_RELAYED_SESSIONS: &str = "not available on relayed sessions";

/// The error a request gets when it arrives after its session ended.
pub const SESSION_ENDED_MESSAGE: &str = "the relayed session ended";

/// Most requests of one relayed session running at once. Past this the
/// session stops reading, so backpressure reaches the guest through the
/// pipe instead of spawning without bound.
pub const MAX_IN_FLIGHT_REQUESTS: usize = 32;

/// [`SessionServer`] over an [`RpcHost`].
pub struct RpcSessionServer {
    host: Arc<dyn RpcHost>,
}

impl RpcSessionServer {
    pub fn new(host: Arc<dyn RpcHost>) -> Self {
        Self { host }
    }
}

#[async_trait::async_trait]
impl SessionServer for RpcSessionServer {
    async fn serve(
        &self,
        session: Arc<LogicalSession>,
        attachment: Attachment,
        channel: SecureChannel,
        inbound: mpsc::Receiver<Inbound>,
    ) {
        serve_session(
            Arc::clone(&self.host),
            session,
            attachment,
            channel,
            inbound,
        )
        .await;
    }

    async fn close_ptys(&self, session: Arc<LogicalSession>, ptys: Vec<u64>) {
        close_session_ptys(&*self.host, &session, ptys).await;
    }

    async fn stop_agents(&self, session: Arc<LogicalSession>, chats: Vec<String>) {
        stop_session_agents(&*self.host, &session, chats).await;
    }

    async fn stop_runs(&self, session: Arc<LogicalSession>, runs: Vec<String>) {
        stop_session_runs(&*self.host, &session, runs).await;
    }
}

/// Why a factory run stopped, as its history and its lead read it.
const RUN_STOP_REASON: &str = "the person who started this run no longer has access";

/// The `factory_run_stop` params that stop `run_id` after its person lost
/// access. Public so the desktop's tests send its handler exactly these.
pub fn run_stop_params(run_id: &str) -> Value {
    json!({ "run_id": run_id, "reason": RUN_STOP_REASON })
}

/// Stop the factory runs a session started, once it lost access (#1210).
/// Run as the session's [`LogicalSession::cleanup_caller`], which never
/// counts as the factory's owner. A run that already ended is left as it is.
/// All at once: one can wait minutes for its agent to start.
async fn stop_session_runs(host: &dyn RpcHost, session: &LogicalSession, runs: Vec<String>) {
    let caller = session.cleanup_caller(Role::Owner);
    let stops = runs.iter().map(|run| stop_run(host, &caller, run));
    futures_util::future::join_all(stops).await;
}

async fn stop_run(host: &dyn RpcHost, caller: &CallerContext, run: &str) {
    let params = run_stop_params(run);
    match authorize_session_call(host, caller, "factory_run_stop", params, &|_| false).await {
        // `dispatch_rpc`: the desktop serves factory methods only there.
        Ok(call) => {
            if let Err(error) = host.dispatch_rpc(call).await {
                tracing::warn!(target: "claudette::relay", %run, error = %error.message, "could not stop a relayed session's factory run");
            }
        }
        Err(e) => {
            tracing::warn!(target: "claudette::relay", %run, error = %e, "could not stop a relayed session's factory run");
        }
    }
}

/// Stop the agents of chats a session prompted, and drop their queued
/// prompts (`stop_agent` does both), once the session lost access to them
/// (#1126). Run as the session's [`LogicalSession::cleanup_caller`]. All at
/// once, as in [`stop_session_runs`]: a factory chat's stop waits too.
async fn stop_session_agents(host: &dyn RpcHost, session: &LogicalSession, chats: Vec<String>) {
    let caller = session.cleanup_caller(Role::Approver);
    let stops = chats.iter().map(|chat| stop_chat(host, &caller, chat));
    futures_util::future::join_all(stops).await;
}

async fn stop_chat(host: &dyn RpcHost, caller: &CallerContext, chat: &str) {
    let params = json!({ "chat_session_id": chat });
    match authorize_session_call(host, caller, "stop_agent", params, &|_| false).await {
        Ok(call) => {
            if let Err(error) = host.dispatch(call).await {
                tracing::debug!(target: "claudette::relay", %chat, %error, "could not stop a relayed session's agent");
            }
        }
        Err(e) => {
            tracing::warn!(target: "claudette::relay", %chat, error = %e, "could not stop a relayed session's agent");
        }
    }
}

/// The repository of workspace `id` on `host`, `None` when unknown.
fn workspace_repository(host: &dyn RpcHost, id: &str) -> Option<String> {
    let db = Database::open(&host.db_path()?).ok()?;
    db.scope_workspace(id)
        .ok()
        .flatten()
        .map(|w| w.repository_id)
}

/// Close terminals a session opened. Checked as the session's caller, at
/// least Operator: a role lowered after a terminal was opened must not
/// leave it running.
async fn close_session_ptys(host: &dyn RpcHost, session: &LogicalSession, ptys: Vec<u64>) {
    let role = session.role().max(Role::Operator);
    let caller = session.caller_with_role(role);
    // Only the terminals handed over here, which the session opened (it
    // may no longer hold them: a scope narrowed or the session ended).
    let listed = ptys.clone();
    let owns = move |id: u64| listed.contains(&id);
    for pty_id in ptys {
        match authorize_session_call(
            host,
            &caller,
            "close_pty",
            json!({ "pty_id": pty_id }),
            &owns,
        )
        .await
        {
            Ok(call) => {
                let _ = host.dispatch(call).await;
            }
            Err(e) => {
                tracing::warn!(target: "claudette::relay", pty_id, error = %e, "could not close a relayed session's terminal");
            }
        }
    }
}

async fn serve_session(
    host: Arc<dyn RpcHost>,
    session: Arc<LogicalSession>,
    attachment: Attachment,
    channel: SecureChannel,
    inbound: mpsc::Receiver<Inbound>,
) {
    // Subscribed before the first request is read, as on WSS. Events
    // emitted while no transport was attached are gone: the guest
    // resyncs from snapshots (§11.4).
    let events = host.subscribe();
    let dropped = u64::from(attachment.resumed);
    serve_link(
        host,
        session,
        attachment,
        PipeLink(channel),
        inbound,
        events,
        dropped,
    )
    .await;
}

/// One transport of a logical session, as the serving loop uses it: the
/// relay pipe ([`PipeLink`]) or a direct WSS socket
/// ([`crate::relay_direct`]). Session notices are controls on the pipe
/// and events on a direct socket (§11.5).
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub(crate) trait SessionLink: Clone + Send + Sync + 'static {
    /// Send a response, waiting for room.
    async fn respond(&self, value: &Value);
    /// Queue an event without waiting (a full queue counts as dropped).
    fn try_event(&self, value: &Value) -> Result<(), TrySendError>;
    /// Tell the guest its role changed. `false` when the queue is full.
    fn try_role_notice(&self, role: Role) -> bool;
    /// Send the current role once when serving starts: a transport that
    /// takes over a session (a direct socket) cannot know whether the
    /// role changed during the cutover.
    fn announce_role_at_start(&self) -> bool {
        false
    }
    /// Say why the session ended as the last message, then close.
    fn end_with(&self, reason: &'static str);
    /// Say `transport_moved` as the last event (§11.3). `false` when it
    /// could not be queued.
    fn announce_moved(&self) -> bool;
    /// Close at once, dropping what is queued.
    fn abort(&self);
    /// Close after what is queued.
    async fn close(&self);
    /// Resolves once the transport is gone.
    async fn ended(&self);
}

/// Requests arriving on a transport.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub(crate) trait RequestSource: Send {
    /// The next request, `None` once the transport is gone. Cancel safe.
    async fn next_request(&mut self) -> Option<Value>;
}

#[async_trait::async_trait]
impl RequestSource for mpsc::Receiver<Inbound> {
    async fn next_request(&mut self) -> Option<Value> {
        loop {
            match self.recv().await? {
                Inbound::Message(request) => return Some(request),
                // The guest sends no control messages the host acts on
                // (keepalives are consumed by the session).
                Inbound::Control(_) => {}
            }
        }
    }
}

#[async_trait::async_trait]
impl RequestSource for mpsc::Receiver<Value> {
    async fn next_request(&mut self) -> Option<Value> {
        self.recv().await
    }
}

/// The relay pipe, inside Noise.
#[derive(Clone)]
pub(crate) struct PipeLink(pub SecureChannel);

#[async_trait::async_trait]
impl SessionLink for PipeLink {
    async fn respond(&self, value: &Value) {
        let _ = self.0.send_json(value).await;
    }

    fn try_event(&self, value: &Value) -> Result<(), TrySendError> {
        self.0.try_send_json(value)
    }

    fn try_role_notice(&self, role: Role) -> bool {
        self.0
            .try_send_control(json!({"type": "role_changed", "role": role.as_str()}))
    }

    fn end_with(&self, reason: &'static str) {
        // The last frame, past a full queue (bounded flush), so a slow
        // guest still learns why.
        self.0.end_with_control(json!({
            "type": "session_ended",
            "reason": claudette::relay::session::end_reason::wire(reason),
        }));
    }

    fn announce_moved(&self) -> bool {
        self.0
            .try_send_control(json!({"type": TRANSPORT_MOVED, "to": "direct"}))
    }

    fn abort(&self) {
        self.0.abort();
    }

    async fn close(&self) {
        self.0.close().await;
    }

    async fn ended(&self) {
        let mut ended = self.0.ended();
        let _ = ended.wait_for(|e| e.is_some()).await.map(|_| ());
    }
}

async fn recv_event(
    events: &mut Option<broadcast::Receiver<Value>>,
) -> Result<Value, broadcast::error::RecvError> {
    match events {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

/// Serve one transport of `session` until it ends, it is replaced, the
/// session ends, or (after a move to a direct transport) its drain
/// window closes. `events` is this transport's subscription to the host's
/// events, and `dropped` the events it already owes a
/// `server-events-dropped` for.
pub(crate) async fn serve_link<L: SessionLink, R: RequestSource>(
    host: Arc<dyn RpcHost>,
    session: Arc<LogicalSession>,
    attachment: Attachment,
    link: L,
    mut requests: R,
    events: broadcast::Receiver<Value>,
    mut dropped: u64,
) {
    let Attachment { mut signal, .. } = attachment;
    let mut events = Some(events);
    let mut signal_open = true;
    let mut ended_signal = session.ended_signal();
    let mut role = session.subscribe_role();
    // The role as of now, marked seen in the same step, so a change
    // between the move and here is never lost.
    let current_role = *role.borrow_and_update();
    let mut role_open = true;
    let mut role_notice: Option<Role> = link.announce_role_at_start().then_some(current_role);
    let in_flight = Arc::new(Semaphore::new(MAX_IN_FLIGHT_REQUESTS));
    let mut slot: Option<OwnedSemaphorePermit> = None;
    // Chat → workspace → repository, for scoping events (#1126); only
    // consulted while the session's scope is narrower than the machine.
    let mut lookup = claudette::remote_access::scope::CachedLookup::new(host.db_path());
    let timings = session.timings();
    // Set once the session moved to a direct transport: this one then
    // only answers the requests it already carried, for `cutover_drain`.
    let mut drain_until: Option<tokio::time::Instant> = None;
    // Past `cutover_drain` with requests still running: wait for them,
    // for at most one `request` timeout more, reading nothing new.
    let mut overtime = false;
    loop {
        // Checked first so a session that ended between attaching and
        // here never serves a request, and a moved transport still stops
        // at once. Nothing here waits on the guest: one that stopped
        // reading must not keep the session alive.
        let ended = *ended_signal.borrow_and_update();
        if let Some(reason) = ended {
            link.end_with(reason);
            break;
        }
        if signal_open {
            let current = signal.borrow_and_update().clone();
            match current {
                AttachSignal::Live => {}
                AttachSignal::Replaced => break,
                AttachSignal::Ended(reason) => {
                    link.end_with(reason);
                    break;
                }
                AttachSignal::Moved if drain_until.is_none() => {
                    // `transport_moved` is the last event here; the new
                    // transport carries on from this subscription.
                    let announced = link.announce_moved();
                    if let Some(tx) = session.take_handoff() {
                        let handed = events.take().unwrap_or_else(|| host.subscribe());
                        let _ = tx.send(EventHandoff {
                            events: handed,
                            dropped,
                        });
                    }
                    events = None;
                    dropped = 0;
                    role_open = false;
                    role_notice = None;
                    if !announced {
                        // The guest cannot learn where the events went:
                        // cut the pipe so it resyncs (§11.3 step 3).
                        link.abort();
                        break;
                    }
                    drain_until = Some(tokio::time::Instant::now() + timings.cutover_drain);
                }
                AttachSignal::Moved => {}
            }
        }
        if dropped > 0 {
            let notice = json!({
                "event": claudette::transport::EVENTS_DROPPED_EVENT,
                "payload": { "skipped": dropped },
            });
            if link.try_event(&notice).is_ok() {
                dropped = 0;
            }
        }
        if let Some(r) = role_notice
            && link.try_role_notice(r)
        {
            role_notice = None;
        }
        let drain_at = drain_until.unwrap_or_else(tokio::time::Instant::now);
        tokio::select! {
            biased;
            changed = signal.changed(), if signal_open => {
                if changed.is_err() {
                    // A moved transport's signal goes away with the move;
                    // the session's own end signal still applies.
                    if drain_until.is_some() {
                        signal_open = false;
                    } else {
                        break;
                    }
                }
            }
            _ = ended_signal.changed() => {}
            _ = link.ended() => break,
            _ = tokio::time::sleep_until(drain_at), if drain_until.is_some() => {
                // The slot is a permit taken ahead of a request, not one
                // running.
                let running = MAX_IN_FLIGHT_REQUESTS
                    - in_flight.available_permits()
                    - usize::from(slot.is_some());
                if overtime || running == 0 {
                    break;
                }
                overtime = true;
                slot = None;
                drain_until = Some(tokio::time::Instant::now() + timings.request);
            }
            _ = Arc::clone(&in_flight).acquire_many_owned(MAX_IN_FLIGHT_REQUESTS as u32), if overtime => break,
            changed = role.changed(), if role_open => {
                if changed.is_err() {
                    role_open = false;
                    continue;
                }
                // Sent at the top of the loop, retried while the queue is
                // full; the role itself already applies.
                role_notice = Some(*role.borrow_and_update());
            }
            permit = Arc::clone(&in_flight).acquire_owned(), if slot.is_none() && !overtime => {
                slot = permit.ok();
            }
            msg = requests.next_request(), if slot.is_some() => match msg {
                Some(request) => {
                    let permit = slot.take();
                    let host = Arc::clone(&host);
                    let session = Arc::clone(&session);
                    let link = link.clone();
                    tokio::spawn(async move {
                        handle_request(host, session, link, request).await;
                        drop(permit);
                    });
                }
                None => break,
            },
            event = recv_event(&mut events) => match event {
                // The current role, so a lowered role stops terminal
                // output at once.
                Ok(envelope) if remote_access::events::may_receive(session.role(), &envelope)
                    && claudette::remote_access::scope::event_in_scope(
                        &session.scope(),
                        &mut lookup,
                        &|id| session.owns_pty(id),
                        &envelope,
                    ) => {
                    let envelope = claudette::remote_access::scope::project_event(&session.scope(), &envelope);
                    match link.try_event(&envelope) {
                        Ok(()) => {}
                        // Presence heals itself; no resync for it.
                        Err(TrySendError::Full) if remote_access::events::is_droppable(&envelope) => {}
                        Err(TrySendError::Full) => dropped += 1,
                        Err(TrySendError::Session(_)) => break,
                    }
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(n)) => dropped += n,
                Err(broadcast::error::RecvError::Closed) => break,
            },
        }
    }
    if session.is_ended() {
        host.caller_left(&session.caller());
    }
    link.close().await;
}

async fn handle_request<L: SessionLink>(
    host: Arc<dyn RpcHost>,
    session: Arc<LogicalSession>,
    link: L,
    request: Value,
) {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    if matches!(method, "authenticate" | "revoke_session") {
        link.respond(&json!({"id": id, "error": {"code": -1, "message": NOT_ON_RELAYED_SESSIONS}}))
            .await;
        return;
    }
    // A request that arrives after the session ended (on a transport
    // still draining, or racing the end) is not served.
    if session.is_ended() {
        link.respond(&json!({"id": id, "error": {"code": -1, "message": SESSION_ENDED_MESSAGE}}))
            .await;
        return;
    }
    let params = request.get("params").cloned().unwrap_or_default();
    let closing_pty = (method == "close_pty")
        .then(|| params.get("pty_id").and_then(Value::as_u64))
        .flatten();
    // The chat the host acts on, read as that host reads it: only it is
    // stopped later, not another chat a second spelling names (#1178).
    let prompted_chat: Option<String> =
        if method == "steer_queued_chat_message" || remote_access::is_prompt_method(method) {
            host.prompted_chat(method, &params)
        } else {
            None
        };
    let pty_workspace = (method == "spawn_pty")
        .then(|| params.get("workspace_id").and_then(Value::as_str))
        .flatten()
        .map(String::from);
    // The role and scope as they are now (D24); a request already running
    // keeps what it was checked with.
    let caller = session.caller();
    let owns = |id: u64| session.owns_pty(id);
    let call = match authorize_session_call(&*host, &caller, method, params, &owns).await {
        Ok(call) => call,
        Err(denied) => {
            tracing::info!(
                target: "claudette::relay",
                session = %caller.session_id,
                method,
                role = %caller.role,
                "relayed call refused"
            );
            link.respond(&json!({"id": id, "error": denied.rpc_error()}))
                .await;
            return;
        }
    };
    let result = crate::host::dispatch_attributed(&*host, call).await;
    if let Ok(value) = &result {
        let mut late = host.started_runs(method, value);
        late.retain(|run| !session.track_run(run, &caller.scope));
        if !late.is_empty() {
            // Access was taken away while these runs were starting.
            stop_session_runs(&*host, &session, late).await;
        }
    }
    match (method, &result) {
        ("spawn_pty", Ok(v)) => {
            if let Some(pty_id) = v.get("pty_id").and_then(Value::as_u64) {
                let repo = pty_workspace
                    .as_deref()
                    .and_then(|ws| workspace_repository(&*host, ws));
                let in_scope = |scope: &Scope, ws: &str| {
                    repo.as_deref()
                        .is_some_and(|r| scope.allows_workspace_of(ws, r))
                };
                if !session.track_pty(pty_id, pty_workspace, in_scope) {
                    // The session ended, or its scope narrowed past this
                    // workspace, while the terminal was starting.
                    close_session_ptys(&*host, &session, vec![pty_id]).await;
                }
            }
        }
        (m, Ok(_)) if m == "steer_queued_chat_message" || remote_access::is_prompt_method(m) => {
            if let Some(chat) = prompted_chat
                && !session.track_prompt(&chat, &caller.scope)
            {
                // Access was taken away while this prompt was running.
                stop_session_agents(&*host, &session, vec![chat]).await;
            }
        }
        ("close_pty", _) => {
            if let Some(pty_id) = closing_pty {
                session.untrack_pty(pty_id);
            }
        }
        _ => {}
    }
    let result = result
        .map(|v| scoped_result(&*host, &caller, method, v))
        .map(|v| capabilities::role::for_caller(&caller, method, v));
    link.respond(&handler::rpc_envelope_with_data(id, result))
        .await;
}

/// Accept relayed sessions through `signaling` for `host`. The direct
/// listener is set up (not started: it binds on a session's first offer)
/// only when `relay_direct_connections` is on in `db_path` (off when the
/// database cannot be read); otherwise the
/// host's hello does not offer `direct_wss`. Separate from
/// [`start_relay_host_with_direct`] so tests can run it on an in-process
/// relay.
#[allow(clippy::too_many_arguments)]
pub fn start_acceptor(
    db_path: &Path,
    signaling: Arc<dyn Signaling>,
    host: Arc<dyn RpcHost>,
    server_name: String,
    app_version: &str,
    timings: SessionTimings,
    direct_config: DirectListenerConfig,
    access: Option<Arc<dyn GuestAccess>>,
) -> (AcceptorHandle, Option<Arc<DirectListener>>) {
    // Fails closed: a database that cannot be read keeps sessions on the
    // relay rather than opening a listener the user may have turned off.
    let direct_on = Database::open(db_path)
        .map(|db| claudette::relay::direct_connections_enabled(&db))
        .unwrap_or(false);
    let direct = direct_on.then(|| {
        Arc::new(DirectListener::new(
            Arc::clone(&host),
            server_name.clone(),
            direct_config,
        ))
    });
    let acceptor = run_acceptor(
        signaling,
        Arc::new(RpcSessionServer::new(host)),
        AcceptorConfig {
            server_name,
            app_version: app_version.to_string(),
            timings,
            direct: direct
                .clone()
                .map(|d| d as Arc<dyn claudette::relay::session::DirectOffer>),
            access,
        },
    );
    // Which path each session ran on, kept in this database only (#1130).
    acceptor
        .registry()
        .record_paths(claudette::relay::path_stats::PathStatsRecorder::for_database(db_path));
    (acceptor, direct)
}

/// The relay host of a running app or server: the relay client and the
/// acceptor serving its sessions.
pub struct RelayHost {
    client: Arc<RelayClient>,
    acceptor: AcceptorHandle,
    /// The relay-mode WSS listener offered to guests, when direct
    /// connections are on (`relay_direct_connections`). It binds only once
    /// a session asks for it.
    direct: Option<Arc<DirectListener>>,
    /// The person grants of this relay origin (#1126).
    grants: PersonGrants,
    /// Asks the relay to wake this account's phones when an agent needs
    /// the user (§13.2, #1132). Idle unless the relay offers push.
    wake: WakeWatcher,
}

impl RelayHost {
    pub fn client(&self) -> &Arc<RelayClient> {
        &self.client
    }

    /// The direct listener, when direct connections are on.
    pub fn direct_listener(&self) -> Option<&Arc<DirectListener>> {
        self.direct.as_ref()
    }

    /// The person grants of this host's relay origin. Pass
    /// [`Self::sessions`] to their write calls so changes reach live
    /// sessions at once.
    pub fn grants(&self) -> &PersonGrants {
        &self.grants
    }

    /// The live relayed sessions (list, end one, change a role).
    pub fn sessions(&self) -> &Arc<claudette::relay::session::SessionRegistry> {
        self.acceptor.registry()
    }

    /// Stop taking connect requests, end every relayed session
    /// (`ended_by_host`), stop the acceptor and disconnect from the relay.
    /// Works on a shared handle and more than once.
    pub async fn stop(&self) {
        self.wake.stop();
        // Not connectable first, so no new offer arrives while sessions
        // end. Bounded: the relay may be unreachable.
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(300),
            self.client.set_connectable(false),
        )
        .await;
        self.acceptor
            .registry()
            .end_all(claudette::relay::session::end_reason::ENDED_BY_HOST);
        self.acceptor.stop().await;
        if let Some(direct) = &self.direct {
            direct.stop().await;
        }
        // The ended sessions' path counters, before a quit can drop them.
        if let Some(recorder) = self.sessions().path_recorder().cloned() {
            let written = tokio::task::spawn_blocking(move || recorder.write_pending()).await;
            if let Ok(Err(e)) = written {
                tracing::warn!(target: "claudette::relay", error = %e, "could not save relay path counters");
            }
        }
        let _ =
            tokio::time::timeout(std::time::Duration::from_millis(300), self.client.close()).await;
    }
}

/// Whether the relay is enabled in `db_path` and this device holds an own
/// account pin for its origin. Reads the database only: no keychain, no
/// network. A device without an own pin cannot be enrolled, so nothing
/// past this runs for it.
pub fn relay_enabled_and_enrolled(db_path: &Path) -> Result<Option<RelaySettings>, RelayError> {
    RelaySettings::enabled_and_enrolled(db_path)
}

/// Serve `host` over the relay if the relay is enabled in `db_path`'s
/// settings and this device is enrolled. Otherwise this reads the database
/// and returns `None`: no keychain, network or relay code runs
/// ([`relay_enabled_and_enrolled`]).
pub async fn start_relay_host_if_enabled(
    db_path: &Path,
    host: Arc<dyn RpcHost>,
    server_name: String,
    app_version: &str,
) -> Result<Option<RelayHost>, String> {
    let deps_path = db_path.to_path_buf();
    start_relay_host_with(db_path, host, server_name, app_version, || {
        RelayDeps::native(deps_path, app_version)
    })
    .await
}

/// [`start_relay_host_if_enabled`] with the keychain, HTTP client and data
/// directory from `deps`, which is called only for an enabled relay on an
/// enrolled device.
pub async fn start_relay_host_with(
    db_path: &Path,
    host: Arc<dyn RpcHost>,
    server_name: String,
    app_version: &str,
    deps: impl FnOnce() -> Result<RelayDeps, RelayError>,
) -> Result<Option<RelayHost>, String> {
    start_relay_host_with_direct(
        db_path,
        host,
        server_name,
        app_version,
        deps,
        DirectListenerConfig::default(),
    )
    .await
}

/// [`start_relay_host_with`] with the direct listener's configuration.
/// The listener is created only when `relay_direct_connections` is on,
/// and binds only once a session negotiates `direct_wss`.
pub async fn start_relay_host_with_direct(
    db_path: &Path,
    host: Arc<dyn RpcHost>,
    server_name: String,
    app_version: &str,
    deps: impl FnOnce() -> Result<RelayDeps, RelayError>,
    direct_config: DirectListenerConfig,
) -> Result<Option<RelayHost>, String> {
    let settings = relay_enabled_and_enrolled(db_path).map_err(|e| e.to_string())?;
    let Some(settings) = settings else {
        tracing::debug!(target: "claudette::relay", "relay off or this device is not enrolled; not accepting relayed sessions");
        return Ok(None);
    };
    let deps = deps().map_err(|e| e.to_string())?;
    let client = RelayClient::start(settings, deps)
        .await
        .map_err(|e| e.to_string())?;
    if client.own_account().is_none() {
        tracing::info!(target: "claudette::relay", "relay enabled but this device is not enrolled; not accepting relayed sessions");
        client.shutdown().await;
        return Ok(None);
    }
    start_relay_host_on(
        Arc::new(client),
        db_path,
        host,
        server_name,
        app_version,
        direct_config,
        None,
    )
    .await
    .map(Some)
}

/// Serve `host` over an already started, enrolled `client`: open the
/// control socket (if it is not open yet), become connectable and run the
/// acceptor, with a direct listener when `relay_direct_connections` is on
/// in `db_path` (read now, so a change takes effect at the next start).
/// The desktop shares one client between its relay settings and the host,
/// because two clients of one device would race token refreshes, which
/// the relay treats as reuse.
///
/// Other accounts' devices get what their person grants in `db_path` give
/// (#1126). `approvals` is where "ask me before anyone joins" asks the host
/// user; without one (headless), every such connect is refused while the
/// setting is on.
pub async fn start_relay_host_on(
    client: Arc<RelayClient>,
    db_path: &Path,
    host: Arc<dyn RpcHost>,
    server_name: String,
    app_version: &str,
    direct_config: DirectListenerConfig,
    approvals: Option<Arc<JoinApprovals>>,
) -> Result<RelayHost, String> {
    if client.own_account().is_none() {
        return Err(RelayError::NotEnrolled.to_string());
    }
    client.connect().await.map_err(|e| e.to_string())?;
    // Stored before the push, and re-sent after every (re)join.
    let _ = client.set_connectable(true).await;
    let signaling: Arc<dyn Signaling> = Arc::clone(&client) as Arc<dyn Signaling>;
    let grants = PersonGrants::new(db_path.to_path_buf(), client.origin().clone());
    let access: Arc<dyn GuestAccess> = Arc::new(GrantsAccess::new(grants.clone(), approvals));
    let wake = run_wake_watcher(
        Arc::clone(&client) as Arc<dyn WakeSink>,
        host.subscribe(),
        WAKE_MIN_INTERVAL,
    );
    let (acceptor, direct) = start_acceptor(
        db_path,
        signaling,
        host,
        server_name,
        app_version,
        SessionTimings::default(),
        direct_config,
        Some(access),
    );
    tracing::info!(target: "claudette::relay", origin = %client.origin().as_str(), "accepting relayed sessions");
    Ok(RelayHost {
        client,
        acceptor,
        direct,
        grants,
        wake,
    })
}
