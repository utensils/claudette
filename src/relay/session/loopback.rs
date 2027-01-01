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
//!
//! [`LoopbackRelay::revoke`] is what an honest relay does with a
//! revocation (§6.5): it cuts the device off before anyone hears of the new
//! log. [`LoopbackRelay::append_log`] only stores the entry, for relays that
//! hide a revocation or do not act on it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::{broadcast, mpsc, watch};
use uuid::Uuid;

use super::own_access::CLOSE_REVOKED;
use super::pipe::{PIPE_BUFFER, PipeClose, PipeEnd};
use super::signaling::{GuestStatus, PeerHead, Signaling, check_head_with};
use crate::device_identity::DeviceIdentity;
use crate::relay::RelayError;
use crate::relay::channels::{ControlLink, SocketLink};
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
    /// The guest's and the host's device ids (zero outside a relay).
    devices: [[u8; 32]; 2],
    /// The close code each end reads.
    close: [PipeClose; 2],
    cut: watch::Sender<bool>,
    stalled: Arc<AtomicBool>,
    to_guest_paused: watch::Sender<bool>,
    host_closed: watch::Receiver<bool>,
    /// The host's side of the pipe towards the relay.
    from_host: mpsc::WeakSender<Vec<u8>>,
    /// Every frame the relay forwarded, both directions, as it saw them.
    wire: Arc<Mutex<Vec<u8>>>,
}

impl PipeControl {
    /// Close both ends (a relay restart, a network drop).
    pub fn cut(&self) {
        let _ = self.cut.send(true);
    }

    /// Close both ends with `code`, as the relay does on a cap or a
    /// revocation (§9.3). Frames it has not forwarded yet are lost.
    pub fn close_with(&self, code: u16) {
        for end in &self.close {
            end.set(code);
        }
        self.cut();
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

    /// Whether the pipe takes no more frames from the host.
    pub fn host_is_blocked(&self) -> bool {
        self.from_host
            .upgrade()
            .is_some_and(|tx| tx.capacity() == 0)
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
    /// Each device's control socket.
    links: HashMap<[u8; 32], watch::Sender<SocketLink>>,
    /// Each device's mark that its own user is taking it off the relay.
    leaving: HashMap<[u8; 32], Arc<AtomicBool>>,
    /// Devices the relay cut off: no socket, no requests, no log.
    cut_off: HashSet<[u8; 32]>,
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

impl State {
    /// Whether `device`'s control socket is open.
    fn connected(&self, device: &[u8; 32]) -> bool {
        self.links
            .get(device)
            .is_some_and(|l| *l.borrow() == SocketLink::Open)
    }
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

    /// Append to `account`'s log and do nothing else. For a revocation that
    /// is a relay which hides it or does not act on it; an honest one is
    /// [`Self::revoke`].
    pub fn append_log(&self, account: Uuid, entry: LogEntry) {
        lock(&self.state)
            .logs
            .entry(account)
            .or_default()
            .push(entry);
    }

    /// Accept a revocation as the real relay does (§6.5), in its order: the
    /// entry is stored, `subject` is cut off ([`Self::cut_off`]), and only
    /// then does anyone else hear of the new log.
    pub fn revoke(&self, account: Uuid, subject: [u8; 32], entry: LogEntry) {
        self.append_log(account, entry);
        self.cut_off(&subject);
        self.announce_log_updated(account);
    }

    /// Cut a device off as revoked: tell it (`device_revoked`), close its
    /// control socket with `4010`, close its pipes with `4010` at both ends,
    /// and refuse it from now on. A lying relay can do this with no
    /// revocation in the log.
    pub fn cut_off(&self, device: &[u8; 32]) {
        self.send_to(
            device,
            RelayEvent::DeviceRevoked {
                device_id: b64(device),
            },
        );
        self.close_socket(device, CLOSE_REVOKED);
        lock(&self.state).cut_off.insert(*device);
        self.close_pipes(device, CLOSE_REVOKED);
    }

    /// Close `device`'s control socket with `code`. It misses events from
    /// then on.
    pub fn close_socket(&self, device: &[u8; 32], code: u16) {
        self.set_socket(device, SocketLink::Down(Some(code)));
    }

    /// Put `device`'s control socket in any state.
    pub fn set_socket(&self, device: &[u8; 32], state: SocketLink) {
        if let Some(link) = lock(&self.state).links.get(device) {
            link.send_replace(state);
        }
    }

    /// `device`'s own user starts to take it off the relay.
    pub fn set_leaving(&self, device: &[u8; 32]) {
        if let Some(l) = lock(&self.state).leaving.get(device) {
            l.store(true, Ordering::SeqCst);
        }
    }

    /// Wait until no session of `device` watches its control socket.
    pub async fn socket_unwatched(&self, device: &[u8; 32]) {
        let link = lock(&self.state).links.get(device).cloned();
        if let Some(link) = link {
            link.closed().await;
        }
    }

    /// Close every pipe `device` is in, at both ends, with `code`.
    pub fn close_pipes(&self, device: &[u8; 32], code: u16) {
        for pipe in &lock(&self.state).pipes {
            if pipe.devices.contains(device) {
                pipe.close_with(code);
            }
        }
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
        if st.cut_off.contains(device) {
            return Err(RelayError::NotConnected);
        }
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
            if !st.connected(device) || st.withheld.contains_key(&(*device, account)) {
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
        let link = watch::channel(SocketLink::Open).0;
        {
            let mut st = lock(&self.state);
            st.devices.insert(me, (account, events.clone()));
            st.links.insert(me, link);
            st.leaving.insert(me, Arc::default());
        }
        let mut pins = HashMap::new();
        pins.insert(account, Pin::new(log, true));
        Ok(Arc::new(LoopbackDevice {
            relay: Arc::clone(self),
            identity: Arc::new(identity),
            account,
            events,
            pins: Mutex::new(pins),
            replay: ReplayCache::new(),
            during_head_check: Mutex::default(),
        }))
    }

    fn send_to(&self, device: &[u8; 32], event: RelayEvent) -> bool {
        let mut st = lock(&self.state);
        if !st.connected(device) {
            return false;
        }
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
        let (guest_end, host_end, mut control) = relayed_pipe(tamper);
        control.devices = [*guest, *host];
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
    let close = [guest_end.close.clone(), host_end.close.clone()];
    let from_host = host_end.tx.downgrade();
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
            devices: [[0; 32]; 2],
            close,
            cut,
            stalled,
            to_guest_paused,
            host_closed,
            from_host,
            wire,
        },
    )
}

/// A session-side end and the relay-side end facing it.
fn half() -> (PipeEnd, PipeEnd) {
    let (to_session, rx) = mpsc::channel(PIPE_BUFFER);
    let (tx, from_session) = mpsc::channel(PIPE_BUFFER);
    (
        PipeEnd {
            tx,
            rx,
            close: PipeClose::default(),
        },
        PipeEnd {
            tx: to_session,
            rx: from_session,
            close: PipeClose::default(),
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
            // A closed pipe forwards nothing more, even what is queued.
            biased;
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
                biased;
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
    during_head_check: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl LoopbackDevice {
    pub fn device_id(&self) -> [u8; 32] {
        self.identity.public_identity().ed25519_public
    }

    pub fn account(&self) -> Uuid {
        self.account
    }

    /// What happens while the next check of a peer's head asks the relay.
    pub fn during_head_check(&self, happens: impl FnOnce() + Send + 'static) {
        *lock(&self.during_head_check) = Some(Box::new(happens));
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
        if !lock(&self.relay.state).connected(&self.device_id()) {
            return Err(RelayError::NotConnected);
        }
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

    async fn control_link(&self) -> Option<ControlLink> {
        let me = self.device_id();
        let st = lock(&self.relay.state);
        Some(ControlLink {
            socket: st.links.get(&me)?.subscribe(),
            leaving: Arc::clone(st.leaving.get(&me)?),
        })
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
            Err(RelayError::Mismatch(_)) => GuestStatus::NotPinned,
            Err(e) => GuestStatus::Unknown(e.to_string()),
        }
    }

    async fn check_peer_head(&self, account_id: Uuid, seq: u64, hash: [u8; 32]) -> PeerHead {
        let pin = lock(&self.pins).get(&account_id).cloned();
        check_head_with(pin, seq, hash, || async move {
            let happens = lock(&self.during_head_check).take();
            if let Some(happens) = happens {
                happens();
            }
            self.refresh_pin(account_id)
        })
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
