//! When the phone's secret store cannot be opened any more, and the way
//! back (#1502).
//!
//! On Android every secret is encrypted with one key the Keystore holds. If
//! that key is gone, nothing the app saved can be read again, and the store
//! refuses to open rather than start over with a new key: pairing, listing,
//! connecting, forgetting and removing the relay would all fail. The app
//! then says so ([`status`]) and offers to clear what cannot be read
//! ([`reset`]), after which the user pairs and signs in again. Nothing is
//! cleared without the user asking, and never while the store may still be
//! readable.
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    Ready,
    /// The key that encrypts the secrets is gone, so they are lost.
    Lost,
    /// The store did not open, for a reason that may pass. Not a reason to
    /// clear anything.
    Unavailable(String),
}

impl Health {
    /// What the outcome of opening the store and looking up an item says.
    /// Only `BadStoreFormat` means lost: the store crate returns it for a
    /// key that is missing (and for a file and key that do not belong
    /// together), and every other error for a call that failed.
    pub fn of(outcome: Result<(), keyring_core::Error>) -> Self {
        match outcome {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Self::Ready,
            Err(keyring_core::Error::BadStoreFormat(_)) => Self::Lost,
            // `Display`, never `Debug`: some variants carry stored bytes.
            Err(e) => Self::Unavailable(e.to_string()),
        }
    }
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
        Err(NOT_LOST.into())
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
        message: String,
    },
}

const NOT_LOST: &str = "The saved sign-ins can still be read; nothing was cleared.";
const STILL_LOST: &str =
    "The saved sign-ins were cleared. Close Claudette, open it again, then pair again.";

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
    let health = {
        let platform = Arc::clone(&platform);
        blocking(move || platform.health()).await?
    };
    Ok(match health {
        Health::Ready => SecretStorageStatus::Ready,
        Health::Unavailable(message) => SecretStorageStatus::Unavailable { message },
        Health::Lost => SecretStorageStatus::Lost {
            machines: blocking(move || records.without_inline_secrets())
                .await??
                .into_iter()
                .map(|c| c.name)
                .collect(),
            relay_url: relay.status(relay_db)?.relay_url,
        },
    })
}

/// Clear what can no longer be read, so the user can pair and sign in
/// again: the store, the saved machines whose secrets were in it, and the
/// relay enrolment whose key was. Refused unless the key is really gone.
///
/// The store goes first. If the app dies after that, what is left behind
/// is what the app already handles: machines that ask to be paired again,
/// and a relay enrolment without its key.
pub async fn reset(
    platform: Arc<dyn Platform>,
    records: Storage,
    relay: &RelayState,
    relay_db: &Path,
    manager: &ConnectionManager,
) -> Result<(), String> {
    let after = blocking(move || match platform.health() {
        Health::Ready => Err(NOT_LOST.to_string()),
        Health::Unavailable(message) => Err(message),
        Health::Lost => {
            platform.wipe()?;
            Ok(platform.health())
        }
    })
    .await??;

    let lost = blocking(move || records.remove_without_inline_secrets()).await??;
    for id in lost {
        if let Some(conn) = manager.forget(&id).await
            && let Err(e) = conn.transport.close().await
        {
            tracing::warn!(target: "claudette::mobile", error = %e, "close transport on reset");
        }
    }
    crate::relay_commands::close_relayed(manager).await;
    relay.reset(relay_db).await?;

    match after {
        Health::Ready => Ok(()),
        // The store crate keeps an open store for the life of the process,
        // so one whose key went while the app ran gets a new key only at
        // the next start.
        Health::Lost => Err(STILL_LOST.into()),
        Health::Unavailable(message) => Err(message),
    }
}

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
            Ok(false) => Err(IdentityError::Keychain(
                "the change could not be saved to the phone's storage; free some space and try again"
                    .into(),
            )),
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

/// Clear the secrets that can no longer be read. The user asked for it.
#[tauri::command]
pub async fn secret_storage_reset(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
) -> Result<(), String> {
    let (records, relay_db) = app_paths(&app)?;
    reset(platform(), records, &relay, &relay_db, &manager).await
}

#[cfg(test)]
#[path = "secret_storage/tests.rs"]
mod tests;
