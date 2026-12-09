//! The phone's relay wiring. No test touches the real keychain or the
//! network: dependencies come from a factory that records whether it was
//! called, and relayed sessions run over core's in-process loopback relay.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use claudette::db::Database;
use claudette::device_identity::{DeviceIdentity, MemoryStore};
use claudette::relay::device_log::{DeviceKind, DeviceRecord, LogEntry, RecordBody, VerifiedLog};
use claudette::relay::encoding::{RelayOrigin, b64};
use claudette::relay::enrol::root_entry;
use claudette::relay::pins::PinStore;
use claudette::relay::session::loopback::LoopbackRelay;
use claudette::relay::session::{
    AcceptorConfig, Attachment, Inbound, LogicalSession, SecureChannel, SessionServer,
    SessionTimings, run_acceptor,
};
use claudette::relay::{OwnDevice, RelayError};
use claudette::transport::Transport;
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::*;

const ORIGIN: &str = "https://relay.example.com";
const LINK: &str = "https://relay.example.com/enrol#v=1&s=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&d=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn identity() -> DeviceIdentity {
    DeviceIdentity::load_or_create_in(&MemoryStore::new(), "x").unwrap()
}

fn db(dir: &Path) -> PathBuf {
    let path = dir.join(RELAY_DB_FILE);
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
    assert!(relay.turn_on(&dir.path().join(RELAY_DB_FILE)).is_err());
    let path = db(dir.path());
    save_settings(&path, &RelayOrigin::parse(ORIGIN).unwrap()).unwrap();
    assert!(relay.turn_on(&path).is_err(), "settings without a pin");
}

#[test]
fn status_on_a_fresh_install_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(RELAY_DB_FILE);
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
    assert!(relay.poll_enrol(&path).await.is_err());
    assert!(relay.confirm_enrol(&path, true).await.is_err());
    assert!(relay.poll_sign_in("phone").await.is_err());
    // A link whose relay cannot be started surfaces the reason.
    let e = relay
        .begin_enrol(&path, EnrolInput::parse(LINK, None).unwrap(), "phone")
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

/// Answers every request with the method it was asked.
struct Echo;

#[async_trait::async_trait]
impl SessionServer for Echo {
    async fn serve(
        &self,
        _session: Arc<LogicalSession>,
        _attachment: Attachment,
        channel: SecureChannel,
        mut inbound: mpsc::Receiver<Inbound>,
    ) {
        while let Some(msg) = inbound.recv().await {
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
