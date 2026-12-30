//! The host's logical sessions (`relay/PROTOCOL.md` §11.3 to §11.5).
//!
//! A [`LogicalSession`] outlives any one transport. It owns the caller's
//! identity, a role that can change while it is live (D24: every request
//! and event reads the current role), and the terminals it opened. Its
//! state machine, under one lock, is:
//!
//! ```text
//!   Detached(g) --attach--> Attached(g+1) --detach(g+1)--> Detached(g+1)
//!       |  grace expires with no attach                         |
//!       v                                                       v
//!     Ended  <------------------- end (revoked, removed) ---- any state
//! ```
//!
//! so a resume racing the grace timer has exactly one winner, and a
//! revocation leaves nothing to resume. A session ending hands its
//! terminals to the registry's cleanup channel, whose owner closes them.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use uuid::Uuid;

use super::SessionTimings;
use super::direct::{TransportPath, UpgradeTokens};
use crate::relay::encoding::b64;
use crate::relay::path_stats::{PathMeter, PathStatsRecorder, RelaySessionSide};
use crate::remote_access::scope::Scope;
use crate::remote_access::{CallerContext, Role};

/// What an attached transport is told about its place in the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachSignal {
    Live,
    /// A newer transport (a resume) took over; this one just closes.
    Replaced,
    /// The session moved to a direct transport (§11.3): send
    /// `transport_moved` as the last event, hand the event subscription
    /// over ([`LogicalSession::take_handoff`]), and keep answering the
    /// requests already received until the guest closes this transport.
    Moved,
    /// The session ended; send `session_ended` with this reason and close.
    Ended(&'static str),
}

/// One transport's hold on a session.
#[derive(Debug)]
pub struct Attachment {
    pub generation: u64,
    pub signal: watch::Receiver<AttachSignal>,
    /// The session had a transport before (a resume).
    pub resumed: bool,
}

/// The event subscription a transport hands to the one that replaces it
/// in a move (§11.3), so the new transport continues exactly where the
/// old one stopped: no event is lost or sent twice.
#[derive(Debug)]
pub struct EventHandoff {
    pub events: broadcast::Receiver<Value>,
    /// Events the old transport could not deliver and has not yet
    /// reported (`server-events-dropped`).
    pub dropped: u64,
}

/// What a session must no longer hold: terminals it left behind when it
/// ended or that its narrowed scope no longer covers, and the chats whose
/// agents it started and the factory runs it started, when its access was
/// taken away (#1126, #1210).
#[derive(Debug)]
pub struct Cleanup {
    pub session: Arc<LogicalSession>,
    pub ptys: Vec<u64>,
    /// Chats whose agents to stop, and whose queued prompts to drop.
    pub chats: Vec<String>,
    /// Factory runs to stop.
    pub runs: Vec<String>,
}

/// What a session gave up when its access changed
/// ([`LogicalSession::set_access`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Released {
    /// Terminals outside the new scope.
    pub ptys: Vec<u64>,
    /// Chats the session prompted while it had the whole machine, now that
    /// it does not.
    pub chats: Vec<String>,
    /// Factory runs the session started while it had the whole machine,
    /// now that it does not.
    pub runs: Vec<String>,
}

/// End reasons that take a person's access away: the agents their session
/// started are stopped, not left running.
fn revokes_access(reason: &str) -> bool {
    matches!(
        reason,
        super::end_reason::ACCESS_REVOKED | super::end_reason::DEVICE_REVOKED
    )
}

#[derive(Debug)]
enum State {
    Attached {
        generation: u64,
        signal: watch::Sender<AttachSignal>,
    },
    Detached {
        generation: u64,
    },
    /// Ended, and why (an `end_reason`, or [`GRACE_EXPIRED`]).
    Ended(&'static str),
}

/// Why a session ended when its grace period ran out (internal; never sent
/// in `session_ended`, since no transport is attached then).
pub const GRACE_EXPIRED: &str = "grace_expired";

/// How long an ended session's reason is kept to answer a late resume.
const TOMBSTONE_TTL: Duration = Duration::from_secs(10 * 60);
/// Most ended sessions remembered at once.
const MAX_TOMBSTONES: usize = 4096;

/// Why [`SessionRegistry::reserve_resume`] refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeRefusal {
    /// No session with that id for this guest device and account.
    Unknown,
    /// The guest's session ended recently, for this reason.
    Ended(&'static str),
}

#[derive(Debug)]
struct Tombstone {
    device_id: [u8; 32],
    account_id: Uuid,
    reason: &'static str,
    at: Instant,
}

#[derive(Debug)]
struct Inner {
    state: State,
    ever_attached: bool,
    next_generation: u64,
    path: TransportPath,
}

/// Who a session's guest is, from the verified offer.
#[derive(Debug, Clone)]
pub struct GuestIdentity {
    pub device_id: [u8; 32],
    pub account_id: Uuid,
    /// The guest is a device of the host's own account.
    pub own_account: bool,
    /// The device name from the verified log.
    pub device_name: String,
    pub device_fingerprint: String,
    pub account_fingerprint: String,
    /// The account name the relay supplied with the offer. Unverified:
    /// shown next to `account_fingerprint`, never trusted (#1127).
    pub display_name: Option<String>,
}

/// A logical session (§11.3).
#[derive(Debug)]
pub struct LogicalSession {
    pub id: Uuid,
    pub guest: GuestIdentity,
    /// The relay the session came through ([`SessionRegistry::serve_origin`]).
    relay_origin: Option<String>,
    pub started_at_ms: u64,
    /// Follows the role, for the transports' `role_changed` notices.
    role: watch::Sender<Role>,
    /// The role and scope every request is checked with, changed together
    /// (a person grant edited, #1126).
    access: Mutex<(Role, Arc<Scope>)>,
    inner: Mutex<Inner>,
    /// Terminals the session opened, with the workspace each was opened in.
    ptys: Mutex<HashMap<u64, Option<String>>>,
    /// Chats the session prompted or steered (#1126): their agents are
    /// stopped when its access is revoked or narrowed.
    prompted: Mutex<HashSet<String>>,
    /// Factory runs the session started (#1210), stopped when its access is
    /// revoked or narrowed.
    runs: Mutex<HashSet<String>>,
    /// `Some(reason)` once the session ended. Every transport serving the
    /// session watches it, including a pipe still draining after a move.
    ended: watch::Sender<Option<&'static str>>,
    /// Set while a move to a direct transport waits for the old
    /// transport's event subscription.
    handoff: Mutex<Option<oneshot::Sender<EventHandoff>>>,
    /// The registry's timings, for the transports serving this session.
    timings: SessionTimings,
    /// Which path the session runs on, for how long, and its bytes
    /// (#1130). Kept on this machine only.
    meter: Arc<PathMeter>,
}

/// A live session as a host UI lists it (§11.5).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub guest_device_id: String,
    pub guest_account_id: String,
    pub device_name: String,
    pub device_fingerprint: String,
    pub account_fingerprint: String,
    pub role: Role,
    /// What part of the machine the session may see (#1126).
    pub scope: Scope,
    /// The guest is a device of the host's own account.
    pub own_account: bool,
    pub attached: bool,
    /// The transport the session's events travel on (§11.3).
    pub transport: TransportPath,
    pub started_at_ms: u64,
}

/// Empty `set`, in a stable order.
fn drain_sorted(set: &Mutex<HashSet<String>>) -> Vec<String> {
    let mut v: Vec<String> = lock(set).drain().collect();
    v.sort();
    v
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl LogicalSession {
    /// The caller every request is checked as: the identity fixed at
    /// connect, with the role as it is now.
    pub fn caller(&self) -> CallerContext {
        let (role, scope) = self.access();
        self.caller_with(role, scope)
    }

    /// [`Self::caller`] with another role (closing terminals at the end of
    /// a session whose role was lowered meanwhile).
    pub fn caller_with_role(&self, role: Role) -> CallerContext {
        self.caller_with(role, self.scope())
    }

    /// The caller the host stops this session's agents as when its access
    /// is revoked or narrowed (#1126): the session's identity with at
    /// least `min_role`, over the whole machine, since the chats may now
    /// be outside its scope. Host-internal cleanup only; never for a
    /// request the guest sent.
    /// It is marked [`CallerContext::host_cleanup`], so it never acts as the
    /// owner (a stop here must not hold a factory lead's wakes).
    pub fn cleanup_caller(&self, min_role: Role) -> CallerContext {
        let mut caller = self.caller_with(self.role().max(min_role), Arc::new(Scope::Machine));
        caller.host_cleanup = true;
        caller
    }

    fn caller_with(&self, role: Role, scope: Arc<Scope>) -> CallerContext {
        CallerContext::relay_session(
            self.id.to_string(),
            self.guest.device_name.clone(),
            role,
            scope,
            b64(&self.guest.device_id),
            self.guest.account_id.to_string(),
        )
        .with_account_identity(
            self.guest.account_fingerprint.clone(),
            self.guest.display_name.clone(),
            self.guest.own_account,
        )
        .with_relay_origin(self.relay_origin.clone())
    }

    pub fn role(&self) -> Role {
        lock(&self.access).0
    }

    /// What the session may see now.
    pub fn scope(&self) -> Arc<Scope> {
        Arc::clone(&lock(&self.access).1)
    }

    /// The role and scope, read together.
    pub fn access(&self) -> (Role, Arc<Scope>) {
        let a = lock(&self.access);
        (a.0, Arc::clone(&a.1))
    }

    /// Follow role changes (each attached transport sends `role_changed`).
    pub fn subscribe_role(&self) -> watch::Receiver<Role> {
        self.role.subscribe()
    }

    /// Change the role from the next request on (§11.5). Requests already
    /// running finish under the old one.
    pub fn set_role(&self, role: Role) {
        lock(&self.access).0 = role;
        self.role
            .send_if_modified(|r| std::mem::replace(r, role) != role);
    }

    /// Change the role and scope together from the next request on
    /// (§11.5, #1126). Returned, for the caller to release: terminals
    /// opened in workspaces the new scope no longer covers (`in_scope`
    /// says no), and, when the session no longer has the whole machine,
    /// every chat it prompted and factory run it started (an agent it
    /// started may reach anywhere on the disk, D67). All are untracked.
    pub fn set_access(
        &self,
        role: Role,
        scope: Arc<Scope>,
        in_scope: impl Fn(&Scope, &str) -> bool,
    ) -> Released {
        // The new access is visible before the trackers are swept, and
        // the trackers read it under their own lock, so a terminal or
        // prompt racing this change is caught by one or the other.
        {
            let mut a = lock(&self.access);
            *a = (role, Arc::clone(&scope));
        }
        self.role
            .send_if_modified(|r| std::mem::replace(r, role) != role);
        if scope.is_machine() {
            return Released::default();
        }
        let mut ptys = lock(&self.ptys);
        let mut outside: Vec<u64> = ptys
            .iter()
            .filter(|(_, ws)| !ws.as_deref().is_some_and(|w| in_scope(&scope, w)))
            .map(|(id, _)| *id)
            .collect();
        outside.sort_unstable();
        for id in &outside {
            ptys.remove(id);
        }
        drop(ptys);
        Released {
            ptys: outside,
            chats: drain_sorted(&self.prompted),
            runs: drain_sorted(&self.runs),
        }
    }

    /// Record a terminal the session opened, in `workspace_id`. `false`
    /// when the session has already ended, or when its scope (as it is
    /// now, not when the terminal was asked for) does not cover the
    /// workspace: the caller closes it at once, since nothing else will.
    pub fn track_pty(
        &self,
        pty_id: u64,
        workspace_id: Option<String>,
        in_scope: impl Fn(&Scope, &str) -> bool,
    ) -> bool {
        let inner = lock(&self.inner);
        if matches!(inner.state, State::Ended(_)) {
            return false;
        }
        let mut ptys = lock(&self.ptys);
        let scope = self.scope();
        if !scope.is_machine() && !workspace_id.as_deref().is_some_and(|w| in_scope(&scope, w)) {
            return false;
        }
        ptys.insert(pty_id, workspace_id);
        true
    }

    /// Record that the session prompted or steered `chat_session_id`'s
    /// agent, under a caller whose scope was `authorized_with`. `false`
    /// when the session ended meanwhile because its access was revoked,
    /// or lost the whole machine since: the caller stops that agent at
    /// once, since nothing else will. A device of the host's own account
    /// is never tracked: removing it is not taking a person's access
    /// away, and its agents are the host user's own work.
    pub fn track_prompt(&self, chat_session_id: &str, authorized_with: &Scope) -> bool {
        self.track_started(&self.prompted, chat_session_id, authorized_with)
    }

    /// Record that the session started factory run `run_id` (#1210), under
    /// a caller whose scope was `authorized_with`. As
    /// [`Self::track_prompt`]: `false` means the caller stops the run at
    /// once, and the host user's own devices are never tracked.
    pub fn track_run(&self, run_id: &str, authorized_with: &Scope) -> bool {
        self.track_started(&self.runs, run_id, authorized_with)
    }

    fn track_started(
        &self,
        started: &Mutex<HashSet<String>>,
        id: &str,
        authorized_with: &Scope,
    ) -> bool {
        if self.guest.own_account {
            return true;
        }
        let inner = lock(&self.inner);
        if let State::Ended(reason) = inner.state {
            return !revokes_access(reason);
        }
        let mut started = lock(started);
        if authorized_with.is_machine() && !self.scope().is_machine() {
            return false;
        }
        started.insert(id.to_string());
        true
    }

    /// Record a prompted chat without [`Self::track_prompt`]'s checks, so
    /// tests can reach the guards behind it.
    #[cfg(test)]
    pub(crate) fn record_prompt_unchecked(&self, chat_session_id: &str) {
        lock(&self.prompted).insert(chat_session_id.to_string());
    }

    /// As [`Self::record_prompt_unchecked`], for a factory run.
    #[cfg(test)]
    pub(crate) fn record_run_unchecked(&self, run_id: &str) {
        lock(&self.runs).insert(run_id.to_string());
    }

    /// Factory runs the session started, for tests.
    pub fn started_runs(&self) -> Vec<String> {
        let mut v: Vec<String> = lock(&self.runs).iter().cloned().collect();
        v.sort();
        v
    }

    /// Chats the session prompted, for the host's session list and tests.
    pub fn prompted_chats(&self) -> Vec<String> {
        let mut v: Vec<String> = lock(&self.prompted).iter().cloned().collect();
        v.sort();
        v
    }

    pub fn untrack_pty(&self, pty_id: u64) {
        lock(&self.ptys).remove(&pty_id);
    }

    /// Whether the session opened terminal `pty_id` and holds it open.
    pub fn owns_pty(&self, pty_id: u64) -> bool {
        lock(&self.ptys).contains_key(&pty_id)
    }

    /// Terminals the session holds open.
    pub fn ptys(&self) -> Vec<u64> {
        let mut v: Vec<u64> = lock(&self.ptys).keys().copied().collect();
        v.sort_unstable();
        v
    }

    /// The timings of the registry this session belongs to (drain
    /// windows, request bound).
    pub fn timings(&self) -> SessionTimings {
        self.timings
    }

    /// The session's path counters (#1130): its transports count their
    /// bytes here, and the registry records its path changes.
    pub fn path_meter(&self) -> &Arc<PathMeter> {
        &self.meter
    }

    pub fn is_ended(&self) -> bool {
        matches!(lock(&self.inner).state, State::Ended(_))
    }

    /// Why the session ended, once it has.
    pub fn end_reason(&self) -> Option<&'static str> {
        match lock(&self.inner).state {
            State::Ended(r) => Some(r),
            _ => None,
        }
    }

    pub fn is_attached(&self) -> bool {
        matches!(lock(&self.inner).state, State::Attached { .. })
    }

    /// The transport the session is on now: the relay pipe, or direct WSS
    /// after an upgrade (§11.3). A detached session keeps the path of its
    /// last transport.
    pub fn transport_path(&self) -> TransportPath {
        lock(&self.inner).path
    }

    /// Follow the session ending: `Some(reason)` once it has.
    pub fn ended_signal(&self) -> watch::Receiver<Option<&'static str>> {
        self.ended.subscribe()
    }

    /// The sender a transport that was told [`AttachSignal::Moved`] hands
    /// its event subscription to. `None` when nothing waits for it.
    pub fn take_handoff(&self) -> Option<oneshot::Sender<EventHandoff>> {
        lock(&self.handoff).take()
    }

    fn mark_ended(&self, reason: &'static str) {
        self.ended.send_if_modified(|r| {
            let first = r.is_none();
            if first {
                *r = Some(reason);
            }
            first
        });
    }

    fn summary(&self) -> SessionSummary {
        SessionSummary {
            session_id: self.id.to_string(),
            guest_device_id: b64(&self.guest.device_id),
            guest_account_id: self.guest.account_id.to_string(),
            device_name: self.guest.device_name.clone(),
            device_fingerprint: self.guest.device_fingerprint.clone(),
            account_fingerprint: self.guest.account_fingerprint.clone(),
            role: self.role(),
            scope: (*self.scope()).clone(),
            own_account: self.guest.own_account,
            attached: self.is_attached(),
            transport: self.transport_path(),
            started_at_ms: self.started_at_ms,
        }
    }
}

/// Every logical session on this host.
#[derive(Debug)]
pub struct SessionRegistry {
    sessions: Mutex<HashMap<Uuid, Arc<LogicalSession>>>,
    ended: Mutex<HashMap<Uuid, Tombstone>>,
    timings: SessionTimings,
    cleanup: mpsc::UnboundedSender<Cleanup>,
    tokens: UpgradeTokens,
    /// Where sessions' path counters go (#1130); unset, nothing is kept.
    recorder: OnceLock<PathStatsRecorder>,
    /// The relay the sessions come through, as person grants name it.
    origin: OnceLock<String>,
}

impl SessionRegistry {
    /// A registry and the channel its ended sessions' terminals arrive on.
    pub fn new(timings: SessionTimings) -> (Arc<Self>, mpsc::UnboundedReceiver<Cleanup>) {
        let (cleanup, rx) = mpsc::unbounded_channel();
        (
            Arc::new(Self {
                sessions: Mutex::new(HashMap::new()),
                ended: Mutex::new(HashMap::new()),
                timings,
                cleanup,
                tokens: UpgradeTokens::default(),
                recorder: OnceLock::new(),
                origin: OnceLock::new(),
            }),
            rx,
        )
    }

    pub fn timings(&self) -> SessionTimings {
        self.timings
    }

    /// The direct-upgrade tokens of this host's sessions (§11.1).
    pub fn upgrade_tokens(&self) -> &UpgradeTokens {
        &self.tokens
    }

    /// Record the path counters of sessions created from now on through
    /// `recorder` (#1130). Only the first call counts.
    pub fn record_paths(&self, recorder: PathStatsRecorder) {
        let _ = self.recorder.set(recorder);
    }

    /// Name the relay that sessions created from now on come through, so
    /// their callers can be matched to their person grants (#1210). Only
    /// the first call counts.
    pub fn serve_origin(&self, origin: String) {
        let _ = self.origin.set(origin);
    }

    /// Where sessions' path counters go, once set.
    pub fn path_recorder(&self) -> Option<&PathStatsRecorder> {
        self.recorder.get()
    }

    /// A new session, detached until its first transport attaches; it
    /// ends if none does within the grace period.
    pub fn create(
        self: &Arc<Self>,
        guest: GuestIdentity,
        role: Role,
        scope: Scope,
    ) -> Arc<LogicalSession> {
        let id = Uuid::new_v4();
        let meter = PathMeter::new(RelaySessionSide::Host);
        if let Some(recorder) = self.recorder.get() {
            meter.record_to(recorder);
        }
        let session = Arc::new(LogicalSession {
            id,
            guest,
            relay_origin: self.origin.get().cloned(),
            started_at_ms: crate::relay::encoding::now_ms(),
            role: watch::channel(role).0,
            access: Mutex::new((role, Arc::new(scope))),
            inner: Mutex::new(Inner {
                state: State::Detached { generation: 0 },
                ever_attached: false,
                next_generation: 1,
                path: TransportPath::Pipe,
            }),
            ptys: Mutex::new(HashMap::new()),
            prompted: Mutex::new(HashSet::new()),
            runs: Mutex::new(HashSet::new()),
            ended: watch::channel(None).0,
            handoff: Mutex::new(None),
            timings: self.timings,
            meter,
        });
        lock(&self.sessions).insert(session.id, Arc::clone(&session));
        self.start_grace(&session, 0);
        session
    }

    pub fn get(&self, id: &Uuid) -> Option<Arc<LogicalSession>> {
        lock(&self.sessions).get(id).cloned()
    }

    /// Live sessions of guest accounts other than the host's own, for
    /// `account_id` (the §8.2 step 5 budget).
    pub fn other_account_sessions(&self, account_id: &Uuid) -> usize {
        lock(&self.sessions)
            .values()
            .filter(|s| !s.guest.own_account && s.guest.account_id == *account_id)
            .count()
    }

    /// The session `id` if it is still held for this guest device and
    /// account, with its grace period restarted so the resumed transport
    /// has time to arrive (§11.4). A session that ended recently is
    /// refused with its reason, but only to the guest it belonged to.
    pub fn reserve_resume(
        self: &Arc<Self>,
        id: &Uuid,
        guest_device_id: &[u8; 32],
        guest_account_id: &Uuid,
    ) -> Result<Arc<LogicalSession>, ResumeRefusal> {
        let Some(session) = self.get(id) else {
            return Err(self.tombstone(id, guest_device_id, guest_account_id));
        };
        if session.guest.device_id != *guest_device_id
            || session.guest.account_id != *guest_account_id
        {
            return Err(ResumeRefusal::Unknown);
        }
        let restart = {
            let mut inner = lock(&session.inner);
            match inner.state {
                State::Ended(r) => return Err(ResumeRefusal::Ended(r)),
                State::Attached { .. } => None,
                State::Detached { .. } => {
                    let g = inner.next_generation;
                    inner.next_generation += 1;
                    inner.state = State::Detached { generation: g };
                    Some(g)
                }
            }
        };
        if let Some(g) = restart {
            self.start_grace(&session, g);
        }
        Ok(session)
    }

    fn tombstone(&self, id: &Uuid, device_id: &[u8; 32], account_id: &Uuid) -> ResumeRefusal {
        match lock(&self.ended).get(id) {
            Some(t)
                if t.device_id == *device_id
                    && t.account_id == *account_id
                    && t.at.elapsed() < TOMBSTONE_TTL =>
            {
                ResumeRefusal::Ended(t.reason)
            }
            _ => ResumeRefusal::Unknown,
        }
    }

    /// Attach a transport. A transport already attached is told it was
    /// replaced (the guest usually notices a drop before the host does).
    /// `None` once the session ended.
    pub fn attach(&self, session: &Arc<LogicalSession>) -> Option<Attachment> {
        let mut inner = lock(&session.inner);
        if let State::Attached { signal, .. } = &inner.state {
            let _ = signal.send(AttachSignal::Replaced);
        }
        if matches!(inner.state, State::Ended(_)) {
            return None;
        }
        Some(Self::attach_locked(
            session,
            &mut inner,
            TransportPath::Pipe,
        ))
    }

    /// Attach a direct transport after an upgrade (§11.3). The transport
    /// attached now, if any, is told it [`AttachSignal::Moved`]: it sends
    /// `transport_moved` and hands its event subscription to the returned
    /// receiver. With no transport attached there is nothing to hand over
    /// (`None`), and the caller subscribes afresh and reports a gap.
    /// `None` overall once the session ended.
    pub fn attach_direct(
        &self,
        session: &Arc<LogicalSession>,
    ) -> Option<(Attachment, Option<oneshot::Receiver<EventHandoff>>)> {
        let mut inner = lock(&session.inner);
        if matches!(inner.state, State::Ended(_)) {
            return None;
        }
        let handoff = match &inner.state {
            State::Attached { signal, .. } => {
                let (tx, rx) = oneshot::channel();
                *lock(&session.handoff) = Some(tx);
                let _ = signal.send(AttachSignal::Moved);
                Some(rx)
            }
            _ => None,
        };
        let attachment = Self::attach_locked(session, &mut inner, TransportPath::Direct);
        Some((attachment, handoff))
    }

    fn attach_locked(
        session: &LogicalSession,
        inner: &mut Inner,
        path: TransportPath,
    ) -> Attachment {
        match path {
            TransportPath::Pipe => session.meter.enter(path.into()),
            TransportPath::Direct => session.meter.upgrade_succeeded(path.into()),
        }
        let generation = inner.next_generation;
        inner.next_generation += 1;
        let (signal, rx) = watch::channel(AttachSignal::Live);
        inner.state = State::Attached { generation, signal };
        inner.path = path;
        let resumed = std::mem::replace(&mut inner.ever_attached, true);
        Attachment {
            generation,
            signal: rx,
            resumed,
        }
    }

    /// The transport of `generation` is gone. Starts the grace period
    /// unless a newer transport took over or the session ended.
    pub fn detach(self: &Arc<Self>, session: &Arc<LogicalSession>, generation: u64) {
        {
            let mut inner = lock(&session.inner);
            match inner.state {
                State::Attached { generation: g, .. } if g == generation => {
                    inner.state = State::Detached { generation };
                    session.meter.leave();
                }
                _ => return,
            }
        }
        self.start_grace(session, generation);
    }

    fn start_grace(self: &Arc<Self>, session: &Arc<LogicalSession>, generation: u64) {
        let registry = Arc::downgrade(self);
        let session = Arc::clone(session);
        let grace = self.timings.grace;
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            let expired = {
                let mut inner = lock(&session.inner);
                match inner.state {
                    State::Detached { generation: g } if g == generation => {
                        inner.state = State::Ended(GRACE_EXPIRED);
                        session.mark_ended(GRACE_EXPIRED);
                        true
                    }
                    _ => false,
                }
            };
            if expired && let Some(registry) = registry.upgrade() {
                tracing::info!(
                    target: "claudette::relay",
                    session = %session.id,
                    "relayed session grace period over; closing its terminals"
                );
                registry.finish(&session);
            }
        });
    }

    /// End a session now: its transport is told why (`session_ended`),
    /// its terminals close without grace, and it can't be resumed.
    /// Returns whether it was live.
    pub fn end(&self, session: &Arc<LogicalSession>, reason: &'static str) -> bool {
        {
            let mut inner = lock(&session.inner);
            if let State::Attached { signal, .. } = &inner.state {
                let _ = signal.send(AttachSignal::Ended(reason));
            }
            if matches!(inner.state, State::Ended(_)) {
                return false;
            }
            inner.state = State::Ended(reason);
            session.mark_ended(reason);
        }
        self.finish(session);
        true
    }

    /// End the session `id` from the host's session list
    /// (`ended_by_host`).
    pub fn end_by_host(&self, id: &Uuid) -> bool {
        match self.get(id) {
            Some(s) => self.end(&s, super::end_reason::ENDED_BY_HOST),
            None => false,
        }
    }

    fn finish(&self, session: &Arc<LogicalSession>) {
        session.meter.close();
        lock(&self.sessions).remove(&session.id);
        // An ended session cannot be upgraded.
        self.tokens.revoke_session(&session.id);
        lock(&session.handoff).take();
        {
            let mut ended = lock(&self.ended);
            ended.retain(|_, t| t.at.elapsed() < TOMBSTONE_TTL);
            if ended.len() >= MAX_TOMBSTONES
                && let Some(oldest) = ended.iter().min_by_key(|(_, t)| t.at).map(|(k, _)| *k)
            {
                ended.remove(&oldest);
            }
            ended.insert(
                session.id,
                Tombstone {
                    device_id: session.guest.device_id,
                    account_id: session.guest.account_id,
                    reason: session.end_reason().unwrap_or(GRACE_EXPIRED),
                    at: Instant::now(),
                },
            );
        }
        let ptys: Vec<u64> = lock(&session.ptys).drain().map(|(id, _)| id).collect();
        let prompted = drain_sorted(&session.prompted);
        let started = drain_sorted(&session.runs);
        // Disconnecting (a grace period running out, the host stopping)
        // leaves agents and factory runs going; losing access stops them.
        // Own devices never stop either, whatever ended them.
        let (chats, runs) =
            if !session.guest.own_account && session.end_reason().is_some_and(revokes_access) {
                (prompted, started)
            } else {
                (Vec::new(), Vec::new())
            };
        let _ = self.cleanup.send(Cleanup {
            session: Arc::clone(session),
            ptys,
            chats,
            runs,
        });
    }

    /// Live sessions, for the host's session list.
    pub fn list(&self) -> Vec<SessionSummary> {
        let mut v: Vec<SessionSummary> =
            lock(&self.sessions).values().map(|s| s.summary()).collect();
        v.sort_by_key(|s| s.started_at_ms);
        v
    }

    /// Hand what a live session must no longer hold (its access
    /// narrowed) to the cleanup channel, whose owner closes the terminals
    /// and stops the agents and factory runs.
    pub fn release(&self, session: &Arc<LogicalSession>, released: Released) {
        if released == Released::default() {
            return;
        }
        let _ = self.cleanup.send(Cleanup {
            session: Arc::clone(session),
            ptys: released.ptys,
            chats: released.chats,
            runs: released.runs,
        });
    }

    /// Live sessions of one guest account.
    pub fn sessions_of_account(&self, account_id: &Uuid) -> Vec<Arc<LogicalSession>> {
        lock(&self.sessions)
            .values()
            .filter(|s| s.guest.account_id == *account_id)
            .cloned()
            .collect()
    }

    /// Whether a session is attached to a direct transport right now.
    pub fn has_direct_attachment(&self) -> bool {
        self.all()
            .iter()
            .any(|s| s.is_attached() && s.transport_path() == TransportPath::Direct)
    }

    /// Every live session.
    pub fn all(&self) -> Vec<Arc<LogicalSession>> {
        lock(&self.sessions).values().cloned().collect()
    }

    /// End every session (the host stops serving the relay).
    pub fn end_all(&self, reason: &'static str) {
        for s in self.all() {
            self.end(&s, reason);
        }
    }
}
