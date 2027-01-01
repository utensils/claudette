//! When the phone's secret store cannot be opened any more, and the way
//! back (#1502).
//!
//! On Android every secret is encrypted with one key the Keystore holds. If
//! that key is gone, nothing the app saved can be read again, and the store
//! refuses to open rather than start over with a new key: pairing, listing,
//! connecting, forgetting and removing the relay would all fail. The app
//! then says so ([`status`]) and offers to clear what cannot be read
//! ([`reset`]), after which the user pairs and signs in again. Nothing is
//! cleared without the user asking, never while the store opens, and only
//! after a warning while it may still be readable.
//!
//! [`VerifiedStore`] is the other half: `android-native-keyring-store` 2.0
//! ignores a write Android reports as failed, and a read then answers from
//! memory. A secret must not count as saved until it is on disk.
//!
//! The logic is here, away from JNI, so it is tested on any host;
//! `crate::android` has the Android calls.

use std::path::Path;
use std::sync::Arc;

use claudette::device_identity::{IdentityError, SecretStore};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::relay::RelayState;
use crate::state::ConnectionManager;
use crate::storage::Storage;

/// Whether the platform's secret store can be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Ready,
    /// The key that encrypts the secrets is proven gone, or only the key is
    /// left (a wipe that stopped halfway): there is nothing to read.
    Lost,
    /// The store did not open, for a reason that may pass.
    Unavailable(Reason),
}

/// Why a store that may still be fine did not open. The webview has the
/// words for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// This process holds a stale view of the store; a new one reads it
    /// afresh.
    Reopen,
    /// The Keystore or the store failed or did not answer.
    NoAnswer,
}

/// What is really there, looked up past the store crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub key: bool,
    pub file: bool,
}

impl Health {
    /// What the outcome of opening the store and looking up an item says.
    ///
    /// Only `BadStoreFormat` can mean lost, and it is not enough: the store
    /// crate also returns it when all is well but Android could not read
    /// the file once. `SharedPreferences` keeps that failure as an empty
    /// file for the life of the process, so the crate starts a new store
    /// and trips over the key ("already exists"). So `found` looks at the
    /// key and the file themselves.
    pub fn of(
        outcome: Result<(), keyring_core::Error>,
        found: impl FnOnce() -> Result<Found, String>,
    ) -> Self {
        let e = match outcome {
            Ok(()) | Err(keyring_core::Error::NoEntry) => return Self::Ready,
            Err(e) => e,
        };
        // `Display`, never `Debug`: some variants carry stored bytes.
        tracing::warn!(target: "claudette::mobile", error = %e, "the secret store did not open");
        if !matches!(e, keyring_core::Error::BadStoreFormat(_)) {
            return Self::Unavailable(Reason::NoAnswer);
        }
        match found() {
            Ok(Found { key, file }) if key != file => Self::Lost,
            // Both there: nothing is lost. Neither: it was all cleared, and
            // the store crate keeps the old store until the process ends.
            Ok(_) => Self::Unavailable(Reason::Reopen),
            Err(e) => {
                tracing::warn!(target: "claudette::mobile", error = %e, "could not tell whether the key is gone");
                Self::Unavailable(Reason::NoAnswer)
            }
        }
    }
}

/// The webview knows these words too (see [`NOT_ON_DISK`]).
const UNREAD: &str = "the store's file could not be read";

/// Refuse to open a store whose file is there but reads as empty.
///
/// `SharedPreferences` turns a failed read into an empty file, and the store
/// crate starts a new store in an empty one. Only the old key stops it from
/// writing over the good file, and on Android 7 to 11 a Keystore that is
/// down looks like no key. Empty, not "without the crate's configuration":
/// a file with only an entry of ours in it holds nothing to protect, and
/// refusing it would block the store for good.
///
/// `file_exists` is asked first: Android fills its memory before the disk, so
/// a first write by another thread in between cannot look like a failed read.
pub fn refuse_unread(
    file_exists: impl FnOnce() -> Result<bool, String>,
    reads_empty: impl FnOnce() -> Result<bool, String>,
) -> Result<(), keyring_core::Error> {
    let failed = |e: String| keyring_core::Error::PlatformFailure(e.into());
    if file_exists().map_err(failed)? && reads_empty().map_err(failed)? {
        return Err(keyring_core::Error::BadStoreFormat(UNREAD.into()));
    }
    Ok(())
}

/// The Keystore calls [`key_exists`] needs.
pub trait Keys {
    /// Whether the Keystore returns this key. `false` can also mean that it
    /// did not answer.
    fn has(&self, alias: &str) -> Result<bool, String>;
    fn create(&self, alias: &str) -> Result<(), String>;
    fn delete(&self, alias: &str) -> Result<(), String>;
}

/// A key that only ever exists while [`key_exists`] runs.
const PROBE: &str = "claudette-keystore-check";

/// Whether the key is there, or an error if the Keystore cannot say.
///
/// Android 7 to 11 report a Keystore service that is down as "no such key".
/// So "no" counts only between two looks at a throwaway key that the same
/// Keystore just made and still returns.
pub fn key_exists(keys: &impl Keys, alias: &str) -> Result<bool, String> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    if keys.has(alias)? {
        return Ok(true);
    }
    keys.create(PROBE)?;
    let answer = (|| {
        let before = keys.has(PROBE)?;
        let there = keys.has(alias)?;
        let after = keys.has(PROBE)?;
        match before && after {
            true => Ok(there),
            false => Err("the Keystore did not return a key it had just made".to_string()),
        }
    })();
    if let Err(e) = keys.delete(PROBE) {
        tracing::warn!(target: "claudette::mobile", error = %e, "could not delete the throwaway key");
    }
    answer
}

/// The platform calls this module needs. They may block.
pub trait Platform: Send + Sync {
    fn health(&self) -> Health;
    /// Delete the store: every encrypted value and the key, if there is one.
    fn wipe(&self) -> Result<(), String>;
}

/// This build's platform. Only Android's store can lose its key while its
/// items stay; elsewhere this reports ready and touches no keychain.
pub fn platform() -> Arc<dyn Platform> {
    #[cfg(target_os = "android")]
    {
        Arc::new(crate::android::Keystore)
    }
    #[cfg(not(target_os = "android"))]
    {
        Arc::new(AlwaysReady)
    }
}

#[cfg(not(target_os = "android"))]
struct AlwaysReady;

#[cfg(not(target_os = "android"))]
impl Platform for AlwaysReady {
    fn health(&self) -> Health {
        Health::Ready
    }
    fn wipe(&self) -> Result<(), String> {
        Err("this store is never cleared".into())
    }
}

/// What the webview is told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SecretStorageStatus {
    Ready,
    Lost {
        /// The saved machines to pair with again.
        machines: Vec<String>,
        /// The relay to add this phone to again, if it was in an account.
        relay_url: Option<String>,
    },
    Unavailable {
        reason: Reason,
    },
}

/// Why [`reset`] did not finish. The webview has the words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ResetError {
    /// The store opens; nothing was cleared.
    StillReadable,
    /// The store may still be readable, and the user was not told so
    /// before confirming; nothing was cleared.
    MaybeReadable,
    /// The store could not be deleted, or not all of it.
    NotDeleted,
    /// The secrets are cleared, but not all that belonged to them. Another
    /// try goes on from there.
    Unfinished,
    /// Everything is cleared; the app has to be closed and opened once.
    Reopen,
}

/// Exists, next to `connections.json`, from the moment the secrets are
/// wiped until what belonged to them is gone too.
const UNFINISHED: &str = "secrets-cleared";

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("storage task failed: {e}"))
}

/// Whether the saved secrets can be read, and what is lost if not.
/// `records` must be a [`Storage`] that keeps to the file
/// ([`Storage::records_only`]).
pub async fn status(
    platform: Arc<dyn Platform>,
    records: Storage,
    relay: &RelayState,
    relay_db: &Path,
) -> Result<SecretStorageStatus, String> {
    let unfinished = records.sibling(UNFINISHED).exists();
    let health = match unfinished {
        true => Health::Lost,
        false => blocking(move || platform.health()).await?,
    };
    Ok(match health {
        Health::Ready => SecretStorageStatus::Ready,
        Health::Unavailable(reason) => SecretStorageStatus::Unavailable { reason },
        // What is affected is a courtesy: failing to read it must not hide
        // that the secrets are lost.
        Health::Lost => SecretStorageStatus::Lost {
            machines: blocking(move || records.without_inline_secrets())
                .await?
                .unwrap_or_else(|e| {
                    tracing::warn!(target: "claudette::mobile", error = %e, "could not list the machines to pair again");
                    Vec::new()
                })
                .into_iter()
                .map(|c| c.name)
                .collect(),
            relay_url: match relay.status(relay_db) {
                Ok(status) => status.relay_url,
                Err(e) => {
                    tracing::warn!(target: "claudette::mobile", error = %e, "could not read the relay to add again");
                    None
                }
            },
        },
    })
}

fn failed(code: ResetError, what: &str, error: String) -> ResetError {
    tracing::warn!(target: "claudette::mobile", %error, "{what}");
    code
}

/// Clear what cannot be read, so the user can pair and sign in again: the
/// store, the saved machines whose secrets were in it, and the relay
/// enrolment whose key was.
///
/// Refused while the store opens. While it only might be readable, it takes
/// `maybe_readable`: the user was told so, and that it will be deleted.
///
/// The store goes first, and a marker file then says that the rest is still
/// to do, so a try that fails or dies after that is finished by the next.
/// If the app dies between the two, or the marker cannot be written, the
/// next start does not notice: the machines ask to be paired again and the
/// relay has to be removed on its own screen. Writing the marker first would
/// not help. A store that opens could then be a new one or one that was
/// never wiped, and that one must not be cleared.
pub async fn reset(
    platform: Arc<dyn Platform>,
    records: Storage,
    relay: &RelayState,
    relay_db: &Path,
    manager: &ConnectionManager,
    maybe_readable: bool,
) -> Result<(), ResetError> {
    let marker = records.sibling(UNFINISHED);
    let unfinished = |e| failed(ResetError::Unfinished, "clearing did not finish", e);

    let wiped = marker.clone();
    let wiper = Arc::clone(&platform);
    blocking(move || {
        if wiped.exists() {
            return Ok(());
        }
        match wiper.health() {
            Health::Ready => return Err(ResetError::StillReadable),
            Health::Unavailable(_) if !maybe_readable => return Err(ResetError::MaybeReadable),
            Health::Unavailable(_) | Health::Lost => {}
        }
        wiper.wipe().map_err(|e| {
            failed(
                ResetError::NotDeleted,
                "could not delete the secret store",
                e,
            )
        })?;
        if let Err(e) = std::fs::write(&wiped, b"") {
            tracing::warn!(target: "claudette::mobile", error = %e, "could not note that the secrets are cleared");
        }
        Ok(())
    })
    .await
    .map_err(unfinished)??;

    let lost = blocking(move || records.remove_without_inline_secrets())
        .await
        .and_then(|r| r)
        .map_err(unfinished)?;
    for id in lost {
        if let Some(conn) = manager.forget(&id).await
            && let Err(e) = conn.transport.close().await
        {
            tracing::warn!(target: "claudette::mobile", error = %e, "close transport on reset");
        }
    }
    crate::relay_commands::close_relayed(manager).await;
    let done = relay.reset(relay_db).await;
    // One that was still opening while the relay went.
    crate::relay_commands::close_relayed(manager).await;
    done.map_err(unfinished)?;
    // The relay deletes its items through a store that may still be open
    // from before the wipe. Android then writes the file again, with nothing
    // in it but without a key, which would count as lost secrets.
    let wiper = Arc::clone(&platform);
    blocking(move || match wiper.health() {
        Health::Lost => wiper.wipe(),
        Health::Ready | Health::Unavailable(_) => Ok(()),
    })
    .await
    .and_then(|r| r)
    .map_err(unfinished)?;
    if let Err(e) = std::fs::remove_file(&marker)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(unfinished(e.to_string()));
    }

    match blocking(move || platform.health()).await {
        Ok(Health::Ready) => Ok(()),
        // The store crate keeps an open store for the life of the process,
        // so one whose key went while the app ran gets a new key only at
        // the next start.
        _ => Err(ResetError::Reopen),
    }
}

/// The webview knows these words and shows its own
/// (`src/ui-mobile/src/client/errors.ts`).
const NOT_ON_DISK: &str = "the change could not be saved to the phone's storage";

/// A store whose writes count only once `on_disk` says they are there.
pub struct VerifiedStore<S, F> {
    store: S,
    on_disk: F,
}

impl<S, F> VerifiedStore<S, F>
where
    S: SecretStore,
    F: Fn() -> Result<bool, String> + Send + Sync,
{
    /// `on_disk` writes out whatever of the store is only in memory, and
    /// returns whether that worked.
    pub fn new(store: S, on_disk: F) -> Self {
        Self { store, on_disk }
    }

    fn verify(&self) -> Result<(), IdentityError> {
        match (self.on_disk)() {
            Ok(true) => Ok(()),
            Ok(false) => Err(IdentityError::Keychain(NOT_ON_DISK.into())),
            Err(e) => Err(IdentityError::Keychain(e)),
        }
    }
}

impl<S, F> SecretStore for VerifiedStore<S, F>
where
    S: SecretStore,
    F: Fn() -> Result<bool, String> + Send + Sync,
{
    fn get(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, IdentityError> {
        self.store.get(account)
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), IdentityError> {
        self.store.set(account, secret)?;
        self.verify()
    }

    fn delete(&self, account: &str) -> Result<(), IdentityError> {
        self.store.delete(account)?;
        self.verify()
    }
}

fn app_paths(app: &tauri::AppHandle) -> Result<(Storage, std::path::PathBuf), String> {
    Ok((
        Storage::records_only(app)?,
        crate::relay_commands::db_path(app)?,
    ))
}

/// Whether the saved secrets can still be read. The webview asks on the
/// pairing screen.
#[tauri::command]
pub async fn secret_storage_status(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<SecretStorageStatus, String> {
    let (records, relay_db) = app_paths(&app)?;
    status(platform(), records, &relay, &relay_db).await
}

/// Clear the secrets that cannot be read. The user asked for it, and with
/// `maybe_readable` was told that they might still be recoverable.
#[tauri::command]
pub async fn secret_storage_reset(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
    maybe_readable: bool,
) -> Result<(), ResetError> {
    let (records, relay_db) =
        app_paths(&app).map_err(|e| failed(ResetError::NotDeleted, "no app data directory", e))?;
    reset(
        platform(),
        records,
        &relay,
        &relay_db,
        &manager,
        maybe_readable,
    )
    .await
}

#[cfg(test)]
#[path = "secret_storage/tests.rs"]
mod tests;
