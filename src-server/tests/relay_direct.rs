//! Direct upgrade of relayed sessions (#1120, `relay/PROTOCOL.md` §11),
//! end to end in process: real signed connect requests and device logs,
//! the real Noise session over the in-process relay, and the real
//! relay-mode WSS listener on 127.0.0.1 with the guest's real
//! certificate-pinning client. No relay server.
//!
//! Each test pins one invariant of the upgrade: where the token and
//! candidates travel, what the token is bound to, that the certificate is
//! pinned and its fingerprint signed, that the cutover keeps requests,
//! terminals and event order, that failures fall back to the pipe, that
//! the same roles and revocations apply on the direct path, and that
//! nothing listens before a session asks for it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use claudette::device_identity::{DeviceIdentity, MemoryStore};
use claudette::relay::device_log::{
    DeviceKind, DeviceRecord, LogEntry, RecordBody, RevokeReason, VerifiedLog,
};
use claudette::relay::encoding::RelayOrigin;
use claudette::relay::enrol::{revoke_entry, root_entry};
use claudette::relay::path_stats::PathStatsRecorder;
use claudette::relay::session::acceptor::AcceptorConfig;
use claudette::relay::session::direct::{DirectContext, UpgradeToken};
use claudette::relay::session::loopback::{LoopbackDevice, LoopbackRelay};
use claudette::relay::session::{
    AcceptorHandle, Candidate, ConnectOptions, DirectEndpoint, DirectOffer, RelayTransport,
    SessionTimings, Signaling, TransportPath, UpgradeRequest, connect_with, end_reason,
    run_acceptor,
};
use claudette::remote_access::{AuthorizedCall, FORBIDDEN_RPC_CODE, Role};
use claudette::transport::ws::WebSocketTransport;
use claudette::transport::{EVENTS_DROPPED_EVENT, ServerEvent, Transport};
use claudette_server::relay::RpcSessionServer;
use claudette_server::relay_direct::{DirectListener, DirectListenerConfig, IdleGate};
use claudette_server::{RpcHost, ServerOptions};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, broadcast};
use uuid::Uuid;

#[derive(Debug, Clone)]
struct Seen {
    method: String,
    params: Value,
    role: Role,
    session_id: String,
}

struct RecordingHost {
    calls: Mutex<Vec<Seen>>,
    next_pty: Mutex<u64>,
    events: broadcast::Sender<Value>,
    /// While set, `load_initial_data` waits on it.
    hold: Mutex<Option<Arc<Semaphore>>>,
    running: AtomicUsize,
    /// `subscribe()` calls.
    subscribes: AtomicUsize,
}

impl RecordingHost {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            next_pty: Mutex::new(100),
            events: broadcast::channel(4096).0,
            hold: Mutex::new(None),
            running: AtomicUsize::new(0),
            subscribes: AtomicUsize::new(0),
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
        self.calls("close_pty")
            .iter()
            .filter_map(|c| c.params["pty_id"].as_u64())
            .collect()
    }

    fn emit(&self, n: u64) {
        let _ = self
            .events
            .send(json!({"event": "tick", "payload": {"n": n}}));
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
        });
        let hold = self.hold.lock().unwrap().clone();
        if let Some(hold) = hold.filter(|_| call.method() == "load_initial_data") {
            self.running.fetch_add(1, Ordering::SeqCst);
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
        self.subscribes.fetch_add(1, Ordering::SeqCst);
        self.events.subscribe()
    }

    async fn session_bypasses_approval(&self, _chat_session_id: &str) -> Option<bool> {
        None
    }
}

/// How the host offers its listener in a test.
#[derive(Default)]
struct Offer {
    /// Wait for a permit before offering (to hold the upgrade back).
    gate: Option<Arc<Semaphore>>,
    /// Offer this fingerprint instead of the listener's.
    fingerprint: Option<[u8; 32]>,
    /// Offer these candidates instead of the listener's.
    candidates: Option<Vec<Candidate>>,
    /// The listener's idle check (default 30 s).
    idle_check: Option<Duration>,
    /// Pause the listener's idle stop once (see `IdleGate`).
    idle_gate: Option<Arc<IdleGate>>,
}

struct TestOffer {
    listener: Arc<DirectListener>,
    offer: Offer,
}

#[async_trait::async_trait]
impl DirectOffer for TestOffer {
    async fn endpoint(&self, ctx: &DirectContext) -> Option<DirectEndpoint> {
        if let Some(gate) = &self.offer.gate {
            let _ = gate.acquire().await.map(|p| p.forget());
        }
        let mut e = self.listener.endpoint(ctx).await?;
        if let Some(fp) = self.offer.fingerprint {
            e.cert_fingerprint = fp;
        }
        if let Some(c) = &self.offer.candidates {
            e.candidates = c.clone();
        }
        Some(e)
    }
}

fn identity() -> DeviceIdentity {
    DeviceIdentity::load_or_create_in(&MemoryStore::new(), "test").unwrap()
}

fn id_of(d: &DeviceIdentity) -> [u8; 32] {
    d.public_identity().ed25519_public
}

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
        probe_connect: Duration::from_secs(2),
        probe_total: Duration::from_secs(4),
        ..SessionTimings::default()
    }
}

/// Host A (with a relay-mode listener on 127.0.0.1) and guests B and C of
/// the same account.
struct World {
    relay: Arc<LoopbackRelay>,
    account: Uuid,
    host_id: [u8; 32],
    host_signer: DeviceIdentity,
    host_dev: Arc<LoopbackDevice>,
    host: Arc<RecordingHost>,
    listener: Arc<DirectListener>,
    acceptor: AcceptorHandle,
    b: Arc<LoopbackDevice>,
    c: Arc<LoopbackDevice>,
    _tls: tempfile::TempDir,
    /// The host's path counters (#1130), queued, never written.
    stats: PathStatsRecorder,
}

impl World {
    async fn new(offer: Offer) -> Self {
        // The listener is on loopback, which a shipped guest never probes.
        claudette::relay::session::direct::allow_loopback_candidates(true);
        let relay = LoopbackRelay::new(RelayOrigin::parse("https://relay.example.com").unwrap());
        let account = Uuid::new_v4();
        let a_store = MemoryStore::new();
        let a = DeviceIdentity::load_or_create_in(&a_store, "a").unwrap();
        let host_signer = DeviceIdentity::load(&a_store, "a").unwrap().unwrap();
        let (b, c) = (identity(), identity());
        relay.set_log(account, log(account, &a, &[(&b, "Pixel"), (&c, "Laptop")]));
        let host_id = id_of(&a);
        let host_dev = relay.device(a, account).unwrap();
        let b = relay.device(b, account).unwrap();
        let c = relay.device(c, account).unwrap();
        let host = RecordingHost::new();
        let tls = tempfile::tempdir().unwrap();
        let listener = Arc::new(DirectListener::new(
            host.clone(),
            "Studio Mac".into(),
            DirectListenerConfig {
                port: 0,
                tls_dir: tls.path().to_path_buf(),
                candidates: Some(vec!["127.0.0.1".parse().unwrap()]),
                idle_check: offer.idle_check.unwrap_or(Duration::from_secs(30)),
                idle_gate: offer.idle_gate.clone(),
            },
        ));
        let acceptor = run_acceptor(
            host_dev.clone(),
            Arc::new(RpcSessionServer::new(host.clone())),
            AcceptorConfig {
                server_name: "Studio Mac".into(),
                app_version: "0.31.0-test".into(),
                timings: timings(),
                direct: Some(Arc::new(TestOffer {
                    listener: Arc::clone(&listener),
                    offer,
                })),
                access: None,
            },
        );
        let stats = PathStatsRecorder::unstarted(&tls.path().join("claudette.db"));
        acceptor.registry().record_paths(stats.clone());
        Self {
            relay,
            account,
            host_id,
            host_signer,
            host_dev,
            host,
            listener,
            acceptor,
            b,
            c,
            _tls: tls,
            stats,
        }
    }

    async fn connect(&self, guest: &Arc<LoopbackDevice>, direct: bool) -> RelayTransport {
        connect_with(
            &**guest,
            self.host_id,
            None,
            "guest",
            "0.31.0-test",
            timings(),
            ConnectOptions { direct_wss: direct },
        )
        .await
        .expect("connected")
    }

    fn ctx(&self) -> DirectContext {
        DirectContext {
            registry: Arc::clone(self.acceptor.registry()),
            signaling: self.host_dev.clone(),
        }
    }

    /// Start the listener (as a session asking for `direct_wss` would)
    /// and return its port and fingerprint.
    async fn listening(&self) -> (u16, [u8; 32]) {
        let e = self.listener.endpoint(&self.ctx()).await.unwrap();
        (e.candidates[0].port, e.cert_fingerprint)
    }

    /// Revoke `device` as an honest relay does: its pipes are cut and its
    /// control socket closed before the host hears of it (§6.5).
    fn revoke(&self, device: [u8; 32]) {
        self.relay
            .revoke(self.account, device, self.revoke_record(device));
    }

    /// The host hears of the revocation but the relay leaves the pipes open
    /// (its clean-up failed): only the host ends them.
    fn revoke_without_cut_off(&self, device: [u8; 32]) {
        self.relay
            .append_log(self.account, self.revoke_record(device));
        self.relay.announce_log_updated(self.account);
    }

    fn revoke_record(&self, device: [u8; 32]) -> LogEntry {
        let state = VerifiedLog::verify(self.account, &self.relay.log(self.account)).unwrap();
        revoke_entry(
            &self.host_signer,
            state.state(),
            device,
            RevokeReason::Lost,
            10,
        )
        .unwrap()
    }
}

async fn call(t: &RelayTransport, method: &str, params: Value) -> Value {
    t.send(json!({"method": method, "params": params}))
        .await
        .expect("response")
}

async fn wait_until(mut f: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(8), async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("condition");
}

async fn wait_path(t: &RelayTransport, path: TransportPath) {
    let mut p = t.path();
    tokio::time::timeout(Duration::from_secs(8), p.wait_for(|x| *x == path))
        .await
        .expect("path in time")
        .unwrap();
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

/// Send `authenticate` with `params` on a fresh pinned connection to the
/// listener, and return the response.
async fn authenticate_raw(port: u16, fp: &[u8; 32], params: Value) -> Value {
    let conn = WebSocketTransport::connect("127.0.0.1", port, Some(&hex::encode(fp)))
        .await
        .expect("pinned connection");
    conn.transport
        .send(json!({"method": "authenticate", "params": params}))
        .await
        .expect("response")
}

fn upgrade_params(
    signer: &DeviceIdentity,
    token: &UpgradeToken,
    session_id: Uuid,
    host_id: &[u8; 32],
    fp: &[u8; 32],
) -> Value {
    json!({"relay_upgrade": UpgradeRequest::sign(signer, token, session_id, host_id, fp).to_params()})
}

fn auth_failed(r: &Value) -> bool {
    r["error"]["code"] == -2
}

// ---- The upgrade itself ----

/// A guest that allows direct connections moves to the host's listener:
/// the same logical session, caller and role, and the host records the
/// path.
#[tokio::test]
async fn a_relayed_session_moves_to_the_direct_listener() {
    let w = World::new(Offer::default()).await;
    let t = w.connect(&w.b, true).await;
    wait_path(&t, TransportPath::Direct).await;
    let r = call(&t, "load_initial_data", json!({})).await;
    assert_eq!(r["result"], json!({"ok": true}));
    let seen = w.host.calls("load_initial_data");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].session_id, t.session_id().to_string());
    assert_eq!(seen[0].role, Role::Owner);
    let listed = w.acceptor.registry().list();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].transport, TransportPath::Direct);
    assert!(listed[0].attached);
    // The pipe is closed once drained.
    wait_until(|| w.relay.pipes()[0].host_closed()).await;
    assert!(t.is_connected());
    // The token was used up.
    assert!(w.acceptor.registry().upgrade_tokens().is_empty());
}

/// Requests in flight on the pipe when the session moves are answered on
/// the pipe, not failed; terminals opened before the move stay open and
/// are closed through the direct socket; the pipe closes once its last
/// request is answered.
#[tokio::test]
async fn the_cutover_keeps_in_flight_requests_and_terminals() {
    let gate = Arc::new(Semaphore::new(0));
    let w = World::new(Offer {
        gate: Some(Arc::clone(&gate)),
        ..Offer::default()
    })
    .await;
    let t = Arc::new(w.connect(&w.b, true).await);
    let pty = call(&t, "spawn_pty", json!({})).await["result"]["pty_id"]
        .as_u64()
        .unwrap();
    // Hold a request on the pipe.
    let hold = Arc::new(Semaphore::new(0));
    *w.host.hold.lock().unwrap() = Some(Arc::clone(&hold));
    let held = {
        let t = Arc::clone(&t);
        tokio::spawn(async move { call(&t, "load_initial_data", json!({})).await })
    };
    wait_until(|| w.host.running.load(Ordering::SeqCst) == 1).await;
    // Now let the host offer the listener; the session moves.
    gate.add_permits(1);
    wait_path(&t, TransportPath::Direct).await;
    assert_eq!(
        w.acceptor.registry().list()[0].transport,
        TransportPath::Direct
    );
    // Still open while its request is outstanding.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!w.relay.pipes()[0].host_closed());
    // New requests go direct and are served while the pipe request waits.
    *w.host.hold.lock().unwrap() = None;
    assert_eq!(
        call(&t, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
    hold.add_permits(1);
    let r = held.await.unwrap();
    assert_eq!(
        r["result"],
        json!({"ok": true}),
        "answered on the pipe: {r}"
    );
    wait_until(|| w.relay.pipes()[0].host_closed()).await;
    // The terminal survived the move and belongs to the session.
    assert!(w.host.closed_ptys().is_empty());
    assert_eq!(
        w.acceptor.registry().get(&t.session_id()).unwrap().ptys(),
        vec![pty]
    );
    let r = call(&t, "close_pty", json!({"pty_id": pty})).await;
    assert!(r.get("result").is_some(), "{r}");
    assert_eq!(w.host.closed_ptys(), vec![pty]);
    assert!(
        w.acceptor
            .registry()
            .get(&t.session_id())
            .unwrap()
            .ptys()
            .is_empty()
    );
}

/// Events emitted while the session moves arrive once each, in order,
/// with no `server-events-dropped`: the direct socket continues the
/// pipe's own subscription, and the guest holds direct events until the
/// pipe's `transport_moved`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn events_stay_in_order_across_the_cutover() {
    let gate = Arc::new(Semaphore::new(0));
    let w = World::new(Offer {
        gate: Some(Arc::clone(&gate)),
        ..Offer::default()
    })
    .await;
    let t = w.connect(&w.b, true).await;
    let mut events = t.event_stream();
    // A round trip, so the host's side is subscribed before the first
    // event.
    call(&t, "load_initial_data", json!({})).await;
    // Read while the events flow, as a client does.
    let collector = tokio::spawn(async move {
        let mut seen: Vec<u64> = Vec::new();
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let e = events.recv().await.expect("stream open");
                assert_ne!(e.event, EVENTS_DROPPED_EVENT, "no gap expected");
                if e.event == "tick" {
                    let n = e.payload["n"].as_u64().unwrap();
                    seen.push(n);
                    if n == u64::MAX {
                        break;
                    }
                }
            }
        })
        .await
        .expect("all events");
        seen
    });
    // Emit before, during and after the move: until the guest has been
    // on the direct socket for another 200 events.
    let host = Arc::clone(&w.host);
    let path = t.path();
    let emitter = tokio::spawn(async move {
        let mut n = 0u64;
        let mut after = 0;
        while after < 200 {
            host.emit(n);
            n += 1;
            if *path.borrow() == TransportPath::Direct {
                after += 1;
            }
            if n.is_multiple_of(4) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        n
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    gate.add_permits(1);
    let last = tokio::time::timeout(Duration::from_secs(8), emitter)
        .await
        .expect("moved")
        .unwrap();
    assert!(last > 200, "events flowed before the move too");
    w.host.emit(u64::MAX);
    let mut seen = collector.await.unwrap();
    assert_eq!(seen.pop(), Some(u64::MAX));
    assert_eq!(seen, (0..last).collect::<Vec<_>>());
}

// ---- Fallback ----

/// No candidate answers: the guest gives up within the probe budget and
/// the session stays on the pipe, fully working.
#[tokio::test]
async fn with_no_candidate_answering_the_session_stays_on_the_pipe() {
    let closed_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let w = World::new(Offer {
        candidates: Some(vec![Candidate {
            host: "127.0.0.1".into(),
            port: closed_port,
        }]),
        ..Offer::default()
    })
    .await;
    let t = w.connect(&w.b, true).await;
    tokio::time::sleep(timings().probe_total + Duration::from_millis(300)).await;
    assert_eq!(*t.path().borrow(), TransportPath::Pipe);
    assert_eq!(
        call(&t, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
    assert_eq!(
        w.acceptor.registry().list()[0].transport,
        TransportPath::Pipe
    );
    assert!(!w.relay.pipes()[0].host_closed());
}

/// A guest that turned direct connections off never gets candidates, and
/// the listener does not even start.
#[tokio::test]
async fn a_guest_without_direct_wss_stays_on_the_pipe_and_starts_nothing() {
    let w = World::new(Offer::default()).await;
    let t = w.connect(&w.b, false).await;
    assert_eq!(
        call(&t, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(*t.path().borrow(), TransportPath::Pipe);
    assert!(w.listener.port().await.is_none());
    assert!(w.acceptor.registry().upgrade_tokens().is_empty());
}

// ---- Listener lifecycle ----

/// Nothing listens until a session negotiates `direct_wss`: not when the
/// relay host starts, not while sessions stay on the pipe.
#[tokio::test]
async fn the_listener_starts_only_when_a_session_asks_for_it() {
    let w = World::new(Offer::default()).await;
    assert!(w.listener.port().await.is_none(), "not at start");
    let _pipe_only = w.connect(&w.c, false).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        w.listener.port().await.is_none(),
        "not for a pipe-only guest"
    );
    let t = w.connect(&w.b, true).await;
    wait_path(&t, TransportPath::Direct).await;
    assert!(w.listener.port().await.is_some());
    w.listener.stop().await;
    assert!(w.listener.port().await.is_none());
}

// ---- Certificate pinning ----

/// The guest pins the fingerprint it got inside Noise: a listener whose
/// certificate does not match is refused before any credential is sent
/// (the host never sees the token), and the session stays on the pipe.
#[tokio::test]
async fn a_wrong_certificate_fingerprint_is_refused() {
    let w = World::new(Offer {
        fingerprint: Some([0x42; 32]),
        ..Offer::default()
    })
    .await;
    let t = w.connect(&w.b, true).await;
    tokio::time::sleep(timings().probe_total + Duration::from_millis(300)).await;
    assert_eq!(*t.path().borrow(), TransportPath::Pipe);
    assert_eq!(
        w.acceptor.registry().upgrade_tokens().len(),
        1,
        "the token was never presented"
    );
    assert_eq!(
        call(&t, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
}

/// The proof signs the certificate fingerprint the guest saw. A guest
/// that was sent to another certificate (a substituted listener that
/// relays the token) fails at the real host, even with a valid token.
#[tokio::test]
async fn a_proof_over_another_certificate_is_refused() {
    let w = World::new(Offer::default()).await;
    let t = w.connect(&w.b, false).await;
    let (port, fp) = w.listening().await;
    let reg = w.acceptor.registry();
    let token = reg
        .upgrade_tokens()
        .mint(t.session_id(), w.b.device_id(), Duration::from_secs(60));
    let other_fp = [0x24; 32];
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(
            &w.b.identity(),
            &token,
            t.session_id(),
            &w.host_id,
            &other_fp,
        ),
    )
    .await;
    assert!(auth_failed(&r), "{r}");
    // And with the right fingerprint the same kind of proof passes
    // (control), on a fresh token.
    let token = reg
        .upgrade_tokens()
        .mint(t.session_id(), w.b.device_id(), Duration::from_secs(60));
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(&w.b.identity(), &token, t.session_id(), &w.host_id, &fp),
    )
    .await;
    assert_eq!(
        r["result"]["session_id"],
        json!(t.session_id().to_string()),
        "{r}"
    );
}

// ---- Tokens ----

/// A token works once.
#[tokio::test]
async fn an_upgrade_token_is_single_use() {
    let w = World::new(Offer::default()).await;
    let t = w.connect(&w.b, false).await;
    let (port, fp) = w.listening().await;
    let token = w.acceptor.registry().upgrade_tokens().mint(
        t.session_id(),
        w.b.device_id(),
        Duration::from_secs(60),
    );
    let params = upgrade_params(&w.b.identity(), &token, t.session_id(), &w.host_id, &fp);
    let first = authenticate_raw(port, &fp, params.clone()).await;
    assert!(first.get("result").is_some(), "{first}");
    let again = authenticate_raw(port, &fp, params).await;
    assert!(auth_failed(&again), "{again}");
}

/// A token is bound to its session and its guest device: another device
/// (even of the same account, signing correctly) or another session id
/// cannot use it, and trying burns it.
#[tokio::test]
async fn an_upgrade_token_is_bound_to_its_device_and_session() {
    let w = World::new(Offer::default()).await;
    let tb = w.connect(&w.b, false).await;
    let tc = w.connect(&w.c, false).await;
    let (port, fp) = w.listening().await;
    let tokens = w.acceptor.registry().upgrade_tokens();

    // C presents B's token for B's session, signed by C.
    let token = tokens.mint(tb.session_id(), w.b.device_id(), Duration::from_secs(60));
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(&w.c.identity(), &token, tb.session_id(), &w.host_id, &fp),
    )
    .await;
    assert!(auth_failed(&r), "{r}");
    // Burnt: B cannot use it after that either.
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(&w.b.identity(), &token, tb.session_id(), &w.host_id, &fp),
    )
    .await;
    assert!(auth_failed(&r), "{r}");

    // A token leaked from B's session, used by C for C's own session and
    // signed correctly by C: only the token's binding stands in the way.
    let token = tokens.mint(tb.session_id(), w.b.device_id(), Duration::from_secs(60));
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(&w.c.identity(), &token, tc.session_id(), &w.host_id, &fp),
    )
    .await;
    assert!(auth_failed(&r), "{r}");

    // B's token presented for C's session.
    let token = tokens.mint(tb.session_id(), w.b.device_id(), Duration::from_secs(60));
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(&w.b.identity(), &token, tc.session_id(), &w.host_id, &fp),
    )
    .await;
    assert!(auth_failed(&r), "{r}");

    // A device id claimed without its key: the proof does not verify.
    let token = tokens.mint(tb.session_id(), w.b.device_id(), Duration::from_secs(60));
    let mut forged =
        UpgradeRequest::sign(&w.c.identity(), &token, tb.session_id(), &w.host_id, &fp);
    forged.device_id = w.b.device_id();
    let r = authenticate_raw(port, &fp, json!({"relay_upgrade": forged.to_params()})).await;
    assert!(auth_failed(&r), "{r}");
    assert!(w.host.calls.lock().unwrap().is_empty());
}

/// A token expires, and a newer one replaces it.
#[tokio::test]
async fn an_upgrade_token_expires_and_is_replaced_by_a_newer_one() {
    let w = World::new(Offer::default()).await;
    let t = w.connect(&w.b, false).await;
    let (port, fp) = w.listening().await;
    let tokens = w.acceptor.registry().upgrade_tokens();
    let short = tokens.mint(t.session_id(), w.b.device_id(), Duration::from_millis(50));
    tokio::time::sleep(Duration::from_millis(120)).await;
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(&w.b.identity(), &short, t.session_id(), &w.host_id, &fp),
    )
    .await;
    assert!(auth_failed(&r), "expired: {r}");

    let old = tokens.mint(t.session_id(), w.b.device_id(), Duration::from_secs(60));
    let new = tokens.mint(t.session_id(), w.b.device_id(), Duration::from_secs(60));
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(&w.b.identity(), &old, t.session_id(), &w.host_id, &fp),
    )
    .await;
    assert!(auth_failed(&r), "replaced: {r}");
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(&w.b.identity(), &new, t.session_id(), &w.host_id, &fp),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
}

/// A token of a session that ended is gone with it, and a revoked device
/// cannot upgrade even with a token minted before the revocation.
#[tokio::test]
async fn a_revoked_device_cannot_upgrade() {
    let w = World::new(Offer::default()).await;
    let t = w.connect(&w.b, false).await;
    let (port, fp) = w.listening().await;
    let token = w.acceptor.registry().upgrade_tokens().mint(
        t.session_id(),
        w.b.device_id(),
        Duration::from_secs(60),
    );
    w.revoke(w.b.device_id());
    wait_until(|| w.acceptor.registry().get(&t.session_id()).is_none()).await;
    assert!(w.acceptor.registry().upgrade_tokens().is_empty());
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(&w.b.identity(), &token, t.session_id(), &w.host_id, &fp),
    )
    .await;
    assert!(auth_failed(&r), "{r}");
}

// ---- Older clients and the Share server ----

/// The relay-mode listener pairs nobody and takes no session tokens, and
/// the "Share this machine" server, which has no relay context, answers a
/// `relay_upgrade` exactly as an older server does. Its own token paths
/// are unchanged (covered in `wss_end_to_end.rs` and `pairing.rs`).
#[tokio::test]
async fn other_credentials_and_older_servers_are_unchanged() {
    let w = World::new(Offer::default()).await;
    let (port, fp) = w.listening().await;
    for params in [
        json!({"pairing_token": "anything", "client_name": "x"}),
        json!({"session_token": "anything"}),
    ] {
        let r = authenticate_raw(port, &fp, params).await;
        assert_eq!(r["error"]["code"], -2, "{r}");
    }

    let dir = tempfile::tempdir().unwrap();
    let mut share = claudette_server::start(
        ServerOptions {
            port: 0,
            bind: "127.0.0.1".into(),
            name: Some("Share".into()),
            no_mdns: true,
            config_path: Some(dir.path().join("server.toml")),
            tls_dir: Some(dir.path().to_path_buf()),
        },
        w.host.clone(),
    )
    .await
    .unwrap();
    let share_fp: [u8; 32] = hex::decode(&share.cert_fingerprint)
        .unwrap()
        .try_into()
        .unwrap();
    let t = w.connect(&w.b, false).await;
    let token = w.acceptor.registry().upgrade_tokens().mint(
        t.session_id(),
        w.b.device_id(),
        Duration::from_secs(60),
    );
    let r = authenticate_raw(
        share.port,
        &share_fp,
        upgrade_params(
            &w.b.identity(),
            &token,
            t.session_id(),
            &w.host_id,
            &share_fp,
        ),
    )
    .await;
    assert_eq!(
        r["error"],
        json!({"code": -2, "message": "Authentication failed (1/3)"})
    );
    share.stop_and_wait().await;
}

// ---- Roles and revocation on the direct path ----

/// The role is read per request on the direct path too: lowering it
/// applies at once, the guest is told by event, and a Viewer gets no
/// terminals.
#[tokio::test]
async fn a_role_change_reaches_a_direct_session() {
    let w = World::new(Offer::default()).await;
    let t = w.connect(&w.b, true).await;
    wait_path(&t, TransportPath::Direct).await;
    let mut events = t.event_stream();
    let session = w.acceptor.registry().get(&t.session_id()).unwrap();
    session.set_role(Role::Viewer);
    // Refused from the next request on, whether or not the notice has
    // arrived yet.
    let r = call(&t, "spawn_pty", json!({})).await;
    assert_eq!(r["error"]["code"], FORBIDDEN_RPC_CODE, "{r}");
    // A direct socket states the role it starts with, and that notice may
    // still be on its way when the stream is opened: any event before the
    // change says "owner".
    let changed = loop {
        let e = next_event(&mut events, claudette::relay::session::ROLE_CHANGED_EVENT).await;
        if e.payload["role"] != "owner" {
            break e;
        }
    };
    assert_eq!(changed.payload["role"], "viewer");
    assert_eq!(*t.role().borrow(), Some(Role::Viewer));
    let r = call(&t, "spawn_pty", json!({})).await;
    assert_eq!(r["error"]["code"], FORBIDDEN_RPC_CODE, "{r}");
    assert!(w.host.calls("spawn_pty").is_empty());
    assert_eq!(
        call(&t, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
}

/// Revoking the guest device ends its direct session at once: the guest
/// is told why, the socket closes, and its terminals close with no grace
/// period.
#[tokio::test]
async fn a_revoked_device_loses_its_direct_session() {
    let w = World::new(Offer::default()).await;
    let t = w.connect(&w.b, true).await;
    wait_path(&t, TransportPath::Direct).await;
    let pty = call(&t, "spawn_pty", json!({})).await["result"]["pty_id"]
        .as_u64()
        .unwrap();
    let mut events = t.event_stream();
    w.revoke(w.b.device_id());
    let ended = next_event(&mut events, claudette::relay::session::SESSION_ENDED_EVENT).await;
    assert_eq!(ended.payload["reason"], end_reason::DEVICE_REVOKED);
    let mut closed = t.closed();
    tokio::time::timeout(Duration::from_secs(5), closed.wait_for(|c| *c))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        t.ended_reason().as_deref(),
        Some(end_reason::DEVICE_REVOKED)
    );
    wait_until(|| w.host.closed_ptys() == vec![pty]).await;
}

/// A pipe still draining after the move stops as soon as the session
/// ends, not at the end of its 30 s drain window: a revoked guest gets
/// nothing more through it.
#[tokio::test]
async fn a_draining_pipe_stops_when_the_session_ends() {
    let gate = Arc::new(Semaphore::new(0));
    let w = World::new(Offer {
        gate: Some(Arc::clone(&gate)),
        ..Offer::default()
    })
    .await;
    let t = Arc::new(w.connect(&w.b, true).await);
    let hold = Arc::new(Semaphore::new(0));
    *w.host.hold.lock().unwrap() = Some(Arc::clone(&hold));
    let held = {
        let t = Arc::clone(&t);
        tokio::spawn(async move { call(&t, "load_initial_data", json!({})).await })
    };
    wait_until(|| w.host.running.load(Ordering::SeqCst) == 1).await;
    gate.add_permits(1);
    wait_path(&t, TransportPath::Direct).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!w.relay.pipes()[0].host_closed(), "draining");
    w.revoke_without_cut_off(w.b.device_id());
    tokio::time::timeout(Duration::from_secs(3), async {
        while !w.relay.pipes()[0].host_closed() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the draining pipe closed on revocation");
    hold.add_permits(1);
    let r = held.await.unwrap();
    assert!(r.get("error").is_some(), "no answer after the end: {r}");
}

/// The host moved the session but the guest never got its direct socket
/// (here: the `authenticate` result never reached it). The pipe then
/// carries no more events, so the guest closes at once and resumes,
/// instead of sitting on a silent pipe until the host's drain window ends.
#[tokio::test]
async fn a_move_the_guest_did_not_complete_closes_the_session_for_a_resume() {
    let w = World::new(Offer {
        fingerprint: Some([0x42; 32]),
        ..Offer::default()
    })
    .await;
    let t = w.connect(&w.b, true).await;
    tokio::time::sleep(timings().probe_total + Duration::from_millis(300)).await;
    assert_eq!(*t.path().borrow(), TransportPath::Pipe);
    let session = w.acceptor.registry().get(&t.session_id()).unwrap();
    let _direct = w.acceptor.registry().attach_direct(&session).unwrap();
    let mut closed = t.closed();
    tokio::time::timeout(Duration::from_secs(3), closed.wait_for(|c| *c))
        .await
        .expect("closed well before the 30 s drain")
        .unwrap();
}

/// The upgrade secret and the listener's addresses exist only inside the
/// Noise session: neither the bytes the relay forwarded on the pipe nor
/// any signaling message it delivered carry the token (raw or base64url),
/// the certificate fingerprint (raw or hex) or the listener's port.
#[tokio::test]
async fn candidates_and_token_never_reach_the_relay() {
    let w = World::new(Offer::default()).await;
    let t = w.connect(&w.b, true).await;
    let tokens = w.acceptor.registry().upgrade_tokens();
    wait_until(|| !tokens.minted().is_empty()).await;
    // Checked before the move completes too, so a leak that breaks the
    // session still fails here.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (_, fp) = w.listening().await;
    let port = w.listener.port().await.unwrap();
    let check = || {
        let wire = w.relay.pipes()[0].wire_bytes();
        let signaling = w.relay.signaling_log().join("\n");
        assert!(!wire.is_empty(), "the session went through the pipe");
        assert!(!signaling.is_empty(), "the connect went through the relay");
        let mut secrets: Vec<Vec<u8>> = vec![
            fp.to_vec(),
            hex::encode(fp).into_bytes(),
            hex::encode_upper(fp).into_bytes(),
            format!("\"port\":{port}").into_bytes(),
            format!(":{port}").into_bytes(),
            b"direct_candidates".to_vec(),
            b"upgrade_token".to_vec(),
        ];
        for token in tokens.minted() {
            secrets.push(token.to_vec());
            secrets.push(claudette::relay::encoding::b64(&token).into_bytes());
        }
        for secret in &secrets {
            let shown = String::from_utf8_lossy(secret);
            assert!(
                !wire.windows(secret.len()).any(|w| w == secret.as_slice()),
                "on the pipe outside Noise: {shown}"
            );
            assert!(
                !signaling
                    .as_bytes()
                    .windows(secret.len())
                    .any(|w| w == secret.as_slice()),
                "in signaling: {shown}"
            );
        }
    };
    check();
    wait_path(&t, TransportPath::Direct).await;
    check();
}

/// The move hands the pipe's own event subscription to the direct socket:
/// the host is subscribed once per session, not again by the upgrade
/// (which would open a window where events are missed or duplicated).
#[tokio::test]
async fn the_upgrade_takes_over_the_pipes_subscription() {
    let w = World::new(Offer::default()).await;
    let t = w.connect(&w.b, true).await;
    wait_path(&t, TransportPath::Direct).await;
    let r = call(&t, "load_initial_data", json!({})).await;
    assert_eq!(r["result"], json!({"ok": true}));
    assert_eq!(w.host.subscribes.load(Ordering::SeqCst), 1);
}

/// A pipe session served by the host's real serving loop, with a guest
/// end the test drives by hand (it never closes the pipe on its own).
struct RawPipe {
    guest: claudette::relay::session::SecureChannel,
    guest_in: tokio::sync::mpsc::Receiver<claudette::relay::session::Inbound>,
    registry: Arc<claudette::relay::session::SessionRegistry>,
    session: Arc<claudette::relay::session::LogicalSession>,
    host: Arc<RecordingHost>,
    serving: tokio::task::JoinHandle<()>,
    _cleanup: tokio::sync::mpsc::UnboundedReceiver<claudette::relay::session::Cleanup>,
}

impl RawPipe {
    async fn new(timings: SessionTimings) -> Self {
        use claudette::relay::session::noise::handshake;
        use claudette::relay::session::{
            GuestIdentity, Inbound, SecureChannel, SessionBinding, SessionRegistry, SessionServer,
            Side, memory_pipe,
        };
        let (a, b) = (identity(), identity());
        let (mut g, mut h) = memory_pipe();
        let binding = SessionBinding {
            pipe_id: Uuid::new_v4(),
            request_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            guest_device_id: id_of(&b),
            host_device_id: id_of(&a),
        };
        let (gt, ht) = tokio::join!(
            handshake(
                &mut g,
                &b,
                &a.public_identity().x25519_public,
                &binding,
                Side::Initiator,
                Duration::from_secs(5)
            ),
            handshake(
                &mut h,
                &a,
                &b.public_identity().x25519_public,
                &binding,
                Side::Responder,
                Duration::from_secs(5)
            ),
        );
        let (guest, mut guest_in) = SecureChannel::start(g, gt.unwrap(), timings);
        let (host_ch, mut host_in) = SecureChannel::start(h, ht.unwrap(), timings);
        let hello = json!({"type": "hello", "v": 1});
        guest.send_control(hello.clone()).await.unwrap();
        host_ch.send_control(hello).await.unwrap();
        assert!(matches!(host_in.recv().await, Some(Inbound::Control(_))));
        assert!(matches!(guest_in.recv().await, Some(Inbound::Control(_))));

        let (registry, cleanup) = SessionRegistry::new(timings);
        let session = registry.create(
            GuestIdentity {
                device_id: id_of(&b),
                account_id: Uuid::new_v4(),
                own_account: true,
                device_name: "Pixel".into(),
                device_fingerprint: String::new(),
                account_fingerprint: String::new(),
                display_name: None,
            },
            Role::Owner,
            claudette::remote_access::scope::Scope::Machine,
        );
        let attachment = registry.attach(&session).unwrap();
        let host = RecordingHost::new();
        let server = RpcSessionServer::new(host.clone());
        let serving = {
            let session = Arc::clone(&session);
            tokio::spawn(async move { server.serve(session, attachment, host_ch, host_in).await })
        };
        Self {
            guest,
            guest_in,
            registry,
            session,
            host,
            serving,
            _cleanup: cleanup,
        }
    }

    /// Move the session to a direct transport (as an accepted upgrade
    /// does) and read the pipe's `transport_moved`. Returns the direct
    /// attachment, which keeps the session on the direct path.
    async fn move_direct(&mut self) -> claudette::relay::session::Attachment {
        use claudette::relay::session::Inbound;
        let (direct, handoff) = self.registry.attach_direct(&self.session).unwrap();
        let handed = tokio::time::timeout(Duration::from_secs(5), handoff.unwrap())
            .await
            .unwrap();
        assert!(handed.is_ok());
        loop {
            let moved = tokio::time::timeout(Duration::from_secs(5), self.guest_in.recv())
                .await
                .unwrap();
            match moved {
                Some(Inbound::Control(c)) if c["type"] == "transport_moved" => return direct,
                Some(_) => {}
                None => panic!("pipe closed before transport_moved"),
            }
        }
    }
}

/// The host does not rely on the guest to close a pipe after a move: a
/// guest that keeps its moved pipe open still loses it as soon as the
/// session ends, well inside the drain window, and nothing it sends
/// there afterwards is served.
#[tokio::test]
async fn a_moved_pipe_held_open_by_the_guest_ends_with_the_session() {
    use claudette::relay::session::Inbound;
    let mut p = RawPipe::new(timings()).await;
    let _direct = p.move_direct().await;
    // The guest keeps the pipe open. The session ends.
    p.registry.end(&p.session, end_reason::DEVICE_REVOKED);
    let ended = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match p.guest_in.recv().await {
                Some(Inbound::Control(c)) if c["type"] == "session_ended" => return Some(c),
                Some(_) => {}
                None => return None,
            }
        }
    })
    .await
    .expect("the host ended the moved pipe at once");
    assert_eq!(ended.unwrap()["reason"], end_reason::DEVICE_REVOKED);
    tokio::time::timeout(Duration::from_secs(3), p.serving)
        .await
        .expect("the pipe's serving loop stopped")
        .unwrap();
    let _ = p
        .guest
        .send_json(&json!({"id": 1, "method": "load_initial_data", "params": {}}))
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(p.host.calls.lock().unwrap().is_empty());
}

fn short_drain(request: Duration) -> SessionTimings {
    SessionTimings {
        cutover_drain: Duration::from_millis(300),
        request,
        ..timings()
    }
}

/// With nothing outstanding, a moved pipe the guest keeps open closes when
/// the session's `cutover_drain` runs out, not before and not at a fixed
/// 30 s.
#[tokio::test]
async fn an_idle_moved_pipe_closes_when_the_drain_runs_out() {
    let mut p = RawPipe::new(short_drain(Duration::from_secs(10))).await;
    let _direct = p.move_direct().await;
    let moved = tokio::time::Instant::now();
    tokio::time::timeout(Duration::from_secs(3), &mut p.serving)
        .await
        .expect("closed at the end of the drain")
        .unwrap();
    assert!(
        moved.elapsed() >= Duration::from_millis(250),
        "closed before the drain ran out: {:?}",
        moved.elapsed()
    );
}

/// A request the pipe carried that is still running when the drain runs
/// out keeps the pipe open until it is answered there.
#[tokio::test]
async fn a_request_running_at_the_end_of_the_drain_is_still_answered_on_the_pipe() {
    use claudette::relay::session::Inbound;
    let mut p = RawPipe::new(short_drain(Duration::from_secs(10))).await;
    let hold = Arc::new(Semaphore::new(0));
    *p.host.hold.lock().unwrap() = Some(Arc::clone(&hold));
    p.guest
        .send_json(&json!({"id": 7, "method": "load_initial_data", "params": {}}))
        .await
        .unwrap();
    let running = Arc::clone(&p.host);
    wait_until(|| running.running.load(Ordering::SeqCst) == 1).await;
    let _direct = p.move_direct().await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(!p.serving.is_finished(), "closed with a request running");
    hold.add_permits(1);
    let answer = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match p.guest_in.recv().await {
                Some(Inbound::Message(m)) if m["id"] == 7 => return m,
                Some(_) => {}
                None => panic!("pipe closed before the answer"),
            }
        }
    })
    .await
    .expect("answered on the pipe");
    assert_eq!(answer["result"], json!({"ok": true}));
    tokio::time::timeout(Duration::from_secs(3), &mut p.serving)
        .await
        .expect("closed once answered")
        .unwrap();
}

/// The extension is bounded: past one `request` timeout more, the pipe
/// closes whatever is still running.
#[tokio::test]
async fn the_drain_extension_ends_after_one_request_timeout() {
    let mut p = RawPipe::new(short_drain(Duration::from_millis(600))).await;
    let hold = Arc::new(Semaphore::new(0));
    *p.host.hold.lock().unwrap() = Some(Arc::clone(&hold));
    p.guest
        .send_json(&json!({"id": 7, "method": "load_initial_data", "params": {}}))
        .await
        .unwrap();
    let running = Arc::clone(&p.host);
    wait_until(|| running.running.load(Ordering::SeqCst) == 1).await;
    let _direct = p.move_direct().await;
    let moved = tokio::time::Instant::now();
    tokio::time::timeout(Duration::from_secs(3), &mut p.serving)
        .await
        .expect("closed after the extension")
        .unwrap();
    assert!(
        moved.elapsed() >= Duration::from_millis(800),
        "closed before drain + request: {:?}",
        moved.elapsed()
    );
    hold.add_permits(1);
}

// ---- The listener's lifetime and exposure ----

/// An upgrade cancelled while it waits for the pipe's handoff (here: the
/// listener stops) still detaches the socket it attached, so the session
/// gets its grace period instead of staying attached to nothing.
#[tokio::test]
async fn an_upgrade_dropped_mid_handoff_leaves_the_session_to_its_grace() {
    use claudette::relay::session::GuestIdentity;
    let w = World::new(Offer::default()).await;
    let registry = Arc::clone(w.acceptor.registry());
    let session = registry.create(
        GuestIdentity {
            device_id: w.b.device_id(),
            account_id: w.account,
            own_account: true,
            device_name: "Pixel".into(),
            device_fingerprint: String::new(),
            account_fingerprint: String::new(),
            display_name: None,
        },
        Role::Owner,
        claudette::remote_access::scope::Scope::Machine,
    );
    // A pipe attachment nobody serves: the handoff never comes.
    let _pipe = registry.attach(&session).unwrap();
    let (port, fp) = w.listening().await;
    let token =
        registry
            .upgrade_tokens()
            .mint(session.id, w.b.device_id(), Duration::from_secs(60));
    let params = upgrade_params(&w.b.identity(), &token, session.id, &w.host_id, &fp);
    let upgrading = tokio::spawn(async move {
        let conn = WebSocketTransport::connect("127.0.0.1", port, Some(&hex::encode(fp)))
            .await
            .expect("pinned connection");
        let _ = conn
            .transport
            .send(json!({"method": "authenticate", "params": params}))
            .await;
    });
    wait_until(|| session.transport_path() == TransportPath::Direct).await;
    assert!(session.is_attached());
    w.listener.stop().await;
    wait_until(|| !session.is_attached()).await;
    wait_until(|| registry.get(&session.id).is_none()).await;
    upgrading.abort();
}

/// The listener binds only the addresses it offers, never the wildcard.
#[tokio::test]
async fn the_listener_binds_only_the_offered_addresses() {
    let w = World::new(Offer::default()).await;
    let (port, _) = w.listening().await;
    let bound = w.listener.addresses().await;
    assert_eq!(
        bound,
        vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))]
    );
    assert!(bound.iter().all(|a| !a.ip().is_unspecified()));
}

/// The listener stops once no session holds a live upgrade token or a
/// direct connection, and starts again on the next offer.
#[tokio::test]
async fn an_idle_listener_stops_and_starts_again_on_the_next_offer() {
    let check = Duration::from_millis(150);
    let w = World::new(Offer {
        idle_check: Some(check),
        ..Offer::default()
    })
    .await;
    let registry = Arc::clone(w.acceptor.registry());

    // Started with nothing to wait for: it stops.
    w.listening().await;
    wait_until_async(&w.listener, false, "idle from the start").await;

    // A live token keeps it up.
    w.listening().await;
    let t = w.connect(&w.b, false).await;
    let _token =
        registry
            .upgrade_tokens()
            .mint(t.session_id(), w.b.device_id(), Duration::from_secs(2));
    tokio::time::sleep(check * 4).await;
    assert!(
        w.listener.port().await.is_some(),
        "stopped with a live token"
    );
    // Once it expires, the listener goes.
    wait_until_async(&w.listener, false, "token expired").await;

    // A direct connection keeps it up after its token is used.
    let d = w.connect(&w.c, true).await;
    wait_path(&d, TransportPath::Direct).await;
    assert!(registry.upgrade_tokens().is_empty());
    tokio::time::sleep(check * 4).await;
    assert!(
        w.listener.port().await.is_some(),
        "stopped under a direct connection"
    );
    let r = call(&d, "load_initial_data", json!({})).await;
    assert_eq!(r["result"], json!({"ok": true}));
    // The direct connection goes: so does the listener.
    drop(d);
    wait_until_async(&w.listener, false, "direct connection gone").await;
    // And the next offer starts it again.
    w.listening().await;
    assert!(w.listener.port().await.is_some());
}

async fn wait_until_async(listener: &DirectListener, running: bool, what: &str) {
    tokio::time::timeout(Duration::from_secs(8), async {
        while listener.port().await.is_some() != running {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("listener running={running}: {what}"));
}

/// A role changed while the session is between transports (the pipe has
/// stopped carrying notices, the direct socket has not started) still
/// reaches the guest: the direct socket states the role when it starts.
#[tokio::test]
async fn a_role_change_during_the_cutover_reaches_the_direct_socket() {
    use claudette::relay::session::GuestIdentity;
    let w = World::new(Offer::default()).await;
    let registry = Arc::clone(w.acceptor.registry());
    let session = registry.create(
        GuestIdentity {
            device_id: w.b.device_id(),
            account_id: w.account,
            own_account: true,
            device_name: "Pixel".into(),
            device_fingerprint: String::new(),
            account_fingerprint: String::new(),
            display_name: None,
        },
        Role::Owner,
        claudette::remote_access::scope::Scope::Machine,
    );
    // A pipe attachment nobody serves: the upgrade waits out its handoff,
    // which leaves time to change the role mid-cutover.
    let _pipe = registry.attach(&session).unwrap();
    let (port, fp) = w.listening().await;
    let token =
        registry
            .upgrade_tokens()
            .mint(session.id, w.b.device_id(), Duration::from_secs(60));
    let params = upgrade_params(&w.b.identity(), &token, session.id, &w.host_id, &fp);
    let conn = WebSocketTransport::connect("127.0.0.1", port, Some(&hex::encode(fp)))
        .await
        .expect("pinned connection");
    let mut events = conn.transport.event_stream();
    let authenticating = {
        let transport = Arc::new(conn.transport);
        let t = Arc::clone(&transport);
        (
            tokio::spawn(async move {
                t.send(json!({"method": "authenticate", "params": params}))
                    .await
            }),
            transport,
        )
    };
    wait_until(|| session.transport_path() == TransportPath::Direct).await;
    session.set_role(Role::Viewer);
    let r = tokio::time::timeout(Duration::from_secs(10), authenticating.0)
        .await
        .expect("authenticated")
        .unwrap()
        .expect("response");
    assert!(r.get("result").is_some(), "{r}");
    let changed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let e = events.recv().await.expect("event stream open");
            if e.event == claudette::relay::session::ROLE_CHANGED_EVENT {
                return e;
            }
        }
    })
    .await
    .expect("the role was stated on the direct socket");
    assert_eq!(changed.payload["role"], "viewer");
}

/// An offer that races the idle stop (the idle task has decided to stop
/// but not stopped yet) still hands out a listener that answers: the offer
/// waits for the stop, sees it, and starts the listener again.
#[tokio::test]
async fn an_offer_racing_the_idle_stop_gets_a_listener_that_answers() {
    let gate = Arc::new(IdleGate::default());
    let w = World::new(Offer {
        // Long enough that the restarted listener is not idle again before
        // the test connects.
        idle_check: Some(Duration::from_millis(600)),
        idle_gate: Some(Arc::clone(&gate)),
        ..Offer::default()
    })
    .await;
    w.listening().await;
    tokio::time::timeout(Duration::from_secs(5), gate.reached())
        .await
        .expect("the idle task decided to stop");
    let offer = {
        let listener = Arc::clone(&w.listener);
        let ctx = w.ctx();
        tokio::spawn(async move { listener.endpoint(&ctx).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    gate.release();
    let e = tokio::time::timeout(Duration::from_secs(5), offer)
        .await
        .expect("offered in time")
        .unwrap()
        .expect("an endpoint");
    // Let a stop that raced the offer land before connecting.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let conn = WebSocketTransport::connect(
        "127.0.0.1",
        e.candidates[0].port,
        Some(&hex::encode(e.cert_fingerprint)),
    )
    .await;
    assert!(conn.is_ok(), "the offered listener answers");
}

#[path = "relay_direct/path_stats.rs"]
mod path_stats;
