//! A running server's pairing state: `server.toml` as connections and the
//! machine's owner see it.
//!
//! One [`Pairing`] per running server. Every change, and every read but
//! the session check below, goes through [`Pairing::edit`], a transaction
//! that:
//!
//! - holds the in-process lock (so two clients racing to pair with the same
//!   token are serialized and exactly one wins) and the cross-process
//!   config lock (so the `claudette-server` subcommands, editing the same
//!   file, never lose a write or have theirs overwritten). The file lock is
//!   taken on a blocking thread, never on a tokio worker. Nobody waits for
//!   the two longer than [`CONFIG_LOCK_WAIT`]. That thread holds the
//!   in-process lock too, so a caller that goes away (a connection that ran
//!   out of time or was stopped) leaves no transaction behind that works on
//!   an outdated copy;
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
//! **A paired device's session** is checked against the file itself
//! ([`Pairing::session_on_disk`]), without the lock: the file is only ever
//! replaced whole (by rename), so a read sees the last saved state, a
//! revocation by any process included. The lock and a successful save are
//! needed only to update the device's `last_seen`, which is best effort
//! (#1410). A file that is missing or invalid lets nobody in: the server
//! first saves what it has in memory back, within [`REPAIR_WAIT`], and then
//! reads the file again. If that fails the device is told to try again, not
//! that it is no longer paired.
//!
//! What is in memory is what the file held when it was last taken over. A
//! newer file may have been read since: by a session check, which may have
//! refused a device for it, or by a transaction that then failed. So saving
//! memory back first takes away all access that such a file no longer gave
//! ([`Seen`]). It is not saved back
//! when another process has saved since (told by the lock file's stamp,
//! [`auth::ConfigLock`]): the server may have missed a revocation. Nor is it
//! while the file still changes, since someone is saving it.
//!
//! A task beside the accept loop calls [`Pairing::sync`] every second, so
//! an edit made by a subcommand reaches a running server without any
//! client activity.
//!
//! Nothing here is reachable by a remote caller: role and device
//! management are local-only (see
//! [`claudette::remote_access::methods::LOCAL_ONLY_METHODS`]).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use claudette::remote_access::{CallerContext, Role};
use tokio::sync::{Mutex, OwnedMutexGuard, broadcast, watch};

use crate::auth::{
    self, CONFIG_LOCK_WAIT, PairedDevice, PairingError, ServerConfig, SessionRole, ended_sessions,
    lock_config,
};
use crate::seen::Seen;

/// Revocation notices buffered per connection. A connection that lags
/// re-checks its session against the config instead.
const REVOCATION_CHANNEL_CAPACITY: usize = 64;

/// How often a running server looks for edits made by another process.
pub(crate) const SYNC_INTERVAL: Duration = Duration::from_secs(1);

/// Longest a returning device waits for its `last_seen` to be saved. Short:
/// it is already authenticated, and the time is only shown in a list.
const LAST_SEEN_WAIT: Duration = Duration::from_millis(250);

/// Longest a returning device waits for a missing or invalid config to be
/// saved back.
const REPAIR_WAIT: Duration = Duration::from_secs(2);

/// How often, and how far apart, the lockless read is tried when the file
/// can't be opened. On Windows that can happen while it is being replaced.
const OPEN_ATTEMPTS: u32 = 5;
const OPEN_RETRY: Duration = Duration::from_millis(20);

/// A missing or invalid config must stay as it is this long before it is
/// saved over: an editor that writes in place leaves it empty or cut short
/// for a moment. Checked at most [`SETTLE_ATTEMPTS`] times.
const SETTLE: Duration = Duration::from_millis(100);
const SETTLE_ATTEMPTS: u32 = 10;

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
            // Says what could not be locked already.
            StoreError::Lock(e) => f.write_str(e),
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

#[derive(Clone)]
struct Loaded {
    config: ServerConfig,
    /// The file's text as last read or written, to notice another
    /// process's edit.
    on_disk: Option<String>,
    /// The lock file's stamp when a valid file was last read or written
    /// under the lock.
    stamp: String,
}

pub struct Pairing {
    loaded: Arc<Mutex<Loaded>>,
    /// What was read in the file and `loaded` may not have yet.
    seen: Arc<Seen>,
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
    /// `config` is what was just saved at `path`, with `stamp`. What's on disk is taken
    /// to be its serialized form, so an edit another process made since
    /// (during startup) differs from it and is picked up, not overwritten.
    pub(crate) fn new(
        config: ServerConfig,
        stamp: String,
        path: PathBuf,
        host: String,
        port: u16,
    ) -> Self {
        let on_disk = toml::to_string_pretty(&config).ok();
        let current = watch::channel(auth::connection_string(
            &host,
            port,
            &config.auth.pairing_token,
        ))
        .0;
        Self {
            loaded: Arc::new(Mutex::new(Loaded {
                config,
                on_disk,
                stamp,
            })),
            seen: Arc::default(),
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
        self.edit_within(CONFIG_LOCK_WAIT, edit).await
    }

    /// [`Self::edit`], waiting at most `wait` for the in-process and the
    /// cross-process lock together.
    async fn edit_within<R: Send + 'static>(
        &self,
        wait: Duration,
        edit: impl FnOnce(&mut ServerConfig) -> R + Send + 'static,
    ) -> Result<R, StoreError> {
        let deadline = Instant::now() + wait;
        let lock = Arc::clone(&self.loaded).lock_owned();
        let loaded: OwnedMutexGuard<Loaded> = tokio::time::timeout_at(deadline.into(), lock)
            .await
            .map_err(|_| {
                StoreError::Lock(format!(
                    "could not lock {}: another change is still waiting for it. Nothing was \
                     changed. Try again in a moment.",
                    self.path.display()
                ))
            })?;
        let path = self.path.clone();
        let seen = Arc::clone(&self.seen);
        // The guard goes along: when this future is dropped, the job still
        // runs, and nobody may take over a newer file before it is done.
        let (mut loaded, new, result) = tokio::task::spawn_blocking(move || {
            transact(&path, deadline, loaded.clone(), &seen, edit)
                .map(|(new, result)| (loaded, new, result))
        })
        .await
        .map_err(|e| StoreError::Io(e.to_string()))??;
        self.commit(&mut loaded, new);
        Ok(result)
    }

    /// Make `new` what the server goes by: end the connections of sessions
    /// it no longer holds, and wake watchers when something changed.
    fn commit(&self, loaded: &mut Loaded, new: Loaded) {
        let before = std::mem::replace(loaded, new);
        self.seen.settle();
        let changed = before.on_disk != loaded.on_disk
            || toml::to_string_pretty(&before.config).ok() != loaded.on_disk;
        for token in ended_sessions(&before.config, &loaded.config) {
            let _ = self.revocations.send(token);
        }
        if changed {
            // A device that is no longer paired: what it started stops.
            claudette::remote_work::changed();
            self.current.send_replace(auth::connection_string(
                &self.host,
                self.port,
                &loaded.config.auth.pairing_token,
            ));
        }
    }

    /// Wait for a transaction whose caller is gone.
    pub(crate) async fn finish(&self) {
        drop(self.loaded.lock().await);
    }

    /// Pick up another process's edit (and end the connections it revoked).
    pub async fn sync(&self) {
        let Err(e) = self.edit(|_| ()).await else {
            return;
        };
        tracing::warn!(target: "claudette::ws", error = %e, "pairing config sync failed");
        self.read_unlocked().await;
    }

    /// Pick up a valid file without the lock or a save, when either can't be
    /// had. A device removed by hand must not stay connected, or come back
    /// with a later repair, because some process sits on the lock or the disk
    /// is full.
    async fn read_unlocked(&self) {
        let mut loaded = self.loaded.lock().await;
        let path = self.path.clone();
        self.seen.begin();
        let read = tokio::task::spawn_blocking(move || {
            let text = read_retrying(&path)?;
            ServerConfig::parse(&text, &path).map(|config| (config, text))
        });
        let Ok(Ok((config, text))) = read.await else {
            return;
        };
        if loaded.on_disk.as_ref() != Some(&text) {
            let new = Loaded {
                config,
                on_disk: Some(text),
                stamp: loaded.stamp.clone(),
            };
            self.commit(&mut loaded, new);
        } else {
            self.seen.settle();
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

    /// The caller and server name for `session_token` as `server.toml` has
    /// it now, read without the lock (see the module docs). `None` when it
    /// holds no such session. Never answered from memory: a missing or
    /// invalid file is saved back first, and it is an error when it still
    /// can't be read then.
    async fn session_on_disk(
        &self,
        session_token: &str,
    ) -> Result<Option<(CallerContext, String)>, StoreError> {
        let error = match self.read_session(session_token).await {
            Ok(session) => return Ok(session),
            Err(error) => error,
        };
        tracing::warn!(target: "claudette::ws", %error, "can't read the pairing config; saving it back");
        self.edit_within(REPAIR_WAIT, |_| ()).await?;
        self.read_session(session_token).await
    }

    async fn read_session(
        &self,
        session_token: &str,
    ) -> Result<Option<(CallerContext, String)>, StoreError> {
        let path = self.path.clone();
        let token = session_token.to_string();
        let seen = Arc::clone(&self.seen);
        tokio::task::spawn_blocking(move || {
            let config = ServerConfig::parse(&read_retrying(&path)?, &path)?;
            seen.note(&config);
            Ok(config
                .session_caller(&token)
                .map(|caller| (caller, config.server.name)))
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
        .map_err(StoreError::Io)
    }

    /// Authenticate a returning device, then update its `last_seen` if that
    /// can be done quickly. Only the first decides: a config that can't be
    /// locked or saved keeps no paired device out (#1410). An error says
    /// nothing about whether the device is paired.
    ///
    /// The update is awaited, not left running: a stopped server must have
    /// no connection that can still save ([`crate::ServerHandle::stop_and_wait`]).
    pub(crate) async fn authenticate_session(
        &self,
        session_token: &str,
    ) -> Result<Option<(CallerContext, String)>, StoreError> {
        let Some(session) = self.session_on_disk(session_token).await? else {
            return Ok(None);
        };
        let token = session_token.to_string();
        if let Err(e) = self
            .edit_within(LAST_SEEN_WAIT, move |c| c.validate_session(&token))
            .await
        {
            tracing::warn!(target: "claudette::ws", error = %e, "could not save when a device was last seen");
        }
        Ok(Some(session))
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
        match self.session_on_disk(session_token).await {
            Ok(session) => session.is_some_and(|(caller, _)| caller.role == role),
            Err(e) => {
                tracing::warn!(target: "claudette::ws", error = %e, "ending a connection whose session can't be checked");
                false
            }
        }
    }

    /// A device un-pairing itself. Only ever the caller's own session.
    pub(crate) async fn revoke_own_session(&self, session_token: &str) -> Result<bool, StoreError> {
        let token = session_token.to_string();
        self.edit(move |c| c.revoke_session(&token)).await
    }
}

/// Read `path`, trying again for a moment when it can't be opened: a read
/// without the lock can meet the file being replaced. Blocks the thread.
fn read_retrying(path: &Path) -> Result<String, String> {
    let mut attempt = 1;
    loop {
        match std::fs::read_to_string(path) {
            Ok(text) => return Ok(text),
            // The contents are wrong; opening it again changes nothing.
            Err(e) if attempt == OPEN_ATTEMPTS || e.kind() == std::io::ErrorKind::InvalidData => {
                return Err(format!("could not read {}: {e}", path.display()));
            }
            Err(_) => {}
        }
        attempt += 1;
        std::thread::sleep(OPEN_RETRY);
    }
}

/// The config at `path` and its text. `None` when it is missing or invalid
/// and stays so for [`SETTLE`]. Text equal to `known` is not parsed again.
/// Blocks the thread; call it with the lock held.
fn read_settled(path: &Path, known: &Loaded) -> Result<Option<Loaded>, StoreError> {
    let read = || match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(StoreError::Io(format!(
            "could not read {}: {e}",
            path.display()
        ))),
    };
    let mut now = read()?;
    for _ in 0..SETTLE_ATTEMPTS {
        let problem = match now.as_deref().map(std::str::from_utf8) {
            Some(Ok(text)) if known.on_disk.as_deref() == Some(text) => {
                return Ok(Some(known.clone()));
            }
            Some(Ok(text)) => match ServerConfig::parse(text, path) {
                Ok(config) => {
                    return Ok(Some(Loaded {
                        config,
                        on_disk: Some(text.to_string()),
                        stamp: String::new(),
                    }));
                }
                Err(e) => e,
            },
            Some(Err(_)) => format!("{} is not text", path.display()),
            None => format!("{} is missing", path.display()),
        };
        std::thread::sleep(SETTLE);
        let later = read()?;
        if later == now {
            tracing::warn!(target: "claudette::ws", error = %problem, "the pairing config can't be used");
            return Ok(None);
        }
        now = later;
    }
    Err(StoreError::Io(format!(
        "{} keeps changing; try again in a moment",
        path.display()
    )))
}

/// The blocking half of [`Pairing::edit`]: lock, reload if another process
/// changed the file, apply `edit` to a copy, save. Returns what is now in
/// the file; on any error nothing has been written to it.
fn transact<R>(
    path: &Path,
    deadline: Instant,
    known: Loaded,
    seen: &Seen,
    edit: impl FnOnce(&mut ServerConfig) -> R,
) -> Result<(Loaded, R), StoreError> {
    let io = |e: std::io::Error| StoreError::Io(e.to_string());
    let mut lock = lock_config(path, deadline).map_err(StoreError::Lock)?;
    let stamp = lock.stamp().map_err(io)?;
    seen.begin();
    let mut new = match read_settled(path, &known)? {
        Some(read) => {
            // Memory doesn't get it if the save below fails.
            seen.note_locked(&read.config);
            read
        }
        // Nobody has saved since this server last read or wrote the file, so
        // what is in memory is no older than the last save: the save below
        // puts it back, less what someone took away by hand. An empty stamp
        // is a lock file that was deleted too.
        None if stamp.is_empty() || stamp == known.stamp => {
            let mut config = known.config;
            seen.limit(&mut config);
            Loaded {
                config,
                on_disk: None,
                stamp: known.stamp,
            }
        }
        None => {
            return Err(StoreError::Io(format!(
                "{} was changed by another process and then lost or broken before this server \
                 read the change. It is not restored, since that could undo the change. Put a \
                 valid file back, or delete it and restart the server (every device then has to \
                 pair again).",
                path.display()
            )));
        }
    };
    new.stamp = stamp;
    let result = edit(&mut new.config);
    let text = toml::to_string_pretty(&new.config).map_err(|e| StoreError::Io(e.to_string()))?;
    if new.on_disk.as_ref() != Some(&text) {
        new.stamp = lock.save(path, &text).map_err(io)?;
        new.on_disk = Some(text);
    }
    Ok((new, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A caller that gives up while its transaction waits for the file lock
    /// (the authentication deadline, a stopped server) leaves that running.
    /// It must not save its old copy over what the server learned since.
    #[tokio::test]
    async fn an_abandoned_transaction_brings_no_removed_device_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.toml");
        let (config, stamp) = ServerConfig::edit_file_stamped(&path, |c| c.clone()).unwrap();
        let pairing = Pairing::new(config, stamp, path.clone(), "host".into(), 1);
        let token = pairing.connection_string();
        let token = token.rsplit('/').next().unwrap();
        let (removed, ..) = pairing.pair(token, "phone").await.unwrap();

        let deadline = Instant::now() + CONFIG_LOCK_WAIT;
        let lock = lock_config(&path, deadline).unwrap();
        let abandoned = tokio::time::timeout(Duration::from_millis(100), pairing.devices());
        assert!(abandoned.await.is_err());

        let mut edited = ServerConfig::parse(&read_retrying(&path).unwrap(), &path).unwrap();
        assert!(edited.revoke_session(&removed));
        std::fs::write(&path, toml::to_string_pretty(&edited).unwrap()).unwrap();
        assert!(pairing.read_session(&removed).await.unwrap().is_none());
        tokio::join!(pairing.read_unlocked(), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            std::fs::write(&path, "not toml [").unwrap();
            drop(lock);
        });
        pairing.finish().await;
        // Long enough for a transaction that nobody waits for.
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(pairing.session_on_disk(&removed).await.unwrap().is_none());
        assert!(pairing.devices().await.unwrap().is_empty());
    }
}
