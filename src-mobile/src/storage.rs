//! Persistent storage for paired servers.
//!
//! `<app-data-dir>/connections.json` holds one record per paired server:
//! its id, name, host, port and pairing time. Where the secrets (the
//! session token and the pinned TLS certificate fingerprint) live depends
//! on the build (#1181):
//!
//! - **iOS and Android:** the platform's keystore, one item per server
//!   (account `paired-connection:<id>`, service
//!   [`claudette::device_identity::KEYCHAIN_SERVICE`]), through the same
//!   store the relay keeps its device key in
//!   ([`crate::relay::platform_store`]): the Keychain's Protected Data
//!   store on iOS, the Android Keystore store on Android. The file keeps
//!   no secret.
//! - **Everywhere else** (the desktop fallback build): inline in the file,
//!   as before. The desktop fallback must not touch the macOS keychain at
//!   launch (`AGENTS.md`, macOS privacy-prompt contract).
//!
//! **Migration.** A file written before #1181 (or by an Android build
//! from before it had a store) has the secrets inline. On iOS and Android,
//! every load that finds inline secrets copies them to the keystore,
//! reads each item back, and only then rewrites the file without them
//! (write to `connections.json.tmp`, sync, rename). If the app dies at any
//! point, the file still holds the secrets until the rename, the Keychain
//! writes are idempotent, and the next load simply runs the migration
//! again; a leftover `.tmp` (which an interrupted pre-#1181 save could
//! also leave, with secrets in it) is deleted on every load. A Keychain
//! error leaves the file as it is and the inline secrets in use.
//!
//! Every operation runs under one lock, so concurrent commands never lose
//! each other's writes. Keychain calls can block: async callers run these
//! functions on `spawn_blocking`.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use claudette::device_identity::SecretStore;
use serde::{Deserialize, Serialize};
use tauri::Manager;

/// Persisted record of a paired server, as it is in `connections.json`.
#[derive(Clone, Serialize, Deserialize)]
pub struct SavedConnection {
    /// App-generated UUID, used to key the connection in `ConnectionManager`.
    pub id: String,
    /// Server-supplied display name (e.g. the desktop machine hostname).
    pub name: String,
    pub host: String,
    pub port: u16,
    /// Long-lived session token issued in exchange for the one-time pairing
    /// token. Inline only where secrets are kept in the file (see the module
    /// docs) and in files written before #1181.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_token: Option<String>,
    /// SHA-256 fingerprint of the server's TLS cert observed on first
    /// pair, pinned so a later connection with a different cert is
    /// rejected. Inline under the same rule as `session_token`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// ISO-ish timestamp captured at pair time, used to sort the saved
    /// connections list newest-first.
    pub created_at: String,
}

impl std::fmt::Debug for SavedConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedConnection")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("has_inline_secrets", &self.inline_secrets().is_some())
            .finish_non_exhaustive()
    }
}

impl SavedConnection {
    fn inline_secrets(&self) -> Option<Secrets> {
        Some(Secrets {
            session_token: self.session_token.clone()?,
            fingerprint: self.fingerprint.clone()?,
        })
    }

    fn strip_secrets(&mut self) {
        self.session_token = None;
        self.fingerprint = None;
    }

    pub fn info(&self) -> ConnectionInfo {
        ConnectionInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            host: self.host.clone(),
            port: self.port,
            created_at: self.created_at.clone(),
        }
    }
}

/// What the webview is told about a paired server: never a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectionInfo {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub created_at: String,
}

/// The secrets of one paired server.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secrets {
    pub session_token: String,
    pub fingerprint: String,
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secrets { .. }")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConnectionStore {
    #[serde(default)]
    pub connections: Vec<SavedConnection>,
}

/// Where this build keeps the secrets.
#[derive(Clone)]
pub enum SecretBackend {
    /// Inline in `connections.json`.
    File,
    /// One keychain item per server.
    Keychain(Arc<dyn SecretStore>),
}

/// The keychain account of a paired server's secrets.
pub fn secret_account(id: &str) -> String {
    format!("paired-connection:{id}")
}

/// This build's backend: the iOS Keychain on iOS, the Android Keystore on
/// Android, the file everywhere else. Opens no keychain on a desktop.
pub fn platform_backend() -> Result<SecretBackend, String> {
    #[cfg(target_os = "ios")]
    {
        crate::relay::platform_store()
            .map(SecretBackend::Keychain)
            .map_err(|e| format!("The iOS Keychain is not available: {e}"))
    }
    #[cfg(target_os = "android")]
    {
        crate::relay::platform_store()
            .map(SecretBackend::Keychain)
            .map_err(|e| format!("The Android Keystore is not available: {e}"))
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        Ok(SecretBackend::File)
    }
}

/// Serializes every storage operation in the process.
static LOCK: Mutex<()> = Mutex::new(());

/// The paired-server store at one path.
#[derive(Clone)]
pub struct Storage {
    path: PathBuf,
    backend: SecretBackend,
}

impl Storage {
    pub fn new(path: PathBuf, backend: SecretBackend) -> Self {
        Self { path, backend }
    }

    /// The app's store.
    pub fn for_app(app: &tauri::AppHandle) -> Result<Self, String> {
        Ok(Self::new(Self::app_path(app)?, platform_backend()?))
    }

    /// The app's records alone, for when the secret store does not open
    /// ([`crate::secret_storage`]): it never touches that store.
    pub fn records_only(app: &tauri::AppHandle) -> Result<Self, String> {
        Ok(Self::new(Self::app_path(app)?, SecretBackend::File))
    }

    /// A file next to the records.
    pub fn sibling(&self, name: &str) -> PathBuf {
        self.path.with_file_name(name)
    }

    fn app_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
        let dir = app
            .path()
            .app_local_data_dir()
            .map_err(|e| format!("app_local_data_dir: {e}"))?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("create app data dir: {e}"))?;
        Ok(dir.join("connections.json"))
    }

    fn tmp_path(&self) -> PathBuf {
        self.path.with_extension("json.tmp")
    }

    /// Every record, migrating inline secrets to the keychain first where
    /// the backend is one.
    pub fn load(&self) -> Result<ConnectionStore, String> {
        let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        self.load_locked()
    }

    fn load_locked(&self) -> Result<ConnectionStore, String> {
        // Never read: either a save that died before its rename, or one
        // whose rename never happened. It can hold secrets.
        let tmp = self.tmp_path();
        if tmp.exists()
            && let Err(e) = std::fs::remove_file(&tmp)
        {
            tracing::warn!(target: "claudette::mobile", error = %e, "could not remove a stale connections.json.tmp");
        }
        if !self.path.exists() {
            return Ok(ConnectionStore::default());
        }
        let bytes = std::fs::read(&self.path).map_err(|e| format!("read connections.json: {e}"))?;
        // Position only: serde's message can quote a value from the file.
        let store: ConnectionStore = serde_json::from_slice(&bytes).map_err(|e| {
            format!(
                "parse connections.json: invalid at line {} column {}",
                e.line(),
                e.column()
            )
        })?;
        if let SecretBackend::Keychain(keychain) = &self.backend
            && store
                .connections
                .iter()
                .any(|c| c.inline_secrets().is_some())
        {
            match self.migrate(keychain.as_ref(), &store) {
                Ok(migrated) => return Ok(migrated),
                Err(e) => {
                    // The inline secrets stay in use; the next load retries.
                    tracing::warn!(target: "claudette::mobile", error = %e, "could not move saved connection secrets to the keychain; will retry");
                }
            }
        }
        Ok(store)
    }

    /// Copy every inline secret to the keychain, check each reads back, then
    /// rewrite the file without them.
    fn migrate(
        &self,
        keychain: &dyn SecretStore,
        store: &ConnectionStore,
    ) -> Result<ConnectionStore, String> {
        for conn in &store.connections {
            if let Some(secrets) = conn.inline_secrets() {
                put_secrets(keychain, &conn.id, &secrets)?;
            }
        }
        let mut stripped = store.clone();
        for conn in &mut stripped.connections {
            conn.strip_secrets();
        }
        self.write_locked(&stripped)?;
        tracing::info!(target: "claudette::mobile", count = stripped.connections.len(), "moved saved connection secrets to the keychain");
        Ok(stripped)
    }

    fn write_locked(&self, store: &ConnectionStore) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(store).map_err(|e| format!("encode: {e}"))?;
        let tmp = self.tmp_path();
        let mut file = std::fs::File::create(&tmp).map_err(|e| format!("write tmp: {e}"))?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("write tmp: {e}"))?;
        drop(file);
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("rename: {e}"))
    }

    /// Webview-safe records, newest first.
    pub fn list(&self) -> Result<Vec<ConnectionInfo>, String> {
        let mut store = self.load()?;
        store
            .connections
            .sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(store
            .connections
            .iter()
            .map(SavedConnection::info)
            .collect())
    }

    /// The record of `id`, or `None`.
    pub fn get(&self, id: &str) -> Result<Option<SavedConnection>, String> {
        Ok(self.load()?.connections.into_iter().find(|c| c.id == id))
    }

    /// The secrets of `id`: inline if the record still has them (file
    /// backend, or a migration that has not succeeded yet), else the
    /// keychain item. `Ok(None)` when there are none; a keychain error is an
    /// error, never "none".
    pub fn secrets(&self, id: &str) -> Result<Option<Secrets>, String> {
        let Some(conn) = self.get(id)? else {
            return Ok(None);
        };
        if let Some(inline) = conn.inline_secrets() {
            return Ok(Some(inline));
        }
        match &self.backend {
            SecretBackend::File => Ok(None),
            SecretBackend::Keychain(k) => get_secrets(k.as_ref(), id),
        }
    }

    /// Add or replace a paired server. On the keychain backend the secret
    /// is written before the record, so a record never exists without it
    /// (an interrupted add leaves at most an unreferenced keychain item).
    pub fn upsert(&self, mut conn: SavedConnection, secrets: &Secrets) -> Result<(), String> {
        let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        match &self.backend {
            SecretBackend::File => {
                conn.session_token = Some(secrets.session_token.clone());
                conn.fingerprint = Some(secrets.fingerprint.clone());
            }
            SecretBackend::Keychain(k) => {
                put_secrets(k.as_ref(), &conn.id, secrets)?;
                conn.strip_secrets();
            }
        }
        let mut store = self.load_locked()?;
        if let Some(existing) = store.connections.iter_mut().find(|c| c.id == conn.id) {
            *existing = conn;
        } else {
            store.connections.push(conn);
        }
        self.write_locked(&store)
    }

    /// Forget a paired server: the record first, then its keychain item (a
    /// failure there leaves an unreferenced item, never a record without
    /// its secret).
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut store = self.load_locked()?;
        store.connections.retain(|c| c.id != id);
        self.write_locked(&store)?;
        if let SecretBackend::Keychain(k) = &self.backend {
            k.delete(&secret_account(id))
                .map_err(|e| format!("delete the keychain item: {e}"))?;
        }
        Ok(())
    }
}

impl Storage {
    /// The records whose secrets are not in the file, so are in the secret
    /// store.
    pub fn without_inline_secrets(&self) -> Result<Vec<SavedConnection>, String> {
        let mut store = self.load()?;
        store.connections.retain(|c| c.inline_secrets().is_none());
        Ok(store.connections)
    }

    /// Remove those records and return their ids. One that still has its
    /// secrets in the file (its move to the secret store never succeeded)
    /// works without the store, so it stays.
    pub fn remove_without_inline_secrets(&self) -> Result<Vec<String>, String> {
        let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut store = self.load_locked()?;
        let (keep, lost): (Vec<_>, Vec<_>) = store
            .connections
            .into_iter()
            .partition(|c| c.inline_secrets().is_some());
        store.connections = keep;
        if !lost.is_empty() {
            self.write_locked(&store)?;
        }
        Ok(lost.into_iter().map(|c| c.id).collect())
    }
}

fn put_secrets(keychain: &dyn SecretStore, id: &str, secrets: &Secrets) -> Result<(), String> {
    let account = secret_account(id);
    let bytes = serde_json::to_vec(secrets).map_err(|e| format!("encode: {e}"))?;
    keychain
        .set(&account, &bytes)
        .map_err(|e| format!("write the keychain item: {e}"))?;
    // Never drop the file's copy on the strength of a write that did not
    // stick.
    match get_secrets(keychain, id)? {
        Some(read) if read == *secrets => Ok(()),
        _ => Err("the keychain item did not read back as written".into()),
    }
}

fn get_secrets(keychain: &dyn SecretStore, id: &str) -> Result<Option<Secrets>, String> {
    let Some(bytes) = keychain
        .get(&secret_account(id))
        .map_err(|e| format!("read the keychain item: {e}"))?
    else {
        return Ok(None);
    };
    if bytes.is_empty() {
        return Ok(None);
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| "the keychain item is unreadable".to_string())
}

#[cfg(test)]
#[path = "storage/tests.rs"]
mod tests;
