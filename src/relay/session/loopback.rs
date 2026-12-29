//! An in-process relay for the session layer: [`LoopbackRelay`] delivers
//! signed connect requests and answers between [`LoopbackDevice`]s and
//! pairs pipes in memory. Signatures, replay checks and device logs are
//! the real ones (the same functions [`crate::relay::RelayClient`] uses);
//! only the network and the Phoenix relay are missing.
//!
//! It exists so the session rules (handshake, roles, grace, revocation)
//! are tested without a relay server, from this crate and from
//! `claudette-server`. It also misbehaves on request: tamper with pipe
//! frames, stall, pause or cut a pipe, serve a changed log, or withhold
//! new log entries from one device. Built only for tests (feature
//! `relay-test-support`).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::{broadcast, mpsc, watch};
use uuid::Uuid;

use super::pipe::{PIPE_BUFFER, PipeEnd};
use super::signaling::{GuestStatus, PeerHead, Signaling, check_head_with};
use crate::device_identity::DeviceIdentity;
use crate::relay::RelayError;
use crate::relay::device_log::{ActiveDevice, Advance, LogEntry, Pin, TrustError, VerifiedLog};
use crate::relay::encoding::{RelayOrigin, b64, now_ms};
use crate::relay::error::{ErrorCode, RemoteError};
use crate::relay::http::Secret;
use crate::relay::layouts::ConnectDecision;
use crate::relay::signaling::{
    ConnectAnswer, ConnectOffer, ConnectOutcome, OfferGuest, PendingConnect, PipeReady, RelayEvent,
    ReplayCache, VerifiedOffer, build_connect_request, build_connect_response, preverify_offer,
    verify_connect_answer,
};

/// What the relay does to the next pipe's frames. Frame indexes count
/// from 0 per direction and include the handshake message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tamper {
    None,
    /// Deliver frame `index` from the guest (or host) twice.
    Duplicate {
        from_guest: bool,
        index: usize,
    },
    /// Deliver frames `index` and `index + 1` in swapped order.
    Swap {
        from_guest: bool,
        index: usize,
    },
}

/// One pipe the relay paired.
#[derive(Debug, Clone)]
pub struct PipeControl {
    pub pipe_id: Uuid,
    cut: watch::Sender<bool>,
    stalled: Arc<AtomicBool>,
    to_guest_paused: watch::Sender<bool>,
    host_closed: watch::Receiver<bool>,
    /// Every frame the relay forwarded, both directions, as it saw them.
    wire: Arc<Mutex<Vec<u8>>>,
}

impl PipeControl {
    /// Close both ends (a relay restart, a network drop).
    pub fn cut(&self) {
        let _ = self.cut.send(true);
    }

    /// Stop forwarding while keeping both ends open (a dead peer behind
    /// a live relay). An end that then closes is not reported to the
    /// other, which stays open until it closes too or the pipe is cut.
    pub fn stall(&self) {
        self.stalled.store(true, Ordering::Relaxed);
    }

    /// Stop taking frames from the host while holding them (a guest that
    /// stopped reading): the host's side of the pipe fills up.
    pub fn pause_to_guest(&self) {
        self.to_guest_paused.send_replace(true);
    }

    /// Undo [`Self::pause_to_guest`].
    pub fn resume_to_guest(&self) {
        self.to_guest_paused.send_replace(false);
    }

    /// Whether the host's end of the pipe has been dropped.
    pub fn host_closed(&self) -> bool {
        *self.host_closed.borrow()
    }

    /// The bytes the relay forwarded on this pipe so far, both
    /// directions concatenated: what a relay could read.
    pub fn wire_bytes(&self) -> Vec<u8> {
        lock(&self.wire).clone()
    }
}

#[derive(Default)]
struct State {
    devices: HashMap<[u8; 32], (Uuid, broadcast::Sender<RelayEvent>)>,
    logs: HashMap<Uuid, Vec<LogEntry>>,
    tickets: HashMap<String, PipeEnd>,
    tamper: VecDeque<Tamper>,
    pipes: Vec<PipeControl>,
    /// `(device, account)` → what the relay hides from that device of
    /// `account`'s log (and it gets no `device_log_updated` for it).
    withheld: HashMap<([u8; 32], Uuid), Withheld>,
    /// While `Some`, pipe tickets are held here instead of delivered.
    held_tickets: Option<Vec<([u8; 32], RelayEvent)>>,
    /// Every signaling message the relay delivered, as text.
    signaling: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
struct Withheld {
    /// Entries served.
    len: usize,
    /// Fetches still answered with the short log; `None`: all of them.
    fetches: Option<usize>,
    /// Once those fetches are used up, fail every later one (a relay that
    /// stopped answering) instead of serving the full log.
    then_fail: bool,
}

/// The in-process relay.
pub struct LoopbackRelay {
    origin: RelayOrigin,
    state: Mutex<State>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl LoopbackRelay {
    pub fn new(origin: RelayOrigin) -> Arc<Self> {
        Arc::new(Self {
            origin,
            state: Mutex::new(State::default()),
        })
    }

    pub fn origin(&self) -> &RelayOrigin {
        &self.origin
    }

    /// Replace the log the relay serves for `account`.
    pub fn set_log(&self, account: Uuid, entries: Vec<LogEntry>) {
        lock(&self.state).logs.insert(account, entries);
    }

    /// Append to `account`'s log.
    pub fn append_log(&self, account: Uuid, entry: LogEntry) {
        lock(&self.state)
            .logs
            .entry(account)
            .or_default()
            .push(entry);
    }

    /// Serve `device` only the first `len` entries of `account`'s log for
    /// its next `fetches` fetches (`None`: for good), and never tell it
    /// the log changed (a relay hiding a revocation from one device).
    pub fn withhold_log(
        &self,
        device: [u8; 32],
        account: Uuid,
        len: usize,
        fetches: Option<usize>,
    ) {
        lock(&self.state).withheld.insert(
            (device, account),
            Withheld {
                len,
                fetches,
                then_fail: false,
            },
        );
    }

    /// As [`Self::withhold_log`] for the next `fetches` fetches, then fail
    /// every fetch of `account`'s log by `device` with a network error.
    pub fn withhold_then_fail(&self, device: [u8; 32], account: Uuid, len: usize, fetches: usize) {
        lock(&self.state).withheld.insert(
            (device, account),
            Withheld {
                len,
                fetches: Some(fetches),
                then_fail: true,
            },
        );
    }

    /// Hold the pipe tickets of accepted requests until
    /// [`Self::release_pipes`] (a relay slow to pair).
    pub fn hold_pipes(&self) {
        lock(&self.state).held_tickets.get_or_insert_with(Vec::new);
    }

    /// Deliver the held pipe tickets and stop holding.
    pub fn release_pipes(&self) {
        let held = lock(&self.state).held_tickets.take().unwrap_or_default();
        for (device, event) in held {
            self.send_to(&device, event);
        }
    }

    /// Deliver any event to a device, as the relay would.
    pub fn inject_event(&self, device: &[u8; 32], event: RelayEvent) -> bool {
        self.send_to(device, event)
    }

    /// The log the relay serves `device` for `account` (one fetch).
    fn log_for(&self, device: &[u8; 32], account: Uuid) -> Result<Vec<LogEntry>, RelayError> {
        let mut log = self.log(account);
        let mut st = lock(&self.state);
        if let Some(w) = st.withheld.get_mut(&(*device, account)) {
            match &mut w.fetches {
                None => log.truncate(w.len),
                Some(0) if w.then_fail => {
                    return Err(RelayError::Network("the relay did not answer".into()));
                }
                Some(0) => {}
                Some(n) => {
                    *n -= 1;
                    log.truncate(w.len);
                }
            }
        }
        Ok(log)
    }

    /// The log the relay serves for `account`.
    pub fn log(&self, account: Uuid) -> Vec<LogEntry> {
        lock(&self.state)
            .logs
            .get(&account)
            .cloned()
            .unwrap_or_default()
    }

    /// Tell every device that `account`'s log changed (§7.4).
    pub fn announce_log_updated(&self, account: Uuid) {
        let entries = self.log(account);
        let head = entries.last().map(|e| crate::relay::device_log::WireHead {
            seq: e.seq,
            hash: b64(&e.hash()),
        });
        let Some(head) = head else { return };
        let mut guard = lock(&self.state);
        let st = &mut *guard;
        for (device, (_, tx)) in &st.devices {
            if st.withheld.contains_key(&(*device, account)) {
                continue;
            }
            let event = RelayEvent::DeviceLogUpdated {
                account_id: account.to_string(),
                head: head.clone(),
            };
            st.signaling.push(format!("{event:?}"));
            let _ = tx.send(event);
        }
    }

    /// Tamper with the next pipe the relay pairs.
    pub fn tamper_next_pipe(&self, tamper: Tamper) {
        lock(&self.state).tamper.push_back(tamper);
    }

    /// Every pipe paired so far, oldest first.
    pub fn pipes(&self) -> Vec<PipeControl> {
        lock(&self.state).pipes.clone()
    }

    /// A device of `account` (whose log must already be set), pinning its
    /// own account's current log.
    pub fn device(
        self: &Arc<Self>,
        identity: DeviceIdentity,
        account: Uuid,
    ) -> Result<Arc<LoopbackDevice>, RelayError> {
        let log = VerifiedLog::verify(account, &self.log(account))?;
        let me = identity.public_identity().ed25519_public;
        let (events, _) = broadcast::channel(256);
        lock(&self.state)
            .devices
            .insert(me, (account, events.clone()));
        let mut pins = HashMap::new();
        pins.insert(account, Pin::new(log, true));
        Ok(Arc::new(LoopbackDevice {
            relay: Arc::clone(self),
            identity: Arc::new(identity),
            account,
            events,
            pins: Mutex::new(pins),
            replay: ReplayCache::new(),
        }))
    }

    fn send_to(&self, device: &[u8; 32], event: RelayEvent) -> bool {
        let mut st = lock(&self.state);
        st.signaling.push(format!("{event:?}"));
        match st.devices.get(device) {
            Some((_, tx)) => tx.send(event).is_ok(),
            None => false,
        }
    }

    /// Every signaling message the relay delivered so far, as text (its
    /// `Debug` form): what a relay could read outside the pipes.
    pub fn signaling_log(&self) -> Vec<String> {
        lock(&self.state).signaling.clone()
    }

    /// Pair a pipe for an accepted request and hand out the tickets.
    fn pair(&self, request_id: Uuid, guest: &[u8; 32], host: &[u8; 32]) {
        let tamper = lock(&self.state).tamper.pop_front().unwrap_or(Tamper::None);
        let (guest_end, host_end, control) = relayed_pipe(tamper);
        let pipe_id = control.pipe_id;
        let guest_ticket = b64(&rand::random::<[u8; 32]>());
        let host_ticket = b64(&rand::random::<[u8; 32]>());
        {
            let mut st = lock(&self.state);
            st.tickets.insert(guest_ticket.clone(), guest_end);
            st.tickets.insert(host_ticket.clone(), host_end);
            st.pipes.push(control);
        }
        let ready = |ticket: String, role: &str| {
            RelayEvent::PipeReady(PipeReady {
                request_id: request_id.to_string(),
                pipe_id: pipe_id.to_string(),
                url: format!("{}/pipe/v1", self.origin.ws_origin()),
                ticket: Secret::new(ticket),
                role: role.into(),
                expires_in: 60,
            })
        };
        let events = [
            (*guest, ready(guest_ticket, "initiator")),
            (*host, ready(host_ticket, "responder")),
        ];
        let mut st = lock(&self.state);
        if let Some(held) = st.held_tickets.as_mut() {
            held.extend(events);
            return;
        }
        drop(st);
        for (device, event) in events {
            self.send_to(&device, event);
        }
    }
}

/// A pipe through a relay in the middle: the guest's end, the host's end,
/// and the relay's control over it.
pub fn relayed_pipe(tamper: Tamper) -> (PipeEnd, PipeEnd, PipeControl) {
    let (guest_end, guest_relay) = half();
    let (host_end, host_relay) = half();
    let (cut, cut_rx) = watch::channel(false);
    let stalled = Arc::new(AtomicBool::new(false));
    let (to_guest_paused, paused_rx) = watch::channel(false);
    let (host_closed_tx, host_closed) = watch::channel(false);
    let (_, never_paused) = watch::channel(false);
    let wire = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(forward(
        guest_relay.rx,
        host_relay.tx,
        tamper_for(tamper, true),
        cut_rx.clone(),
        Arc::clone(&stalled),
        never_paused,
        None,
        Arc::clone(&wire),
    ));
    tokio::spawn(forward(
        host_relay.rx,
        guest_relay.tx,
        tamper_for(tamper, false),
        cut_rx,
        Arc::clone(&stalled),
        paused_rx,
        Some(host_closed_tx),
        Arc::clone(&wire),
    ));
    (
        guest_end,
        host_end,
        PipeControl {
            pipe_id: Uuid::new_v4(),
            cut,
            stalled,
            to_guest_paused,
            host_closed,
            wire,
        },
    )
}

/// A session-side end and the relay-side end facing it.
fn half() -> (PipeEnd, PipeEnd) {
    let (to_session, rx) = mpsc::channel(PIPE_BUFFER);
    let (tx, from_session) = mpsc::channel(PIPE_BUFFER);
    (
        PipeEnd { tx, rx },
        PipeEnd {
            tx: to_session,
            rx: from_session,
        },
    )
}

fn tamper_for(t: Tamper, guest_direction: bool) -> Tamper {
    match t {
        Tamper::Duplicate { from_guest, .. } | Tamper::Swap { from_guest, .. }
            if from_guest == guest_direction =>
        {
            t
        }
        _ => Tamper::None,
    }
}

#[allow(clippy::too_many_arguments)]
async fn forward(
    mut rx: mpsc::Receiver<Vec<u8>>,
    tx: mpsc::Sender<Vec<u8>>,
    tamper: Tamper,
    mut cut: watch::Receiver<bool>,
    stalled: Arc<AtomicBool>,
    mut paused: watch::Receiver<bool>,
    source_closed: Option<watch::Sender<bool>>,
    wire: Arc<Mutex<Vec<u8>>>,
) {
    let mut index = 0usize;
    let mut held: Option<Vec<u8>> = None;
    let mut source_gone = false;
    loop {
        let frame = tokio::select! {
            _ = cut.wait_for(|c| *c) => break,
            f = rx.recv() => match f {
                Some(f) => f,
                None => {
                    source_gone = true;
                    break;
                }
            },
        };
        if *paused.borrow() {
            // Hold this frame and take no more, so the source's side of
            // the pipe fills up; only notice it going away.
            tokio::select! {
                _ = cut.wait_for(|c| *c) => break,
                _ = paused.wait_for(|p| !*p) => {}
                _ = poll_closed(&rx) => break,
            }
        }
        lock(&wire).extend_from_slice(&frame);
        let i = index;
        index += 1;
        if stalled.load(Ordering::Relaxed) {
            continue;
        }
        let out: Vec<Vec<u8>> = match tamper {
            Tamper::Duplicate { index: n, .. } if n == i => vec![frame.clone(), frame],
            Tamper::Swap { index: n, .. } if n == i => {
                held = Some(frame);
                vec![]
            }
            Tamper::Swap { index: n, .. } if n + 1 == i => {
                let mut v = vec![frame];
                v.extend(held.take());
                v
            }
            _ => vec![frame],
        };
        for f in out {
            if tx.send(f).await.is_err() {
                break;
            }
        }
    }
    if let Some(closed) = source_closed {
        // Wait for the source to really be gone (a cut drops this side
        // first).
        poll_closed(&rx).await;
        closed.send_replace(true);
    }
    if source_gone && stalled.load(Ordering::Relaxed) {
        // A stalled relay forwards nothing, a close included: the other
        // end stays open until it goes away itself or the pipe is cut.
        tokio::select! {
            _ = cut.wait_for(|c| *c) => {}
            () = tx.closed() => {}
        }
    }
}

/// Resolves once every sender of `rx` is dropped, without taking frames.
async fn poll_closed(rx: &mpsc::Receiver<Vec<u8>>) {
    while !rx.is_closed() {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// One device on a [`LoopbackRelay`].
pub struct LoopbackDevice {
    relay: Arc<LoopbackRelay>,
    identity: Arc<DeviceIdentity>,
    account: Uuid,
    events: broadcast::Sender<RelayEvent>,
    pins: Mutex<HashMap<Uuid, Pin>>,
    replay: ReplayCache,
}

impl LoopbackDevice {
    pub fn device_id(&self) -> [u8; 32] {
        self.identity.public_identity().ed25519_public
    }

    pub fn account(&self) -> Uuid {
        self.account
    }

    /// Pin another account's current log (as a user accepting its
    /// fingerprint would).
    pub fn pin_account(&self, account: Uuid) -> Result<(), RelayError> {
        let log = VerifiedLog::verify(account, &self.relay.log(account))?;
        lock(&self.pins).insert(account, Pin::new(log, account == self.account));
        Ok(())
    }

    /// Send a signed connect request to any device, without checking
    /// that this account's log lists it (what a modified client could do).
    pub fn send_unchecked_connect_request(
        &self,
        host_device_id: [u8; 32],
        resume_session_id: Option<Uuid>,
    ) -> Result<PendingConnect, RelayError> {
        let (payload, pending) = build_connect_request(
            &self.identity,
            &self.relay.origin,
            self.account,
            host_device_id,
            resume_session_id,
            now_ms(),
        );
        let offer = ConnectOffer {
            request: payload["request"].as_str().unwrap_or_default().to_string(),
            signature: payload["signature"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            guest: OfferGuest {
                account_id: self.account.to_string(),
                display_name: "Guest".into(),
                head: None,
            },
        };
        if !self
            .relay
            .send_to(&host_device_id, RelayEvent::ConnectOffer(offer))
        {
            return Err(RelayError::Remote(RemoteError {
                status: None,
                code: ErrorCode::parse("device_offline"),
                message: "the host is offline".into(),
                retry_after: None,
            }));
        }
        Ok(pending)
    }

    /// The pin for `account`, advanced over the relay's current log.
    fn refresh_pin(&self, account: Uuid) -> Result<Pin, RelayError> {
        let pin = lock(&self.pins)
            .get(&account)
            .cloned()
            .ok_or(RelayError::Mismatch("account not pinned"))?;
        match pin.advance(&self.relay.log_for(&self.device_id(), account)?)? {
            Advance::Unchanged => Ok(pin),
            Advance::Extended(next) => {
                lock(&self.pins).insert(account, next.clone());
                Ok(next)
            }
        }
    }
}

#[async_trait::async_trait]
impl Signaling for LoopbackDevice {
    fn events(&self) -> broadcast::Receiver<RelayEvent> {
        self.events.subscribe()
    }

    fn identity(&self) -> Arc<DeviceIdentity> {
        Arc::clone(&self.identity)
    }

    fn own_pin(&self) -> Result<Option<Pin>, RelayError> {
        Ok(lock(&self.pins).get(&self.account).cloned())
    }

    async fn verify_offer(&self, offer: &ConnectOffer) -> Result<VerifiedOffer, RelayError> {
        let pre = preverify_offer(
            offer,
            &self.device_id(),
            &self.relay.origin,
            &self.replay,
            now_ms(),
        )?;
        let pin = self.refresh_pin(pre.request.guest_account_id)?;
        pre.with_guest_log(&pin)
    }

    async fn respond_to_offer(
        &self,
        offer: &VerifiedOffer,
        decision: ConnectDecision,
    ) -> Result<(), RelayError> {
        let payload = build_connect_response(
            &self.identity,
            &self.relay.origin,
            &offer.request,
            decision,
            now_ms(),
        );
        let answer: ConnectAnswer =
            serde_json::from_value(payload).map_err(|e| RelayError::Protocol(e.to_string()))?;
        let guest = offer.request.guest_device_id;
        self.relay
            .send_to(&guest, RelayEvent::ConnectAnswer(answer));
        if matches!(decision, ConnectDecision::Accept { .. }) {
            self.relay
                .pair(offer.request.request_id, &guest, &self.device_id());
        }
        Ok(())
    }

    async fn send_connect_request(
        &self,
        host_device_id: [u8; 32],
        resume_session_id: Option<Uuid>,
    ) -> Result<PendingConnect, RelayError> {
        let pin = self.refresh_pin(self.account)?;
        pin.require_active(&host_device_id)?;
        self.send_unchecked_connect_request(host_device_id, resume_session_id)
    }

    async fn send_contact_connect_request(
        &self,
        host_account: Uuid,
        host_device_id: [u8; 32],
        resume_session_id: Option<Uuid>,
    ) -> Result<PendingConnect, RelayError> {
        let pin = self.refresh_pin(host_account)?;
        pin.require_active(&host_device_id)?;
        self.send_unchecked_connect_request(host_device_id, resume_session_id)
    }

    async fn cancel_connect(&self, _pending: &PendingConnect) -> Result<(), RelayError> {
        Ok(())
    }

    fn verify_connect_answer(
        &self,
        answer: &ConnectAnswer,
        pending: &PendingConnect,
    ) -> Result<ConnectOutcome, RelayError> {
        let host = self.host_device(&pending.request.host_device_id)?;
        verify_connect_answer(answer, pending, &host, &self.relay.origin, now_ms())
    }

    fn host_device(&self, host_device_id: &[u8; 32]) -> Result<ActiveDevice, RelayError> {
        let pin = self.own_pin()?.ok_or(RelayError::NotEnrolled)?;
        Ok(pin.require_active(host_device_id)?.clone())
    }

    async fn guest_status(&self, account_id: Uuid, device_id: [u8; 32]) -> GuestStatus {
        match self.refresh_pin(account_id) {
            Ok(pin) if pin.log().state().active_device(&device_id).is_some() => GuestStatus::Active,
            Ok(_) => GuestStatus::Revoked,
            Err(RelayError::Trust(TrustError::IdentityChanged { .. })) => {
                GuestStatus::IdentityChanged
            }
            Err(RelayError::Mismatch(_)) => GuestStatus::IdentityChanged,
            Err(e) => GuestStatus::Unknown(e.to_string()),
        }
    }

    async fn check_peer_head(&self, account_id: Uuid, seq: u64, hash: [u8; 32]) -> PeerHead {
        let pin = lock(&self.pins).get(&account_id).cloned();
        check_head_with(
            pin,
            seq,
            hash,
            || async move { self.refresh_pin(account_id) },
        )
        .await
    }

    fn pinned(&self, account_id: Uuid) -> Option<Pin> {
        lock(&self.pins).get(&account_id).cloned()
    }

    async fn open_pipe(&self, ready: &PipeReady) -> Result<PipeEnd, RelayError> {
        lock(&self.relay.state)
            .tickets
            .remove(ready.ticket.expose())
            .ok_or(RelayError::Protocol("unknown pipe ticket".into()))
    }
}
