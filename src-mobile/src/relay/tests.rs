//! The phone's relay wiring. No test touches the real keychain or the
//! network: dependencies come from a factory that records whether it was
//! called, and relayed sessions run over core's in-process loopback relay.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use claudette::db::Database;
use claudette::device_identity::{DeviceIdentity, MemoryStore, SecretStore, install_account};
use claudette::relay::device_log::{DeviceKind, DeviceRecord, LogEntry, RecordBody, VerifiedLog};
use claudette::relay::encoding::{RelayOrigin, b64};
use claudette::relay::enrol::root_entry;
use claudette::relay::pins::PinStore;
use claudette::relay::session::loopback::LoopbackRelay;
use claudette::relay::session::{
    AcceptorConfig, Attachment, Inbound, LogicalSession, SecureChannel, SessionServer,
    SessionTimings, end_reason, run_acceptor,
};
use claudette::relay::{OwnDevice, RelayError};
use claudette::transport::Transport;
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::*;

pub(crate) const ORIGIN: &str = "https://relay.example.com";
const LINK: &str = "https://relay.example.com/enrol#v=1&s=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&d=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn identity() -> DeviceIdentity {
    DeviceIdentity::load_or_create_in(&MemoryStore::new(), "x").unwrap()
}

fn db(dir: &Path) -> PathBuf {
    let path = relay_db_path(dir).unwrap();
    Database::open(&path).unwrap();
    path
}

/// Pin an account rooted at a fresh identity; `own` marks it this
/// phone's.
fn pin(path: &Path, own: bool) {
    let account = Uuid::new_v4();
    let entry = root_entry(&identity(), account, DeviceKind::Desktop, "Mac", 1).unwrap();
    let log = VerifiedLog::verify(account, &[entry]).unwrap();
    PinStore::new(path.to_path_buf(), RelayOrigin::parse(ORIGIN).unwrap())
        .pin_first(&log, own, None)
        .unwrap();
}

/// A relay state whose dependencies fail (standing in for the keychain
/// and the network) and record that they were asked for.
fn state() -> (RelayState, Arc<AtomicBool>) {
    let called = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&called);
    let deps: DepsFactory = Arc::new(move |_| {
        flag.store(true, Ordering::SeqCst);
        Err(RelayError::Keychain("not in tests".into()))
    });
    (RelayState::new(deps), called)
}

#[test]
fn one_scan_tells_pairing_from_enrolment() {
    assert_eq!(classify("claudette://mac.local:7683/tok"), Scanned::Pairing);
    assert_eq!(classify(&format!("  {LINK}\n")), Scanned::RelayEnrolment);
    assert_eq!(classify("https://relay.example.com/"), Scanned::Unknown);
    assert_eq!(classify("hello"), Scanned::Unknown);
}

#[test]
fn enrol_input_is_a_link_or_an_address_and_a_code() {
    match EnrolInput::parse(LINK, None).unwrap() {
        EnrolInput::Link(qr) => assert_eq!(qr.origin.as_str(), ORIGIN),
        other => panic!("{other:?}"),
    }
    // A blank code means "this is a link".
    assert!(matches!(
        EnrolInput::parse(LINK, Some("  ")).unwrap(),
        EnrolInput::Link(_)
    ));
    match EnrolInput::parse("relay.example.com", Some(" ABCD-EFGH ")).unwrap() {
        EnrolInput::Code { origin, code } => {
            assert_eq!(origin.as_str(), ORIGIN);
            assert_eq!(code, "ABCD-EFGH");
        }
        other => panic!("{other:?}"),
    }
    assert!(EnrolInput::parse("claudette://h/t", None).is_err());
    assert!(EnrolInput::parse("http://", Some("ABCD")).is_err());
}

#[test]
fn status_reads_the_database_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    let (relay, called) = state();

    let s = relay.status(&path).unwrap();
    assert!(s.supported && !s.enrolled && s.relay_url.is_none());

    save_settings(&path, &RelayOrigin::parse(ORIGIN).unwrap()).unwrap();
    assert!(!relay.status(&path).unwrap().enrolled, "settings alone");

    pin(&path, false);
    assert!(
        !relay.status(&path).unwrap().enrolled,
        "another account's pin"
    );

    let dir2 = tempfile::tempdir().unwrap();
    let path2 = db(dir2.path());
    save_settings(&path2, &RelayOrigin::parse(ORIGIN).unwrap()).unwrap();
    pin(&path2, true);
    let s = relay.status(&path2).unwrap();
    assert!(s.enrolled);
    assert_eq!(s.relay_url.as_deref(), Some(ORIGIN));

    assert!(!called.load(Ordering::SeqCst), "status built dependencies");
}

#[tokio::test]
async fn an_unenrolled_phone_never_touches_the_keychain() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    let (relay, called) = state();

    // Relay off.
    assert!(relay.enrolled_client(&path).await.unwrap().is_none());
    assert!(relay.devices(&path).await.unwrap().is_empty());
    // Relay on but not enrolled (D52).
    save_settings(&path, &RelayOrigin::parse(ORIGIN).unwrap()).unwrap();
    assert!(relay.devices(&path).await.unwrap().is_empty());
    let e = relay.open(&path, "abc", "phone").await.unwrap_err();
    assert!(e.contains("not enrolled"), "{e}");

    assert!(!called.load(Ordering::SeqCst));
}

#[tokio::test]
async fn an_enrolled_phone_builds_its_dependencies_on_demand() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    save_settings(&path, &RelayOrigin::parse(ORIGIN).unwrap()).unwrap();
    pin(&path, true);
    let (relay, called) = state();

    let e = relay.devices(&path).await.unwrap_err();
    assert!(e.contains("not in tests"), "{e}");
    assert!(called.load(Ordering::SeqCst));
}

#[tokio::test]
async fn turning_off_keeps_the_enrolment_for_turning_back_on() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    save_settings(&path, &RelayOrigin::parse(ORIGIN).unwrap()).unwrap();
    pin(&path, true);
    let (relay, called) = state();

    relay.turn_off(&path).await.unwrap();
    let s = relay.status(&path).unwrap();
    assert!(!s.enrolled && s.turned_off);
    assert_eq!(s.relay_url.as_deref(), Some(ORIGIN));
    // Off means off: nothing starts.
    assert!(relay.devices(&path).await.unwrap().is_empty());

    relay.turn_on(&path).unwrap();
    let s = relay.status(&path).unwrap();
    assert!(s.enrolled && !s.turned_off);
    assert!(!called.load(Ordering::SeqCst));
}

#[test]
fn turning_on_needs_an_enrolment() {
    let dir = tempfile::tempdir().unwrap();
    let (relay, _) = state();
    assert!(relay.turn_on(&relay_db_path(dir.path()).unwrap()).is_err());
    let path = db(dir.path());
    save_settings(&path, &RelayOrigin::parse(ORIGIN).unwrap()).unwrap();
    assert!(relay.turn_on(&path).is_err(), "settings without a pin");
}

#[test]
fn status_on_a_fresh_install_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = relay_db_path(dir.path()).unwrap();
    let (relay, _) = state();
    let s = relay.status(&path).unwrap();
    assert!(s.supported && !s.enrolled && !s.turned_off);
    assert!(!path.exists());
}

#[test]
fn the_install_id_is_kept_and_names_the_keychain_item() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    let id = install_id(&path).unwrap();
    assert_eq!(install_id(&path).unwrap(), id);
    let other = tempfile::tempdir().unwrap();
    assert_ne!(install_id(&db(other.path())).unwrap(), id, "a reinstall");
}

#[tokio::test]
async fn flows_without_a_started_relay_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    let (relay, _) = state();
    assert!(matches!(
        relay.poll_enrol(&path).await,
        EnrolProgress::Failed { .. }
    ));
    assert!(matches!(
        relay.confirm_enrol(&path, true).await,
        EnrolProgress::Failed { .. }
    ));
    assert!(matches!(
        relay.poll_sign_in("phone").await,
        SignInProgress::Failed { .. }
    ));
    // A link whose relay cannot be started surfaces the reason.
    let e = relay
        .begin_enrol(
            &path,
            EnrolInput::parse(LINK, None).unwrap(),
            "phone",
            false,
        )
        .await
        .unwrap_err();
    assert!(e.contains("not in tests"), "{e}");
}

fn device(id: &str, kind: DeviceKind, is_self: bool) -> OwnDevice {
    OwnDevice {
        device_id: id.into(),
        name: id.into(),
        kind,
        fingerprint: String::new(),
        is_self,
        online: None,
    }
}

#[test]
fn the_device_list_shows_machines_not_phones_or_itself() {
    let shown = hosts(vec![
        device("me", DeviceKind::Mobile, true),
        device("ipad", DeviceKind::Mobile, false),
        device("mac", DeviceKind::Desktop, false),
        device("vm", DeviceKind::Server, false),
    ]);
    let ids: Vec<_> = shown.iter().map(|d| d.device_id.as_str()).collect();
    assert_eq!(ids, ["mac", "vm"]);
}

// ---- Relayed sessions over the loopback relay ----

/// Answers every request with the method it was asked, and says why the
/// session ended, as the real server does.
struct Echo;

#[async_trait::async_trait]
impl SessionServer for Echo {
    async fn serve(
        &self,
        session: Arc<LogicalSession>,
        _attachment: Attachment,
        channel: SecureChannel,
        mut inbound: mpsc::Receiver<Inbound>,
    ) {
        let mut ended = session.ended_signal();
        loop {
            let msg = tokio::select! {
                msg = inbound.recv() => match msg {
                    Some(msg) => msg,
                    None => break,
                },
                reason = async { ended.wait_for(|r| r.is_some()).await.ok().and_then(|r| *r) } => {
                    let reason = end_reason::wire(reason.unwrap_or_default());
                    channel.end_with_control(json!({"type": "session_ended", "reason": reason}));
                    break;
                }
            };
            if let Inbound::Message(v) = msg
                && let Some(id) = v.get("id").cloned()
            {
                let reply = json!({"id": id, "result": {"echo": v["method"]}});
                if channel.send_json(&reply).await.is_err() {
                    break;
                }
            }
        }
    }

    async fn close_ptys(&self, _session: Arc<LogicalSession>, _ptys: Vec<u64>) {}
}

fn timings() -> SessionTimings {
    SessionTimings {
        handshake: Duration::from_secs(5),
        hello: Duration::from_secs(5),
        connect: Duration::from_secs(5),
        request: Duration::from_secs(10),
        ..SessionTimings::default()
    }
}

/// An account log: `host` (a desktop) as root, then `phone` added by it.
fn log(account: Uuid, host: &DeviceIdentity, phone: &DeviceIdentity) -> Vec<LogEntry> {
    let root = root_entry(host, account, DeviceKind::Desktop, "Mac", 1).unwrap();
    let p = phone.public_identity();
    let add = DeviceRecord {
        account_id: account,
        seq: 1,
        prev_hash: root.hash(),
        created_at: 2,
        signer: host.public_identity().ed25519_public,
        subject: p.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: p.x25519_public,
            binding_sig: p.binding_signature,
            kind: DeviceKind::Mobile,
            name: "Phone".into(),
        },
    }
    .sign(host);
    vec![root, add]
}

#[tokio::test]
async fn a_relayed_session_carries_rpc_like_a_direct_connection() {
    let relay = LoopbackRelay::new(RelayOrigin::parse(ORIGIN).unwrap());
    let account = Uuid::new_v4();
    let (host_id, phone_id) = (identity(), identity());
    let host_key = host_id.public_identity().ed25519_public;
    relay.set_log(account, log(account, &host_id, &phone_id));
    let host = relay.device(host_id, account).unwrap();
    let phone = relay.device(phone_id, account).unwrap();
    let acceptor = run_acceptor(
        host,
        Arc::new(Echo),
        AcceptorConfig {
            server_name: "Mac".into(),
            app_version: "test".into(),
            timings: timings(),
            direct: None,
            access: None,
        },
    );

    let transport = open_session(phone.as_ref(), &b64(&host_key), "Phone", timings())
        .await
        .unwrap();
    // Registered as `Arc<dyn Transport>`, the way `relay_connect` does.
    let transport: Arc<dyn Transport> = Arc::new(transport);
    let reply = transport
        .send(json!({"method": "load_initial_data", "params": {}}))
        .await
        .unwrap();
    assert_eq!(reply["result"]["echo"], "load_initial_data");

    transport.close().await.unwrap();
    acceptor.stop().await;
}

/// A real relayed session, registered the way `relay_connect` does. `end`
/// ends it from outside the phone, and what it returns is kept until the end
/// was reported. Returns the state reported last.
async fn end_of_a_registered_session<T, F: Future<Output = T>>(
    end: impl FnOnce(Arc<LoopbackRelay>, claudette::relay::session::AcceptorHandle, [u8; 32]) -> F,
) -> crate::link::LinkState {
    use crate::relay_commands::register_relayed;
    use crate::test_support::{Recorder, env};

    let relay = LoopbackRelay::new(RelayOrigin::parse(ORIGIN).unwrap());
    let account = Uuid::new_v4();
    let (host_id, phone_id) = (identity(), identity());
    let host_key = host_id.public_identity().ed25519_public;
    let phone_key = phone_id.public_identity().ed25519_public;
    relay.set_log(account, log(account, &host_id, &phone_id));
    let host = relay.device(host_id, account).unwrap();
    let phone = relay.device(phone_id, account).unwrap();
    let acceptor = run_acceptor(
        host,
        Arc::new(Echo),
        AcceptorConfig {
            server_name: "Mac".into(),
            app_version: "test".into(),
            timings: timings(),
            direct: None,
            access: None,
        },
    );
    let transport = open_session(phone.as_ref(), &b64(&host_key), "Phone", timings())
        .await
        .unwrap();
    let manager = crate::state::ConnectionManager::default();
    let sink = Arc::new(Recorder::default());
    let active = register_relayed(
        &manager,
        manager.open_ticket("relay:DEV"),
        "DEV",
        ORIGIN.into(),
        "Mac".into(),
        transport.into(),
        env(sink.clone()),
    )
    .await
    .unwrap();
    assert_eq!(
        manager.link_state(&active.id),
        Some(crate::link::LinkState::Connected)
    );
    let _held = end(relay, acceptor, phone_key).await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while manager.link_state(&active.id) == Some(crate::link::LinkState::Connected) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the session's end was reported");
    sink.last_state().unwrap().state
}

#[tokio::test]
async fn a_host_that_ends_the_session_is_named_as_the_reason() {
    let state =
        end_of_a_registered_session(|_relay, acceptor, _| async move { acceptor.stop().await })
            .await;
    assert_eq!(
        state,
        crate::link::LinkState::Ended {
            reason: Some(crate::relay_link::SessionEnd::EndedByHost)
        }
    );
}

#[tokio::test]
async fn a_revoked_phone_is_told_so_when_its_session_ends() {
    let state = end_of_a_registered_session(|relay, acceptor, phone| async move {
        relay.cut_off(&phone);
        acceptor
    })
    .await;
    assert_eq!(
        state,
        crate::link::LinkState::Ended {
            reason: Some(crate::relay_link::SessionEnd::DeviceRevoked)
        }
    );
}

/// Counts how often the host was asked to offer its direct listener.
#[derive(Default)]
struct CountingOffer(std::sync::atomic::AtomicUsize);

#[async_trait::async_trait]
impl claudette::relay::session::DirectOffer for CountingOffer {
    async fn endpoint(
        &self,
        _ctx: &claudette::relay::session::direct::DirectContext,
    ) -> Option<claudette::relay::session::DirectEndpoint> {
        self.0.fetch_add(1, Ordering::SeqCst);
        None
    }
}

/// The phone does not offer direct connections yet (no setting, and a LAN
/// probe would raise the iOS Local Network prompt): a host that offers
/// them is never asked to, and the session stays on the relay.
#[tokio::test]
async fn the_phone_keeps_its_sessions_on_the_relay() {
    let relay = LoopbackRelay::new(RelayOrigin::parse(ORIGIN).unwrap());
    let account = Uuid::new_v4();
    let (host_id, phone_id) = (identity(), identity());
    let host_key = host_id.public_identity().ed25519_public;
    relay.set_log(account, log(account, &host_id, &phone_id));
    let host = relay.device(host_id, account).unwrap();
    let phone = relay.device(phone_id, account).unwrap();
    let offer = Arc::new(CountingOffer::default());
    let acceptor = run_acceptor(
        host,
        Arc::new(Echo),
        AcceptorConfig {
            server_name: "Mac".into(),
            app_version: "test".into(),
            timings: timings(),
            direct: Some(offer.clone()),
            access: None,
        },
    );
    let transport = open_session(phone.as_ref(), &b64(&host_key), "Phone", timings())
        .await
        .unwrap();
    assert!(transport.host_offers_direct(), "the host offers direct_wss");
    let reply = transport
        .send(json!({"method": "load_initial_data", "params": {}}))
        .await
        .unwrap();
    assert_eq!(reply["result"]["echo"], "load_initial_data");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(offer.0.load(Ordering::SeqCst), 0, "no candidates offered");
    assert_eq!(
        *transport.path().borrow(),
        claudette::relay::session::TransportPath::Pipe
    );
    transport.close().await.unwrap();
    acceptor.stop().await;
}

#[tokio::test]
async fn a_bad_device_id_fails_before_any_request() {
    let relay = LoopbackRelay::new(RelayOrigin::parse(ORIGIN).unwrap());
    let account = Uuid::new_v4();
    let (host_id, phone_id) = (identity(), identity());
    relay.set_log(account, log(account, &host_id, &phone_id));
    let phone = relay.device(phone_id, account).unwrap();
    let e = open_session(phone.as_ref(), "not-a-key", "Phone", timings())
        .await
        .unwrap_err();
    assert!(e.starts_with("Device id"), "{e}");
}

#[tokio::test]
async fn a_device_outside_the_account_is_refused() {
    let relay = LoopbackRelay::new(RelayOrigin::parse(ORIGIN).unwrap());
    let account = Uuid::new_v4();
    let (host_id, phone_id) = (identity(), identity());
    relay.set_log(account, log(account, &host_id, &phone_id));
    let phone = relay.device(phone_id, account).unwrap();
    let stranger = identity().public_identity().ed25519_public;
    let e = open_session(phone.as_ref(), &b64(&stranger), "Phone", timings())
        .await
        .unwrap_err();
    assert!(e.starts_with("Could not open a session"), "{e}");
}

// ---- Against a scripted relay (HTTP only, no socket) ----

use std::collections::{HashMap, VecDeque};

use claudette::relay::http::{HttpBackend, HttpRequest, HttpResponse};
use claudette::relay::{RemoteError, error::ErrorCode as Code};

type Reply = Result<(u16, serde_json::Value), String>;

/// Answers each path from a queue; the last answer repeats.
#[derive(Default)]
struct Scripted {
    routes: std::sync::Mutex<HashMap<String, VecDeque<Reply>>>,
}

impl Scripted {
    fn on(&self, path: &str, replies: Vec<Reply>) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.into(), replies.into());
    }
}

#[async_trait::async_trait]
impl HttpBackend for Scripted {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, String> {
        let path = request.url.trim_start_matches(ORIGIN).to_string();
        let mut routes = self.routes.lock().unwrap();
        let Some(queue) = routes.get_mut(&path) else {
            return Ok(HttpResponse {
                status: 404,
                body: br#"{"error":{"code":"not_found","message":"no route"}}"#.to_vec(),
            });
        };
        let reply = if queue.len() > 1 {
            queue.pop_front().unwrap()
        } else {
            queue.front().cloned().unwrap()
        };
        reply.map(|(status, body)| HttpResponse {
            status,
            body: serde_json::to_vec(&body).unwrap(),
        })
    }
}

fn ok(v: serde_json::Value) -> Reply {
    Ok((200, v))
}

fn tokens(account: Uuid) -> serde_json::Value {
    json!({
        "account_id": account.to_string(),
        "access_token": "cra_access",
        "access_expires_in": 3600,
        "refresh_token": "crr_refresh",
        "refresh_expires_in": 5184000,
    })
}

/// A relay state whose dependencies are a scripted relay and one memory
/// keychain shared across calls.
fn scripted() -> (RelayState, Arc<Scripted>, Arc<MemoryStore>) {
    let http = Arc::new(Scripted::default());
    http.on(
        "/.well-known/claudette-relay",
        vec![ok(json!({
            "protocol": "claudette-relay", "versions": [1], "server_version": "test",
            "features": {"pipe": true, "direct_wss": true, "oidc": true, "invite_codes": true},
            "limits": {}
        }))],
    );
    let store = Arc::new(MemoryStore::new());
    let relay = relay_over(Arc::clone(&http), store.clone());
    (relay, http, store)
}

fn relay_over(http: Arc<Scripted>, store: Arc<dyn SecretStore>) -> RelayState {
    let deps: DepsFactory = Arc::new(move |db_path: PathBuf| {
        Ok(RelayDeps {
            http: http.clone(),
            store: store.clone(),
            identity_account: install_account(&install_id(&db_path)?),
            db_path,
            app_version: "test".into(),
            channels: Default::default(),
            clock: None,
        })
    });
    RelayState::new(deps)
}

/// A relay whose secret store opens, and whose network does not answer.
pub(crate) fn relay_with_store(store: Arc<dyn SecretStore>) -> RelayState {
    relay_over(Arc::default(), store)
}

fn sign_in_routes(http: &Scripted, account: Uuid) {
    http.on(
        "/api/v1/login/oidc",
        vec![ok(json!({
            "login_id": Uuid::new_v4().to_string(),
            "poll_secret": "secret",
            "browser_url": format!("{ORIGIN}/login/abc"),
            "user_code": "ABCD-EFGH",
            "expires_in": 600,
            "interval": 2,
        }))],
    );
    http.on("/api/v1/tokens/revoke", vec![ok(json!({"revoked": 1}))]);
    let _ = account;
}

fn complete(account: Uuid) -> Reply {
    ok(json!({
        "status": "complete",
        "tokens": tokens(account),
        "account": {"account_id": account.to_string(), "display_name": "Sean", "created": false},
    }))
}

#[test]
fn only_network_trouble_and_rate_limits_are_retried() {
    let remote = |status, code| {
        RelayError::Remote(RemoteError {
            status: Some(status),
            code,
            message: String::new(),
            retry_after: None,
        })
    };
    assert!(is_transient(&RelayError::Network("down".into())));
    assert!(is_transient(&RelayError::Timeout));
    assert!(is_transient(&remote(429, Code::RateLimited)));
    assert!(is_transient(&remote(503, Code::Other("x".into()))));
    assert!(!is_transient(&RelayError::Protocol("bad".into())));
    assert!(!is_transient(&RelayError::Mismatch("other relay")));
    assert!(!is_transient(&RelayError::NotConfirmed));
    assert!(!is_transient(&remote(
        410,
        Code::Other("enrolment_expired".into())
    )));
}

#[tokio::test]
async fn sign_in_to_an_account_without_devices_fails_with_a_reason() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    let (relay, http, _) = scripted();
    let account = Uuid::new_v4();
    sign_in_routes(&http, account);
    http.on("/api/v1/login/poll", vec![complete(account)]);
    http.on(
        "/api/v1/account",
        vec![ok(
            json!({"account_id": account.to_string(), "display_name": "Sean", "head": null}),
        )],
    );

    let started = relay
        .start_sign_in(&path, "relay.example.com", "phone", false)
        .await
        .unwrap();
    assert_eq!(started.user_code, "ABCD-EFGH");
    assert_eq!(
        relay.poll_sign_in("phone").await,
        SignInProgress::Failed {
            message: NO_DEVICES.into()
        }
    );
    // The flow is over.
    assert!(matches!(
        relay.poll_sign_in("phone").await,
        SignInProgress::Failed { .. }
    ));
}

#[tokio::test]
async fn a_poll_after_a_network_error_carries_on_where_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    let (relay, http, _) = scripted();
    let account = Uuid::new_v4();
    sign_in_routes(&http, account);
    http.on(
        "/api/v1/login/poll",
        vec![Err("offline".into()), complete(account)],
    );
    // The account check fails once after sign-in; the signed-in state must
    // survive it rather than lose the installed tokens' flow.
    http.on(
        "/api/v1/account",
        vec![
            Err("offline".into()),
            ok(json!({"account_id": account.to_string(), "display_name": "Sean", "head": null})),
        ],
    );
    relay
        .start_sign_in(&path, ORIGIN, "phone", false)
        .await
        .unwrap();

    assert!(matches!(
        relay.poll_sign_in("phone").await,
        SignInProgress::Retrying { .. }
    ));
    assert!(matches!(
        relay.poll_sign_in("phone").await,
        SignInProgress::Retrying { .. }
    ));
    assert_eq!(
        relay.poll_sign_in("phone").await,
        SignInProgress::Failed {
            message: NO_DEVICES.into()
        }
    );
}

#[tokio::test]
async fn a_malformed_answer_ends_the_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    let (relay, http, _) = scripted();
    sign_in_routes(&http, Uuid::new_v4());
    http.on("/api/v1/login/poll", vec![ok(json!({"status": "weird"}))]);
    relay
        .start_sign_in(&path, ORIGIN, "phone", false)
        .await
        .unwrap();
    assert!(matches!(
        relay.poll_sign_in("phone").await,
        SignInProgress::Failed { .. }
    ));
}

/// Make the phone an enrolled one.
pub(crate) fn enrolled(path: &Path) {
    save_settings(path, &RelayOrigin::parse(ORIGIN).unwrap()).unwrap();
    pin(path, true);
}

#[tokio::test]
async fn an_enrolled_phone_refuses_another_enrolment_unless_replacing() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    enrolled(&path);
    let (relay, http, _) = scripted();
    sign_in_routes(&http, Uuid::new_v4());

    let link = EnrolInput::parse(LINK, None).unwrap();
    let e = relay
        .begin_enrol(&path, link.clone(), "phone", false)
        .await
        .unwrap_err();
    assert!(e.contains("already in a relay account"), "{e}");
    let e = relay
        .start_sign_in(&path, ORIGIN, "phone", false)
        .await
        .unwrap_err();
    assert!(e.contains("already in a relay account"), "{e}");

    // Turned off is still enrolled.
    relay.turn_off(&path).await.unwrap();
    assert!(
        relay
            .begin_enrol(&path, link, "phone", false)
            .await
            .is_err()
    );

    // Replacing removes the old enrolment first.
    relay
        .start_sign_in(&path, ORIGIN, "phone", true)
        .await
        .unwrap();
    assert!(!relay.status(&path).unwrap().turned_off);
}

#[tokio::test]
async fn a_missing_key_reports_removed_and_reset_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    enrolled(&path);
    // A backup restored onto a new phone: the database is back, the
    // device-only key is not (the store is empty).
    let (relay, _, store) = scripted();
    let old_account = install_account(&install_id(&path).unwrap());
    let old_key = relay_key_account(&path);

    let e = relay.devices(&path).await.unwrap_err();
    assert_eq!(e, KEY_MISSING);
    assert!(
        store.get(&old_key).unwrap().is_none() && store.get(&old_account).unwrap().is_none(),
        "the missing key must not be silently replaced"
    );
    let s = relay.status(&path).unwrap();
    assert!(!s.enrolled && s.removed.as_deref() == Some(KEY_MISSING));

    relay.reset(&path).await.unwrap();
    let s = relay.status(&path).unwrap();
    assert!(!s.enrolled && !s.turned_off && s.removed.is_none() && s.relay_url.is_none());
    let db = Database::open(&path).unwrap();
    assert!(db.relay_pin_accounts(ORIGIN).unwrap().is_empty());
    assert_ne!(install_account(&install_id(&path).unwrap()), old_account);
}

#[tokio::test]
async fn a_key_the_account_does_not_list_reports_removed() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    enrolled(&path);
    let (relay, _, store) = scripted();
    // A key is present, but the pinned own log never listed it (as after a
    // revoke that this phone learned about).
    DeviceIdentity::load_or_create_in(store.as_ref(), &relay_key_account(&path)).unwrap();

    assert_eq!(relay.devices(&path).await.unwrap_err(), NOT_IN_ACCOUNT);
    assert_eq!(
        relay.status(&path).unwrap().removed.as_deref(),
        Some(NOT_IN_ACCOUNT)
    );
}

#[tokio::test]
async fn reset_deletes_the_old_key_and_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    enrolled(&path);
    let (relay, _, store) = scripted();
    let account = install_account(&install_id(&path).unwrap());
    let key = relay_key_account(&path);
    assert_ne!(key, account, "the relay's own key, not the install's base");
    let tokens =
        claudette::relay::tokens::token_account(&account, &RelayOrigin::parse(ORIGIN).unwrap());
    store.set(&key, b"key").unwrap();
    // A key from before per-relay keys (#1176) goes too.
    store.set(&account, b"old key").unwrap();
    store.set(&tokens, b"tokens").unwrap();
    // Items reset must not touch: a desktop instance's identity on the same
    // keychain (desktop fallback) and another install's key and tokens.
    let desktop = claudette::device_identity::keychain_account(dir.path()).unwrap();
    let other = install_account(&Uuid::new_v4());
    let other_tokens =
        claudette::relay::tokens::token_account(&other, &RelayOrigin::parse(ORIGIN).unwrap());
    for item in [&desktop, &other, &other_tokens] {
        store.set(item, b"keep").unwrap();
    }

    relay.reset(&path).await.unwrap();

    assert!(store.get(&key).unwrap().is_none());
    assert!(store.get(&account).unwrap().is_none());
    assert!(store.get(&tokens).unwrap().is_none());
    for item in [&desktop, &other, &other_tokens] {
        assert_eq!(
            store.get(item).unwrap().as_deref().map(Vec::as_slice),
            Some(&b"keep"[..]),
            "{item}"
        );
    }
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
#[test]
fn the_relay_directory_is_excluded_from_backups() {
    let dir = tempfile::tempdir().unwrap();
    let relay_dir = dir.path().join(RELAY_DIR);
    std::fs::create_dir_all(&relay_dir).unwrap();
    assert!(!is_excluded_from_backup(&relay_dir).unwrap());
    exclude_from_backup(&relay_dir).unwrap();
    assert!(is_excluded_from_backup(&relay_dir).unwrap());
}

// ---- A stopped control socket ----

use claudette::relay::channels::StopReason;

#[test]
fn only_a_refusing_relay_marks_the_enrolment_removed() {
    use StopReason as R;
    let removed = |r: &R| matches!(stop_outcome(true, r), StopOutcome::Removed(_));
    assert!(removed(&R::DeviceRevoked));
    assert!(removed(&R::NotEnrolled));
    assert!(removed(&R::SignInRequired));
    assert!(!removed(&R::ShutDown));
    assert!(!removed(&R::Other {
        message: "x".into()
    }));
    assert_eq!(
        stop_outcome(true, &R::Incompatible),
        StopOutcome::Error(UPDATE_APP.into())
    );
    // A client this state already closed never marks anything.
    assert!(!matches!(
        stop_outcome(false, &R::DeviceRevoked),
        StopOutcome::Removed(_)
    ));
}

/// A socket the relay keeps refusing ends the wait with its own text; an
/// ordinary reconnect does not (#1169).
#[test]
fn a_refused_socket_ends_the_wait_and_a_reconnect_does_not() {
    use claudette::relay::channels::ConnectionState as S;
    let refused = S::Refused {
        code: "signature_invalid".into(),
        delay_ms: 900_000,
    };
    assert_eq!(wait_end(&refused), Some(WaitEnd::Refused));
    assert_eq!(
        wait_end(&S::Stopped(StopReason::DeviceRevoked)),
        Some(WaitEnd::Stopped(StopReason::DeviceRevoked))
    );
    let reconnecting = S::Reconnecting {
        attempt: 3,
        delay_ms: 1,
    };
    for s in [S::Connecting, S::Connected, reconnecting] {
        assert_eq!(wait_end(&s), None, "{s:?}");
    }
}

/// Enrol this install for real: its own key is the root of a pinned own
/// log, so the client starts and opens its socket.
fn enrolled_with_key(path: &Path, store: &MemoryStore) {
    let identity = DeviceIdentity::load_or_create_in(store, &relay_key_account(path)).unwrap();
    let account = Uuid::new_v4();
    let entry = root_entry(&identity, account, DeviceKind::Mobile, "Phone", 1).unwrap();
    let log = VerifiedLog::verify(account, &[entry]).unwrap();
    PinStore::new(path.to_path_buf(), RelayOrigin::parse(ORIGIN).unwrap())
        .pin_first(&log, true, None)
        .unwrap();
    save_settings(path, &RelayOrigin::parse(ORIGIN).unwrap()).unwrap();
}

#[tokio::test]
async fn turning_off_during_the_machine_list_is_not_a_removal() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    let (relay, http, store) = scripted();
    enrolled_with_key(&path, &store);
    // The socket keeps retrying: tokens cannot be fetched (offline).
    http.on("/api/v1/tokens/nonce", vec![Err("offline".into())]);
    let relay = Arc::new(relay);

    let r = Arc::clone(&relay);
    let p = path.clone();
    let listing = tokio::spawn(async move { r.devices(&p).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    relay.turn_off(&path).await.unwrap();

    let result = tokio::time::timeout(Duration::from_secs(5), listing)
        .await
        .expect("the list ends when the client closes, not after the ready timeout")
        .unwrap();
    assert!(result.is_err());
    assert!(relay.status(&path).unwrap().removed.is_none());
}

#[tokio::test]
async fn a_revoked_phone_is_reported_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    let (relay, http, store) = scripted();
    enrolled_with_key(&path, &store);
    http.on(
        "/api/v1/tokens/nonce",
        vec![ok(json!({"nonce": b64(&[7u8; 32])}))],
    );
    http.on(
        "/api/v1/tokens/device",
        vec![Ok((
            403,
            json!({"error": {"code": "device_revoked", "message": "revoked"}}),
        ))],
    );

    let e = tokio::time::timeout(Duration::from_secs(5), relay.devices(&path))
        .await
        .expect("a revoked phone must not wait for the ready timeout")
        .unwrap_err();
    assert_eq!(e, NOT_IN_ACCOUNT);
    assert_eq!(
        relay.status(&path).unwrap().removed.as_deref(),
        Some(NOT_IN_ACCOUNT)
    );

    // Turning off and on clears it.
    relay.turn_off(&path).await.unwrap();
    relay.turn_on(&path).unwrap();
    assert!(relay.status(&path).unwrap().removed.is_none());
}

/// The keychain account of this install's key for the test relay: its own
/// per-relay account (#1176), since the install was never enrolled before.
fn relay_key_account(path: &Path) -> String {
    claudette::relay::identities::identity_account_at(
        path,
        &install_account(&install_id(path).unwrap()),
        &RelayOrigin::parse(ORIGIN).unwrap(),
    )
    .unwrap()
}

/// A phone enrolled before per-relay keys (#1176): its key is under the
/// install's base account and the migration recorded its relay as legacy.
/// The existing-key check finds it there (nothing reports it missing and
/// no new key is made), and reset deletes it and every scheme row.
#[tokio::test]
async fn a_phone_enrolled_before_per_relay_keys_keeps_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path());
    let (relay, http, store) = scripted();
    let base = install_account(&install_id(&path).unwrap());
    let identity = DeviceIdentity::load_or_create_in(store.as_ref(), &base).unwrap();
    let account = Uuid::new_v4();
    let entry = root_entry(&identity, account, DeviceKind::Mobile, "Phone", 1).unwrap();
    let log = VerifiedLog::verify(account, &[entry]).unwrap();
    PinStore::new(path.clone(), RelayOrigin::parse(ORIGIN).unwrap())
        .pin_first(&log, true, None)
        .unwrap();
    save_settings(&path, &RelayOrigin::parse(ORIGIN).unwrap()).unwrap();
    Database::open(&path)
        .unwrap()
        .relay_identity_seed_legacy_for_test(ORIGIN)
        .unwrap();
    assert_eq!(relay_key_account(&path), base);
    http.on("/api/v1/tokens/nonce", vec![Err("offline".into())]);
    let relay = Arc::new(relay);

    let r = Arc::clone(&relay);
    let p = path.clone();
    let listing = tokio::spawn(async move { r.devices(&p).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Checked before turning off, which clears `removed`.
    assert!(
        relay.status(&path).unwrap().removed.is_none(),
        "the key under the base account was found"
    );
    assert!(!listing.is_finished(), "still connecting, not refused");
    relay.turn_off(&path).await.unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), listing).await;
    let per_relay =
        claudette::relay::identities::origin_account(&base, &RelayOrigin::parse(ORIGIN).unwrap());
    assert!(
        store.get(&per_relay).unwrap().is_none(),
        "no new key was made"
    );
    assert_eq!(
        DeviceIdentity::load(store.as_ref(), &base)
            .unwrap()
            .unwrap()
            .public_identity()
            .device_id(),
        identity.public_identity().device_id()
    );

    relay.reset(&path).await.unwrap();
    assert!(
        store.get(&base).unwrap().is_none(),
        "reset deletes the old key"
    );
    assert!(
        Database::open(&path)
            .unwrap()
            .relay_identity_schemes()
            .unwrap()
            .is_empty()
    );
}
