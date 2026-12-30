//! A running server's pairing state: `server.toml` as connections and the
//! machine's owner see it.
//!
//! One [`Pairing`] per running server. Every read and change goes through
//! [`Pairing::edit`], a transaction that:
//!
//! - holds the in-process lock (so two clients racing to pair with the same
//!   token are serialized and exactly one wins) and the cross-process
//!   config lock (so the `claudette-server` subcommands, editing the same
//!   file, never lose a write or have theirs overwritten). The file lock is
//!   taken on a blocking thread, never on a tokio worker;
//! - first picks up the file if another process changed it;
//! - applies the change to a copy, saves it (only when something changed),
//!   and commits the copy only once the save succeeded. **It fails closed:**
//!   when the lock can't be taken or the save fails, the call fails and
//!   nothing changes in memory, so a pairing that couldn't be saved issues
//!   no session and doesn't use the token up;
//! - ends the connections of every session the change revoked or gave a
//!   new role (D31: a role is read when a device authenticates, so a
//!   changed role takes effect when it reconnects);
//! - tells watchers ([`Pairing::subscribe`]) the current connection
//!   string, so the Share modal and the headless server's console follow
//!   a pairing that used up the token, and announces each new device
//!   ([`Pairing::subscribe_paired`]).
//!
//! A task beside the accept loop calls [`Pairing::sync`] every second, so
//! an edit made by a subcommand reaches a running server without any
//! client activity.
//!
//! Nothing here is reachable by a remote caller: role and device
//! management are local-only (see
//! [`claudette::remote_access::methods::LOCAL_ONLY_METHODS`]).

use std::path::PathBuf;

use claudette::remote_access::{CallerContext, Role};
use tokio::sync::{Mutex, broadcast, watch};

use crate::auth::{
    self, PairedDevice, PairingError, ServerConfig, SessionRole, ended_sessions, lock_config,
    write_atomically,
};

/// Revocation notices buffered per connection. A connection that lags
/// re-checks its session against the config instead.
const REVOCATION_CHANNEL_CAPACITY: usize = 64;

/// How often a running server looks for edits made by another process.
pub(crate) const SYNC_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// Why a pairing transaction failed. Nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// The cross-process config lock couldn't be taken.
    Lock(String),
    /// The config couldn't be read or saved.
    Io(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Lock(e) => write!(f, "could not lock the pairing config: {e}"),
            StoreError::Io(e) => write!(f, "could not save the pairing config: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

/// A management call's failure: the store, or the request itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManageError {
    Store(StoreError),
    Pairing(PairingError),
}

impl std::fmt::Display for ManageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ManageError::Store(e) => e.fmt(f),
            ManageError::Pairing(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ManageError {}

impl From<StoreError> for ManageError {
    fn from(e: StoreError) -> Self {
        ManageError::Store(e)
    }
}

/// New devices buffered for [`Pairing::subscribe_paired`].
const PAIRED_CHANNEL_CAPACITY: usize = 16;

struct Loaded {
    config: ServerConfig,
    /// The file's text as last read or written, to notice another
    /// process's edit.
    on_disk: Option<String>,
}

pub struct Pairing {
    loaded: Mutex<Loaded>,
    path: PathBuf,
    /// Host and bound port for the connection string.
    host: String,
    port: u16,
    /// Session tokens whose connections must end (revoked or role changed).
    revocations: broadcast::Sender<String>,
    /// The current connection string. Replaced (and watchers woken) on
    /// every change, including ones that keep the string, such as a device
    /// list change.
    current: watch::Sender<String>,
    /// Each newly paired device (never its token).
    paired: broadcast::Sender<PairedDevice>,
}

impl Pairing {
    /// `config` is what was just saved at `path`. What's on disk is taken
    /// to be its serialized form, so an edit another process made since
    /// (during startup) differs from it and is picked up, not overwritten.
    pub(crate) fn new(config: ServerConfig, path: PathBuf, host: String, port: u16) -> Self {
        let on_disk = toml::to_string_pretty(&config).ok();
        let current = watch::channel(auth::connection_string(
            &host,
            port,
            &config.auth.pairing_token,
        ))
        .0;
        Self {
            loaded: Mutex::new(Loaded { config, on_disk }),
            path,
            host,
            port,
            revocations: broadcast::channel(REVOCATION_CHANNEL_CAPACITY).0,
            current,
            paired: broadcast::channel(PAIRED_CHANNEL_CAPACITY).0,
        }
    }

    /// The connection string that pairs the next device.
    pub fn connection_string(&self) -> String {
        self.current.borrow().clone()
    }

    /// Woken on every pairing change; holds the current connection string.
    pub fn subscribe(&self) -> watch::Receiver<String> {
        self.current.subscribe()
    }

    /// Each device that pairs from now on (name, role, id; never a token).
    pub fn subscribe_paired(&self) -> broadcast::Receiver<PairedDevice> {
        self.paired.subscribe()
    }

    pub(crate) fn subscribe_revocations(&self) -> broadcast::Receiver<String> {
        self.revocations.subscribe()
    }

    /// Read or change the config as one transaction. See the module docs.
    pub(crate) async fn edit<R: Send + 'static>(
        &self,
        edit: impl FnOnce(&mut ServerConfig) -> R + Send + 'static,
    ) -> Result<R, StoreError> {
        let mut loaded = self.loaded.lock().await;
        let path = self.path.clone();
        let base = loaded.config.clone();
        let on_disk = loaded.on_disk.clone();
        let (config, on_disk, result) =
            tokio::task::spawn_blocking(move || transact(&path, base, on_disk, edit))
                .await
                .map_err(|e| StoreError::Io(e.to_string()))??;

        let before = std::mem::replace(&mut loaded.config, config);
        let changed = loaded.on_disk.as_ref() != Some(&on_disk)
            || toml::to_string_pretty(&before).ok().as_ref() != Some(&on_disk);
        loaded.on_disk = Some(on_disk);
        for token in ended_sessions(&before, &loaded.config) {
            let _ = self.revocations.send(token);
        }
        if changed {
            self.current.send_replace(auth::connection_string(
                &self.host,
                self.port,
                &loaded.config.auth.pairing_token,
            ));
        }
        Ok(result)
    }

    /// Pick up another process's edit (and end the connections it revoked).
    pub async fn sync(&self) {
        if let Err(e) = self.edit(|_| ()).await {
            tracing::warn!(target: "claudette::ws", error = %e, "pairing config sync failed");
        }
    }

    /// Every paired device, without tokens.
    pub async fn devices(&self) -> Result<Vec<PairedDevice>, StoreError> {
        self.edit(|c| c.paired_devices()).await
    }

    /// The role the next device to pair gets, as stored.
    pub async fn pairing_role(&self) -> Result<SessionRole, StoreError> {
        self.edit(|c| c.auth.pairing_role.clone()).await
    }

    /// Set the role the next pairing gets (rotating the token if it changed).
    pub async fn set_pairing_role(&self, role: Role) -> Result<(), StoreError> {
        self.edit(move |c| c.set_pairing_role(role)).await
    }

    /// Change a device's role; its open connections end, and the new role
    /// applies when it reconnects.
    pub async fn set_device_role(&self, id: &str, role: Role) -> Result<PairedDevice, ManageError> {
        let id = id.to_string();
        self.edit(move |c| c.set_device_role(&id, role))
            .await?
            .map_err(ManageError::Pairing)
    }

    /// Revoke a device; its open connections end.
    pub async fn revoke_device(&self, id: &str) -> Result<PairedDevice, ManageError> {
        let id = id.to_string();
        self.edit(move |c| c.revoke_device(&id))
            .await?
            .map_err(ManageError::Pairing)
    }

    /// Issue a new connection string; paired devices are kept.
    pub async fn rotate_pairing_token(&self) -> Result<(), StoreError> {
        self.edit(ServerConfig::rotate_pairing_token).await
    }

    /// Authenticate a returning device. Updates its `last_seen`. Fails
    /// closed: `None` when the config can't be locked or saved.
    pub(crate) async fn authenticate_session(
        &self,
        session_token: &str,
    ) -> Option<(CallerContext, String)> {
        let token = session_token.to_string();
        self.edit(move |c| {
            if !c.validate_session(&token) {
                return None;
            }
            let caller = c.session_caller(&token)?;
            Some((caller, c.server.name.clone()))
        })
        .await
        .inspect_err(
            |e| tracing::warn!(target: "claudette::ws", error = %e, "refusing authentication"),
        )
        .ok()
        .flatten()
    }

    /// Pair a new device. Returns its session token, caller and the server
    /// name. The pairing token is used up. Fails closed: when the config
    /// can't be locked or saved, no session exists and the token is unused.
    pub(crate) async fn pair(
        &self,
        pairing_token: &str,
        client_name: &str,
    ) -> Option<(String, CallerContext, String)> {
        let token = pairing_token.to_string();
        let name = client_name.to_string();
        let paired = self
            .edit(move |c| {
                let session_token = c.pair(&token, &name)?;
                let caller = c.session_caller(&session_token)?;
                let device = c
                    .paired_devices()
                    .into_iter()
                    .find(|d| d.id == caller.session_id)?;
                Some((session_token, caller, c.server.name.clone(), device))
            })
            .await
            .inspect_err(
                |e| tracing::warn!(target: "claudette::ws", error = %e, "refusing to pair"),
            )
            .ok()
            .flatten()?;
        let (session_token, caller, server_name, device) = paired;
        let _ = self.paired.send(device);
        Some((session_token, caller, server_name))
    }

    /// Whether `session_token` is still paired with `role`: what a
    /// connection that may have missed a revocation notice checks. Fails
    /// closed: `false` when the config can't be read.
    pub(crate) async fn still_valid(&self, session_token: &str, role: Role) -> bool {
        let token = session_token.to_string();
        self.edit(move |c| {
            c.session_caller(&token)
                .is_some_and(|caller| caller.role == role)
        })
        .await
        .unwrap_or(false)
    }

    /// A device un-pairing itself. Only ever the caller's own session.
    pub(crate) async fn revoke_own_session(&self, session_token: &str) -> Result<bool, StoreError> {
        let token = session_token.to_string();
        self.edit(move |c| c.revoke_session(&token)).await
    }
}

/// The blocking half of [`Pairing::edit`]: lock, reload if another process
/// changed the file, apply `edit` to a copy, save. Returns the new config
/// and the text now on disk; on any error nothing has been written.
fn transact<R>(
    path: &std::path::Path,
    mut config: ServerConfig,
    mut on_disk: Option<String>,
    edit: impl FnOnce(&mut ServerConfig) -> R,
) -> Result<(ServerConfig, String, R), StoreError> {
    let _lock = lock_config(path).map_err(|e| StoreError::Lock(e.to_string()))?;
    match std::fs::read_to_string(path) {
        Ok(text) if on_disk.as_ref() != Some(&text) => {
            match toml::from_str::<ServerConfig>(&text) {
                Ok(fresh) => {
                    config = fresh;
                    on_disk = Some(text);
                }
                Err(e) => {
                    // Keep serving with what's in memory; the save below
                    // replaces the unreadable file.
                    tracing::warn!(
                        target: "claudette::ws",
                        error = %e,
                        "ignoring an unreadable edit to the pairing config"
                    );
                }
            }
        }
        Ok(_) => {}
        // Deleted: what's in memory is saved back.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => on_disk = None,
        Err(e) => return Err(StoreError::Io(e.to_string())),
    }
    let result = edit(&mut config);
    let text = toml::to_string_pretty(&config).map_err(|e| StoreError::Io(e.to_string()))?;
    if on_disk.as_ref() != Some(&text) {
        write_atomically(path, &text).map_err(|e| StoreError::Io(e.to_string()))?;
    }
    Ok((config, text, result))
}
