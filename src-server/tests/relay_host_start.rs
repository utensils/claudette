//! When the relay host starts at launch (#1119): only for an enabled relay
//! on an enrolled device. Everything else reads the database and stops
//! there, before the keychain or the network (the macOS privacy-prompt
//! contract in `AGENTS.md`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use claudette::db::Database;
use claudette::device_identity::{DeviceIdentity, MemoryStore};
use claudette::relay::RelayError;
use claudette::relay::device_log::{DeviceKind, VerifiedLog};
use claudette::relay::encoding::RelayOrigin;
use claudette::relay::enrol::root_entry;
use claudette::relay::pins::PinStore;
use claudette::remote_access::AuthorizedCall;
use claudette_server::RpcHost;
use claudette_server::relay::{relay_enabled_and_enrolled, start_relay_host_with};
use serde_json::Value;
use tokio::sync::broadcast;
use uuid::Uuid;

const ORIGIN: &str = "https://relay.example.com";

struct NullHost(broadcast::Sender<Value>);

#[async_trait::async_trait]
impl RpcHost for NullHost {
    async fn dispatch(&self, _call: AuthorizedCall) -> Result<Value, String> {
        Ok(Value::Null)
    }
    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.0.subscribe()
    }
    async fn session_bypasses_approval(&self, _chat_session_id: &str) -> Option<bool> {
        None
    }
}

fn db(dir: &Path, enabled: bool) -> PathBuf {
    let path = dir.join("claudette.sqlite");
    let db = Database::open(&path).unwrap();
    if enabled {
        db.set_app_setting("relay_enabled", "true").unwrap();
        db.set_app_setting("relay_url", ORIGIN).unwrap();
    }
    path
}

fn pin(path: &Path, own: bool) {
    let account = Uuid::new_v4();
    let root = DeviceIdentity::load_or_create_in(&MemoryStore::new(), "x").unwrap();
    let entry = root_entry(&root, account, DeviceKind::Desktop, "Mac", 1).unwrap();
    let log = VerifiedLog::verify(account, &[entry]).unwrap();
    PinStore::new(path.to_path_buf(), RelayOrigin::parse(ORIGIN).unwrap())
        .pin_first(&log, own, None)
        .unwrap();
}

/// Start with `deps` recording whether it was called (it fails, standing in
/// for the keychain and the network).
async fn start(path: &Path) -> (Result<bool, String>, bool) {
    let called = Arc::new(AtomicBool::new(false));
    let flag = called.clone();
    let host = Arc::new(NullHost(broadcast::channel(4).0));
    let r = start_relay_host_with(path, host, "n".into(), "v", move || {
        flag.store(true, Ordering::SeqCst);
        Err(RelayError::Keychain("not in tests".into()))
    })
    .await
    .map(|h| h.is_some());
    (r, called.load(Ordering::SeqCst))
}

#[tokio::test]
async fn a_disabled_relay_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path(), false);
    pin(&path, true);
    assert_eq!(start(&path).await, (Ok(false), false));
}

#[tokio::test]
async fn an_enabled_relay_on_a_device_that_is_not_enrolled_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path(), true);
    assert_eq!(start(&path).await, (Ok(false), false));
    // Another account's pin is not an enrolment.
    pin(&path, false);
    assert!(relay_enabled_and_enrolled(&path).unwrap().is_none());
    assert_eq!(start(&path).await, (Ok(false), false));
}

#[tokio::test]
async fn an_enabled_relay_on_an_enrolled_device_opens_the_keychain() {
    let dir = tempfile::tempdir().unwrap();
    let path = db(dir.path(), true);
    pin(&path, true);
    assert!(relay_enabled_and_enrolled(&path).unwrap().is_some());
    let (r, called) = start(&path).await;
    assert!(called, "deps built for an enrolled device");
    assert!(r.unwrap_err().contains("not in tests"));
}

// ---- Direct connections (`relay_direct_connections`, #1120) ----

mod direct {
    use super::*;
    use claudette::relay::device_log::{DeviceRecord, LogEntry, RecordBody};
    use claudette::relay::session::loopback::LoopbackRelay;
    use claudette::relay::session::{ConnectOptions, SessionTimings, connect_with};
    use claudette_server::relay::start_acceptor;
    use claudette_server::relay_direct::DirectListenerConfig;

    fn log(account: Uuid, root: &DeviceIdentity, guest: &DeviceIdentity) -> Vec<LogEntry> {
        let first = root_entry(root, account, DeviceKind::Desktop, "Mac", 1).unwrap();
        let p = guest.public_identity();
        let second = DeviceRecord {
            account_id: account,
            seq: 1,
            prev_hash: first.hash(),
            created_at: 2,
            signer: root.public_identity().ed25519_public,
            subject: p.ed25519_public,
            body: RecordBody::Add {
                x25519_pub: p.x25519_public,
                binding_sig: p.binding_signature,
                kind: DeviceKind::Mobile,
                name: "Pixel".into(),
            },
        }
        .sign(root);
        vec![first, second]
    }

    /// Start the acceptor the way the host does, with `setting` stored for
    /// `relay_direct_connections` (`None`: never set), and connect a
    /// guest that allows direct connections. Returns whether the host set
    /// up a direct listener and whether its hello offered `direct_wss`.
    async fn hello_offers_direct(setting: Option<&str>) -> (bool, bool) {
        let dir = tempfile::tempdir().unwrap();
        let path = db(dir.path(), true);
        if let Some(v) = setting {
            Database::open(&path)
                .unwrap()
                .set_app_setting(claudette::relay::SETTING_DIRECT, v)
                .unwrap();
        }
        hello_offers_direct_at(&path).await
    }

    async fn hello_offers_direct_at(path: &Path) -> (bool, bool) {
        let path = path.to_path_buf();
        let relay = LoopbackRelay::new(RelayOrigin::parse(ORIGIN).unwrap());
        let account = Uuid::new_v4();
        let host_id = DeviceIdentity::load_or_create_in(&MemoryStore::new(), "a").unwrap();
        let guest_id = DeviceIdentity::load_or_create_in(&MemoryStore::new(), "b").unwrap();
        relay.set_log(account, log(account, &host_id, &guest_id));
        let host_device = host_id.public_identity().ed25519_public;
        let host_dev = relay.device(host_id, account).unwrap();
        let guest = relay.device(guest_id, account).unwrap();
        let tls = tempfile::tempdir().unwrap();
        let (acceptor, listener) = start_acceptor(
            &path,
            host_dev,
            Arc::new(NullHost(broadcast::channel(4).0)),
            "Mac".into(),
            "v",
            SessionTimings::default(),
            DirectListenerConfig {
                tls_dir: tls.path().to_path_buf(),
                candidates: Some(vec!["127.0.0.1".parse().unwrap()]),
                ..DirectListenerConfig::default()
            },
            None,
        );
        let t = connect_with(
            &*guest,
            host_device,
            None,
            "guest",
            "v",
            SessionTimings::default(),
            ConnectOptions { direct_wss: true },
        )
        .await
        .expect("relayed session");
        let offered = t.host_offers_direct();
        if let Some(l) = &listener {
            l.stop().await;
        }
        acceptor.stop().await;
        (listener.is_some(), offered)
    }

    #[tokio::test]
    async fn with_direct_connections_off_the_host_offers_no_direct_path() {
        assert_eq!(hello_offers_direct(Some("false")).await, (false, false));
    }

    /// A database that cannot be read fails closed: no direct listener.
    #[tokio::test]
    async fn an_unreadable_database_keeps_direct_connections_off() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the database file should be: it cannot open.
        let path = dir.path().join("claudette.sqlite");
        std::fs::create_dir(&path).unwrap();
        assert!(Database::open(&path).is_err());
        assert_eq!(hello_offers_direct_at(&path).await, (false, false));
    }

    #[tokio::test]
    async fn direct_connections_are_offered_by_default() {
        assert_eq!(hello_offers_direct(None).await, (true, true));
    }
}
