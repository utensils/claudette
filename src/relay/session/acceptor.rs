//! The host side of relayed sessions: answer connect offers, run the Noise
//! responder on each pipe, and hand established sessions to a
//! [`SessionServer`] (`relay/PROTOCOL.md` §8.2, §8.5, §10, §11.4, §11.5).
//!
//! Who may connect (§8.2 step 4): every active device of the host's own
//! account is an Owner of the whole machine. A device of another account
//! gets the role and scope its person grant gives ([`GuestAccess`],
//! #1126); without a grant it is denied (`no_access`) without asking the
//! user. With "ask me before anyone joins" on, a person with a grant is
//! also refused (`user_declined`) until the host user approves the
//! connect. An offer that fails
//! verification (bad signature, replay, clock, an unpinned account) gets
//! no answer at all: the host cannot sign a response to a request it
//! could not verify, and the relay times the request out (§8.4).
//!
//! Access changes reach live sessions (§11.5): the host re-validates a
//! guest account's log when the relay says it changed, when one of its
//! devices is revoked, and every `recheck` interval while it has a live
//! session. A revoked device's sessions end at once, with no grace.
//!
//! The guest's `hello` carries its own log head (§10.5). A head newer than
//! the host's pin makes the host fetch the log and re-check the account's
//! live sessions; a head the relay will not serve, or
//! answers with a log that does not verify, is a rollback
//! (`device_log_rollback`, §6.6): the connecting session is refused and
//! every live session of that account ends, since the relay is shown to
//! be withholding that account's log. A log under another root (§6.7) is
//! handled alike: otherwise a relay could serve a made-up root to get
//! around the rollback rule. Neither stops the agents a session started.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde_json::json;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use uuid::Uuid;

use super::access::{GuestAccess, JoinRequest, apply_to_session};
use super::direct::{DIRECT_WSS, DirectContext, DirectOffer, hello_has, offer_for};
use super::engine::{Inbound, SecureChannel};
use super::noise::{SessionBinding, Side, handshake};
use super::registry::{
    Attachment, Cleanup, GuestIdentity, LogicalSession, ResumeRefusal, SessionRegistry,
};
use super::signaling::{GuestStatus, PeerHead, Signaling};
use super::{
    MAX_SESSIONS_PER_OTHER_ACCOUNT, SessionError, SessionTimings, end_reason, exchange_hello,
    hello_head, parse_head, verify_peer_head,
};
use crate::relay::encoding::parse_uuid;
use crate::relay::layouts::{ConnectDecision, DenyReason};
use crate::relay::path_stats::RelayPathKind;
use crate::relay::signaling::{ConnectOffer, PipeReady, RelayEvent, VerifiedOffer};
use crate::remote_access::Role;
use crate::remote_access::scope::Scope;

/// Serves established sessions. `claudette-server` implements it over its
/// `RpcHost`.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait SessionServer: Send + Sync + 'static {
    /// Serve one transport of `session` until it ends (pipe closed, or
    /// `attachment.signal` says it was replaced or the session ended).
    /// The acceptor starts the grace period once this returns.
    async fn serve(
        &self,
        session: Arc<LogicalSession>,
        attachment: Attachment,
        channel: SecureChannel,
        inbound: mpsc::Receiver<Inbound>,
    );

    /// Close terminals a session left behind when it ended.
    async fn close_ptys(&self, session: Arc<LogicalSession>, ptys: Vec<u64>);

    /// Stop the agents of chats a session started, and drop their queued
    /// prompts, when its access was revoked or narrowed (#1126). Servers
    /// that run no agents have nothing to stop.
    async fn stop_agents(&self, session: Arc<LogicalSession>, chats: Vec<String>) {
        let _ = (session, chats);
    }

    /// Stop the factory runs a session started, when its access was revoked
    /// or narrowed (#1210). Servers that run no factories have none.
    async fn stop_runs(&self, session: Arc<LogicalSession>, runs: Vec<String>) {
        let _ = (session, runs);
    }
}

/// What the host says about itself in `hello`, and how it offers direct
/// upgrades.
#[derive(Clone)]
pub struct AcceptorConfig {
    pub server_name: String,
    pub app_version: String,
    pub timings: SessionTimings,
    /// The direct WSS listener to offer guests (§11.1). `None`: sessions
    /// stay on the pipe, and the host's hello does not list `direct_wss`.
    pub direct: Option<Arc<dyn DirectOffer>>,
    /// Person grants for devices of other accounts (#1126). `None`: every
    /// other account is refused.
    pub access: Option<Arc<dyn GuestAccess>>,
}

impl std::fmt::Debug for AcceptorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcceptorConfig")
            .field("server_name", &self.server_name)
            .field("app_version", &self.app_version)
            .field("direct", &self.direct.is_some())
            .field("access", &self.access.is_some())
            .finish_non_exhaustive()
    }
}

/// Most connect offers being verified at once. Verifying can fetch a log
/// over the network; offers beyond this are dropped unanswered (the relay
/// times them out, §8.4) rather than queued.
pub const MAX_VERIFYING_OFFERS: usize = 16;

/// Why a session ended because its guest broke the session protocol
/// (internal: the guest is sent an `error` control instead).
const PROTOCOL_ERROR: &str = "protocol_error";

/// A running acceptor.
pub struct AcceptorHandle {
    registry: Arc<SessionRegistry>,
    shutdown: watch::Sender<bool>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl AcceptorHandle {
    /// The live sessions (for a session list, ending one, changing a role).
    pub fn registry(&self) -> &Arc<SessionRegistry> {
        &self.registry
    }

    /// Stop accepting, end every session (`ended_by_host`) and wait for
    /// the event loop to finish. Safe to call more than once and from a
    /// shared handle.
    pub async fn stop(&self) {
        let _ = self.shutdown.send(true);
        let task = self.task.lock().ok().and_then(|mut t| t.take());
        if let Some(task) = task {
            let _ = task.await;
        }
    }
}

/// An accepted offer waiting for its pipe ticket.
struct Accepted {
    offer: VerifiedOffer,
    session: Arc<LogicalSession>,
    at: Instant,
}

type Pending = Arc<Mutex<HashMap<Uuid, Accepted>>>;

/// Accounts in rollback (§6.7: refused, no override): the head a guest of
/// the account reported that the relay would not serve, whether it served
/// an older log or one under another root. Kept in memory
/// for the life of the acceptor. While this device's pin of the account
/// has not reached that head (same seq, same hash), offers from the
/// account go unanswered and no session of it is served; once the pin
/// reaches it, the floor is cleared. Stale data the relay sends again
/// cannot clear it: only a pin that contains the reported entry does, or
/// the user's own word: a pin's root changes only when they compared the
/// account's new fingerprint, and what its old one reported then says
/// nothing about the new log (#1465).
#[derive(Default)]
pub(crate) struct Floors(Mutex<HashMap<Uuid, Floor>>);

struct Floor {
    seq: u64,
    hash: [u8; 32],
    /// The root pinned when it was reported.
    root: Option<[u8; 32]>,
}

impl Floors {
    /// Record the head the relay would not serve (the highest seq under the
    /// pinned `root` wins).
    fn record(&self, account: Uuid, seq: u64, hash: [u8; 32], root: Option<[u8; 32]>) {
        if let Ok(mut f) = self.0.lock() {
            let keep = f
                .get(&account)
                .is_some_and(|f| f.root == root && f.seq > seq);
            if !keep {
                f.insert(account, Floor { seq, hash, root });
            }
        }
    }

    /// Whether `account` is in rollback against `pin` (clearing its floor
    /// once the pin reached it).
    fn holds(&self, account: Uuid, pin: Option<&crate::relay::device_log::Pin>) -> bool {
        let Ok(mut f) = self.0.lock() else {
            return true;
        };
        let (Some(floor), Some(pin)) = (f.get(&account), pin) else {
            return f.contains_key(&account);
        };
        let replaced = floor.root.is_some_and(|root| root != pin.log().root());
        let cleared = replaced || pin.check_reported_head(floor.seq, &floor.hash) == Ok(false);
        if cleared {
            f.remove(&account);
            tracing::info!(target: "claudette::relay", %account, replaced, "an account is no longer in rollback: its log caught up, or its new identity was verified");
        }
        !cleared
    }
}

/// Start answering offers on `signaling` and serving sessions with
/// `server`.
pub fn run_acceptor(
    signaling: Arc<dyn Signaling>,
    server: Arc<dyn SessionServer>,
    config: AcceptorConfig,
) -> AcceptorHandle {
    let (registry, cleanup) = SessionRegistry::new(config.timings);
    if let Some(origin) = config.access.as_ref().and_then(|a| a.relay_origin()) {
        registry.serve_origin(origin);
    }
    let (shutdown, shutdown_rx) = watch::channel(false);
    // Subscribed before returning, so no offer sent after this call is
    // missed.
    let events = signaling.events();
    let task = tokio::spawn(event_loop(
        Arc::clone(&registry),
        events,
        signaling,
        server,
        Arc::new(config),
        cleanup,
        shutdown_rx,
    ));
    AcceptorHandle {
        registry,
        shutdown,
        task: Mutex::new(Some(task)),
    }
}

async fn event_loop(
    registry: Arc<SessionRegistry>,
    mut events: tokio::sync::broadcast::Receiver<RelayEvent>,
    signaling: Arc<dyn Signaling>,
    server: Arc<dyn SessionServer>,
    config: Arc<AcceptorConfig>,
    mut cleanup: mpsc::UnboundedReceiver<Cleanup>,
    mut shutdown: watch::Receiver<bool>,
) {
    let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
    let verifying = Arc::new(tokio::sync::Semaphore::new(MAX_VERIFYING_OFFERS));
    let floors = Arc::new(Floors::default());
    let mut recheck = tokio::time::interval(config.timings.recheck);
    recheck.tick().await;
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = shutdown.wait_for(|s| *s) => break,
            Some(c) = cleanup.recv() => {
                let server = Arc::clone(&server);
                tasks.spawn(async move { clean_up(&*server, c).await });
            }
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            _ = recheck.tick() => {
                recheck_all(&registry, &signaling, config.access.as_ref(), &mut tasks);
            }
            event = events.recv() => {
                let event = match event {
                    Ok(e) => e,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        // A missed `device_log_updated` or `device_revoked`
                        // may have been for a live session: re-check them
                        // all rather than wait for the next interval.
                        tracing::warn!(target: "claudette::relay", n, "acceptor missed relay events; re-checking live sessions");
                        recheck_all(&registry, &signaling, config.access.as_ref(), &mut tasks);
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                prune(&pending, &config.timings);
                match event {
                    RelayEvent::ConnectOffer(offer) => {
                        let Ok(slot) = Arc::clone(&verifying).try_acquire_owned() else {
                            tracing::warn!(target: "claudette::relay", "too many connect offers being verified; dropping one");
                            continue;
                        };
                        let registry = Arc::clone(&registry);
                        let signaling = Arc::clone(&signaling);
                        let pending = Arc::clone(&pending);
                        let floors = Arc::clone(&floors);
                        let access = config.access.clone();
                        tasks.spawn(async move {
                            answer_offer(registry, signaling, pending, floors, access, offer, slot).await;
                        });
                    }
                    RelayEvent::PipeReady(ready) if ready.role == "responder" => {
                        let Ok(request_id) = parse_uuid("request_id", &ready.request_id) else {
                            continue;
                        };
                        let accepted = pending.lock().ok().and_then(|mut p| p.remove(&request_id));
                        if let Some(accepted) = accepted {
                            tasks.spawn(establish(
                                Arc::clone(&registry),
                                Arc::clone(&signaling),
                                Arc::clone(&floors),
                                Arc::clone(&server),
                                Arc::clone(&config),
                                accepted,
                                ready,
                            ));
                        }
                    }
                    RelayEvent::ConnectCancelled { request_id, .. } => {
                        // A new session's reservation ends with its grace
                        // period; nothing else to undo.
                        if let Ok(id) = parse_uuid("request_id", &request_id)
                            && let Ok(mut p) = pending.lock()
                        {
                            p.remove(&id);
                        }
                    }
                    RelayEvent::DeviceLogUpdated { account_id, .. } => {
                        if let Ok(account) = parse_uuid("account_id", &account_id)
                            && !registry.sessions_of_account(&account).is_empty()
                        {
                            tasks.spawn(recheck_account(
                                Arc::clone(&registry),
                                Arc::clone(&signaling),
                                config.access.clone(),
                                account,
                            ));
                        }
                    }
                    // While the socket was down, or among the events the
                    // client dropped, a revocation or a log update may have
                    // been missed (§11.5).
                    RelayEvent::Joined | RelayEvent::Lagged { .. } => {
                        recheck_all(&registry, &signaling, config.access.as_ref(), &mut tasks);
                    }
                    RelayEvent::DeviceRevoked { device_id } => {
                        // Only a verified log ends a session: re-check the
                        // accounts this device has sessions in.
                        let accounts: HashSet<Uuid> = registry
                            .all()
                            .iter()
                            .filter(|s| crate::relay::encoding::b64(&s.guest.device_id) == device_id)
                            .map(|s| s.guest.account_id)
                            .collect();
                        for account in accounts {
                            tasks.spawn(recheck_account(
                                Arc::clone(&registry),
                                Arc::clone(&signaling),
                                config.access.clone(),
                                account,
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    registry.end_all(end_reason::ENDED_BY_HOST);
    // Close what the ended sessions left behind before returning.
    let left = std::iter::from_fn(|| cleanup.try_recv().ok());
    futures_util::future::join_all(left.map(|c| clean_up(&*server, c))).await;
    // Serving tasks see their session end and say so to the guest; give
    // them a moment before cutting the rest off.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    tasks.shutdown().await;
}

/// Stop and close what a session must no longer hold, all at once: stopping
/// a run can wait minutes for an agent that is still starting, and a removed
/// person's terminals and prompted agents must not outlive their access that
/// long. Runs are asked before chats, so a run whose chat the person also
/// prompted normally settles with why it was stopped.
async fn clean_up(server: &dyn SessionServer, c: Cleanup) {
    let Cleanup {
        session,
        ptys,
        chats,
        runs,
    } = c;
    tokio::join!(
        server.close_ptys(Arc::clone(&session), ptys),
        async {
            if !runs.is_empty() {
                server.stop_runs(Arc::clone(&session), runs).await;
            }
        },
        async {
            if !chats.is_empty() {
                server.stop_agents(Arc::clone(&session), chats).await;
            }
        },
    );
}

/// Re-check every account with a live session.
fn recheck_all(
    registry: &Arc<SessionRegistry>,
    signaling: &Arc<dyn Signaling>,
    access: Option<&Arc<dyn GuestAccess>>,
    tasks: &mut tokio::task::JoinSet<()>,
) {
    let accounts: HashSet<Uuid> = registry.all().iter().map(|s| s.guest.account_id).collect();
    for account in accounts {
        tasks.spawn(recheck_account(
            Arc::clone(registry),
            Arc::clone(signaling),
            access.cloned(),
            account,
        ));
    }
}

/// Drop accepted offers whose pipe never came (the relay's ticket lives
/// 60 s; the session reservation ends with its own grace period).
fn prune(pending: &Pending, timings: &SessionTimings) {
    let horizon = timings.connect + timings.grace;
    if let Ok(mut p) = pending.lock() {
        p.retain(|_, a| a.at.elapsed() < horizon);
    }
}

/// The decision for a verified offer (§8.2 steps 4 and 5, §11.4).
pub(crate) enum Decision {
    Accept(Arc<LogicalSession>),
    Deny(DenyReason),
}

/// The role and scope a verified offer's guest gets, or why not
/// (§8.2 step 4): own devices are Owners of the whole machine; another
/// account gets what its grant gives, after the host user's approval when
/// "ask me before anyone joins" is on. A resume needs neither: the live
/// session already carries its (live-updated) access.
pub(crate) async fn admit(
    registry: &Arc<SessionRegistry>,
    access: Option<&Arc<dyn GuestAccess>>,
    offer: &VerifiedOffer,
) -> Result<(Role, Scope), DenyReason> {
    if offer.own_account {
        return Ok((Role::Owner, Scope::Machine));
    }
    let access = access.ok_or(DenyReason::NoAccess)?;
    let account = offer.request.guest_account_id;
    let (role, scope) = access
        .resolve(account, &offer.guest_account_fingerprint)
        .ok_or(DenyReason::NoAccess)?;
    if offer.request.resume_session_id.is_some() {
        return Ok((role, scope));
    }
    if registry.other_account_sessions(&account) >= MAX_SESSIONS_PER_OTHER_ACCOUNT {
        return Err(DenyReason::Busy);
    }
    if access.ask_before_join() {
        let request = JoinRequest {
            id: Uuid::new_v4().to_string(),
            account_id: account.to_string(),
            display_name: offer.display_name.clone(),
            account_fingerprint: offer.guest_account_fingerprint.clone(),
            device_name: offer.guest.name.clone(),
            device_fingerprint: offer.guest.fingerprint(),
            role,
            requested_at_ms: crate::relay::encoding::now_ms(),
        };
        if !access.approve_join(request).await {
            return Err(DenyReason::UserDeclined);
        }
        // The grant may have changed while the prompt was up.
        return access
            .resolve(account, &offer.guest_account_fingerprint)
            .ok_or(DenyReason::NoAccess);
    }
    Ok((role, scope))
}

pub(crate) fn decide(
    registry: &Arc<SessionRegistry>,
    offer: &VerifiedOffer,
    admitted: Result<(Role, Scope), DenyReason>,
) -> Decision {
    let guest_device = offer.request.guest_device_id;
    if let Some(resume) = offer.request.resume_session_id {
        // No grant any more: nothing to resume.
        if let Err(reason) = admitted {
            return Decision::Deny(reason);
        }
        return match registry.reserve_resume(
            &resume,
            &guest_device,
            &offer.request.guest_account_id,
        ) {
            Ok(s) => Decision::Accept(s),
            // The session ended because access went away: say so, so
            // the guest does not start a new session only to be refused.
            Err(ResumeRefusal::Ended(end_reason::ACCESS_REVOKED | end_reason::DEVICE_REVOKED)) => {
                Decision::Deny(DenyReason::NoAccess)
            }
            Err(_) => Decision::Deny(DenyReason::ResumeUnknown),
        };
    }
    let (role, scope) = match admitted {
        Ok(a) => a,
        Err(reason) => return Decision::Deny(reason),
    };
    let account = offer.request.guest_account_id;
    if !offer.own_account
        && registry.other_account_sessions(&account) >= MAX_SESSIONS_PER_OTHER_ACCOUNT
    {
        return Decision::Deny(DenyReason::Busy);
    }
    Decision::Accept(registry.create(
        GuestIdentity {
            device_id: guest_device,
            account_id: account,
            own_account: offer.own_account,
            device_name: offer.guest.name.clone(),
            device_fingerprint: offer.guest.fingerprint(),
            account_fingerprint: offer.guest_account_fingerprint.clone(),
            display_name: Some(offer.display_name.clone()).filter(|n| !n.trim().is_empty()),
        },
        role,
        scope,
    ))
}

async fn answer_offer(
    registry: Arc<SessionRegistry>,
    signaling: Arc<dyn Signaling>,
    pending: Pending,
    floors: Arc<Floors>,
    access: Option<Arc<dyn GuestAccess>>,
    offer: ConnectOffer,
    slot: tokio::sync::OwnedSemaphorePermit,
) {
    let account = parse_uuid("account_id", &offer.guest.account_id).ok();
    let before = account.and_then(|a| signaling.pinned_head(a));
    let verified = signaling.verify_offer(&offer).await;
    drop(slot);
    let verified = match verified {
        Ok(v) => v,
        Err(e) => {
            tracing::info!(target: "claudette::relay", error = %e, "ignoring a connect offer that did not verify");
            return;
        }
    };
    // Verifying fetched the guest's log. If that moved the pin, live
    // sessions of the account are re-checked against the new log now,
    // not at the next interval.
    let account = verified.request.guest_account_id;
    if signaling.pinned_head(account) != before
        && !registry.sessions_of_account(&account).is_empty()
    {
        tokio::spawn(recheck_account(
            Arc::clone(&registry),
            Arc::clone(&signaling),
            access.clone(),
            account,
        ));
    }
    // An account in rollback is refused (§6.7) until the pin, just
    // refreshed by verifying, reaches the head the relay withheld.
    if floors.holds(account, signaling.pinned(account).as_ref()) {
        tracing::warn!(target: "claudette::relay", %account, "ignoring a connect offer from an account in log rollback");
        return;
    }
    let request_id = verified.request.request_id;
    let admitted = admit(&registry, access.as_ref(), &verified).await;
    let decision = match decide(&registry, &verified, admitted) {
        Decision::Accept(session) => {
            let session_id = session.id;
            // Recorded before answering: the pipe ticket can follow the
            // answer immediately.
            if let Ok(mut p) = pending.lock() {
                p.insert(
                    request_id,
                    Accepted {
                        offer: verified.clone(),
                        session,
                        at: Instant::now(),
                    },
                );
            }
            ConnectDecision::Accept { session_id }
        }
        Decision::Deny(reason) => {
            tracing::info!(
                target: "claudette::relay",
                device = %verified.guest.name,
                ?reason,
                "denied a relayed connect request"
            );
            ConnectDecision::Deny(reason)
        }
    };
    if let Err(e) = signaling.respond_to_offer(&verified, decision).await {
        tracing::warn!(target: "claudette::relay", error = %e, "could not answer a connect offer");
        if let Ok(mut p) = pending.lock() {
            p.remove(&request_id);
        }
    }
}

async fn establish(
    registry: Arc<SessionRegistry>,
    signaling: Arc<dyn Signaling>,
    floors: Arc<Floors>,
    server: Arc<dyn SessionServer>,
    config: Arc<AcceptorConfig>,
    accepted: Accepted,
    ready: PipeReady,
) {
    let Accepted { offer, session, .. } = accepted;
    let result: Result<(), SessionError> = async {
        let pipe_id =
            parse_uuid("pipe_id", &ready.pipe_id).map_err(crate::relay::RelayError::from)?;
        let mut pipe = signaling.open_pipe(&ready).await?;
        let identity = signaling.identity();
        let binding = SessionBinding {
            pipe_id,
            request_id: offer.request.request_id,
            session_id: session.id,
            guest_device_id: offer.request.guest_device_id,
            host_device_id: identity.public_identity().ed25519_public,
        };
        let transport = handshake(
            &mut pipe,
            &identity,
            &offer.guest.x25519_pub,
            &binding,
            Side::Responder,
            config.timings.handshake,
        )
        .await?;
        // Before attaching: with no own pin there is no `hello` to send
        // (§10.5), and returning here drops the pipe, which closes it.
        let head = hello_head(&*signaling)?;
        let (channel, mut inbound) = SecureChannel::start_counted(
            pipe,
            transport,
            config.timings,
            session.path_meter().bytes(RelayPathKind::Pipe),
        );
        let Some(attachment) = registry.attach(&session) else {
            // Ended before its transport arrived (revoked, ended by the
            // host, or its grace period ran out): say why.
            let reason = end_reason::wire(session.end_reason().unwrap_or(end_reason::ENDED_BY_HOST));
            channel.end_with_control(json!({"type": "session_ended", "reason": reason}));
            return Err(SessionError::Closed);
        };
        let generation = attachment.generation;
        let hello = json!({
            "type": "hello",
            "v": 1,
            "app_version": config.app_version,
            "server_name": config.server_name,
            "head": head,
            "session_id": session.id.to_string(),
            "resumed": attachment.resumed,
            "role": session.role().as_str(),
            "features": if config.direct.is_some() { vec![DIRECT_WSS] } else { vec![] },
        });
        let guest_hello =
            match exchange_hello(&channel, &mut inbound, hello, config.timings.hello).await {
                Ok(h) => h,
                Err(e) => {
                    channel.close().await;
                    registry.detach(&session, generation);
                    return Err(e);
                }
            };
        // The guest's log head (§10.5, §6.6). A refusal ends the session
        // here; serving it below then tells the guest why and closes.
        let account = session.guest.account_id;
        // The head is of the log pinned now. The user may verify another
        // root while the check asks the relay.
        let root = signaling.pinned(account).map(|p| p.log().root());
        match verify_peer_head(&*signaling, account, &guest_hello).await {
            Ok(PeerHead::Current) => {}
            Ok(PeerHead::Advanced) => {
                recheck_account(
                    Arc::clone(&registry),
                    Arc::clone(&signaling),
                    config.access.clone(),
                    account,
                )
                .await;
            }
            Ok(refused @ (PeerHead::Rollback(_) | PeerHead::RootChanged(_))) => {
                if let Ok((_, seq, hash)) = parse_head(&guest_hello) {
                    floors.record(account, seq, hash, root);
                }
                tracing::warn!(target: "claudette::relay", %account, ?refused, "a guest reported a log head the relay will not serve; ending the account's sessions");
                for s in registry.sessions_of_account(&account) {
                    registry.end(&s, end_reason::DEVICE_LOG_ROLLBACK);
                }
                registry.end(&session, end_reason::DEVICE_LOG_ROLLBACK);
            }
            Ok(refused) => {
                tracing::info!(target: "claudette::relay", %account, ?refused, "could not verify a guest's log head; refusing the session");
                registry.end(
                    &session,
                    refused
                        .refusal_reason()
                        .unwrap_or(end_reason::DEVICE_LOG_UNAVAILABLE),
                );
            }
            Err(e) => {
                let _ = channel.try_send_control(
                    json!({"type": "error", "code": "protocol_error", "message": e.to_string()}),
                );
                channel.close().await;
                registry.end(&session, PROTOCOL_ERROR);
                return Err(e);
            }
        }
        // Against the pin as it is now, not as it was when the offer was
        // verified: a re-check that took its session list before this
        // session existed, or an advance in between, must not let a
        // revoked device (or an account in rollback) be served.
        if !session.is_ended() {
            let pin = signaling.pinned(account);
            if floors.holds(account, pin.as_ref()) {
                registry.end(&session, end_reason::DEVICE_LOG_ROLLBACK);
            } else if !pin.is_some_and(|p| {
                p.log()
                    .state()
                    .active_device(&session.guest.device_id)
                    .is_some()
            }) {
                registry.end(&session, end_reason::DEVICE_REVOKED);
            }
        }
        // And against the grant as it is now: one removed or narrowed
        // between the offer and here applies before the first request.
        if !session.is_ended() && !session.guest.own_account {
            match config.access.as_deref() {
                Some(access) => apply_to_session(&registry, access, &session),
                None => {
                    registry.end(&session, end_reason::ACCESS_REVOKED);
                }
            }
        }
        tracing::info!(
            target: "claudette::relay",
            session = %session.id,
            device = %session.guest.device_name,
            resumed = attachment.resumed,
            "relayed session established"
        );
        // Offer a direct path when both ends and the relay allow it
        // (§11.1). Its own task: starting the listener must not hold up
        // serving, and a failure only keeps the session on the pipe.
        if let Some(direct) = config.direct.clone()
            && !session.is_ended()
            && hello_has(&guest_hello, DIRECT_WSS)
            && signaling.direct_wss_advertised()
        {
            let ctx = DirectContext {
                registry: Arc::clone(&registry),
                signaling: Arc::clone(&signaling),
            };
            let session = Arc::clone(&session);
            let channel = channel.clone();
            let ttl = config.timings.upgrade_token;
            tokio::spawn(async move {
                let Some(endpoint) = direct.endpoint(&ctx).await else {
                    return;
                };
                if endpoint.candidates.is_empty() || session.is_ended() {
                    return;
                }
                let offer = offer_for(&ctx.registry, &session, &endpoint, ttl);
                if channel.send_control(offer.to_control()).await.is_err() {
                    ctx.registry.upgrade_tokens().revoke_session(&session.id);
                } else {
                    session.path_meter().upgrade_offered();
                }
            });
        }
        server
            .serve(Arc::clone(&session), attachment, channel, inbound)
            .await;
        registry.detach(&session, generation);
        Ok(())
    }
    .await;
    if let Err(e) = result {
        tracing::info!(target: "claudette::relay", session = %session.id, error = %e, "relayed session not established");
    }
}

/// Re-validate one guest account and end the sessions of devices that are
/// no longer active in it, then re-apply its person grant to the sessions
/// left (a change the host made while a live apply was missed).
pub(crate) async fn recheck_account(
    registry: Arc<SessionRegistry>,
    signaling: Arc<dyn Signaling>,
    access: Option<Arc<dyn GuestAccess>>,
    account: Uuid,
) {
    let sessions = registry.sessions_of_account(&account);
    let devices: HashSet<[u8; 32]> = sessions.iter().map(|s| s.guest.device_id).collect();
    for device in devices {
        let reason = match signaling.guest_status(account, device).await {
            GuestStatus::Active => continue,
            GuestStatus::Unknown(why) => {
                tracing::info!(target: "claudette::relay", %account, %why, "could not re-check a guest log; sessions continue");
                continue;
            }
            GuestStatus::Revoked => end_reason::DEVICE_REVOKED,
            GuestStatus::NotPinned => end_reason::ACCESS_REVOKED,
            // Not `access_revoked`: that stops the agents the session
            // started, which an untrusted relay must not be able to do.
            GuestStatus::IdentityChanged => end_reason::DEVICE_LOG_ROLLBACK,
        };
        for s in sessions.iter().filter(|s| s.guest.device_id == device) {
            if registry.end(s, reason) {
                tracing::info!(
                    target: "claudette::relay",
                    session = %s.id,
                    reason,
                    "ended a relayed session after an access change"
                );
            }
        }
    }
    for s in registry.sessions_of_account(&account) {
        if s.guest.own_account {
            continue;
        }
        match access.as_deref() {
            Some(access) => apply_to_session(&registry, access, &s),
            None => {
                registry.end(&s, end_reason::ACCESS_REVOKED);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::device_log::{Pin, VerifiedLog};
    use crate::relay::session::tests::account_log;
    use crate::relay::tests::{device_a, device_b, device_mallory};

    /// Of one root the highest head counts. A head reported under a new root
    /// takes the place of the old root's, even when that was higher: else the
    /// new pin would clear the old floor and nothing would be left.
    #[test]
    fn a_floor_is_replaced_by_a_higher_head_or_one_of_another_root() {
        let account = Uuid::new_v4();
        let pin = |root| {
            let log = account_log(account, root, &[&device_b()]);
            Pin::new(VerifiedLog::verify(account, &log).unwrap(), false)
        };
        let (old, new) = (pin(&device_a()), pin(&device_mallory()));
        let floors = Floors::default();
        let record = |pin: &Pin, seq| floors.record(account, seq, [7; 32], Some(pin.log().root()));
        let seq = || floors.0.lock().unwrap()[&account].seq;
        record(&old, 9);
        record(&old, 5);
        assert_eq!(seq(), 9);
        record(&new, 5);
        assert_eq!(seq(), 5);
        assert!(floors.holds(account, Some(&new)));
        assert!(!floors.holds(account, Some(&old)), "of another root");
    }
}
