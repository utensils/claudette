//! WSS remote: "Share this machine" (the in-process host, [`host`]), the
//! remote client (pairing with a TOFU certificate confirmation, saved
//! connections, forwarded calls; [`client`]) and mDNS Nearby ([`mdns`]).
//!
//! Uses the `remote_connections`
//! table, `server.toml` and `_claudette._tcp` service type.

pub mod bus;
mod cert;
pub mod client;
pub(crate) mod feed;
pub mod forward;
pub mod host;
pub(super) mod host_data;
pub mod ids;
pub mod mdns;
pub(crate) mod pty;
pub mod route;
#[cfg(test)]
mod tests;
mod track;

use serde_json::Value;

use super::{Event, Worker};

pub use host::HostStatus;

/// Default WebSocket port (`claudette_server::DEFAULT_PORT`).
pub const DEFAULT_PORT: u16 = 7683;

/// A saved remote machine. The session token never leaves the backend.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedRemote {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub cert_fingerprint: Option<String>,
    pub auto_connect: bool,
    pub has_session: bool,
}

impl From<claudette::model::RemoteConnection> for SavedRemote {
    fn from(c: claudette::model::RemoteConnection) -> Self {
        Self {
            id: c.id,
            name: c.name,
            host: c.host,
            port: c.port,
            cert_fingerprint: c.cert_fingerprint,
            auto_connect: c.auto_connect,
            has_session: c.session_token.is_some(),
        }
    }
}

/// A server seen on the LAN (`DiscoveredServer`).
#[derive(Debug, Clone, PartialEq)]
pub struct Discovered {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub cert_fingerprint_prefix: String,
    pub is_paired: bool,
}

/// A paired machine's workspace changed, from here or on that machine.
/// Ids are machine-scoped ([`ids`]).
#[derive(Debug, Clone)]
pub enum WorkspaceChange {
    Row {
        workspace: Box<claudette::model::Workspace>,
        /// This window created it.
        select: bool,
    },
    Renamed {
        workspace_id: String,
        name: String,
        branch: Option<String>,
    },
    Archived(String),
    Deleted(String),
    /// Its turn ended.
    Idle(String),
}

/// Requests from the UI thread.
#[derive(Debug, Clone)]
pub enum RemoteCmd {
    /// Saved connections, Nearby, live connections and the share status.
    Refresh,
    HostStart,
    HostStop,
    /// New pairing token; every paired device is revoked.
    HostResetPairing,
    HostStatus,
    /// First contact: read the server's certificate, then ask the user to
    /// trust it ([`RemoteUpdate::ConfirmTrust`]) before sending the token.
    Probe {
        host: String,
        port: u16,
        token: String,
        /// The fingerprint prefix a Nearby advertisement carried.
        advertised: Option<String>,
    },
    /// Pair with the certificate pinned to `fingerprint` (the user trusted it).
    Pair {
        host: String,
        port: u16,
        token: String,
        fingerprint: String,
    },
    Connect {
        id: String,
    },
    Disconnect {
        id: String,
    },
    /// Revoke this device's session, then forget the machine.
    Remove {
        id: String,
    },
    SetAutoConnect {
        id: String,
        on: bool,
    },
    /// Connect every saved machine marked auto-connect (after hydration).
    AutoConnect,
    /// A terminal owns its input and event channels for this connection only.
    Terminal {
        id: String,
        ws: String,
        cwd: String,
        open: pty::Open,
    },
    /// Reload a machine's repositories and workspaces.
    Reload(String),
    /// Ask the machine whether a message without a reply arrived.
    Verify {
        chat_session_id: String,
        message_id: String,
    },
}

/// Reports back to the UI.
#[derive(Debug, Clone)]
pub enum RemoteUpdate {
    Saved(Vec<SavedRemote>),
    AutoConnect(Vec<String>),
    Discovered(Vec<Discovered>),
    Active(Vec<String>),
    Host(HostStatus),
    HostError(String),
    /// The certificate a server presented on first contact.
    ConfirmTrust {
        host: String,
        port: u16,
        token: String,
        fingerprint: String,
        /// The certificate matches the Nearby advertisement.
        matches_advertised: bool,
    },
    Connected {
        id: String,
        name: String,
        initial_data: Value,
    },
    Failed {
        id: Option<String>,
        error: String,
    },
    /// `lost`: the link dropped rather than the user disconnecting.
    Disconnected {
        id: String,
        lost: bool,
    },
    Removed {
        id: String,
        revoke_error: Option<String>,
    },
    /// Events were lost: this connection's data and open chats are stale.
    Resync(String),
    Refreshed {
        id: String,
        initial_data: Value,
    },
    Workspace(WorkspaceChange),
    ArchiveFailed(String),
    /// A create finished, whatever its result (tagged repository).
    CreateDone(String),
    /// A workspace's chat list changed on that machine.
    ChatsChanged(String),
    /// A chat's sub-agents or child runs changed on that machine.
    AgentsChanged(String),
    /// A turn started there with these settings (`chat-turn-settings`).
    TurnSettings(Box<TurnSettings>),
    HistoryFailed(String),
    /// A message was sent but its reply never came.
    Unconfirmed {
        chat_session_id: String,
        message_id: String,
    },
    /// What the machine's history says about an unconfirmed message.
    Delivered {
        chat_session_id: String,
        message_id: String,
        accepted: bool,
    },
}

/// `ChatTurnSettingsPayload`.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TurnSettings {
    pub chat_session_id: String,
    pub model: Option<String>,
    pub backend_id: Option<String>,
    pub fast_mode: bool,
    pub thinking_enabled: bool,
    pub plan_mode: bool,
    pub effort: Option<String>,
    pub chrome_enabled: bool,
}

fn emit(w: &Worker, u: RemoteUpdate) {
    w.emitter.emit(Event::Remote(Box::new(u)));
}

pub async fn dispatch(w: &Worker, cmd: RemoteCmd) {
    match cmd {
        RemoteCmd::Terminal { id, ws, cwd, open } => {
            let worker = w.clone();
            super::spawn_detached(async move { pty::start(&worker, id, ws, cwd, open).await });
        }
        RemoteCmd::Refresh => {
            client::publish_saved(w).await;
            mdns::publish(w).await;
            emit(w, RemoteUpdate::Active(client::manager().active().await));
            emit(w, RemoteUpdate::Host(host::status().await));
        }
        RemoteCmd::HostStart => match host::start(w).await {
            Ok(s) => emit(w, RemoteUpdate::Host(s)),
            Err(e) => emit(w, RemoteUpdate::HostError(e)),
        },
        RemoteCmd::HostStop => {
            host::stop().await;
            emit(w, RemoteUpdate::Host(host::status().await));
        }
        RemoteCmd::HostResetPairing => match host::reset_pairing(w).await {
            Ok(s) => {
                w.emitter.toast(
                    super::ToastKind::Success,
                    crate::i18n::t("modals", "share_reset_done"),
                );
                emit(w, RemoteUpdate::Host(s));
            }
            Err(e) => emit(w, RemoteUpdate::HostError(e)),
        },
        RemoteCmd::HostStatus => emit(w, RemoteUpdate::Host(host::status().await)),
        RemoteCmd::Probe {
            host,
            port,
            token,
            advertised,
        } => client::probe(w, host, port, token, advertised).await,
        RemoteCmd::Pair {
            host,
            port,
            token,
            fingerprint,
        } => client::pair(w, host, port, token, fingerprint).await,
        RemoteCmd::Connect { id } => client::connect_saved(w, id).await,
        RemoteCmd::Disconnect { id } => {
            client::manager().remove(&id).await;
            track::state().forget(&id);
            emit(w, RemoteUpdate::Disconnected { id, lost: false });
        }
        RemoteCmd::Remove { id } => client::remove(w, id).await,
        RemoteCmd::SetAutoConnect { id, on } => {
            let r = super::with_db(w, move |db| {
                db.set_remote_connection_auto_connect(&id, on)
                    .map_err(|e| e.to_string())
            })
            .await;
            if let Err(e) = r {
                emit(w, RemoteUpdate::Failed { id: None, error: e });
            }
            client::publish_saved(w).await;
        }
        RemoteCmd::AutoConnect => client::auto_connect(w).await,
        RemoteCmd::Reload(id) => route::host(w, &id).refresh().await,
        RemoteCmd::Verify {
            chat_session_id,
            message_id,
        } => {
            if let Some(id) = ids::conn(&chat_session_id) {
                let host = route::host(w, id);
                host.verify(chat_session_id, message_id).await;
            }
        }
    }
}

/// A parsed `claudette://host:port/token` connection string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionString {
    pub host: String,
    pub port: u16,
    pub token: String,
}

/// Parse `claudette://host[:port]/token` (port defaults to 7683), as
/// `add_remote_connection` does. Surrounding whitespace is ignored, and an
/// IPv6 host may be bracketed (`claudette://[::1]:7683/t`).
pub fn parse_connection_string(input: &str) -> Result<ConnectionString, String> {
    let stripped = input
        .trim()
        .strip_prefix("claudette://")
        .ok_or("Invalid connection string — must start with claudette://")?;
    let (host_port, token) = stripped
        .split_once('/')
        .ok_or("Invalid connection string — missing token")?;
    let token = token.trim_end_matches('/');
    if token.is_empty() {
        return Err("Invalid connection string — missing token".into());
    }
    let (host, port) = if let Some(rest) = host_port.strip_prefix('[') {
        let (h, tail) = rest
            .split_once(']')
            .ok_or("Invalid connection string — unterminated [host]")?;
        match tail.strip_prefix(':') {
            Some(p) => (h, p.parse().map_err(|_| "Invalid port number")?),
            None if tail.is_empty() => (h, DEFAULT_PORT),
            None => return Err("Invalid connection string — bad host".into()),
        }
    } else if let Some((h, p)) = host_port.rsplit_once(':') {
        (h, p.parse().map_err(|_| "Invalid port number")?)
    } else {
        (host_port, DEFAULT_PORT)
    };
    if host.is_empty() {
        return Err("Invalid connection string — missing host".into());
    }
    Ok(ConnectionString {
        host: host.to_string(),
        port,
        token: token.to_string(),
    })
}

/// `fingerprint_matches_any`: an advertised prefix matches a saved pin.
pub fn fingerprint_matches_any(prefix: &str, saved: &[String]) -> bool {
    !prefix.is_empty() && saved.iter().any(|fp| fp.starts_with(prefix))
}

/// `rpc_result`: the `result`, or the `error.message`.
pub fn rpc_result(response: Value) -> Result<Value, String> {
    if let Some(error) = response.get("error") {
        return Err(error
            .get("message")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| error.to_string()));
    }
    Ok(response.get("result").cloned().unwrap_or(Value::Null))
}

/// `ab:cd:…` groups of the first `bytes` bytes of a hex fingerprint, for
/// reading aloud when confirming a certificate.
pub fn format_fingerprint(hex: &str, bytes: usize) -> String {
    hex.as_bytes()
        .chunks(2)
        .take(bytes)
        .map(|c| String::from_utf8_lossy(c).to_uppercase())
        .collect::<Vec<_>>()
        .join(":")
}
