use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use claudette::device_identity::{IdentityError, MemoryStore, SecretStore};
use zeroize::Zeroizing;

use super::*;

const TOKEN: &str = "session-token-SECRET";
const FP: &str = "ab12fingerprint";

/// A connections.json exactly as the app before #1181 writes it.
const OLD_FILE: &str = r#"{
  "connections": [
    {
      "id": "one",
      "name": "Mac",
      "host": "mac.local",
      "port": 7683,
      "session_token": "session-token-SECRET",
      "fingerprint": "ab12fingerprint",
      "created_at": "2026-01-01T00:00:00Z"
    },
    {
      "id": "two",
      "name": "Server",
      "host": "10.0.0.2",
      "port": 7683,
      "session_token": "second-SECRET",
      "fingerprint": "cd34",
      "created_at": "2026-02-01T00:00:00Z"
    }
  ]
}"#;

/// A keychain that can refuse every write after the first `writable`, or
/// accept writes it then loses.
struct Keychain {
    items: MemoryStore,
    sets: AtomicUsize,
    writable: AtomicUsize,
    lose_writes: bool,
}

impl Default for Keychain {
    fn default() -> Self {
        Self {
            items: MemoryStore::new(),
            sets: AtomicUsize::new(0),
            writable: AtomicUsize::new(usize::MAX),
            lose_writes: false,
        }
    }
}

impl Keychain {
    fn get_str(&self, account: &str) -> Option<String> {
        self.items
            .get(account)
            .unwrap()
            .map(|b| String::from_utf8(b.to_vec()).unwrap())
    }
}

impl SecretStore for Keychain {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, IdentityError> {
        self.items.get(account)
    }
    fn set(&self, account: &str, secret: &[u8]) -> Result<(), IdentityError> {
        let n = self.sets.fetch_add(1, Ordering::SeqCst) + 1;
        if n > self.writable.load(Ordering::SeqCst) {
            return Err(IdentityError::KeychainLocked("locked".into()));
        }
        if self.lose_writes {
            return Ok(());
        }
        self.items.set(account, secret)
    }
    fn delete(&self, account: &str) -> Result<(), IdentityError> {
        self.items.delete(account)
    }
}

fn setup(contents: Option<&str>) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("connections.json");
    if let Some(c) = contents {
        std::fs::write(&path, c).unwrap();
    }
    (dir, path)
}

fn keychain_storage(path: &std::path::Path, k: &Arc<Keychain>) -> Storage {
    Storage::new(path.to_path_buf(), SecretBackend::Keychain(k.clone()))
}

fn file_text(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn an_old_file_moves_its_secrets_to_the_keychain() {
    let (_d, path) = setup(Some(OLD_FILE));
    let k = Arc::new(Keychain::default());
    let storage = keychain_storage(&path, &k);

    let infos = storage.list().unwrap();
    assert_eq!(
        infos.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["two", "one"],
        "newest first, as before"
    );
    let text = file_text(&path);
    assert!(!text.contains("SECRET"), "token left in the file: {text}");
    assert!(!text.contains(FP), "fingerprint left in the file");
    assert!(!text.contains("session_token"));
    assert_eq!(
        storage.secrets("one").unwrap(),
        Some(Secrets {
            session_token: TOKEN.into(),
            fingerprint: FP.into()
        })
    );
    assert!(
        k.get_str(&secret_account("two"))
            .unwrap()
            .contains("second-SECRET")
    );
}

#[test]
fn migrating_again_changes_nothing() {
    let (_d, path) = setup(Some(OLD_FILE));
    let k = Arc::new(Keychain::default());
    let storage = keychain_storage(&path, &k);
    storage.load().unwrap();
    let after_first = file_text(&path);
    let sets = k.sets.load(Ordering::SeqCst);

    storage.load().unwrap();
    storage.list().unwrap();
    assert_eq!(file_text(&path), after_first);
    assert_eq!(k.sets.load(Ordering::SeqCst), sets, "no keychain writes");
}

#[test]
fn an_interrupted_migration_keeps_the_file_secrets_and_finishes_next_time() {
    let (_d, path) = setup(Some(OLD_FILE));
    // The first keychain write lands, then the keychain refuses writes (as
    // if the app died after it, or the phone locked).
    let k = Arc::new(Keychain::default());
    k.writable.store(1, Ordering::SeqCst);
    let storage = keychain_storage(&path, &k);
    let loaded = storage.load().unwrap();
    assert_eq!(file_text(&path), OLD_FILE, "file untouched");
    assert!(k.get_str(&secret_account("one")).is_some());
    assert!(k.get_str(&secret_account("two")).is_none());
    assert_eq!(
        storage.secrets("two").unwrap().unwrap().session_token,
        "second-SECRET",
        "still usable from the file"
    );
    assert!(loaded.connections[0].session_token.is_some());

    k.writable.store(usize::MAX, Ordering::SeqCst);

    // An interrupted rewrite also leaves a stale temp file behind.
    std::fs::write(path.with_extension("json.tmp"), OLD_FILE).unwrap();

    let storage = keychain_storage(&path, &k);
    storage.load().unwrap();
    assert!(!file_text(&path).contains("SECRET"));
    assert!(!path.with_extension("json.tmp").exists());
    assert_eq!(
        storage.secrets("two").unwrap().unwrap().session_token,
        "second-SECRET"
    );
}

#[test]
fn a_keychain_write_that_does_not_read_back_keeps_the_file_secrets() {
    let (_d, path) = setup(Some(OLD_FILE));
    let k = Arc::new(Keychain {
        lose_writes: true,
        ..Default::default()
    });
    let storage = keychain_storage(&path, &k);
    storage.load().unwrap();
    assert_eq!(file_text(&path), OLD_FILE);
}

#[test]
fn a_stale_temp_file_is_removed_on_load() {
    let (_d, path) = setup(None);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, OLD_FILE).unwrap();
    let storage = Storage::new(path.clone(), SecretBackend::File);
    assert!(storage.list().unwrap().is_empty());
    assert!(
        !tmp.exists(),
        "a temp file with secrets in it must not linger"
    );
}

#[test]
fn a_file_written_by_this_version_reads_back() {
    for keychain in [false, true] {
        let (_d, path) = setup(None);
        let k = Arc::new(Keychain::default());
        let backend = if keychain {
            SecretBackend::Keychain(k.clone())
        } else {
            SecretBackend::File
        };
        let storage = Storage::new(path.clone(), backend.clone());
        let saved = SavedConnection {
            id: "new".into(),
            name: "Mac".into(),
            host: "mac.local".into(),
            port: 7683,
            session_token: None,
            fingerprint: None,
            created_at: "2026-03-01T00:00:00Z".into(),
        };
        let secrets = Secrets {
            session_token: TOKEN.into(),
            fingerprint: FP.into(),
        };
        storage.upsert(saved.clone(), &secrets).unwrap();

        let reopened = Storage::new(path.clone(), backend);
        assert_eq!(reopened.list().unwrap(), vec![saved.info()]);
        assert_eq!(reopened.secrets("new").unwrap(), Some(secrets));
        assert_eq!(
            file_text(&path).contains(TOKEN),
            !keychain,
            "secrets inline only with the file backend"
        );
    }
}

#[test]
fn the_file_backend_reads_and_keeps_the_current_format() {
    // The desktop fallback keeps today's file as it is.
    let (_d, path) = setup(Some(OLD_FILE));
    let storage = Storage::new(path.clone(), SecretBackend::File);
    assert_eq!(
        storage.secrets("one").unwrap().unwrap().session_token,
        TOKEN
    );
    storage.remove("two").unwrap();
    let v: serde_json::Value = serde_json::from_str(&file_text(&path)).unwrap();
    assert_eq!(v["connections"][0]["session_token"], TOKEN);
    assert_eq!(v["connections"][0]["fingerprint"], FP);
}

#[test]
fn the_webview_never_receives_a_secret() {
    let (_d, path) = setup(Some(OLD_FILE));
    let storage = Storage::new(path, SecretBackend::File);
    let json = serde_json::to_string(&storage.list().unwrap()).unwrap();
    assert!(!json.contains("SECRET"), "{json}");
    assert!(!json.contains(FP), "{json}");
    let debug = format!(
        "{:?} {:?}",
        storage.get("one").unwrap(),
        storage.secrets("one").unwrap()
    );
    assert!(!debug.contains("SECRET") && !debug.contains(FP), "{debug}");
}

#[test]
fn forgetting_a_server_deletes_its_keychain_item() {
    let (_d, path) = setup(Some(OLD_FILE));
    let k = Arc::new(Keychain::default());
    let storage = keychain_storage(&path, &k);
    storage.load().unwrap();
    storage.remove("one").unwrap();
    assert!(k.get_str(&secret_account("one")).is_none());
    assert!(k.get_str(&secret_account("two")).is_some());
    assert_eq!(storage.secrets("one").unwrap(), None);
}

#[test]
fn a_record_without_its_keychain_item_has_no_secrets() {
    // A backup restored onto a new phone: the record came back, the
    // device-only keychain item did not.
    let (_d, path) = setup(Some(OLD_FILE));
    let k = Arc::new(Keychain::default());
    keychain_storage(&path, &k).load().unwrap();
    let new_phone = keychain_storage(&path, &Arc::new(Keychain::default()));
    assert_eq!(new_phone.list().unwrap().len(), 2);
    assert_eq!(new_phone.secrets("one").unwrap(), None);
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
#[test]
fn a_desktop_keeps_secrets_in_the_file() {
    // The desktop fallback must not open the macOS keychain at launch.
    assert!(matches!(platform_backend(), Ok(SecretBackend::File)));
}
