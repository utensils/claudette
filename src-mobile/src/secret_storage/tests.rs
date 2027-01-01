use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use claudette::db::Database;
use claudette::device_identity::MemoryStore;
use claudette::relay::SETTING_URL;

use super::*;
use crate::relay::tests::{ORIGIN as RELAY, enrolled, relay_with_store};
use crate::relay::{DepsFactory, SETTING_INSTALL_ID};
use crate::relay_commands::register_relayed;
use crate::relay_link::RelayedSession;
use crate::state::{Connection, Route};
use crate::storage::SecretBackend;
use crate::test_support::{FakeTransport, Recorder, env};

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
        *self.health.lock().unwrap()
    }
    fn wipe(&self) -> Result<(), String> {
        self.wipes.fetch_add(1, Ordering::SeqCst);
        if self.wipe_fails {
            return Err("not deleted".into());
        }
        *self.health.lock().unwrap() = self.after;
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
    manager: Arc<ConnectionManager>,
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
        manager: Arc::new(ConnectionManager::default()),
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
    async fn reset(&self) -> Result<(), ResetError> {
        self.reset_with(false).await
    }
    async fn reset_with(&self, maybe_readable: bool) -> Result<(), ResetError> {
        let phone: Arc<dyn Platform> = self.phone.clone();
        reset(
            phone,
            self.records.clone(),
            &self.relay,
            &self.relay_db,
            &self.manager,
            maybe_readable,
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

const NO_ANSWER: Health = Health::Unavailable(Reason::NoAnswer);
const REOPEN: Health = Health::Unavailable(Reason::Reopen);

#[test]
fn a_store_that_opens_is_ready_and_other_failures_are_not_a_lost_key() {
    use keyring_core::Error as E;
    let unasked = || -> Result<Found, String> { panic!("nothing to look up") };
    assert_eq!(Health::of(Ok(()), unasked), Health::Ready);
    assert_eq!(Health::of(Err(E::NoEntry), unasked), Health::Ready);
    let failure = || Box::new(std::io::Error::other("keystore busy"));
    // A key that throws, even for good, is never called lost.
    for e in [
        E::PlatformFailure(failure()),
        E::NoStorageAccess(failure()),
        E::BadEncoding(vec![0xAB; 8]),
    ] {
        assert_eq!(Health::of(Err(e), unasked), NO_ANSWER);
    }
}

#[test]
fn only_a_key_or_a_file_without_the_other_counts_as_lost() {
    // The store crate's words for a missing key, and for a key it did not
    // expect: they decide nothing.
    for text in [
        "Keystore key \"keyring-claudette\" is missing",
        "Encryption key already exists",
    ] {
        for (key, file, health) in [
            (false, true, Health::Lost),
            // A wipe that stopped halfway.
            (true, false, Health::Lost),
            // Android could not read an intact file once.
            (true, true, REOPEN),
            // All cleared, with the old store still open.
            (false, false, REOPEN),
        ] {
            let outcome = Err(keyring_core::Error::BadStoreFormat(text.into()));
            let found = || Ok(Found { key, file });
            assert_eq!(Health::of(outcome, found), health, "{text}: {key} {file}");
        }
        let outcome = Err(keyring_core::Error::BadStoreFormat(text.into()));
        assert_eq!(
            Health::of(outcome, || Err("service down".into())),
            NO_ANSWER
        );
    }
}

/// A Keystore whose service is down for some of the calls, as on Android 7
/// to 11: every key then looks missing.
struct FakeKeys {
    keys: Mutex<std::collections::HashSet<String>>,
    calls: AtomicUsize,
    down: std::ops::Range<usize>,
    create_fails: bool,
}

impl FakeKeys {
    fn new(keys: &[&str], down: std::ops::Range<usize>) -> Self {
        Self {
            keys: Mutex::new(keys.iter().map(|k| k.to_string()).collect()),
            calls: AtomicUsize::new(0),
            down,
            create_fails: false,
        }
    }
}

impl Keys for FakeKeys {
    fn has(&self, alias: &str) -> Result<bool, String> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(!self.down.contains(&call) && self.keys.lock().unwrap().contains(alias))
    }
    fn create(&self, alias: &str) -> Result<(), String> {
        if self.create_fails {
            return Err("service down".into());
        }
        self.keys.lock().unwrap().insert(alias.into());
        Ok(())
    }
    fn delete(&self, alias: &str) -> Result<(), String> {
        self.keys.lock().unwrap().remove(alias);
        Ok(())
    }
}

#[test]
fn a_key_is_missing_only_if_the_keystore_proves_it_answers() {
    let there = FakeKeys::new(&["ours"], 0..0);
    assert_eq!(key_exists(&there, "ours"), Ok(true));

    let gone = FakeKeys::new(&[], 0..0);
    assert_eq!(key_exists(&gone, "ours"), Ok(false));
    assert!(gone.keys.lock().unwrap().is_empty(), "throwaway key left");

    // The key is there, but the service is down when asked for it: it dies
    // for good, or comes back before the last look. Never "missing".
    for up_again in [3, usize::MAX] {
        let flaky = FakeKeys::new(&["ours"], 0..up_again);
        assert!(key_exists(&flaky, "ours").is_err(), "{up_again}");
    }
    // Up for the first look at the throwaway key, down after it.
    let dies = FakeKeys::new(&["other"], 2..usize::MAX);
    assert!(key_exists(&dies, "ours").is_err());
    let refuses = FakeKeys {
        create_fails: true,
        ..FakeKeys::new(&[], 0..0)
    };
    assert!(key_exists(&refuses, "ours").is_err());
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
async fn a_store_that_opens_is_never_cleared() {
    let f = fixture(Phone::new(Health::Ready));
    for maybe_readable in [false, true] {
        assert_eq!(
            f.reset_with(maybe_readable).await,
            Err(ResetError::StillReadable)
        );
        assert!(f.untouched());
    }
}

#[tokio::test]
async fn a_store_that_may_be_readable_is_cleared_only_after_the_warning() {
    for health in [NO_ANSWER, REOPEN] {
        let f = fixture(Phone::new(health));
        assert_eq!(f.reset().await, Err(ResetError::MaybeReadable));
        assert!(f.untouched(), "{health:?}");
        assert_eq!(f.reset_with(true).await, Ok(()));
        assert_eq!(f.status().await, SecretStorageStatus::Ready);
        assert_eq!(f.setting(SETTING_URL), None);
    }
    // The shapes the webview reads.
    assert_eq!(
        serde_json::to_value(SecretStorageStatus::Unavailable {
            reason: Reason::NoAnswer
        })
        .unwrap(),
        serde_json::json!({"state": "unavailable", "reason": "no_answer"})
    );
    assert_eq!(
        serde_json::to_value(ResetError::MaybeReadable).unwrap(),
        serde_json::json!({"code": "maybe_readable"})
    );
}

#[tokio::test]
async fn a_wipe_that_fails_keeps_the_records_to_try_again() {
    let f = fixture(Phone {
        wipe_fails: true,
        ..Phone::new(Health::Lost)
    });
    assert_eq!(f.reset().await, Err(ResetError::NotDeleted));
    assert_eq!(std::fs::read_to_string(&f.file).unwrap(), RECORDS);
    assert_eq!(f.setting(SETTING_URL).as_deref(), Some(RELAY));
}

#[tokio::test]
async fn a_reset_that_stops_after_the_wipe_is_finished_by_the_next() {
    let f = fixture(Phone::new(Health::Lost));
    let aside = f.relay_db.with_extension("aside");
    std::fs::rename(&f.relay_db, &aside).unwrap();
    std::fs::create_dir(&f.relay_db).unwrap();

    assert_eq!(f.reset().await, Err(ResetError::Unfinished));
    // The store itself opens again, but the enrolment is still there; and
    // not being able to read which relay does not hide that.
    assert_eq!(f.phone.health(), Health::Ready);
    assert_eq!(
        f.status().await,
        SecretStorageStatus::Lost {
            machines: vec![],
            relay_url: None,
        }
    );

    std::fs::remove_dir(&f.relay_db).unwrap();
    std::fs::rename(&aside, &f.relay_db).unwrap();
    assert_eq!(f.reset().await, Ok(()));
    assert_eq!(
        f.phone.wipes.load(Ordering::SeqCst),
        1,
        "wiped the new store"
    );
    assert_eq!(f.setting(SETTING_URL), None);
    assert_eq!(f.status().await, SecretStorageStatus::Ready);
}

#[tokio::test]
async fn a_relayed_session_that_opens_during_the_reset_is_closed() {
    let mut f = fixture(Phone::new(Health::Lost));
    let late = FakeTransport::new();
    let (manager, transport) = (Arc::clone(&f.manager), late.clone());
    let handle = tokio::runtime::Handle::current();
    // Called in the middle of the relay's reset.
    let deps: DepsFactory = Arc::new(move |_| {
        let (manager, transport, handle) = (manager.clone(), transport.clone(), handle.clone());
        std::thread::spawn(move || {
            handle.block_on(async {
                let ticket = manager.open_ticket("relay:DEV");
                let session = RelayedSession {
                    transport,
                    ended_reason: Box::new(|| None),
                };
                let env = env(Arc::new(Recorder::default()));
                let (origin, name) = (RELAY.into(), "Mac".into());
                register_relayed(&manager, ticket, "DEV", origin, name, session, env)
                    .await
                    .unwrap();
            })
        })
        .join()
        .unwrap();
        Err(claudette::relay::RelayError::NotConnected)
    });
    f.relay = RelayState::new(deps);
    f.reset().await.unwrap();
    assert!(f.manager.get("relay:DEV").await.is_none());
    assert!(late.closes.load(Ordering::SeqCst) > 0);
}

/// Android with a store that was open before its key went: what is on disk
/// decides, and the open store writes its file again on every change.
struct OpenStore {
    key: AtomicBool,
    file: Arc<AtomicBool>,
    wipes: AtomicUsize,
    /// Which wipe fails, counted from 1. 0: none.
    failing_wipe: usize,
}

impl Platform for OpenStore {
    fn health(&self) -> Health {
        let found = Found {
            key: self.key.load(Ordering::SeqCst),
            file: self.file.load(Ordering::SeqCst),
        };
        let outcome = keyring_core::Error::BadStoreFormat("Encryption key not found".into());
        Health::of(Err(outcome), || Ok(found))
    }
    fn wipe(&self) -> Result<(), String> {
        if self.wipes.fetch_add(1, Ordering::SeqCst) + 1 == self.failing_wipe {
            return Err("not deleted".into());
        }
        self.key.store(false, Ordering::SeqCst);
        self.file.store(false, Ordering::SeqCst);
        Ok(())
    }
}

/// A fixture whose relay uses that store, the store, and how often the relay
/// wrote to it.
fn open_store_fixture(failing_wipe: usize) -> (Fixture, Arc<OpenStore>, Arc<AtomicUsize>) {
    let mut f = fixture(Phone::new(Health::Lost));
    let file = Arc::new(AtomicBool::new(true));
    let phone = Arc::new(OpenStore {
        key: AtomicBool::new(false),
        file: Arc::clone(&file),
        wipes: AtomicUsize::new(0),
        failing_wipe,
    });
    let writes = Arc::new(AtomicUsize::new(0));
    let wrote = Arc::clone(&writes);
    f.relay = relay_with_store(Arc::new(VerifiedStore::new(
        MemoryStore::new(),
        move || {
            file.store(true, Ordering::SeqCst);
            wrote.fetch_add(1, Ordering::SeqCst);
            Ok(true)
        },
    )));
    (f, phone, writes)
}

#[tokio::test]
async fn a_file_the_open_store_writes_again_is_not_lost_secrets() {
    let (f, phone, writes) = open_store_fixture(0);
    let platform: Arc<dyn Platform> = phone.clone();
    let done = reset(
        platform.clone(),
        f.records.clone(),
        &f.relay,
        &f.relay_db,
        &f.manager,
        false,
    )
    .await;
    assert_eq!(done, Err(ResetError::Reopen));
    assert!(
        writes.load(Ordering::SeqCst) > 0,
        "the relay used the store"
    );
    assert_eq!(phone.wipes.load(Ordering::SeqCst), 2);
    assert_eq!(
        status(platform, f.records.clone(), &f.relay, &f.relay_db)
            .await
            .unwrap(),
        SecretStorageStatus::Unavailable {
            reason: Reason::Reopen
        }
    );
}

#[tokio::test]
async fn a_second_wipe_that_fails_is_finished_by_the_next_reset() {
    let (f, phone, _) = open_store_fixture(2);
    let platform: Arc<dyn Platform> = phone.clone();
    let again = || {
        reset(
            platform.clone(),
            f.records.clone(),
            &f.relay,
            &f.relay_db,
            &f.manager,
            false,
        )
    };
    let marker = f.records.sibling(UNFINISHED);

    assert_eq!(again().await, Err(ResetError::Unfinished));
    assert!(marker.exists());
    assert_eq!(phone.health(), Health::Lost);

    assert_eq!(again().await, Err(ResetError::Reopen));
    assert!(!marker.exists());
    assert!(!phone.file.load(Ordering::SeqCst), "left the file behind");
    assert_eq!(phone.wipes.load(Ordering::SeqCst), 3);
}

#[test]
fn a_file_that_reads_as_empty_is_never_opened() {
    use keyring_core::Error as E;
    let check = |file: Result<bool, String>, empty: Result<bool, String>| {
        refuse_unread(move || file, move || empty)
    };
    assert!(matches!(
        check(Ok(true), Ok(true)),
        Err(E::BadStoreFormat(_))
    ));
    // A readable file, whatever is in it, and a phone without one.
    assert!(check(Ok(true), Ok(false)).is_ok());
    assert!(check(Ok(false), Ok(true)).is_ok());
    // Not knowing is a failure that may pass, not a bad store.
    let down = || Err("no answer".to_string());
    assert!(matches!(
        check(down(), Ok(false)),
        Err(E::PlatformFailure(_))
    ));
    assert!(matches!(
        check(Ok(true), down()),
        Err(E::PlatformFailure(_))
    ));
}

#[tokio::test]
async fn a_store_that_needs_a_restart_says_so() {
    let f = fixture(Phone {
        after: REOPEN,
        ..Phone::new(Health::Lost)
    });
    assert_eq!(f.reset().await, Err(ResetError::Reopen));
    assert_eq!(f.records.list().unwrap().len(), 1);
    assert_eq!(
        f.status().await,
        SecretStorageStatus::Unavailable {
            reason: Reason::Reopen
        }
    );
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
