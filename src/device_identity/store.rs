//! Where the device identity's private keys live.
//!
//! [`SecretStore`] is the seam between the identity logic and the OS
//! keychain, so the logic can be tested against [`MemoryStore`] and no
//! test ever touches the real keychain. Production code uses
//! [`KeychainStore::native`], which talks to the platform store through
//! `keyring-core`:
//!
//! | Platform | Store |
//! |----------|-------|
//! | macOS    | Keychain Services (login keychain, generic password item) |
//! | Windows  | Credential Manager (generic credential, `Local` persistence) |
//! | Linux    | Secret Service over D-Bus (GNOME Keyring, KWallet) |
//! | other    | none: [`IdentityError::KeychainUnavailable`] |
//!
//! There is deliberately no file or SQLite fallback. Linux kernel
//! keyutils is not used because its keys do not survive a reboot, which
//! would silently give the machine a new identity.
//!
//! Every call here may block (D-Bus round trip, a keychain unlock
//! prompt). Async callers run it on `tokio::task::spawn_blocking`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use zeroize::Zeroizing;

use super::IdentityError;

/// A byte-secret store keyed by account name.
///
/// Implementations must report "no item" as `Ok(None)` and every other
/// failure as an error: [`super::DeviceIdentity::load_or_create_in`] only
/// generates new keys on `Ok(None)`, so an error disguised as "missing"
/// would rotate the device identity.
pub trait SecretStore: Send + Sync {
    /// Read the secret stored under `account`, or `Ok(None)` if there is
    /// no such item.
    fn get(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, IdentityError>;

    /// Create or replace the secret stored under `account`.
    fn set(&self, account: &str, secret: &[u8]) -> Result<(), IdentityError>;

    /// Remove the secret stored under `account`; `Ok` if there was none.
    ///
    /// Added for relay tokens (#1118), which must be discarded after a
    /// failed refresh. The default overwrites the item with zero bytes,
    /// a tombstone that readers of such items treat as "none"; the
    /// keychain and memory stores delete for real.
    ///
    /// Never call this on a device identity item that is still in use.
    /// The exceptions retire a key for good: the mobile app's "Remove
    /// relay from this phone" (#1122) deletes the identity item of an
    /// install whose id it rotates, and the desktop's "Remove relay from
    /// this device" and Sign out (D63) delete it after stopping the only
    /// client that holds it, so the next start creates a new key under the
    /// same account.
    fn delete(&self, account: &str) -> Result<(), IdentityError> {
        self.set(account, &[])
    }
}

/// The OS keychain, through `keyring-core` and the platform's store crate.
pub struct KeychainStore {
    store: Arc<keyring_core::CredentialStore>,
    service: String,
    /// Entry modifiers passed to the store for every item (see
    /// [`NATIVE_MODIFIERS`] and [`KeychainStore::with_credential_store`]).
    modifiers: Vec<(String, String)>,
}

impl std::fmt::Debug for KeychainStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeychainStore")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

impl KeychainStore {
    /// Open this platform's keychain, with items filed under `service`.
    ///
    /// Opening does not read or write any item. On Linux it connects to
    /// the D-Bus session bus, so a machine without a Secret Service
    /// fails here with [`IdentityError::KeychainUnavailable`].
    pub fn native(service: &str) -> Result<Self, IdentityError> {
        let store = native_store()?;
        Ok(Self::with_credential_store(
            store,
            service,
            NATIVE_MODIFIERS,
        ))
    }

    /// Wrap a `keyring-core` store the caller built, for platforms where
    /// [`KeychainStore::native`] has none (iOS, Android: D35 on #1111).
    /// `modifiers` are passed to the store for every item, e.g. the iOS
    /// protected store's `access-policy`.
    ///
    /// The caller is responsible for choosing an OS-backed store: B11
    /// forbids file or SQLite fallbacks for the device identity.
    pub fn with_credential_store(
        store: Arc<keyring_core::CredentialStore>,
        service: &str,
        modifiers: &[(&str, &str)],
    ) -> Self {
        Self {
            store,
            service: service.to_string(),
            modifiers: modifiers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[cfg(test)]
    fn with_store(store: Arc<keyring_core::CredentialStore>, service: &str) -> Self {
        Self::with_credential_store(store, service, &[])
    }

    fn entry(&self, account: &str) -> Result<keyring_core::Entry, IdentityError> {
        let modifiers: HashMap<&str, &str> = self
            .modifiers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        keyring_core::Entry::new_in_store_with_modifiers(
            &self.store,
            &self.service,
            account,
            &modifiers,
        )
        .map_err(map_keyring_error)
    }
}

impl SecretStore for KeychainStore {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, IdentityError> {
        match self.entry(account)?.get_secret() {
            Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(map_keyring_error(e)),
        }
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), IdentityError> {
        self.entry(account)?
            .set_secret(secret)
            .map_err(map_keyring_error)
    }

    fn delete(&self, account: &str) -> Result<(), IdentityError> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(map_keyring_error(e)),
        }
    }
}

/// Store-specific entry modifiers. On Windows the default persistence is
/// `Enterprise`, which roams with a domain profile to other machines; a
/// device key must stay on this machine, so ask for `Local`. The macOS
/// store writes a non-synchronizable login-keychain item and the Secret
/// Service item is local, so they need none.
#[cfg(target_os = "windows")]
const NATIVE_MODIFIERS: &[(&str, &str)] = &[("persistence", "Local")];
#[cfg(not(target_os = "windows"))]
const NATIVE_MODIFIERS: &[(&str, &str)] = &[];

#[cfg(target_os = "macos")]
fn native_store() -> Result<Arc<keyring_core::CredentialStore>, IdentityError> {
    apple_native_keyring_store::keychain::Store::new()
        .map(|s| s as Arc<keyring_core::CredentialStore>)
        .map_err(|e| IdentityError::KeychainUnavailable(e.to_string()))
}

#[cfg(target_os = "windows")]
fn native_store() -> Result<Arc<keyring_core::CredentialStore>, IdentityError> {
    windows_native_keyring_store::Store::new()
        .map(|s| s as Arc<keyring_core::CredentialStore>)
        .map_err(|e| IdentityError::KeychainUnavailable(e.to_string()))
}

#[cfg(target_os = "linux")]
fn native_store() -> Result<Arc<keyring_core::CredentialStore>, IdentityError> {
    zbus_secret_service_keyring_store::Store::new()
        .map(|s| s as Arc<keyring_core::CredentialStore>)
        .map_err(|e| IdentityError::KeychainUnavailable(e.to_string()))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn native_store() -> Result<Arc<keyring_core::CredentialStore>, IdentityError> {
    Err(IdentityError::KeychainUnavailable(format!(
        "no supported OS keychain on {}",
        std::env::consts::OS
    )))
}

/// Translate a `keyring-core` error. `NoEntry` never reaches here: the
/// caller turns it into `Ok(None)`.
///
/// The error's `Display` is used, never its `Debug`: `BadEncoding` and
/// `BadDataFormat` carry the raw stored bytes, which here are private keys.
pub(super) fn map_keyring_error(e: keyring_core::Error) -> IdentityError {
    use keyring_core::Error as K;
    match e {
        K::NoStorageAccess(inner) => IdentityError::KeychainLocked(inner.to_string()),
        K::NoDefaultStore => {
            IdentityError::KeychainUnavailable("no credential store configured".to_string())
        }
        K::NotSupportedByStore(msg) => IdentityError::KeychainUnavailable(msg),
        K::Ambiguous(entries) => IdentityError::Keychain(format!(
            "{} keychain items match the device identity; expected one",
            entries.len()
        )),
        K::BadEncoding(_) | K::BadDataFormat(_, _) => IdentityError::Corrupt(
            "the keychain returned the device identity in an unreadable format".to_string(),
        ),
        other => IdentityError::Keychain(other.to_string()),
    }
}

/// An in-process store for tests and for callers that need an
/// identity which must not persist. Nothing is written anywhere.
#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<String, Zeroizing<Vec<u8>>>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for MemoryStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = self.items.lock().map(|m| m.len()).unwrap_or(0);
        f.debug_struct("MemoryStore").field("items", &n).finish()
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, IdentityError> {
        let items = self.items.lock().unwrap_or_else(|p| p.into_inner());
        Ok(items.get(account).cloned())
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), IdentityError> {
        let mut items = self.items.lock().unwrap_or_else(|p| p.into_inner());
        items.insert(account.to_string(), Zeroizing::new(secret.to_vec()));
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), IdentityError> {
        let mut items = self.items.lock().unwrap_or_else(|p| p.into_inner());
        items.remove(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_storage_access_maps_to_locked_not_missing() {
        let e = map_keyring_error(keyring_core::Error::NoStorageAccess(Box::new(
            std::io::Error::other("locked"),
        )));
        assert!(matches!(e, IdentityError::KeychainLocked(_)), "{e:?}");
    }

    #[test]
    fn bad_data_error_does_not_carry_the_stored_bytes() {
        let secret = vec![0xAB; 65];
        let e = map_keyring_error(keyring_core::Error::BadEncoding(secret));
        assert!(matches!(e, IdentityError::Corrupt(_)));
        let shown = format!("{e} {e:?}");
        assert!(!shown.contains("171"), "stored bytes leaked: {shown}");
        assert!(!shown.to_lowercase().contains("ab, ab"), "{shown}");
    }

    #[test]
    fn keychain_adapter_reports_a_missing_item_as_none() {
        // keyring-core's in-process mock; the real keychain is never opened.
        let mock = keyring_core::mock::Store::new().unwrap();
        let store = KeychainStore::with_store(mock, "svc");
        assert!(store.get("acct").unwrap().is_none());
    }

    #[test]
    fn keychain_adapter_delete_removes_the_item_and_tolerates_a_missing_one() {
        let mock = keyring_core::mock::Store::new().unwrap();
        let store = KeychainStore::with_store(mock, "svc");
        store.delete("acct").unwrap();
        store.set("acct", b"tokens").unwrap();
        store.delete("acct").unwrap();
        assert!(store.get("acct").unwrap().is_none());
    }

    #[test]
    fn memory_store_round_trips_and_reports_missing_as_none() {
        let s = MemoryStore::new();
        assert!(s.get("a").unwrap().is_none());
        s.set("a", b"xyz").unwrap();
        assert_eq!(s.get("a").unwrap().unwrap().as_slice(), b"xyz");
    }
}
