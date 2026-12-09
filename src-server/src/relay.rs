//! Relayed sessions served through an [`RpcHost`] (`relay/PROTOCOL.md`
//! §10, §11; issue #1119).
//!
//! The session layer (Noise, logical sessions, the connect flows) lives in
//! [`claudette::relay::session`]. This module is the part that needs a
//! host: every request on a relayed session goes through the same
//! [`authorize_call`] as a paired WSS connection, with the caller built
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
use claudette::relay::session::{
    AcceptorConfig, AcceptorHandle, AttachSignal, Attachment, Inbound, LogicalSession,
    SecureChannel, SessionServer, SessionTimings, Signaling, TrySendError, run_acceptor,
};
use claudette::relay::{RelayClient, RelayDeps, RelayError, RelaySettings};
use claudette::remote_access::{self, Role};
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast, mpsc};

use crate::handler;
use crate::host::{RpcHost, authorize_call};

/// The error a host answers `authenticate` and `revoke_session` with
/// inside a relayed session: the Noise session is the authentication, and
/// a guest ends it by closing the pipe (§10.4).
pub const NOT_ON_RELAYED_SESSIONS: &str = "not available on relayed sessions";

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
}

/// Close terminals a session opened. Checked as the session's caller, at
/// least Operator: a role lowered after a terminal was opened must not
/// leave it running.
async fn close_session_ptys(host: &dyn RpcHost, session: &LogicalSession, ptys: Vec<u64>) {
    let role = session.role().max(Role::Operator);
    for pty_id in ptys {
        match remote_access::authorize(
            &session.caller_with_role(role),
            "close_pty",
            json!({ "pty_id": pty_id }),
        ) {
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
    mut inbound: mpsc::Receiver<Inbound>,
) {
    let Attachment {
        mut signal,
        resumed,
        ..
    } = attachment;
    // Subscribed before the first request is read, as on WSS.
    let mut events = host.subscribe();
    let mut role = session.subscribe_role();
    role.borrow_and_update();
    let mut role_open = true;
    let mut role_notice: Option<Role> = None;
    let mut ended = channel.ended();
    let in_flight = Arc::new(Semaphore::new(MAX_IN_FLIGHT_REQUESTS));
    let mut slot: Option<OwnedSemaphorePermit> = None;
    // Events emitted while no transport was attached are gone: the guest
    // resyncs from snapshots (§11.4).
    let mut dropped: u64 = u64::from(resumed);
    loop {
        // Checked first so a session that ended between attaching and
        // here never serves a request. Nothing here waits on the guest:
        // one that stopped reading must not keep the session alive.
        let current = signal.borrow_and_update().clone();
        match current {
            AttachSignal::Live => {}
            AttachSignal::Replaced => break,
            AttachSignal::Ended(reason) => {
                // The last frame, past a full queue (bounded flush), so a
                // slow guest still learns why.
                channel.end_with_control(json!({
                    "type": "session_ended",
                    "reason": claudette::relay::session::end_reason::wire(reason),
                }));
                break;
            }
        }
        if dropped > 0 {
            let notice = json!({
                "event": claudette::transport::EVENTS_DROPPED_EVENT,
                "payload": { "skipped": dropped },
            });
            if channel.try_send_json(&notice).is_ok() {
                dropped = 0;
            }
        }
        if let Some(r) = role_notice
            && channel.try_send_control(json!({"type": "role_changed", "role": r.as_str()}))
        {
            role_notice = None;
        }
        tokio::select! {
            biased;
            changed = signal.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            _ = async { ended.wait_for(|e| e.is_some()).await.map(|_| ()) } => break,
            changed = role.changed(), if role_open => {
                if changed.is_err() {
                    role_open = false;
                    continue;
                }
                // Sent at the top of the loop, retried while the queue is
                // full; the role itself already applies.
                role_notice = Some(*role.borrow_and_update());
            }
            permit = Arc::clone(&in_flight).acquire_owned(), if slot.is_none() => {
                slot = permit.ok();
            }
            msg = inbound.recv(), if slot.is_some() => match msg {
                Some(Inbound::Message(request)) => {
                    let permit = slot.take();
                    let host = Arc::clone(&host);
                    let session = Arc::clone(&session);
                    let channel = channel.clone();
                    tokio::spawn(async move {
                        handle_request(host, session, channel, request).await;
                        drop(permit);
                    });
                }
                // The guest sends no control messages the host acts on
                // (keepalives are consumed by the session).
                Some(Inbound::Control(_)) => {}
                None => break,
            },
            event = events.recv() => match event {
                // The current role, so a lowered role stops terminal
                // output at once.
                Ok(envelope) if remote_access::events::may_receive(session.role(), &envelope) => {
                    match channel.try_send_json(&envelope) {
                        Ok(()) => {}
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
    channel.close().await;
}

async fn handle_request(
    host: Arc<dyn RpcHost>,
    session: Arc<LogicalSession>,
    channel: SecureChannel,
    request: Value,
) {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    if matches!(method, "authenticate" | "revoke_session") {
        let _ = channel
            .send_json(
                &json!({"id": id, "error": {"code": -1, "message": NOT_ON_RELAYED_SESSIONS}}),
            )
            .await;
        return;
    }
    let params = request.get("params").cloned().unwrap_or_default();
    let closing_pty = (method == "close_pty")
        .then(|| params.get("pty_id").and_then(Value::as_u64))
        .flatten();
    // The role as it is now (D24); a request already running keeps the
    // role it was checked with.
    let caller = session.caller();
    let call = match authorize_call(&*host, &caller, method, params).await {
        Ok(call) => call,
        Err(denied) => {
            tracing::info!(
                target: "claudette::relay",
                session = %caller.session_id,
                method,
                role = %caller.role,
                "relayed call refused"
            );
            let _ = channel
                .send_json(&json!({"id": id, "error": denied.rpc_error()}))
                .await;
            return;
        }
    };
    let result = host.dispatch(call).await;
    match (method, &result) {
        ("spawn_pty", Ok(v)) => {
            if let Some(pty_id) = v.get("pty_id").and_then(Value::as_u64)
                && !session.track_pty(pty_id)
            {
                // The session ended while this terminal was starting.
                close_session_ptys(&*host, &session, vec![pty_id]).await;
            }
        }
        ("close_pty", _) => {
            if let Some(pty_id) = closing_pty {
                session.untrack_pty(pty_id);
            }
        }
        _ => {}
    }
    let _ = channel.send_json(&handler::rpc_envelope(id, result)).await;
}

/// The relay host of a running app or server: the relay client and the
/// acceptor serving its sessions.
pub struct RelayHost {
    client: Arc<RelayClient>,
    acceptor: AcceptorHandle,
}

impl RelayHost {
    pub fn client(&self) -> &Arc<RelayClient> {
        &self.client
    }

    /// The live relayed sessions (list, end one, change a role).
    pub fn sessions(&self) -> &Arc<claudette::relay::session::SessionRegistry> {
        self.acceptor.registry()
    }

    /// Stop taking connect requests, end every relayed session
    /// (`ended_by_host`), stop the acceptor and disconnect from the relay.
    /// Works on a shared handle and more than once.
    pub async fn stop(&self) {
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
        let _ =
            tokio::time::timeout(std::time::Duration::from_millis(300), self.client.close()).await;
    }
}

/// Whether the relay is enabled in `db_path` and this device holds an own
/// account pin for its origin. Reads the database only: no keychain, no
/// network. A device without an own pin cannot be enrolled, so nothing
/// past this runs for it.
pub fn relay_enabled_and_enrolled(db_path: &Path) -> Result<Option<RelaySettings>, RelayError> {
    let db = Database::open(db_path).map_err(|e| RelayError::Db(e.to_string()))?;
    let Some(settings) = RelaySettings::from_db(&db)? else {
        return Ok(None);
    };
    let origin = settings.origin.as_str();
    // Own account first (see `relay_pin_accounts`).
    let accounts = db
        .relay_pin_accounts(origin)
        .map_err(|e| RelayError::Db(e.to_string()))?;
    let Some(first) = accounts.first() else {
        return Ok(None);
    };
    let own = db
        .relay_pin_load(origin, first)
        .map_err(|e| RelayError::Db(e.to_string()))?
        .is_some_and(|row| row.is_own);
    Ok(own.then_some(settings))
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
    client.connect().await.map_err(|e| e.to_string())?;
    // Stored before the push, and re-sent after every (re)join.
    let _ = client.set_connectable(true).await;
    let client = Arc::new(client);
    let signaling: Arc<dyn Signaling> = Arc::clone(&client) as Arc<dyn Signaling>;
    let acceptor = run_acceptor(
        signaling,
        Arc::new(RpcSessionServer::new(host)),
        AcceptorConfig {
            server_name,
            app_version: app_version.to_string(),
            timings: SessionTimings::default(),
        },
    );
    tracing::info!(target: "claudette::relay", origin = %client.origin().as_str(), "accepting relayed sessions");
    Ok(Some(RelayHost { client, acceptor }))
}
