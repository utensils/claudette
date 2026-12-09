//! Tauri commands exposed to the mobile webview.
//!
//! Phase 5 ships the pair / connect / list / forget surface. Phases 6-8
//! extend this with `send_rpc` (generic JSON-RPC passthrough over the
//! active Transport) and event-stream forwarding. #1181 puts direct
//! connections under a [`crate::link`] supervisor (reconnect, foreground
//! resume, state events) and their secrets in the iOS Keychain
//! ([`crate::storage`]).

use std::sync::Arc;

use claudette::transport::ws::WebSocketTransport;
use claudette::transport::{ServerEvent, Transport};

use crate::direct::DirectConnector;
use serde::Serialize;
use tauri::Emitter;

use crate::link::{
    AuthFailure, Clock, ConnectError, ConnectionStatus, Connector, LinkEnv, LinkSink, LinkSpec,
    LinkState, RESUMED_EVENT, STATE_EVENT, SystemClock,
};
use crate::state::{ConnectionManager, Route};
use crate::storage::{ConnectionInfo, SavedConnection, Secrets, Storage};

/// Re-emit one server event to the webview as a Tauri event named after
/// the wire event, its payload carrying the originating `connection_id`.
fn emit_server_event(app: &tauri::AppHandle, connection_id: &str, event: ServerEvent) {
    let payload = serde_json::json!({
        "connection_id": connection_id,
        "payload": event.payload,
    });
    if let Err(e) = app.emit(&event.event, payload) {
        tracing::warn!(
            target: "claudette::mobile",
            event = %event.event,
            error = %e,
            "failed to emit server event to webview"
        );
    }
}

/// Spawn the per-connection event-forwarder task. Consumes
/// `transport.event_stream()` (a `broadcast::Receiver`) and re-emits
/// each `ServerEvent` to the webview as a Tauri event named after the
/// wire event (`agent-stream`, `pty-output`, `checkpoint-created`,
/// `agent-permission-prompt`). Each payload carries the originating
/// `connection_id` so screens can filter to the active server when
/// multiple connections are paired. Used for relayed sessions; supervised
/// direct connections get theirs from [`crate::link`].
pub(crate) fn spawn_event_forwarder(
    app: tauri::AppHandle,
    connection_id: String,
    transport: Arc<dyn Transport>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut rx = transport.event_stream();
        loop {
            match rx.recv().await {
                Ok(event) => emit_server_event(&app, &connection_id, event),
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    tracing::info!(
                        target: "claudette::mobile",
                        connection_id = %connection_id,
                        "event stream closed"
                    );
                    break;
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!(
                        target: "claudette::mobile",
                        dropped = n,
                        "event stream lag — receiver dropped events"
                    );
                }
            }
        }
    })
}

/// Supervised connections report to the webview.
struct AppSink(tauri::AppHandle);

impl LinkSink for AppSink {
    fn state(&self, status: &ConnectionStatus) {
        if let Err(e) = self.0.emit(STATE_EVENT, status) {
            tracing::warn!(target: "claudette::mobile", error = %e, "failed to emit connection state");
        }
    }

    fn resumed(&self, connection_id: &str) {
        let payload = serde_json::json!({ "connection_id": connection_id });
        if let Err(e) = self.0.emit(RESUMED_EVENT, payload) {
            tracing::warn!(target: "claudette::mobile", error = %e, "failed to emit connection resumed");
        }
    }

    fn event(&self, connection_id: &str, event: ServerEvent) {
        emit_server_event(&self.0, connection_id, event);
    }
}

fn link_env(app: &tauri::AppHandle) -> LinkEnv {
    LinkEnv::new(Arc::new(AppSink(app.clone())))
}

fn direct_spec(saved: &SavedConnection, fingerprint: &str) -> LinkSpec {
    LinkSpec {
        id: saved.id.clone(),
        route: Route::Direct {
            host: saved.host.clone(),
            port: saved.port,
            fingerprint: fingerprint.to_string(),
        },
        server_name: saved.name.clone(),
    }
}

/// Run a storage operation off the async runtime (keychain calls block).
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("storage task failed: {e}"))?
}

#[derive(Serialize)]
pub struct VersionInfo {
    pub version: &'static str,
    pub commit: Option<&'static str>,
}

#[tauri::command]
pub fn version() -> VersionInfo {
    VersionInfo {
        version: env!("CARGO_PKG_VERSION"),
        commit: option_env!("CLAUDETTE_GIT_SHA"),
    }
}

/// Parsed components of a `claudette://host:port/token` connection
/// string. Lives here (rather than as a generic URL parse) so the
/// error messages are tuned to the pairing UX — "Invalid scheme",
/// "Missing token", etc. — rather than a generic url-crate error.
#[derive(Debug)]
struct ParsedConnectionString {
    host: String,
    port: u16,
    token: String,
}

fn parse_connection_string(input: &str) -> Result<ParsedConnectionString, String> {
    let stripped = input
        .trim()
        .strip_prefix("claudette://")
        .ok_or_else(|| "Invalid connection string — must start with claudette://".to_string())?;

    let (host_port, token) = stripped
        .split_once('/')
        .ok_or_else(|| "Invalid connection string — missing pairing token".to_string())?;

    if token.is_empty() {
        return Err("Invalid connection string — pairing token is empty".to_string());
    }
    // The server-issued pairing token is base64-URL-safe (no `/`) — see
    // `src-server/src/auth.rs::generate_pairing_token`. Reject embedded
    // slashes so a malformed string like `claudette://host/abc/def`
    // doesn't silently parse with `abc/def` as the token (split_once
    // stops at the first `/`).
    if token.contains('/') {
        return Err("Invalid connection string — pairing token must not contain '/'".to_string());
    }

    let (host, port) = if let Some((h, p)) = host_port.rsplit_once(':') {
        let port: u16 = p
            .parse()
            .map_err(|_| format!("Invalid port number in connection string: {p}"))?;
        if h.is_empty() {
            return Err("Invalid connection string — host is empty".to_string());
        }
        (h.to_string(), port)
    } else {
        // Bare host with no `:port` — fall back to the documented
        // default port. Mirrors `claudette-tauri/src/commands/remote.rs`
        // so the parsing is consistent across desktop and mobile.
        (host_port.to_string(), 7683)
    };

    Ok(ParsedConnectionString {
        host,
        port,
        token: token.to_string(),
    })
}

#[derive(Serialize)]
pub struct PairResult {
    /// The new pairing, without its secrets (#1181: the webview never
    /// receives the session token or the pinned fingerprint).
    pub connection: ConnectionInfo,
}

/// Pair this phone with a Claudette server. Parses the
/// `claudette://host:port/token` string, opens a WSS connection, calls
/// `authenticate_pairing` to exchange the one-time pairing token for a
/// long-lived session token, persists the pair (record in the file,
/// secrets where [`crate::storage`] keeps them), and supervises the live
/// `Transport` so it reconnects on its own.
#[tauri::command]
pub async fn pair_with_connection_string(
    app: tauri::AppHandle,
    manager: tauri::State<'_, ConnectionManager>,
    connection_string: String,
) -> Result<PairResult, String> {
    let parsed = parse_connection_string(&connection_string)?;

    let result = WebSocketTransport::connect(&parsed.host, parsed.port, None).await?;
    let transport = result.transport;
    let fingerprint = result.cert_fingerprint;

    let device_name = gethostname::gethostname().to_string_lossy().to_string();
    let auth = transport
        .authenticate_pairing(&parsed.token, &device_name)
        .await?;
    let session_token = auth
        .session_token
        .ok_or_else(|| "Server did not return a session token after pairing".to_string())?;

    let saved = SavedConnection {
        id: uuid::Uuid::new_v4().to_string(),
        name: auth.server_name,
        host: parsed.host,
        port: parsed.port,
        session_token: None,
        fingerprint: None,
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    let secrets = Secrets {
        session_token,
        fingerprint,
    };

    let storage = Storage::for_app(&app)?;
    {
        let (saved, secrets) = (saved.clone(), secrets.clone());
        blocking(move || storage.upsert(saved, &secrets)).await?;
    }

    let transport: Arc<dyn Transport> = Arc::new(transport);
    let spec = direct_spec(&saved, &secrets.fingerprint);
    let connector = Arc::new(DirectConnector::new(
        saved.host.clone(),
        saved.port,
        secrets,
    ));
    manager
        .supervise(spec, connector, link_env(&app), Some(transport))
        .await
        .map_err(|e| e.message().to_string())?;

    Ok(PairResult {
        connection: saved.info(),
    })
}

/// List previously-paired servers. Order is newest first (most recent
/// `created_at`) so the user's last-used server lands at the top. On iOS
/// the first call after an upgrade moves the secrets to the Keychain.
#[tauri::command]
pub async fn list_saved_connections(app: tauri::AppHandle) -> Result<Vec<ConnectionInfo>, String> {
    let storage = Storage::for_app(&app)?;
    blocking(move || storage.list()).await
}

/// What `connect_saved` returns: the saved server (the same fields as
/// before #1181) plus `status`, its connection state once this call has
/// settled. Only `status.state == "connected"` means the link is live; a
/// screen opened on `reconnecting` or `offline` should show that and wait
/// for `connection-state` / `connection-resumed`.
#[derive(Debug, Clone, Serialize)]
pub struct ConnectResult {
    #[serde(flatten)]
    pub connection: ConnectionInfo,
    pub status: ConnectionStatus,
}

/// Re-open a WSS connection to a previously-paired server using the
/// stored session token, and supervise it until it is disconnected or
/// forgotten. The fingerprint is compared against the server's current
/// cert.
///
/// - A network failure (no network, host asleep, timeout) is not an error:
///   the connection is supervised like a dropped one (reconnecting, then
///   offline, retrying with backoff and on `resume_connections`), and
///   `status` says so.
/// - An auth failure (session rejected, certificate changed, credentials
///   missing) is an error; it is also reported as `auth_failed` in
///   `connection-state` and `connection_states`, and nothing retries.
/// - An id that is already supervised is not replaced: a connected link is
///   kept, and one between retries retries now
///   ([`ConnectionManager::ensure_supervised`]); `status` is its state.
#[tauri::command]
pub async fn connect_saved(
    app: tauri::AppHandle,
    manager: tauri::State<'_, ConnectionManager>,
    id: String,
) -> Result<ConnectResult, String> {
    let storage = Storage::for_app(&app)?;
    let (saved, secrets) = {
        let id = id.clone();
        blocking(move || {
            let saved = storage.get(&id)?;
            let secrets = storage.secrets(&id)?;
            Ok((saved, secrets))
        })
        .await?
    };
    let saved = saved.ok_or_else(|| format!("No saved connection with id {id}"))?;
    // Without its secrets the connection still goes through the supervisor,
    // so the UI sees `auth_failed` / `credentials_missing` like any other
    // auth failure.
    let (fingerprint, connector): (String, Arc<dyn Connector>) = match secrets {
        Some(secrets) => (
            secrets.fingerprint.clone(),
            Arc::new(DirectConnector::new(
                saved.host.clone(),
                saved.port,
                secrets,
            )),
        ),
        None => (String::new(), Arc::new(MissingCredentials)),
    };
    let status = manager
        .ensure_supervised(direct_spec(&saved, &fingerprint), connector, link_env(&app))
        .await
        .map_err(|reason| reason.message().to_string())?;
    Ok(ConnectResult {
        connection: saved.info(),
        status,
    })
}

/// The connector of a saved server whose secrets are gone.
struct MissingCredentials;

#[async_trait::async_trait]
impl Connector for MissingCredentials {
    async fn connect(&self) -> Result<Arc<dyn Transport>, ConnectError> {
        Err(ConnectError::Auth(AuthFailure::CredentialsMissing))
    }
}

/// The state of every supervised connection, for a cold UI start. Later
/// changes arrive as `connection-state` events.
#[tauri::command]
pub fn connection_states(manager: tauri::State<'_, ConnectionManager>) -> Vec<ConnectionStatus> {
    manager.statuses()
}

/// The webview calls this when the app returns to the foreground
/// (`visibilitychange` to visible): Tauri 2.10 reports no foreground event
/// on iOS. Every supervised connection checks its link at once and one
/// waiting out a backoff retries now. Idempotent.
#[tauri::command]
pub fn resume_connections(manager: tauri::State<'_, ConnectionManager>) {
    manager.resume_all();
}

/// `send_rpc` failure. A server error stays the bare string it always was;
/// "not connected" is an object, so the UI can tell them apart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum RpcError {
    Message(String),
    Offline(OfflineError),
}

/// The request was not sent because the connection is not up. Nothing is
/// queued: the caller decides whether to retry once it is connected again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OfflineError {
    /// Always `"offline"`.
    pub kind: &'static str,
    pub connection_id: String,
    pub message: &'static str,
}

impl RpcError {
    fn offline(connection_id: &str) -> Self {
        Self::Offline(OfflineError {
            kind: "offline",
            connection_id: connection_id.to_string(),
            message: "Not connected to the server; the request was not sent.",
        })
    }
}

/// [`send_rpc`] without Tauri.
pub async fn rpc(
    manager: &ConnectionManager,
    clock: &dyn Clock,
    connection_id: &str,
    method: String,
    params: serde_json::Value,
) -> Result<serde_json::Value, RpcError> {
    let supervised = manager.link_state(connection_id);
    if supervised
        .as_ref()
        .is_some_and(|s| *s != LinkState::Connected)
    {
        return Err(RpcError::offline(connection_id));
    }
    let Some(conn) = manager.get(connection_id).await else {
        return Err(match supervised {
            Some(_) => RpcError::offline(connection_id),
            None => RpcError::Message(format!("No active connection with id {connection_id}")),
        });
    };
    let request = serde_json::json!({
        "method": method,
        "params": params,
    });
    let response = match conn.transport.send(request).await {
        Ok(r) => r,
        // The transport refuses before writing once it knows the socket is
        // gone, so the request was not sent.
        Err(_) if !conn.transport.is_connected() => return Err(RpcError::offline(connection_id)),
        Err(e) => return Err(RpcError::Message(e)),
    };
    manager.touch(connection_id, clock.now_ms());

    // Unwrap the `{id, result}` / `{id, error}` envelope so the webview
    // sees a clean value or a plain Err. Mirrors the desktop's
    // `send_remote_command` in `src-tauri/src/commands/remote.rs`.
    if let Some(error) = response.get("error") {
        let msg = error
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("Remote returned an error");
        return Err(RpcError::Message(msg.to_string()));
    }
    Ok(response
        .get("result")
        .cloned()
        .unwrap_or(serde_json::Value::Null))
}

/// Generic JSON-RPC passthrough. The webview drives the protocol — the
/// Rust side only knows how to ferry `{method, params}` over the active
/// `Transport` and surface the result back. Keeping this generic means
/// new server-side RPC methods (Phase 7+) work end-to-end without a
/// matching `#[tauri::command]` per method on the mobile side. Fails at
/// once with [`OfflineError`] while the connection is not up; it never
/// queues or replays.
#[tauri::command]
pub async fn send_rpc(
    manager: tauri::State<'_, ConnectionManager>,
    connection_id: String,
    method: String,
    params: serde_json::Value,
) -> Result<serde_json::Value, RpcError> {
    rpc(&manager, &SystemClock, &connection_id, method, params).await
}

/// Forget a paired server — stops reconnecting, closes the live transport
/// (if any) and removes the persisted entry and its secrets. The session
/// token cannot be revoked from the phone side; if you suspect compromise,
/// also run `claudette-server regenerate-token` on the host.
#[tauri::command]
pub async fn forget_connection(
    app: tauri::AppHandle,
    manager: tauri::State<'_, ConnectionManager>,
    id: String,
) -> Result<(), String> {
    if let Some(conn) = manager.remove(&id).await
        && let Err(e) = conn.transport.close().await
    {
        tracing::warn!(target: "claudette::mobile", error = %e, "close transport on forget");
    }
    let storage = Storage::for_app(&app)?;
    blocking(move || storage.remove(&id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_connection_string() {
        let parsed = parse_connection_string("claudette://host.local:7683/sometoken").unwrap();
        assert_eq!(parsed.host, "host.local");
        assert_eq!(parsed.port, 7683);
        assert_eq!(parsed.token, "sometoken");
    }

    #[test]
    fn parses_with_default_port() {
        let parsed = parse_connection_string("claudette://my-host/abc123").unwrap();
        assert_eq!(parsed.host, "my-host");
        assert_eq!(parsed.port, 7683);
        assert_eq!(parsed.token, "abc123");
    }

    #[test]
    fn rejects_missing_scheme() {
        assert!(parse_connection_string("wss://host/token").is_err());
        assert!(parse_connection_string("host:7683/token").is_err());
    }

    #[test]
    fn rejects_empty_token() {
        assert!(parse_connection_string("claudette://host:7683/").is_err());
    }

    #[test]
    fn rejects_token_with_embedded_slash() {
        // A malformed string with extra slashes must error rather than
        // silently parsing `abc/def` as the token — matches the server's
        // base64-URL-safe token guarantee.
        let err = parse_connection_string("claudette://host:7683/abc/def").unwrap_err();
        assert!(err.contains("must not contain '/'"), "unexpected: {err}");
    }

    #[test]
    fn rejects_missing_token() {
        assert!(parse_connection_string("claudette://host:7683").is_err());
    }

    #[test]
    fn rejects_bad_port() {
        assert!(parse_connection_string("claudette://host:notaport/token").is_err());
    }

    mod rpc {
        use std::sync::Arc;

        use crate::commands::{RpcError, rpc};
        use crate::link::{ConnectError, LinkState};
        use crate::state::ConnectionManager;
        use crate::test_support::{
            EPOCH_MS, FakeConnector, FakeTransport, Outcome, Recorder, TestClock, env, settle, spec,
        };

        async fn connected() -> (ConnectionManager, Arc<FakeTransport>) {
            let manager = ConnectionManager::default();
            let t = FakeTransport::new();
            manager
                .supervise(
                    spec("c"),
                    FakeConnector::new([Outcome::Connect(t.clone())]),
                    env(Arc::new(Recorder::default())),
                    None,
                )
                .await
                .unwrap();
            (manager, t)
        }

        fn is_offline(e: &RpcError) -> bool {
            let v = serde_json::to_value(e).unwrap();
            v["kind"] == "offline" && v["connection_id"] == "c"
        }

        #[tokio::test(start_paused = true)]
        async fn while_reconnecting_fails_at_once_with_the_offline_error_and_sends_nothing() {
            let (manager, t) = connected().await;
            t.drop_link();
            settle().await;
            assert!(matches!(
                manager.link_state("c"),
                Some(LinkState::Reconnecting { .. } | LinkState::Offline { .. })
            ));
            let sends = t.sends.load(std::sync::atomic::Ordering::SeqCst);

            let err = rpc(
                &manager,
                &TestClock::new(),
                "c",
                "m".into(),
                serde_json::json!({}),
            )
            .await
            .unwrap_err();
            assert!(is_offline(&err), "{err:?}");
            assert_eq!(t.sends.load(std::sync::atomic::Ordering::SeqCst), sends);
        }

        #[tokio::test(start_paused = true)]
        async fn a_socket_found_dead_by_the_request_is_offline_too() {
            let (manager, t) = connected().await;
            // Closed, but the supervisor has not noticed yet.
            t.close_quietly();
            let err = rpc(
                &manager,
                &TestClock::new(),
                "c",
                "m".into(),
                serde_json::json!({}),
            )
            .await
            .unwrap_err();
            assert!(is_offline(&err), "{err:?}");
        }

        #[tokio::test(start_paused = true)]
        async fn server_errors_and_unknown_ids_stay_plain_strings() {
            let (manager, _t) = connected().await;
            let clock = TestClock::new();
            assert_eq!(
                rpc(&manager, &clock, "c", "m".into(), serde_json::json!({})).await,
                Ok(serde_json::json!("ok"))
            );
            assert_eq!(manager.statuses()[0].last_data_at, Some(EPOCH_MS));

            let unknown = rpc(&manager, &clock, "nope", "m".into(), serde_json::json!({}))
                .await
                .unwrap_err();
            assert_eq!(
                serde_json::to_value(&unknown).unwrap(),
                serde_json::json!("No active connection with id nope")
            );
        }

        #[tokio::test(start_paused = true)]
        async fn an_auth_failed_connection_is_offline() {
            let manager = ConnectionManager::default();
            let result = manager
                .supervise(
                    spec("c"),
                    FakeConnector::new([Outcome::Fail(ConnectError::Auth(
                        crate::link::AuthFailure::Rejected,
                    ))]),
                    env(Arc::new(Recorder::default())),
                    None,
                )
                .await;
            assert!(result.is_err());
            let err = rpc(
                &manager,
                &TestClock::new(),
                "c",
                "m".into(),
                serde_json::json!({}),
            )
            .await
            .unwrap_err();
            assert!(is_offline(&err), "{err:?}");
        }
    }

    #[test]
    fn trims_whitespace() {
        let parsed = parse_connection_string("  claudette://h:1/t  \n").unwrap();
        assert_eq!(parsed.host, "h");
        assert_eq!(parsed.port, 1);
    }
}
