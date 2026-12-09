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
