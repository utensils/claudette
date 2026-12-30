use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use claudette::db::Database;
use claudette::device_identity::MemoryStore;
use claudette::relay::SETTING_URL;

use super::*;
use crate::relay::tests::{ORIGIN as RELAY, enrolled};
use crate::relay::{DepsFactory, SETTING_INSTALL_ID};
use crate::state::{Connection, Route};
use crate::storage::SecretBackend;
use crate::test_support::FakeTransport;

/// "one" keeps its secrets in the secret store; "two" still has them in the
/// file, because its move to the store never succeeded.
const RECORDS: &str = r#"{"connections": [
  {"id": "one", "name": "Mac", "host": "mac.local", "port": 7683, "created_at": "2026-01-01T00:00:00Z"},
  {"id": "two", "name": "Server", "host": "10.0.0.2", "port": 7683, "created_at": "2026-02-01T00:00:00Z",
   "session_token": "inline", "fingerprint": "cd34"}
]}"#;

struct Phone {
    health: Mutex<Health>,
    /// What a wipe leaves behind.
    after: Health,
    wipe_fails: bool,
    wipes: AtomicUsize,
}

impl Phone {
    fn new(health: Health) -> Self {
        Self {
            health: Mutex::new(health),
            after: Health::Ready,
            wipe_fails: false,
            wipes: AtomicUsize::new(0),
        }
    }
}

impl Platform for Phone {
    fn health(&self) -> Health {
        self.health.lock().unwrap().clone()
    }
    fn wipe(&self) -> Result<(), String> {
        self.wipes.fetch_add(1, Ordering::SeqCst);
        if self.wipe_fails {
            return Err("not deleted".into());
        }
        *self.health.lock().unwrap() = self.after.clone();
        Ok(())
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    phone: Arc<Phone>,
    file: PathBuf,
    records: Storage,
    relay: RelayState,
    relay_db: PathBuf,
    manager: ConnectionManager,
}

fn fixture(phone: Phone) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("connections.json");
    std::fs::write(&file, RECORDS).unwrap();
    let relay_db = dir.path().join("relay.sqlite");
    let db = Database::open(&relay_db).unwrap();
    db.set_app_setting(SETTING_INSTALL_ID, &uuid::Uuid::new_v4().to_string())
        .unwrap();
    drop(db);
    enrolled(&relay_db);
    // The store never opens for the relay in these tests: its reset has to
    // work without one.
    let deps: DepsFactory = Arc::new(|_| Err(claudette::relay::RelayError::NotConnected));
    Fixture {
        phone: Arc::new(phone),
        records: Storage::new(file.clone(), SecretBackend::File),
        file,
        relay: RelayState::new(deps),
        relay_db,
        manager: ConnectionManager::default(),
        _dir: dir,
    }
}

impl Fixture {
    async fn status(&self) -> SecretStorageStatus {
        let phone: Arc<dyn Platform> = self.phone.clone();
        status(phone, self.records.clone(), &self.relay, &self.relay_db)
            .await
            .unwrap()
    }
    async fn reset(&self) -> Result<(), String> {
        let phone: Arc<dyn Platform> = self.phone.clone();
        reset(
            phone,
            self.records.clone(),
            &self.relay,
            &self.relay_db,
            &self.manager,
        )
        .await
    }
    fn setting(&self, key: &str) -> Option<String> {
        Database::open(&self.relay_db)
            .unwrap()
            .get_app_setting(key)
            .unwrap()
    }
    fn untouched(&self) -> bool {
        self.phone.wipes.load(Ordering::SeqCst) == 0
            && std::fs::read_to_string(&self.file).unwrap() == RECORDS
            && self.setting(SETTING_URL).as_deref() == Some(RELAY)
    }
}

#[test]
fn only_a_missing_key_counts_as_lost() {
    use keyring_core::Error as E;
    let failure = || Box::new(std::io::Error::other("keystore busy"));
    assert_eq!(Health::of(Ok(())), Health::Ready);
    assert_eq!(Health::of(Err(E::NoEntry)), Health::Ready);
    assert_eq!(
        Health::of(Err(E::BadStoreFormat("Keystore key is missing".into()))),
        Health::Lost
    );
    for e in [
        E::PlatformFailure(failure()),
        E::NoStorageAccess(failure()),
        E::BadEncoding(vec![0xAB; 8]),
    ] {
        match Health::of(Err(e)) {
            Health::Unavailable(m) => assert!(!m.contains("171"), "stored bytes leaked: {m}"),
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn a_lost_key_names_what_to_pair_with_again() {
    let f = fixture(Phone::new(Health::Lost));
    let status = f.status().await;
    assert_eq!(
        status,
        SecretStorageStatus::Lost {
            machines: vec!["Mac".into()],
            relay_url: Some(RELAY.into()),
        }
    );
    // The shape the webview reads.
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        serde_json::json!({"state": "lost", "machines": ["Mac"], "relay_url": RELAY})
    );
    assert!(f.untouched(), "asking must change nothing");
}

#[tokio::test]
async fn resetting_a_lost_store_leaves_a_phone_that_can_pair_and_enrol() {
    let f = fixture(Phone::new(Health::Lost));
    let live = FakeTransport::new();
    f.manager
        .insert(Connection {
            id: "one".into(),
            route: Route::Direct {
                host: "mac.local".into(),
                port: 7683,
                fingerprint: "ab12".into(),
            },
            server_name: "Mac".into(),
            transport: live.clone(),
            event_forwarder: None,
        })
        .await;

    f.reset().await.unwrap();

    assert_eq!(f.phone.wipes.load(Ordering::SeqCst), 1);
    assert_eq!(f.status().await, SecretStorageStatus::Ready);
    let left = f.records.list().unwrap();
    assert_eq!(
        left.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["two"],
        "a machine whose secrets are still in the file keeps working"
    );
    assert!(f.records.secrets("two").unwrap().is_some());
    assert!(f.manager.get("one").await.is_none());
    assert_eq!(live.closes.load(Ordering::SeqCst), 1);
    let relay = f.relay.status(&f.relay_db).unwrap();
    assert!(!relay.enrolled && relay.relay_url.is_none() && relay.removed.is_none());
    assert_eq!(
        f.setting(SETTING_INSTALL_ID),
        None,
        "the next key is a new one"
    );
}

#[tokio::test]
async fn a_store_that_may_still_be_readable_is_never_cleared() {
    for health in [Health::Ready, Health::Unavailable("busy".into())] {
        let f = fixture(Phone::new(health.clone()));
        assert!(f.reset().await.is_err(), "{health:?}");
        assert!(f.untouched(), "{health:?}");
    }
}

#[tokio::test]
async fn a_wipe_that_fails_keeps_the_records_to_try_again() {
    let f = fixture(Phone {
        wipe_fails: true,
        ..Phone::new(Health::Lost)
    });
    assert_eq!(f.reset().await.unwrap_err(), "not deleted");
    assert_eq!(std::fs::read_to_string(&f.file).unwrap(), RECORDS);
    assert_eq!(f.setting(SETTING_URL).as_deref(), Some(RELAY));
}

#[tokio::test]
async fn a_store_that_needs_a_restart_says_so() {
    let f = fixture(Phone {
        after: Health::Lost,
        ..Phone::new(Health::Lost)
    });
    assert_eq!(f.reset().await.unwrap_err(), STILL_LOST);
    assert_eq!(f.records.list().unwrap().len(), 1);
}

#[test]
fn a_write_that_stays_in_memory_is_an_error() {
    let disk = Arc::new(AtomicBool::new(false));
    let on_disk = Arc::clone(&disk);
    let store = VerifiedStore::new(MemoryStore::new(), move || {
        Ok(on_disk.load(Ordering::SeqCst))
    });
    // As on Android: the value is there to read, but only in memory.
    assert!(store.set("a", b"secret").is_err());
    assert!(store.get("a").unwrap().is_some());
    assert!(store.delete("a").is_err());

    disk.store(true, Ordering::SeqCst);
    store.set("a", b"secret").unwrap();
    store.delete("a").unwrap();
    assert!(store.get("a").unwrap().is_none());
}

#[test]
fn a_migration_keeps_the_file_until_the_secrets_are_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("connections.json");
    std::fs::write(&file, RECORDS).unwrap();
    let disk = Arc::new(AtomicBool::new(false));
    let on_disk = Arc::clone(&disk);
    let store = Arc::new(VerifiedStore::new(MemoryStore::new(), move || {
        Ok(on_disk.load(Ordering::SeqCst))
    }));
    let storage = Storage::new(file.clone(), SecretBackend::Keychain(store));

    storage.load().unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), RECORDS);
    assert_eq!(
        storage.secrets("two").unwrap().unwrap().session_token,
        "inline"
    );

    disk.store(true, Ordering::SeqCst);
    storage.load().unwrap();
    assert!(!std::fs::read_to_string(&file).unwrap().contains("inline"));
    assert_eq!(
        storage.secrets("two").unwrap().unwrap().session_token,
        "inline"
    );
}
