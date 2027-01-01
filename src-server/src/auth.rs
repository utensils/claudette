use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use claudette::remote_access::{CallerContext, Role};
use claudette::remote_work::session_revoked;
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Generate a cryptographically random token encoded as URL-safe base64.
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32]; // 256 bits
    rand::thread_rng().fill(&mut bytes);
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, bytes)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub server: ServerSection,
    pub auth: AuthSection,
    #[serde(default)]
    pub sessions: Vec<SessionEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerSection {
    pub name: String,
    pub port: u16,
    pub bind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthSection {
    /// Single use: a successful pairing replaces it.
    pub pairing_token: String,
    /// The role the next device to pair gets. Configs written before
    /// this existed have none, and pair as Owner, as they always did.
    #[serde(default)]
    pub pairing_role: SessionRole,
}

/// Whether `presented` is `expected`, in time that doesn't depend on where
/// they differ. Both sides are hashed first, so their lengths don't leak
/// either.
pub fn tokens_match(expected: &str, presented: &str) -> bool {
    let expected = Sha256::digest(expected.as_bytes());
    let presented = Sha256::digest(presented.as_bytes());
    expected.ct_eq(&presented).into()
}

/// `claudette://host:port/pairing-token`, what a device pairs with.
pub fn connection_string(host: &str, port: u16, pairing_token: &str) -> String {
    format!("claudette://{host}:{port}/{pairing_token}")
}

/// A paired device as the machine's owner sees it: everything but the
/// session token, which never leaves the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PairedDevice {
    /// [`SessionEntry::id`]: stable, non-secret.
    pub id: String,
    pub name: String,
    /// The stored spelling, which may be a role this build doesn't know.
    pub role: String,
    pub created_at: String,
    pub last_seen: String,
}

/// Why a pairing-management operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingError {
    /// No paired device has this id (or unique id prefix).
    UnknownDevice(String),
    /// More than one paired device starts with this id prefix.
    AmbiguousDevice(String),
}

impl std::fmt::Display for PairingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PairingError::UnknownDevice(id) => write!(f, "no paired device has the id {id:?}"),
            PairingError::AmbiguousDevice(id) => {
                write!(f, "more than one paired device has an id starting {id:?}")
            }
        }
    }
}

impl std::error::Error for PairingError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEntry {
    pub token: String,
    pub name: String,
    pub created_at: String,
    pub last_seen: String,
    /// What this device may do. Sessions saved before roles existed have
    /// none and load as Owner, so they keep full access.
    #[serde(default)]
    pub role: SessionRole,
}

/// A session's stored role. A role this build doesn't know (written by a
/// newer version) is kept as written, so saving doesn't erase it, and the
/// session is refused rather than the whole config failing to load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SessionRole {
    Known(Role),
    Unrecognized(String),
}

impl Default for SessionRole {
    fn default() -> Self {
        SessionRole::Known(Role::legacy_default())
    }
}

impl SessionRole {
    /// The stored spelling (`"viewer"`, or whatever a newer build wrote).
    pub fn as_str(&self) -> &str {
        match self {
            SessionRole::Known(role) => role.as_str(),
            SessionRole::Unrecognized(role) => role,
        }
    }

    /// The one that allows less. A role this build doesn't know allows
    /// nothing here.
    fn lesser(&self, other: &Self) -> Self {
        match (self, other) {
            (SessionRole::Known(a), SessionRole::Known(b)) => SessionRole::Known(*a.min(b)),
            (SessionRole::Unrecognized(_), _) => self.clone(),
            (_, SessionRole::Unrecognized(_)) => other.clone(),
        }
    }
}

impl SessionEntry {
    /// Stable, non-secret id for this session: a SHA-256 prefix of the
    /// token, so logs and caller contexts never carry the token itself.
    pub fn id(&self) -> String {
        let digest = Sha256::digest(self.token.as_bytes());
        digest[..8].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The caller context for a connection authenticated as this session,
    /// or `None` when its role is one this build doesn't know.
    pub fn caller(&self) -> Option<CallerContext> {
        match &self.role {
            SessionRole::Known(role) => Some(CallerContext::paired_session(
                self.id(),
                self.name.clone(),
                *role,
            )),
            SessionRole::Unrecognized(role) => {
                tracing::warn!(
                    target: "claudette::ws",
                    session = %self.id(),
                    role = %role,
                    "refusing a session with an unrecognized role"
                );
                None
            }
        }
    }
}

impl ServerConfig {
    /// Parse `text`, the contents of `path`. The error names the file and
    /// line only: the parser's own message quotes the line, and with it the
    /// tokens this file holds.
    pub(crate) fn parse(text: &str, path: &Path) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| {
            let line = e
                .span()
                .and_then(|span| text.as_bytes().get(..span.start))
                .map(|before| before.iter().filter(|b| **b == b'\n').count() + 1);
            match line {
                Some(line) => format!(
                    "{} is not a valid server config (line {line})",
                    path.display()
                ),
                None => format!("{} is not a valid server config", path.display()),
            }
        })
    }

    pub fn load_or_create(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        if path.exists() {
            Ok(Self::parse(&std::fs::read_to_string(path)?, path)?)
        } else {
            let hostname = gethostname::gethostname().to_string_lossy().to_string();
            let config = Self {
                server: ServerSection {
                    name: hostname,
                    port: crate::DEFAULT_PORT,
                    bind: "0.0.0.0".to_string(),
                },
                auth: AuthSection {
                    pairing_token: generate_token(),
                    pairing_role: SessionRole::default(),
                },
                sessions: Vec::new(),
            };
            config.save(path)?;
            Ok(config)
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        write_atomically(path, &toml::to_string_pretty(self)?)?;
        Ok(())
    }

    /// Load (or create) the config at `path`, change it, and save it, while
    /// holding the cross-process config lock, so a running server and the
    /// `claudette-server` subcommands never lose each other's writes. A
    /// running server picks the change up within a second.
    pub fn edit_file<R>(
        path: &Path,
        edit: impl FnOnce(&mut ServerConfig) -> R,
    ) -> Result<R, Box<dyn std::error::Error>> {
        Self::edit_file_stamped(path, edit).map(|(result, _)| result)
    }

    /// [`Self::edit_file`], with the stamp of the save ([`ConfigLock`]).
    pub(crate) fn edit_file_stamped<R>(
        path: &Path,
        edit: impl FnOnce(&mut ServerConfig) -> R,
    ) -> Result<(R, String), Box<dyn std::error::Error>> {
        let mut lock = lock_config(path, Instant::now() + CONFIG_LOCK_WAIT)?;
        let mut config = Self::load_or_create(path)?;
        let result = edit(&mut config);
        let stamp = lock.save(path, &toml::to_string_pretty(&config)?)?;
        Ok((result, stamp))
    }

    /// [`Self::edit_file`] for a change to one device, which only an existing
    /// config can hold. Fails when there is none: a running server would take
    /// a new, empty one as every device revoked.
    pub fn edit_existing_file<R>(
        path: &Path,
        edit: impl FnOnce(&mut ServerConfig) -> R,
    ) -> Result<R, Box<dyn std::error::Error>> {
        Self::require_file(path)?;
        let mut lock = lock_config(path, Instant::now() + CONFIG_LOCK_WAIT)?;
        let mut config = Self::parse(&std::fs::read_to_string(path)?, path)?;
        let result = edit(&mut config);
        lock.save(path, &toml::to_string_pretty(&config)?)?;
        Ok(result)
    }

    /// A fresh connection string for the config at `path`, for a device that
    /// gets `role` (`None`: the role set before). Paired devices are kept.
    /// Creates the config before a first start, but not while a server uses
    /// `path`: that server would take a new, empty one as every device
    /// revoked.
    pub fn new_pairing(
        path: &Path,
        role: Option<Role>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut lock = lock_config(path, Instant::now() + CONFIG_LOCK_WAIT)?;
        // Under the lock: a server marks the config before it creates it.
        if !path.exists() && is_in_use(path) {
            return Err(format!(
                "there is no server config at {}, but a server is running with it (claudette-server \
                 or a Claudette app that shares this machine). A new config would unpair every \
                 device, so nothing was changed. The running server usually writes the file back \
                 within a second: try again. If it stays missing, stop the server first.",
                path.display()
            )
            .into());
        }
        let mut config = Self::load_or_create(path)?;
        match role {
            // Rotates the token when the role changes.
            Some(role) if config.auth.pairing_role.as_str() != role.as_str() => {
                config.set_pairing_role(role)
            }
            _ => config.rotate_pairing_token(),
        }
        lock.save(path, &toml::to_string_pretty(&config)?)?;
        Ok(config)
    }

    fn require_file(path: &Path) -> Result<(), String> {
        if path.exists() {
            return Ok(());
        }
        Err(format!(
            "no server config at {} (start claudette-server once to create it)",
            path.display()
        ))
    }

    /// Read the config at `path` under the cross-process lock, without
    /// creating or changing anything. Fails when there is no config yet.
    pub fn read_file(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        Self::require_file(path)?;
        let _lock = lock_config(path, Instant::now() + CONFIG_LOCK_WAIT)?;
        Ok(Self::parse(&std::fs::read_to_string(path)?, path)?)
    }

    /// New pairing token; revokes every session.
    pub fn regenerate_token(&mut self) {
        self.auth.pairing_token = generate_token();
        for session in self.sessions.drain(..) {
            session_revoked(session.id());
        }
    }

    /// New pairing token, so a connection string handed out earlier can no
    /// longer pair. Paired sessions are kept.
    pub fn rotate_pairing_token(&mut self) {
        self.auth.pairing_token = generate_token();
    }

    /// Set the role the next device to pair gets. The pairing token
    /// rotates when the role changes, so a string handed out for one role
    /// can't later pair with another.
    pub fn set_pairing_role(&mut self, role: Role) {
        let role = SessionRole::Known(role);
        if self.auth.pairing_role != role {
            self.auth.pairing_role = role;
            self.rotate_pairing_token();
        }
    }

    /// Validate a pairing token and issue a new session token with the
    /// pairing role. Pairing tokens are single use: success rotates it, so
    /// a connection string or QR code pairs exactly one device. Callers
    /// serialize access (the server holds the config behind one lock), so
    /// of two clients racing with the same token exactly one wins.
    pub fn pair(&mut self, pairing_token: &str, client_name: &str) -> Option<String> {
        if !tokens_match(&self.auth.pairing_token, pairing_token) {
            return None;
        }
        if let SessionRole::Unrecognized(role) = &self.auth.pairing_role {
            // Written by a newer build. The device would be refused on
            // every connection, so don't pair it or use the token up.
            tracing::warn!(
                target: "claudette::ws",
                role = %role,
                "refusing to pair: the pairing role is one this build doesn't know"
            );
            return None;
        }
        self.rotate_pairing_token();
        let session_token = generate_token();
        let now = now_iso();
        self.sessions.push(SessionEntry {
            token: session_token.clone(),
            name: client_name.to_string(),
            created_at: now.clone(),
            last_seen: now,
            role: self.auth.pairing_role.clone(),
        });
        Some(session_token)
    }

    /// The session holding `session_token`. Every entry is compared in
    /// constant time.
    fn session_index(&self, session_token: &str) -> Option<usize> {
        let mut found = None;
        for (i, session) in self.sessions.iter().enumerate() {
            if tokens_match(&session.token, session_token) && found.is_none() {
                found = Some(i);
            }
        }
        found
    }

    /// Whether `other` has the same sessions, roles and pairing token: the
    /// usual case, told without hashing every pair of tokens. Both are this
    /// server's own files, so the comparison need not be constant-time.
    fn gives_same_access(&self, other: &ServerConfig) -> bool {
        self.auth.pairing_token == other.auth.pairing_token
            && self.auth.pairing_role == other.auth.pairing_role
            && self.sessions.len() == other.sessions.len()
            && self
                .sessions
                .iter()
                .zip(&other.sessions)
                .all(|(a, b)| a.token == b.token && a.role == b.role)
    }

    /// Take away all access that `other` does not give too: sessions it
    /// doesn't hold, and the higher of two roles. A pairing token that
    /// `other` replaced pairs nobody; neither does `other`'s, since either
    /// may be the newer one.
    pub(crate) fn limit_to(&mut self, other: &ServerConfig) {
        if self.gives_same_access(other) {
            return;
        }
        self.sessions.retain_mut(|session| {
            let Some(i) = other.session_index(&session.token) else {
                return false;
            };
            session.role = session.role.lesser(&other.sessions[i].role);
            true
        });
        self.auth.pairing_role = self.auth.pairing_role.lesser(&other.auth.pairing_role);
        if !tokens_match(&self.auth.pairing_token, &other.auth.pairing_token) {
            self.rotate_pairing_token();
        }
    }

    /// Forget a session token. Returns whether it existed.
    pub fn revoke_session(&mut self, session_token: &str) -> bool {
        match self.session_index(session_token) {
            Some(i) => {
                session_revoked(self.sessions.remove(i).id());
                true
            }
            None => false,
        }
    }

    /// Whether a session token is currently valid (without touching `last_seen`).
    pub fn has_session(&self, session_token: &str) -> bool {
        self.session_index(session_token).is_some()
    }

    /// The caller context for a session token, without touching `last_seen`.
    pub fn session_caller(&self, session_token: &str) -> Option<CallerContext> {
        self.session_index(session_token)
            .and_then(|i| self.sessions[i].caller())
    }

    /// Validate an existing session token. Returns true and updates last_seen if valid.
    pub fn validate_session(&mut self, session_token: &str) -> bool {
        match self.session_index(session_token) {
            Some(i) => {
                self.sessions[i].last_seen = now_iso();
                true
            }
            None => false,
        }
    }

    /// Every paired device, without tokens.
    pub fn paired_devices(&self) -> Vec<PairedDevice> {
        self.sessions
            .iter()
            .map(|s| PairedDevice {
                id: s.id(),
                name: s.name.clone(),
                role: s.role.as_str().to_string(),
                created_at: s.created_at.clone(),
                last_seen: s.last_seen.clone(),
            })
            .collect()
    }

    /// The session a device id names: its full [`SessionEntry::id`] or a
    /// prefix only one device's id starts with.
    fn device_index(&self, id: &str) -> Result<usize, PairingError> {
        let id = id.trim().to_ascii_lowercase();
        if id.is_empty() {
            return Err(PairingError::UnknownDevice(id));
        }
        if let Some(i) = self.sessions.iter().position(|s| s.id() == id) {
            return Ok(i);
        }
        let mut matches = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| s.id().starts_with(&id));
        match (matches.next(), matches.next()) {
            (Some((i, _)), None) => Ok(i),
            (Some(_), Some(_)) => Err(PairingError::AmbiguousDevice(id)),
            (None, _) => Err(PairingError::UnknownDevice(id)),
        }
    }

    /// Change a paired device's role. Its open connections must end so it
    /// reconnects with the new role (the running server does that).
    pub fn set_device_role(&mut self, id: &str, role: Role) -> Result<PairedDevice, PairingError> {
        let i = self.device_index(id)?;
        self.sessions[i].role = SessionRole::Known(role);
        Ok(self.paired_devices().swap_remove(i))
    }

    /// Revoke a paired device by id. Returns the device that was removed.
    pub fn revoke_device(&mut self, id: &str) -> Result<PairedDevice, PairingError> {
        let i = self.device_index(id)?;
        let device = self.paired_devices().swap_remove(i);
        self.sessions.remove(i);
        session_revoked(device.id.clone());
        Ok(device)
    }
}

/// Session tokens in `before` that `after` no longer accepts with the same
/// role: revoked, or their role changed. Connections authenticated with
/// them must end (a changed role is read again when the device reconnects).
pub fn ended_sessions(before: &ServerConfig, after: &ServerConfig) -> Vec<String> {
    before
        .sessions
        .iter()
        .filter(|old| {
            !after
                .sessions
                .iter()
                .any(|new| new.token == old.token && new.role == old.role)
        })
        .map(|old| old.token.clone())
        .collect()
}

/// Write `content` to `path` through a temporary file and a rename, so a
/// reader never sees half a config.
pub(crate) fn write_atomically(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)
}

/// Longest anyone waits for the config lock. A holder only reads and
/// writes one small file, so past this it is stuck and the caller fails
/// (nothing is changed) rather than waiting for ever.
pub(crate) const CONFIG_LOCK_WAIT: Duration = Duration::from_secs(5);

/// How often a waiter tries the config lock again.
const CONFIG_LOCK_POLL: Duration = Duration::from_millis(20);

/// The held config lock. The lock file also holds a stamp, a random value
/// that every save under the lock replaces. A running server compares it
/// with the one it last saw to tell whether another process has saved since
/// (a revocation, say), even when the config itself can no longer be read.
pub(crate) struct ConfigLock(File);

impl ConfigLock {
    /// The stamp of the last save. Empty when there was none: a new lock
    /// file, or one from a release without stamps.
    pub(crate) fn stamp(&mut self) -> std::io::Result<String> {
        let mut bytes = Vec::new();
        self.0.rewind()?;
        (&mut self.0).take(64).read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn set_stamp(&mut self, stamp: &str) -> std::io::Result<()> {
        self.0.rewind()?;
        self.0.write_all(stamp.as_bytes())?;
        self.0.set_len(stamp.len() as u64)
    }

    /// Replace the config at `path` with `content`; returns the new stamp.
    /// The stamp goes first: a process that dies in between leaves a server
    /// refusing to restore, not restoring something old. A save that fails
    /// changed nothing, so it puts the old stamp back.
    pub(crate) fn save(&mut self, path: &Path, content: &str) -> std::io::Result<String> {
        let before = self.stamp()?;
        let stamp = format!("{:016x}", rand::random::<u64>());
        self.set_stamp(&stamp)
            .and_then(|()| write_atomically(path, content))
            .inspect_err(|_| {
                let _ = self.set_stamp(&before);
            })?;
        Ok(stamp)
    }
}

fn in_use_path(path: &Path) -> PathBuf {
    let mut marker = path.as_os_str().to_owned();
    marker.push(".running");
    PathBuf::from(marker)
}

/// Marks the config at `path` as used by a running server until dropped: a
/// shared lock on a sibling `server.toml.running` file, which the system
/// releases if the process dies. `None`, with a warning, when it can't be
/// set; the server works without it.
pub(crate) fn mark_in_use(path: &Path) -> Option<File> {
    let marked = || -> std::io::Result<File> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(in_use_path(path))?;
        let deadline = Instant::now() + CONFIG_LOCK_WAIT;
        loop {
            match file.try_lock_shared() {
                Ok(()) => return Ok(file),
                // Another process is asking [`is_in_use`], for an instant.
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(CONFIG_LOCK_POLL);
                }
                Err(e) => return Err(e.into()),
            }
        }
    };
    marked()
        .inspect_err(|e| {
            tracing::warn!(target: "claudette::ws", error = %e, "could not mark the pairing config as in use");
        })
        .ok()
}

/// Whether a running server marked the config at `path` ([`mark_in_use`]).
/// One from a release without the mark is not seen.
fn is_in_use(path: &Path) -> bool {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(in_use_path(path))
        .is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
}

/// Take the cross-process lock that guards `server.toml` (a sibling
/// `server.toml.lock` file, so the config itself can be replaced by
/// rename), waiting until `deadline` at most. Blocks the thread. Released
/// when the returned file is dropped. The error is ready to show: it names
/// the file and, for a lock that is held, says what to do.
pub(crate) fn lock_config(path: &Path, deadline: Instant) -> Result<ConfigLock, String> {
    let failed = |e: std::io::Error| format!("could not lock {}: {e}", path.display());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(failed)?;
    }
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(PathBuf::from(lock_path))
        .map_err(failed)?;
    // Polled: the standard library has no lock with a timeout.
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(ConfigLock(file)),
            Err(TryLockError::Error(e)) => return Err(failed(e)),
            Err(TryLockError::WouldBlock) => {}
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(format!(
                "could not lock {}: another process is still holding it. Nothing was changed. \
                 Quit any other Claudette app or claudette-server that uses this file, then try \
                 again.",
                path.display()
            ));
        }
        std::thread::sleep(left.min(CONFIG_LOCK_POLL));
    }
}

fn now_iso() -> String {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    // Simple ISO-8601 timestamp.
    let secs = dur.as_secs();
    let days = secs / 86400;
    let time_secs = secs % 86400;
    let hours = time_secs / 3600;
    let minutes = (time_secs % 3600) / 60;
    let seconds = time_secs % 60;

    // Approximate date from epoch days (good enough for last_seen timestamps).
    let (year, month, day) = epoch_days_to_date(days);
    format!("{year:04}-{month:02}-{day:02}T{hours:02}:{minutes:02}:{seconds:02}Z")
}

fn epoch_days_to_date(days: u64) -> (u64, u64, u64) {
    // Algorithm from http://howardhinnant.github.io/date_algorithms.html
    let z = days + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `server.toml` written before roles existed.
    const LEGACY_CONFIG: &str = r#"
[server]
name = "studio"
port = 7683
bind = "0.0.0.0"

[auth]
pairing_token = "pair-me"

[[sessions]]
token = "old-session-token"
name = "Old phone"
created_at = "2026-01-01T00:00:00Z"
last_seen = "2026-01-02T00:00:00Z"
"#;

    /// The parser's message quotes the bad line; ours must not, since the
    /// line can hold a token.
    #[test]
    fn a_config_that_does_not_parse_is_reported_without_quoting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.toml");
        let text = LEGACY_CONFIG.replace("old-session-token\"", "old-session-token");
        let raw = toml::from_str::<ServerConfig>(&text).unwrap_err();
        assert!(raw.to_string().contains("old-session-token"), "{raw}");
        std::fs::write(&path, text).unwrap();
        for err in [
            ServerConfig::load_or_create(&path).unwrap_err(),
            ServerConfig::read_file(&path).unwrap_err(),
            ServerConfig::edit_file(&path, |_| ()).unwrap_err(),
        ] {
            let shown = format!("{err} {err:?}");
            assert!(!shown.contains("old-session"), "{shown}");
            assert!(shown.contains("server.toml"), "{shown}");
            assert!(shown.contains("(line 11)"), "{shown}");
        }
    }

    #[test]
    fn a_session_saved_before_roles_existed_loads_as_owner() {
        let config: ServerConfig = toml::from_str(LEGACY_CONFIG).unwrap();
        assert_eq!(config.sessions[0].role, SessionRole::Known(Role::Owner));
        let caller = config.session_caller("old-session-token").unwrap();
        assert_eq!(caller.role, Role::Owner);
        assert_eq!(caller.client_name, "Old phone");
        // Saved back, the role is written out and survives a reload.
        let saved = toml::to_string_pretty(&config).unwrap();
        assert!(saved.contains("role = \"owner\""), "{saved}");
        let reloaded: ServerConfig = toml::from_str(&saved).unwrap();
        assert_eq!(reloaded.sessions[0].role, SessionRole::Known(Role::Owner));
    }

    #[test]
    fn a_session_with_an_unknown_role_is_refused_alone_and_kept_on_save() {
        let mut config: ServerConfig =
            toml::from_str(&format!("{LEGACY_CONFIG}role = \"admin\"\n")).unwrap();
        let other = config.pair("pair-me", "laptop").unwrap();
        assert!(config.session_caller("old-session-token").is_none());
        assert_eq!(config.session_caller(&other).unwrap().role, Role::Owner);
        let saved = toml::to_string_pretty(&config).unwrap();
        assert!(saved.contains("role = \"admin\""), "{saved}");
    }

    #[test]
    fn pairing_uses_the_token_up() {
        let mut config: ServerConfig = toml::from_str(LEGACY_CONFIG).unwrap();
        assert!(config.pair("pair-me", "phone").is_some());
        let next = config.auth.pairing_token.clone();
        assert_ne!(next, "pair-me");
        assert!(
            config.pair("pair-me", "laptop").is_none(),
            "old token paired twice"
        );
        assert!(config.pair(&next, "laptop").is_some());
        assert_ne!(config.auth.pairing_token, next);
        // Paired sessions survive the rotation.
        assert_eq!(config.sessions.len(), 3);
    }

    #[test]
    fn tokens_must_match_exactly() {
        assert!(tokens_match("pair-me", "pair-me"));
        for presented in ["pair-mf", "pair-m", "pair-me ", "", "PAIR-ME"] {
            assert!(!tokens_match("pair-me", presented), "{presented:?}");
        }
        let mut config: ServerConfig = toml::from_str(LEGACY_CONFIG).unwrap();
        assert!(config.pair("", "phone").is_none());
        assert!(config.pair("pair-m", "phone").is_none());
        assert!(!config.has_session("old-session-tokem"));
        assert!(config.has_session("old-session-token"));
    }

    #[test]
    fn a_device_pairs_with_the_chosen_role_and_it_is_saved() {
        let mut config: ServerConfig = toml::from_str(LEGACY_CONFIG).unwrap();
        // A config from before pairing roles pairs as Owner.
        assert_eq!(config.auth.pairing_role, SessionRole::Known(Role::Owner));
        let before = config.auth.pairing_token.clone();
        config.set_pairing_role(Role::Viewer);
        let token = config.auth.pairing_token.clone();
        assert_ne!(
            token, before,
            "changing the role must retire the old string"
        );
        config.set_pairing_role(Role::Viewer);
        assert_eq!(config.auth.pairing_token, token, "same role, same string");

        let session = config.pair(&token, "tablet").unwrap();
        assert_eq!(config.session_caller(&session).unwrap().role, Role::Viewer);
        let reloaded: ServerConfig =
            toml::from_str(&toml::to_string_pretty(&config).unwrap()).unwrap();
        assert_eq!(reloaded.auth.pairing_role, SessionRole::Known(Role::Viewer));
        assert_eq!(
            reloaded.session_caller(&session).unwrap().role,
            Role::Viewer
        );
    }

    #[test]
    fn an_unknown_pairing_role_pairs_nobody_and_keeps_the_token() {
        let mut config: ServerConfig = toml::from_str(&LEGACY_CONFIG.replace(
            "pairing_token = \"pair-me\"",
            "pairing_token = \"pair-me\"\npairing_role = \"admin\"",
        ))
        .unwrap();
        assert_eq!(
            config.auth.pairing_role,
            SessionRole::Unrecognized("admin".into())
        );
        assert!(config.pair("pair-me", "phone").is_none());
        assert_eq!(config.auth.pairing_token, "pair-me");
        assert_eq!(config.sessions.len(), 1);
    }

    #[test]
    fn devices_are_managed_by_id_and_never_show_tokens() {
        let mut config: ServerConfig = toml::from_str(LEGACY_CONFIG).unwrap();
        let token = config.pair("pair-me", "laptop").unwrap();
        let devices = config.paired_devices();
        assert_eq!(devices.len(), 2);
        let listed = serde_json::to_string(&devices).unwrap();
        assert!(!listed.contains(&token) && !listed.contains("old-session-token"));

        let laptop = devices
            .iter()
            .find(|d| d.name == "laptop")
            .unwrap()
            .id
            .clone();
        let changed = config
            .set_device_role(&laptop[..6], Role::Approver)
            .unwrap();
        assert_eq!(changed.role, "approver");
        assert_eq!(config.session_caller(&token).unwrap().role, Role::Approver);

        assert_eq!(
            config.set_device_role("ffffffffffffffff", Role::Owner),
            Err(PairingError::UnknownDevice("ffffffffffffffff".into()))
        );
        assert!(matches!(
            config.revoke_device(""),
            Err(PairingError::UnknownDevice(_))
        ));
        assert_eq!(config.revoke_device(&laptop).unwrap().name, "laptop");
        assert!(!config.has_session(&token));
        assert!(config.has_session("old-session-token"));
    }

    #[test]
    fn ended_sessions_are_the_revoked_and_the_changed_ones() {
        let mut before: ServerConfig = toml::from_str(LEGACY_CONFIG).unwrap();
        let kept = before.pair("pair-me", "kept").unwrap();
        let changed = before
            .pair(&before.auth.pairing_token.clone(), "changed")
            .unwrap();
        let mut after = before.clone();
        after.revoke_session("old-session-token");
        let id = after
            .sessions
            .iter()
            .find(|s| s.token == changed)
            .unwrap()
            .id();
        after.set_device_role(&id, Role::Viewer).unwrap();
        after.validate_session(&kept);
        let mut ended = ended_sessions(&before, &after);
        ended.sort();
        let mut expected = vec!["old-session-token".to_string(), changed];
        expected.sort();
        assert_eq!(ended, expected);
    }

    #[test]
    fn the_caller_session_id_never_carries_the_token() {
        let mut config: ServerConfig = toml::from_str(LEGACY_CONFIG).unwrap();
        let token = config.pair("pair-me", "laptop").unwrap();
        let caller = config.session_caller(&token).unwrap();
        assert!(!caller.session_id.contains(&token));
        assert_eq!(caller.session_id.len(), 16);
        assert_eq!(caller.role, Role::Owner);
        assert!(config.session_caller("not-a-session").is_none());
    }

    /// What a repair may give is the least that any file gave.
    #[test]
    fn limiting_keeps_only_the_access_both_give() {
        let role = |text: &str| -> SessionRole {
            Role::ALL
                .into_iter()
                .find(|r| r.as_str() == text)
                .map_or(SessionRole::Unrecognized(text.into()), SessionRole::Known)
        };
        let config = |sessions: &[(&str, &str)], pairing: &str| -> ServerConfig {
            let mut config = ServerConfig {
                server: ServerSection {
                    name: "s".into(),
                    port: 1,
                    bind: "b".into(),
                },
                auth: AuthSection {
                    pairing_token: "same".into(),
                    pairing_role: role(pairing),
                },
                sessions: Vec::new(),
            };
            for (token, held) in sessions {
                config.sessions.push(SessionEntry {
                    token: token.to_string(),
                    name: token.to_string(),
                    created_at: String::new(),
                    last_seen: String::new(),
                    role: role(held),
                });
            }
            config
        };
        let mut memory = config(
            &[
                ("a", "owner"),
                ("b", "viewer"),
                ("c", "owner"),
                ("d", "newer"),
                ("e", "owner"),
            ],
            "owner",
        );
        let file = config(
            &[
                ("a", "viewer"),
                ("b", "owner"),
                ("c", "newer"),
                ("d", "owner"),
                ("new", "owner"),
            ],
            "viewer",
        );
        memory.limit_to(&file);
        let left: Vec<_> = memory
            .sessions
            .iter()
            .map(|s| (s.token.as_str(), s.role.as_str()))
            .collect();
        assert_eq!(
            left,
            [
                ("a", "viewer"),
                ("b", "viewer"),
                ("c", "newer"),
                ("d", "newer")
            ]
        );
        assert_eq!(memory.auth.pairing_role.as_str(), "viewer");
        assert_eq!(memory.auth.pairing_token, "same");

        let mut replaced = file.clone();
        replaced.auth.pairing_token = "other".into();
        memory.limit_to(&replaced);
        let token = memory.auth.pairing_token;
        assert!(token != "same" && token != "other");

        // One difference is enough, whatever else is the same.
        let base = config(&[("a", "owner")], "owner");
        for other in [
            config(&[("b", "owner")], "owner"),
            config(&[("a", "viewer")], "owner"),
            config(&[("a", "owner")], "viewer"),
            config(&[], "owner"),
        ] {
            let mut limited = base.clone();
            limited.limit_to(&other);
            assert!(!limited.gives_same_access(&base), "{other:?}");
        }
        let mut other = base.clone();
        other.auth.pairing_token = "other".into();
        let mut limited = base.clone();
        limited.limit_to(&other);
        assert_ne!(limited.auth.pairing_token, "same");
    }
}
