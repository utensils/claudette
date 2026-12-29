//! Relayed sessions served through an `RpcHost` (#1119), end to end in
//! process: real signed connect requests, real device logs, the real Noise
//! session and acceptor, over the in-process relay
//! ([`claudette::relay::session::loopback`]). No relay server, no network.
//!
//! A recording host stands in for whatever serves requests, so each test
//! can assert which calls reached it, as whom, and which terminals were
//! closed.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use claudette::device_identity::{DeviceIdentity, MemoryStore};
use claudette::relay::device_log::{
    DeviceKind, DeviceRecord, LogEntry, RecordBody, RevokeReason, VerifiedLog,
};
use claudette::relay::encoding::RelayOrigin;
use claudette::relay::enrol::{revoke_entry, root_entry};
use claudette::relay::layouts::DenyReason;
use claudette::relay::session::acceptor::AcceptorConfig;
use claudette::relay::session::loopback::{LoopbackDevice, LoopbackRelay};
use claudette::relay::session::{
    AcceptorHandle, RelayTransport, SessionError, SessionTimings, connect, end_reason, run_acceptor,
};
use claudette::relay::signaling::{ConnectOutcome, RelayEvent, verify_connect_answer};
use claudette::remote_access::{AuthorizedCall, FORBIDDEN_RPC_CODE, Role};
use claudette::transport::{ServerEvent, Transport};
use claudette_server::RpcHost;
use claudette_server::relay::{NOT_ON_RELAYED_SESSIONS, RpcSessionServer};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use uuid::Uuid;

/// One call as the host saw it.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    params: Value,
    role: Role,
    session_id: String,
    device_id: Option<String>,
}

struct RecordingHost {
    calls: Mutex<Vec<Seen>>,
    next_pty: Mutex<u64>,
    events: broadcast::Sender<Value>,
    /// When set, `load_initial_data` waits on it (to hold requests open).
    hold: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    running: AtomicUsize,
    most_running: AtomicUsize,
}

impl RecordingHost {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            next_pty: Mutex::new(100),
            events: broadcast::channel(64).0,
            hold: Mutex::new(None),
            running: AtomicUsize::new(0),
            most_running: AtomicUsize::new(0),
        })
    }

    fn calls(&self, method: &str) -> Vec<Seen> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.method == method)
            .cloned()
            .collect()
    }

    fn closed_ptys(&self) -> Vec<u64> {
        let mut v: Vec<u64> = self
            .calls("close_pty")
            .iter()
            .filter_map(|c| c.params["pty_id"].as_u64())
            .collect();
        v.sort_unstable();
        v
    }

    fn emit(&self, event: &str) {
        let _ = self
            .events
            .send(json!({"event": event, "payload": {"n": 1}}));
    }
}

#[async_trait::async_trait]
impl RpcHost for RecordingHost {
    async fn dispatch(&self, call: AuthorizedCall) -> Result<Value, String> {
        let c = call.caller();
        self.calls.lock().unwrap().push(Seen {
            method: call.method().to_string(),
            params: call.params().clone(),
            role: c.role,
            session_id: c.session_id.clone(),
            device_id: c.device_id.clone(),
        });
        let hold = self.hold.lock().unwrap().clone();
        if let Some(hold) = hold.filter(|_| call.method() == "load_initial_data") {
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.most_running.fetch_max(now, Ordering::SeqCst);
            let _ = hold.acquire().await.map(|p| p.forget());
            self.running.fetch_sub(1, Ordering::SeqCst);
        }
        if call.method() == "spawn_pty" {
            let mut n = self.next_pty.lock().unwrap();
            *n += 1;
            return Ok(json!({"pty_id": *n}));
        }
        Ok(json!({"ok": true}))
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events.subscribe()
    }

    async fn session_bypasses_approval(&self, _chat_session_id: &str) -> Option<bool> {
        None
    }
}

fn identity() -> DeviceIdentity {
    DeviceIdentity::load_or_create_in(&MemoryStore::new(), "test").unwrap()
}

fn id_of(d: &DeviceIdentity) -> [u8; 32] {
    d.public_identity().ed25519_public
}

/// A log rooted at `root` that adds each of `others`, signed by the root.
fn log(account: Uuid, root: &DeviceIdentity, others: &[(&DeviceIdentity, &str)]) -> Vec<LogEntry> {
    let mut entries =
        vec![root_entry(root, account, DeviceKind::Desktop, "Studio Mac", 1).unwrap()];
    for (i, (d, name)) in others.iter().enumerate() {
        let prev = entries.last().unwrap();
        let p = d.public_identity();
        entries.push(
            DeviceRecord {
                account_id: account,
                seq: i as u64 + 1,
                prev_hash: prev.hash(),
                created_at: 2 + i as u64,
                signer: id_of(root),
                subject: p.ed25519_public,
                body: RecordBody::Add {
                    x25519_pub: p.x25519_public,
                    binding_sig: p.binding_signature,
                    kind: DeviceKind::Mobile,
                    name: (*name).to_string(),
                },
            }
            .sign(root),
        );
    }
    entries
}

fn timings() -> SessionTimings {
    SessionTimings {
        handshake: Duration::from_secs(5),
        hello: Duration::from_secs(5),
        keepalive_after: Duration::from_secs(2),
        liveness: Duration::from_secs(10),
        grace: Duration::from_millis(800),
        connect: Duration::from_secs(5),
        request: Duration::from_secs(10),
        ..SessionTimings::default()
    }
}

/// Host A with guests B and C in one account, plus Mallory in another
/// account the host has pinned (so its offers verify but it has no grant).
struct World {
    relay: Arc<LoopbackRelay>,
    account: Uuid,
    host_id: [u8; 32],
    host_identity_for_signing: DeviceIdentity,
    host_dev: Arc<LoopbackDevice>,
    host: Arc<RecordingHost>,
    acceptor: Option<AcceptorHandle>,
    b: Arc<LoopbackDevice>,
    c: Arc<LoopbackDevice>,
    mallory: Arc<LoopbackDevice>,
}

impl World {
    async fn new() -> Self {
        let relay = LoopbackRelay::new(RelayOrigin::parse("https://relay.example.com").unwrap());
        let account = Uuid::new_v4();
        let other = Uuid::new_v4();
        let a_store = MemoryStore::new();
        let a = DeviceIdentity::load_or_create_in(&a_store, "a").unwrap();
        // The same identity again, to sign revocations as the host.
        let a_signer = DeviceIdentity::load(&a_store, "a").unwrap().unwrap();
        let (b, c, m) = (identity(), identity(), identity());
        relay.set_log(account, log(account, &a, &[(&b, "Pixel"), (&c, "Laptop")]));
        relay.set_log(other, log(other, &m, &[]));
        let host_id = id_of(&a);
        let host_dev = relay.device(a, account).unwrap();
        host_dev.pin_account(other).unwrap();
        let b = relay.device(b, account).unwrap();
        let c = relay.device(c, account).unwrap();
        let mallory = relay.device(m, other).unwrap();
        mallory.pin_account(account).unwrap();
        let host = RecordingHost::new();
        let acceptor = run_acceptor(
            host_dev.clone(),
            Arc::new(RpcSessionServer::new(host.clone())),
            AcceptorConfig {
                server_name: "Studio Mac".into(),
                app_version: "0.31.0-test".into(),
                timings: timings(),
                direct: None,
                access: None,
            },
        );
        Self {
            relay,
            account,
            host_id,
            host_identity_for_signing: a_signer,
            host_dev,
            host,
            acceptor: Some(acceptor),
            b,
            c,
            mallory,
        }
    }

    fn acceptor(&self) -> &AcceptorHandle {
        self.acceptor.as_ref().unwrap()
    }

    async fn connect(
        &self,
        guest: &Arc<LoopbackDevice>,
        resume: Option<Uuid>,
    ) -> Result<RelayTransport, SessionError> {
        connect(
            &**guest,
            self.host_id,
            resume,
            "guest",
            "0.31.0-test",
            timings(),
        )
        .await
    }
}

async fn call(t: &RelayTransport, method: &str, params: Value) -> Value {
    t.send(json!({"method": method, "params": params}))
        .await
        .expect("response")
}

async fn next_event(rx: &mut broadcast::Receiver<ServerEvent>, name: &str) -> ServerEvent {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let e = rx.recv().await.expect("event stream open");
            if e.event == name {
                return e;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {name} event"))
}

async fn wait_until(mut f: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("condition");
}

/// An own device connects, is an Owner, and its calls reach the host as
/// a relayed caller (logical session id, device id).
#[tokio::test]
async fn an_own_device_connects_as_owner() {
    let w = World::new().await;
    let t = w.connect(&w.b, None).await.unwrap();
    assert!(!t.resumed());
    assert_eq!(t.server_name(), "Studio Mac");
    assert_eq!(*t.role().borrow(), Some(Role::Owner));
    assert_eq!(
        call(&t, "load_initial_data", json!({})).await["result"],
        json!({"ok": true})
    );
    let seen = &w.host.calls("load_initial_data")[0];
    assert_eq!(seen.role, Role::Owner);
    assert_eq!(seen.session_id, t.session_id().to_string());
    assert_eq!(
        seen.device_id.as_deref(),
        Some(claudette::relay::encoding::b64(&w.b.device_id()).as_str())
    );
    let listed = w.acceptor().registry().list();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0].device_name, "Pixel",
        "named from the verified log"
    );
}

/// A device of another account with no grant is refused with a signed
/// `no_access` before any session exists (phase 1: only own devices have
/// a role), and nothing reaches the host.
#[tokio::test]
async fn a_device_without_a_grant_is_refused() {
    let w = World::new().await;
    // A normal client cannot even ask: its own log does not list the host.
    let err = connect(&*w.mallory, w.host_id, None, "m", "t", timings())
        .await
        .unwrap_err();
    assert!(matches!(err, SessionError::Relay(_)), "{err:?}");
    // A modified client asks anyway and gets a signed refusal.
    let mut events = claudette::relay::session::Signaling::events(&*w.mallory);
    let pending = w
        .mallory
        .send_unchecked_connect_request(w.host_id, None)
        .unwrap();
    let answer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let RelayEvent::ConnectAnswer(a) = events.recv().await.unwrap() {
                return a;
            }
        }
    })
    .await
    .unwrap();
    let host_log = VerifiedLog::verify(w.account, &w.relay.log(w.account)).unwrap();
    let host = host_log.state().active_device(&w.host_id).unwrap().clone();
    let outcome = verify_connect_answer(
        &answer,
        &pending,
        &host,
        w.relay.origin(),
        claudette::relay::encoding::now_ms(),
    )
    .unwrap();
    assert_eq!(outcome, ConnectOutcome::Denied(DenyReason::NoAccess));
    assert!(w.acceptor().registry().list().is_empty());
    assert!(w.relay.pipes().is_empty(), "no pipe for a refused request");
    assert!(w.host.calls.lock().unwrap().is_empty());
}

/// A device whose log has a revocation for it cannot connect, and a
/// live session of a device that gets revoked ends at once: the guest is
/// told why, its terminals close without a grace period, and nothing
/// can resume it.
#[tokio::test]
async fn a_revoked_devices_live_session_ends() {
    let w = World::new().await;
    let t = w.connect(&w.b, None).await.unwrap();
    let mut events = t.event_stream();
    let pty = call(&t, "spawn_pty", json!({})).await["result"]["pty_id"]
        .as_u64()
        .unwrap();
    let session_id = t.session_id();

    let state = VerifiedLog::verify(w.account, &w.relay.log(w.account)).unwrap();
    let revoke = revoke_entry(
        &w.host_identity_for_signing,
        state.state(),
        w.b.device_id(),
        RevokeReason::Lost,
        10,
    )
    .unwrap();
    w.relay.revoke(w.account, w.b.device_id(), revoke);

    let ended = next_event(&mut events, claudette::relay::session::SESSION_ENDED_EVENT).await;
    assert_eq!(ended.payload["reason"], end_reason::DEVICE_REVOKED);
    assert_eq!(
        t.ended_reason().as_deref(),
        Some(end_reason::DEVICE_REVOKED)
    );
    let mut closed = t.closed();
    tokio::time::timeout(Duration::from_secs(5), closed.wait_for(|c| *c))
        .await
        .unwrap()
        .unwrap();
    // Well inside the 800 ms grace period.
    wait_until(|| w.host.closed_ptys() == vec![pty]).await;
    assert!(w.acceptor().registry().get(&session_id).is_none());
    // A resume (or a new session) is not answered: the device is revoked.
    let again = w.connect(&w.b, Some(session_id)).await;
    assert!(again.is_err());
    // The other guest is unaffected.
    let tc = w.connect(&w.c, None).await.unwrap();
    assert_eq!(
        call(&tc, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
}

/// The role is read per request and per event (D24): lowering it takes
/// effect on the live session without reconnecting, the guest is told,
/// and the role table applies (a Viewer gets no terminals and no
/// terminal output, but still reads).
#[tokio::test]
async fn a_role_change_applies_to_the_live_session() {
    let w = World::new().await;
    let t = w.connect(&w.b, None).await.unwrap();
    let mut events = t.event_stream();
    assert!(
        call(&t, "spawn_pty", json!({}))
            .await
            .get("result")
            .is_some()
    );

    let session = w.acceptor().registry().get(&t.session_id()).unwrap();
    session.set_role(Role::Viewer);
    let changed = next_event(&mut events, claudette::relay::session::ROLE_CHANGED_EVENT).await;
    assert_eq!(changed.payload["role"], "viewer");
    assert_eq!(*t.role().borrow(), Some(Role::Viewer));

    let refused = call(&t, "spawn_pty", json!({})).await;
    assert_eq!(refused["error"]["code"], FORBIDDEN_RPC_CODE);
    assert_eq!(
        w.host.calls("spawn_pty").len(),
        1,
        "the refused call never reached the host"
    );
    assert_eq!(
        call(&t, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
    assert_eq!(w.host.calls("load_initial_data")[0].role, Role::Viewer);

    // Terminal output is Operator-only; chat activity reaches a Viewer.
    w.host.emit("pty-output");
    w.host.emit("agent-stream");
    let mut seen = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let e = events.recv().await.unwrap();
            seen.push(e.event.clone());
            if e.event == "agent-stream" {
                break;
            }
        }
    })
    .await
    .expect("agent-stream reaches a Viewer");
    assert!(
        !seen.iter().any(|e| e == "pty-output"),
        "a Viewer never receives terminal output: {seen:?}"
    );
    assert!(t.is_connected(), "a role change does not disconnect");
}

/// `authenticate` and `revoke_session` are not available inside a pipe
/// session (§10.4).
#[tokio::test]
async fn authentication_methods_are_not_available_on_relayed_sessions() {
    let w = World::new().await;
    let t = w.connect(&w.b, None).await.unwrap();
    for method in ["authenticate", "revoke_session"] {
        let r = call(&t, method, json!({"session_token": "x"})).await;
        assert_eq!(r["error"]["code"], -1);
        assert_eq!(r["error"]["message"], NOT_ON_RELAYED_SESSIONS);
    }
    assert!(w.host.calls.lock().unwrap().is_empty());
}

/// A guest that reconnects within the grace period resumes the same
/// logical session: its terminal stays open, it is told to resync, and
/// the terminal closes only once the session is finally abandoned.
#[tokio::test]
async fn reconnecting_during_the_grace_period_keeps_the_terminal() {
    let w = World::new().await;
    let t = w.connect(&w.b, None).await.unwrap();
    let pty = call(&t, "spawn_pty", json!({})).await["result"]["pty_id"]
        .as_u64()
        .unwrap();
    let session_id = t.session_id();

    // The pipe drops (relay restart, network change).
    w.relay.pipes()[0].cut();
    let mut closed = t.closed();
    tokio::time::timeout(Duration::from_secs(5), closed.wait_for(|c| *c))
        .await
        .unwrap()
        .unwrap();
    drop(t);

    let t2 = w.connect(&w.b, Some(session_id)).await.unwrap();
    assert!(t2.resumed());
    assert_eq!(t2.session_id(), session_id);
    let mut events = t2.event_stream();
    next_event(&mut events, claudette::transport::EVENTS_DROPPED_EVENT).await;
    // Past the original grace period: still open.
    tokio::time::sleep(timings().grace * 2).await;
    assert!(w.host.closed_ptys().is_empty());
    assert_eq!(
        w.acceptor().registry().get(&session_id).unwrap().ptys(),
        vec![pty]
    );
    assert_eq!(
        call(&t2, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );

    // Abandoned for good: closed once, after the grace period.
    t2.close().await.unwrap();
    drop(t2);
    wait_until(|| w.host.closed_ptys() == vec![pty]).await;
    let late = w.connect(&w.b, Some(session_id)).await.unwrap_err();
    assert_eq!(late, SessionError::Denied(DenyReason::ResumeUnknown));
}

/// Two guests on one host, concurrently: separate logical sessions,
/// interleaved requests each answered on its own session, and one
/// guest's departure closes only its own terminal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_guests_on_one_host() {
    let w = World::new().await;
    let (tb, tc) = tokio::join!(w.connect(&w.b, None), w.connect(&w.c, None));
    let (tb, tc) = (tb.unwrap(), tc.unwrap());
    assert_ne!(tb.session_id(), tc.session_id());
    let pty_b = call(&tb, "spawn_pty", json!({})).await["result"]["pty_id"]
        .as_u64()
        .unwrap();
    let pty_c = call(&tc, "spawn_pty", json!({})).await["result"]["pty_id"]
        .as_u64()
        .unwrap();

    async fn send_many(t: &RelayTransport, tag: &str) {
        let calls = (0..40).map(|i| {
            call(
                t,
                "load_chat_history",
                json!({"session_id": format!("{tag}-{i}")}),
            )
        });
        for r in futures_util::future::join_all(calls).await {
            assert_eq!(r["result"]["ok"], true);
        }
    }
    tokio::join!(send_many(&tb, "b"), send_many(&tc, "c"));
    let history = w.host.calls("load_chat_history");
    assert_eq!(history.len(), 80);
    for seen in &history {
        let tag = &seen.params["session_id"].as_str().unwrap()[..1];
        let expected = if tag == "b" {
            tb.session_id()
        } else {
            tc.session_id()
        };
        assert_eq!(
            seen.session_id,
            expected.to_string(),
            "answered on its own session"
        );
    }
    // Both receive host events.
    let (mut eb, mut ec) = (tb.event_stream(), tc.event_stream());
    w.host.emit("workspaces-changed");
    next_event(&mut eb, "workspaces-changed").await;
    next_event(&mut ec, "workspaces-changed").await;

    tb.close().await.unwrap();
    drop(tb);
    wait_until(|| w.host.closed_ptys() == vec![pty_b]).await;
    tokio::time::sleep(timings().grace).await;
    assert_eq!(w.host.closed_ptys(), vec![pty_b], "C's terminal stays open");
    assert_eq!(
        w.acceptor()
            .registry()
            .get(&tc.session_id())
            .unwrap()
            .ptys(),
        vec![pty_c]
    );
    assert_eq!(
        call(&tc, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
}

/// The host can end a session from its list (`ended_by_host`); stopping
/// the acceptor ends the rest and closes their terminals.
#[tokio::test]
async fn the_host_ends_sessions() {
    let mut w = World::new().await;
    let tb = w.connect(&w.b, None).await.unwrap();
    let tc = w.connect(&w.c, None).await.unwrap();
    let mut eb = tb.event_stream();
    let pty_c = call(&tc, "spawn_pty", json!({})).await["result"]["pty_id"]
        .as_u64()
        .unwrap();
    assert!(w.acceptor().registry().end_by_host(&tb.session_id()));
    let ended = next_event(&mut eb, claudette::relay::session::SESSION_ENDED_EVENT).await;
    assert_eq!(ended.payload["reason"], end_reason::ENDED_BY_HOST);

    let mut ec = tc.event_stream();
    w.acceptor.take().unwrap().stop().await;
    let ended = next_event(&mut ec, claudette::relay::session::SESSION_ENDED_EVENT).await;
    assert_eq!(ended.payload["reason"], end_reason::ENDED_BY_HOST);
    assert_eq!(w.host.closed_ptys(), vec![pty_c]);
    let _ = &w.mallory;
}

// ---- Review round: log heads, key substitution, teardown, limits ----

/// Revoke `device` as an honest relay does: it is cut off before the host
/// hears of the new log (§6.5), so nothing the host sends can reach it.
fn revoke(w: &World, device: [u8; 32]) {
    w.relay.revoke(w.account, device, revoke_record(w, device));
}

/// Revoke `device` in the log while the relay leaves it connected: a relay
/// that hides the revocation, or one whose clean-up failed. What ends the
/// session is then the host alone.
fn revoke_without_cut_off(w: &World, device: [u8; 32]) {
    w.relay.append_log(w.account, revoke_record(w, device));
}

/// The entry that revokes `device`, signed by the host.
fn revoke_record(w: &World, device: [u8; 32]) -> LogEntry {
    let state = VerifiedLog::verify(w.account, &w.relay.log(w.account)).unwrap();
    revoke_entry(
        &w.host_identity_for_signing,
        state.state(),
        device,
        RevokeReason::Lost,
        10,
    )
    .unwrap()
}

/// Wait for a transport to close and return why the host ended it.
async fn ended_reason(t: &RelayTransport) -> Option<String> {
    let mut closed = t.closed();
    tokio::time::timeout(Duration::from_secs(5), closed.wait_for(|c| *c))
        .await
        .expect("closed in time")
        .unwrap();
    t.ended_reason()
}

/// No `connect_answer` reaches `device` within a second.
async fn assert_unanswered(device: &LoopbackDevice) {
    let mut events = claudette::relay::session::Signaling::events(device);
    let answer = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Ok(RelayEvent::ConnectAnswer(a)) = events.recv().await {
                return a;
            }
        }
    })
    .await;
    assert!(answer.is_err(), "the host answered: {answer:?}");
}

/// A frozen host: the relay withholds a revocation from it (no
/// `device_log_updated`, and the log it serves the host stops before the
/// revoke). The phone, which has seen the revoke, connects; its `hello`
/// head is newer than the host's pin, so the host fetches the log again,
/// learns the tablet is revoked, and ends the tablet's live session.
#[tokio::test]
async fn a_frozen_host_ends_a_revoked_tablet_when_a_newer_head_arrives() {
    let w = World::new().await;
    let tablet = w.connect(&w.c, None).await.unwrap();
    let mut tablet_events = tablet.event_stream();
    // The relay hides the revoke from the host for one fetch (the one
    // that verifies the phone's offer) and never announces it.
    let served = w.relay.log(w.account).len();
    w.relay.withhold_log(w.host_id, w.account, served, Some(1));
    revoke_without_cut_off(&w, w.c.device_id());
    w.relay.announce_log_updated(w.account);

    let phone = w.connect(&w.b, None).await.unwrap();
    let ended = next_event(
        &mut tablet_events,
        claudette::relay::session::SESSION_ENDED_EVENT,
    )
    .await;
    assert_eq!(ended.payload["reason"], end_reason::DEVICE_REVOKED);
    // The phone is served.
    assert_eq!(
        call(&phone, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
}

/// The relay keeps withholding: the phone's head is one the relay will not
/// serve the host. That is a rollback (§6.6): the phone's session is
/// refused and every live session of the account ends, since the host can
/// no longer trust what it knows of that account's devices.
#[tokio::test]
async fn a_head_the_relay_withholds_refuses_the_session_and_ends_the_account() {
    let w = World::new().await;
    let tablet = w.connect(&w.c, None).await.unwrap();
    let served = w.relay.log(w.account).len();
    w.relay.withhold_log(w.host_id, w.account, served, None);
    revoke_without_cut_off(&w, w.c.device_id());

    let phone = w.connect(&w.b, None).await.unwrap();
    assert_eq!(
        ended_reason(&phone).await.as_deref(),
        Some(end_reason::DEVICE_LOG_ROLLBACK)
    );
    assert_eq!(
        ended_reason(&tablet).await.as_deref(),
        Some(end_reason::DEVICE_LOG_ROLLBACK)
    );
    assert!(w.host.calls("load_initial_data").is_empty());
    assert!(w.acceptor().registry().list().is_empty());
}

/// The guest checks the host's head the same way: a host head newer than
/// the guest's pin that the relay will not serve the guest fails the
/// connect with `device_log_rollback`.
#[tokio::test]
async fn a_guest_refuses_a_host_head_the_relay_will_not_serve() {
    let w = World::new().await;
    let served = w.relay.log(w.account).len();
    w.relay
        .withhold_log(w.b.device_id(), w.account, served, None);
    revoke_without_cut_off(&w, w.c.device_id());
    // The host has seen the newer log.
    w.host_dev.pin_account(w.account).unwrap();
    let err = w.connect(&w.b, None).await.unwrap_err();
    assert!(
        matches!(
            err,
            SessionError::PeerLog {
                reason: end_reason::DEVICE_LOG_ROLLBACK,
                ..
            }
        ),
        "{err:?}"
    );
    // Without the withholding the same connect succeeds.
    let w = World::new().await;
    revoke_without_cut_off(&w, w.c.device_id());
    w.host_dev.pin_account(w.account).unwrap();
    assert!(w.connect(&w.b, None).await.is_ok());
}

/// Verifying an offer fetches the guest account's log; when that moves the
/// pin, the account's live sessions are re-checked at once (here the relay
/// never announces the change to the host).
#[tokio::test]
async fn a_log_fetched_for_an_offer_rechecks_live_sessions() {
    let w = World::new().await;
    let tablet = w.connect(&w.c, None).await.unwrap();
    let mut tablet_events = tablet.event_stream();
    // No truncation, but no `device_log_updated` for the host either.
    w.relay
        .withhold_log(w.host_id, w.account, usize::MAX, Some(0));
    revoke_without_cut_off(&w, w.c.device_id());
    w.relay.announce_log_updated(w.account);
    let _phone = w.connect(&w.b, None).await.unwrap();
    let ended = next_event(
        &mut tablet_events,
        claudette::relay::session::SESSION_ENDED_EVENT,
    )
    .await;
    assert_eq!(ended.payload["reason"], end_reason::DEVICE_REVOKED);
}

/// Key substitution with a forged root: the relay serves the account's
/// log rooted at another key. The guest's pin refuses it
/// (`identity_changed`), and a request sent anyway, by the honest guest or
/// by the forged log's own device, is never answered and leaves nothing
/// on the host.
#[tokio::test]
async fn a_forged_root_is_refused_on_both_sides() {
    let w = World::new().await;
    let forger = identity();
    w.relay.set_log(w.account, log(w.account, &forger, &[]));
    let forged_device = w.relay.device(forger, w.account).unwrap();

    let err = w.connect(&w.b, None).await.unwrap_err();
    assert!(
        matches!(
            err,
            SessionError::Relay(claudette::relay::RelayError::Trust(
                claudette::relay::device_log::TrustError::IdentityChanged { .. }
            ))
        ),
        "{err:?}"
    );
    w.b.send_unchecked_connect_request(w.host_id, None).unwrap();
    assert_unanswered(&w.b).await;
    forged_device
        .send_unchecked_connect_request(w.host_id, None)
        .unwrap();
    assert_unanswered(&forged_device).await;
    assert!(w.acceptor().registry().list().is_empty());
    assert!(w.host.calls.lock().unwrap().is_empty());
}

/// Key substitution inside the chain: an add record for Mallory's key,
/// signed by Mallory rather than an active device. Guests refuse the log
/// (`SignerNotActive`), and Mallory's offers go unanswered.
#[tokio::test]
async fn an_add_record_signed_outside_the_chain_is_refused() {
    let w = World::new().await;
    let mallory = w.relay.device(identity(), w.account).unwrap();
    let id = claudette::relay::session::Signaling::identity(&*mallory);
    let state = VerifiedLog::verify(w.account, &w.relay.log(w.account)).unwrap();
    let (head_seq, head_hash) = state.state().head().unwrap();
    let p = id.public_identity();
    w.relay.append_log(
        w.account,
        DeviceRecord {
            account_id: w.account,
            seq: head_seq + 1,
            prev_hash: head_hash,
            created_at: 20,
            signer: p.ed25519_public,
            subject: p.ed25519_public,
            body: RecordBody::Add {
                x25519_pub: p.x25519_public,
                binding_sig: p.binding_signature,
                kind: DeviceKind::Mobile,
                name: "Totally the Pixel".into(),
            },
        }
        .sign(&id),
    );

    let err = w.connect(&w.b, None).await.unwrap_err();
    assert!(
        matches!(
            err,
            SessionError::Relay(claudette::relay::RelayError::Trust(
                claudette::relay::device_log::TrustError::Invalid(
                    claudette::relay::device_log::LogError::SignerNotActive { .. }
                )
            ))
        ),
        "{err:?}"
    );
    mallory
        .send_unchecked_connect_request(w.host_id, None)
        .unwrap();
    assert_unanswered(&mallory).await;
    assert!(w.acceptor().registry().list().is_empty());
    assert!(w.host.calls.lock().unwrap().is_empty());
}

/// A revoked guest that stopped reading cannot hold the session open: the
/// host's queues are full, yet the serving task ends and the host's end of
/// the pipe closes within a bound.
#[tokio::test]
async fn a_guest_that_stops_reading_is_torn_down_after_revocation() {
    let w = World::new().await;
    let baseline = w.host.events.receiver_count();
    let t = w.connect(&w.b, None).await.unwrap();
    let session_id = t.session_id();
    wait_until(|| w.host.events.receiver_count() == baseline + 1).await;
    let pipe = w.relay.pipes().last().unwrap().clone();
    pipe.pause_to_guest();
    for i in 0..3000 {
        w.host.emit("agent-stream");
        if i % 20 == 0 {
            tokio::task::yield_now().await;
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!pipe.host_closed());

    let start = std::time::Instant::now();
    revoke_without_cut_off(&w, w.b.device_id());
    w.relay.announce_log_updated(w.account);
    wait_until(|| {
        pipe.host_closed()
            && w.host.events.receiver_count() == baseline
            && w.acceptor().registry().get(&session_id).is_none()
    })
    .await;
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "torn down in {:?}",
        start.elapsed()
    );
}

/// When the acceptor misses relay events (its queue overflowed), it
/// re-checks every live session instead of waiting for the interval.
#[tokio::test]
async fn missed_relay_events_recheck_live_sessions() {
    let w = World::new().await;
    let tablet = w.connect(&w.c, None).await.unwrap();
    let mut tablet_events = tablet.event_stream();
    // Revoked, but the announcement is lost in the overflow below.
    revoke_without_cut_off(&w, w.c.device_id());
    for _ in 0..1000 {
        w.relay.inject_event(
            &w.host_id,
            RelayEvent::ConnectCancelled {
                request_id: "noise".into(),
                reason: "noise".into(),
            },
        );
    }
    let ended = next_event(
        &mut tablet_events,
        claudette::relay::session::SESSION_ENDED_EVENT,
    )
    .await;
    assert_eq!(ended.payload["reason"], end_reason::DEVICE_REVOKED);
}

/// A resume of a session that ended because access was revoked is denied
/// with the real reason (`no_access`), not `resume_unknown`.
#[tokio::test]
async fn a_resume_after_access_was_revoked_is_denied_with_no_access() {
    let w = World::new().await;
    let t = w.connect(&w.b, None).await.unwrap();
    let id = t.session_id();
    let registry = w.acceptor().registry();
    let session = registry.get(&id).unwrap();
    assert!(registry.end(&session, end_reason::ACCESS_REVOKED));
    assert_eq!(
        ended_reason(&t).await.as_deref(),
        Some(end_reason::ACCESS_REVOKED)
    );
    let err = w.connect(&w.b, Some(id)).await.unwrap_err();
    assert_eq!(err, SessionError::Denied(DenyReason::NoAccess));
}

/// One session runs at most `MAX_IN_FLIGHT_REQUESTS` requests at once;
/// the rest wait (the session stops reading) and all complete.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_flight_requests_are_capped_per_session() {
    use claudette_server::relay::MAX_IN_FLIGHT_REQUESTS;
    let w = World::new().await;
    let t = w.connect(&w.b, None).await.unwrap();
    let hold = Arc::new(tokio::sync::Semaphore::new(0));
    *w.host.hold.lock().unwrap() = Some(hold.clone());
    let total = MAX_IN_FLIGHT_REQUESTS + 8;
    let calls = futures_util::future::join_all(
        (0..total).map(|_| call(&t, "load_initial_data", json!({}))),
    );
    let check = async {
        wait_until(|| w.host.running.load(Ordering::SeqCst) == MAX_IN_FLIGHT_REQUESTS).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            w.host.most_running.load(Ordering::SeqCst),
            MAX_IN_FLIGHT_REQUESTS
        );
        hold.add_permits(total);
    };
    let (results, ()) = tokio::join!(calls, check);
    assert!(results.iter().all(|r| r["result"]["ok"] == true));
}

/// The relay serves the host a stale log while it verifies the phone's
/// offer, then stops answering. The phone's newer head cannot be checked:
/// only the phone's session is refused (`device_log_unavailable`); the
/// tablet's live session continues, since nothing shows the relay lied.
#[tokio::test]
async fn a_head_whose_log_cannot_be_fetched_refuses_only_that_session() {
    let w = World::new().await;
    let tablet = w.connect(&w.c, None).await.unwrap();
    let served = w.relay.log(w.account).len();
    w.relay.withhold_then_fail(w.host_id, w.account, served, 1);
    // The log grows (a new device), so the phone's head is newer than the
    // host's pin.
    let state = VerifiedLog::verify(w.account, &w.relay.log(w.account)).unwrap();
    let (head_seq, head_hash) = state.state().head().unwrap();
    let new_device = identity();
    let d = new_device.public_identity();
    w.relay.append_log(
        w.account,
        DeviceRecord {
            account_id: w.account,
            seq: head_seq + 1,
            prev_hash: head_hash,
            created_at: 30,
            signer: w.host_id,
            subject: d.ed25519_public,
            body: RecordBody::Add {
                x25519_pub: d.x25519_public,
                binding_sig: d.binding_signature,
                kind: DeviceKind::Mobile,
                name: "Tablet 2".into(),
            },
        }
        .sign(&w.host_identity_for_signing),
    );

    let phone = w.connect(&w.b, None).await.unwrap();
    assert_eq!(
        ended_reason(&phone).await.as_deref(),
        Some(end_reason::DEVICE_LOG_UNAVAILABLE)
    );
    // The tablet is untouched.
    assert_eq!(
        call(&tablet, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
    assert_eq!(w.acceptor().registry().list().len(), 1);
}

/// After a rollback ended the account's sessions, the account stays in
/// rollback (§6.7): the revoked tablet, which the relay also keeps in the
/// dark, reconnects with a head that matches the host's stale pin and is
/// still refused. No session, no terminal.
#[tokio::test]
async fn a_reconnect_after_a_rollback_is_refused() {
    let w = World::new().await;
    let tablet = w.connect(&w.c, None).await.unwrap();
    assert!(
        call(&tablet, "spawn_pty", json!({}))
            .await
            .get("result")
            .is_some()
    );
    let served = w.relay.log(w.account).len();
    w.relay.withhold_log(w.host_id, w.account, served, None);
    w.relay
        .withhold_log(w.c.device_id(), w.account, served, None);
    revoke_without_cut_off(&w, w.c.device_id());

    let phone = w.connect(&w.b, None).await.unwrap();
    assert_eq!(
        ended_reason(&phone).await.as_deref(),
        Some(end_reason::DEVICE_LOG_ROLLBACK)
    );
    assert_eq!(
        ended_reason(&tablet).await.as_deref(),
        Some(end_reason::DEVICE_LOG_ROLLBACK)
    );

    let again = w.connect(&w.c, None).await;
    assert!(
        matches!(again, Err(SessionError::Timeout(_))),
        "{:?}",
        again.err()
    );
    assert!(w.acceptor().registry().list().is_empty());
    assert_eq!(w.host.calls("spawn_pty").len(), 1);
}

/// The rollback floor clears once the host's pin reaches the head it was
/// in rollback against: the phone is served again.
#[tokio::test]
async fn the_rollback_floor_clears_once_the_pin_catches_up() {
    let w = World::new().await;
    let served = w.relay.log(w.account).len();
    w.relay.withhold_log(w.host_id, w.account, served, None);
    revoke_without_cut_off(&w, w.c.device_id());
    let phone = w.connect(&w.b, None).await.unwrap();
    assert_eq!(
        ended_reason(&phone).await.as_deref(),
        Some(end_reason::DEVICE_LOG_ROLLBACK)
    );
    // The relay serves the host the whole log again (still never
    // announcing it).
    w.relay
        .withhold_log(w.host_id, w.account, usize::MAX, Some(0));
    let phone = w.connect(&w.b, None).await.unwrap();
    assert_eq!(
        call(&phone, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
}

/// The device is checked against the pin as it is when the session is
/// about to be served, not as it was when its offer was verified: a
/// revocation the host learns in between (here without any re-check)
/// ends the session before any request is served.
#[tokio::test]
async fn a_device_revoked_between_offer_and_serve_is_not_served() {
    let w = World::new().await;
    w.relay.hold_pipes();
    let attempt = tokio::spawn({
        let c = w.c.clone();
        let host = w.host_id;
        async move { connect(&*c, host, None, "tablet", "t", timings()).await }
    });
    wait_until(|| w.acceptor().registry().list().len() == 1).await;
    revoke_without_cut_off(&w, w.c.device_id());
    // The host's pin advances past the revoke without a re-check.
    w.host_dev.pin_account(w.account).unwrap();
    w.relay.release_pipes();
    let tablet = attempt.await.unwrap().unwrap();
    assert_eq!(
        ended_reason(&tablet).await.as_deref(),
        Some(end_reason::DEVICE_REVOKED)
    );
    assert!(w.host.calls.lock().unwrap().is_empty());
}

/// A session that ended before its pipe arrived tells the guest why: the
/// real reason, and `ended_by_host` for an internal one (its grace period
/// ran out while the relay was slow to pair).
#[tokio::test]
async fn a_session_ended_before_its_transport_arrived_says_why() {
    let w = World::new().await;
    for revoked in [true, false] {
        w.relay.hold_pipes();
        let attempt = tokio::spawn({
            let c = w.c.clone();
            let host = w.host_id;
            async move { connect(&*c, host, None, "tablet", "t", timings()).await }
        });
        wait_until(|| w.acceptor().registry().list().len() == 1).await;
        let expected = if revoked {
            let registry = w.acceptor().registry();
            let id = uuid::Uuid::parse_str(&registry.list()[0].session_id).unwrap();
            registry.end(&registry.get(&id).unwrap(), end_reason::DEVICE_REVOKED);
            end_reason::DEVICE_REVOKED
        } else {
            // Past the 800 ms grace period.
            wait_until(|| w.acceptor().registry().list().is_empty()).await;
            end_reason::ENDED_BY_HOST
        };
        w.relay.release_pipes();
        let err = attempt.await.unwrap().unwrap_err();
        assert_eq!(err, SessionError::Ended(expected.to_string()));
    }
}

/// Fill a paused guest's pipe until the host's outbound queue is full.
async fn back_up(w: &World, pipe: &claudette::relay::session::loopback::PipeControl) {
    pipe.pause_to_guest();
    for i in 0..3000 {
        w.host.emit("agent-stream");
        if i % 20 == 0 {
            tokio::task::yield_now().await;
        }
    }
    // Every event was offered to the queue, and the pipe takes nothing
    // from it.
    wait_until(|| w.host.events.is_empty() && pipe.host_is_blocked()).await;
}

/// The final `session_ended` does not depend on room in a full outbound
/// queue: a guest that was only slow (its reads resume) still learns why
/// its session ended, instead of seeing a bare close. The host took the
/// access away, so the relay leaves the pipe open.
#[tokio::test]
async fn a_slow_guest_still_learns_why_its_session_ended() {
    let w = World::new().await;
    let t = w.connect(&w.b, None).await.unwrap();
    let pipe = w.relay.pipes().last().unwrap().clone();
    back_up(&w, &pipe).await;
    let registry = w.acceptor().registry();
    let session = registry.get(&t.session_id()).unwrap();
    assert!(registry.end(&session, end_reason::ACCESS_REVOKED));
    wait_until(|| registry.list().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    pipe.resume_to_guest();
    assert_eq!(
        ended_reason(&t).await.as_deref(),
        Some(end_reason::ACCESS_REVOKED)
    );
}

/// The same slow guest, revoked: the relay cuts its pipe with the host's
/// frames still queued, so the host's reason never arrives. The guest names
/// it from its own control socket (#1148), and the host drops the session
/// by itself.
#[tokio::test]
async fn a_slow_guest_that_is_revoked_learns_why_from_the_relay() {
    let w = World::new().await;
    let t = w.connect(&w.b, None).await.unwrap();
    let pipe = w.relay.pipes().last().unwrap().clone();
    back_up(&w, &pipe).await;
    revoke(&w, w.b.device_id());
    assert_eq!(
        ended_reason(&t).await.as_deref(),
        Some(end_reason::DEVICE_REVOKED)
    );
    wait_until(|| w.acceptor().registry().list().is_empty()).await;
}

/// Removing one of your own devices ends its session but leaves the
/// agents it prompted running: they are your own work, not a person's
/// whose access was taken away (#1126 review).
#[tokio::test]
async fn removing_an_own_device_leaves_its_agents_running() {
    let w = World::new().await;
    let t = w.connect(&w.b, None).await.unwrap();
    let v = call(
        &t,
        "send_chat_message",
        json!({"chat_session_id": "c1", "content": "hi"}),
    )
    .await;
    assert!(v.get("error").is_none(), "{v}");
    let pty = call(&t, "spawn_pty", json!({})).await["result"]["pty_id"]
        .as_u64()
        .unwrap();
    revoke(&w, w.b.device_id());
    assert_eq!(
        ended_reason(&t).await.as_deref(),
        Some(end_reason::DEVICE_REVOKED)
    );
    // The cleanup that would stop agents runs before terminals close.
    wait_until(|| w.host.closed_ptys() == vec![pty]).await;
    let stopped: Vec<String> = w
        .host
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.method == "stop_agent")
        .map(|c| c.params.to_string())
        .collect();
    assert!(stopped.is_empty(), "{stopped:?}");
}
