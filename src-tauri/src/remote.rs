use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{RwLock, broadcast};

use claudette::transport::Transport;

use crate::remote_pty::PtyAliases;

/// Persisted remote connection configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteConnectionInfo {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub session_token: Option<String>,
    pub cert_fingerprint: Option<String>,
    pub auto_connect: bool,
    pub created_at: String,
}

/// An active connection to a remote claudette-server: direct WSS, or a
/// relayed session (`claudette::relay::session::RelayTransport`).
pub struct RemoteConnection {
    pub info: RemoteConnectionInfo,
    pub transport: Arc<dyn Transport>,
    _event_task: tokio::task::JoinHandle<()>,
}

/// Manages all active remote connections.
pub struct RemoteConnectionManager {
    pub connections: RwLock<Vec<RemoteConnection>>,
    /// Local aliases for terminals opened on remote servers.
    pty_aliases: std::sync::Mutex<PtyAliases>,
}

impl RemoteConnectionManager {
    pub fn new() -> Self {
        Self {
            connections: RwLock::new(Vec::new()),
            pty_aliases: std::sync::Mutex::new(PtyAliases::default()),
        }
    }

    fn with_pty_aliases<R>(&self, f: impl FnOnce(&mut PtyAliases) -> R) -> R {
        let mut aliases = self
            .pty_aliases
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        f(&mut aliases)
    }

    /// Add an active connection and start forwarding its events to the Tauri event bus.
    /// If a connection with the same ID already exists, it is closed and replaced.
    pub async fn add(
        &self,
        info: RemoteConnectionInfo,
        transport: Arc<dyn Transport>,
        app: AppHandle,
    ) {
        // Close and remove any existing connection with the same ID.
        let mut connections = self.connections.write().await;
        if let Some(idx) = connections.iter().position(|c| c.info.id == info.id) {
            let old = connections.remove(idx);
            let _ = old.transport.close().await;
        }

        let event_rx = transport.event_stream();
        let closed_rx = transport.closed();
        let event_task = tokio::spawn(forward_remote_events(
            app,
            info.id.clone(),
            Arc::clone(&transport),
            event_rx,
            closed_rx,
        ));

        let conn = RemoteConnection {
            info,
            transport,
            _event_task: event_task,
        };

        connections.push(conn);
    }

    /// Send a JSON-RPC request to a specific remote connection.
    pub async fn send(
        &self,
        connection_id: &str,
        request: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let connections = self.connections.read().await;
        let conn = connections
            .iter()
            .find(|c| c.info.id == connection_id)
            .ok_or_else(|| format!("Remote connection {connection_id} is not connected"))?;
        let transport = Arc::clone(&conn.transport);
        // Don't hold the read lock across the network round-trip — a slow
        // remote would otherwise block connect/disconnect for every server.
        drop(connections);
        transport.send(request).await
    }

    /// Like [`Self::send`], but unwraps the JSON-RPC envelope: returns the
    /// `result` value, or the server's `error.message` as `Err`.
    ///
    /// Terminal IDs are translated between local aliases and the server's
    /// own IDs (see [`crate::remote_pty`]).
    pub async fn call(
        &self,
        app: &AppHandle,
        connection_id: &str,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let alias_in_request = params.get("pty_id").and_then(|v| v.as_u64());
        self.with_pty_aliases(|a| a.translate_request(connection_id, method, &mut params))?;
        let spawning = method == "spawn_pty";
        if spawning {
            self.with_pty_aliases(|a| a.begin_spawn(connection_id));
        }
        let outcome = self
            .send(
                connection_id,
                serde_json::json!({ "method": method, "params": params }),
            )
            .await
            .and_then(rpc_result);
        let result = match outcome {
            Ok(result) => result,
            Err(e) => {
                if spawning {
                    self.with_pty_aliases(|a| a.end_spawn(connection_id));
                }
                return Err(e);
            }
        };
        Ok(self.with_pty_aliases(|a| {
            let (result, early) =
                a.translate_response(connection_id, method, alias_in_request, result);
            // Emitted under the alias lock so the forwarder can't emit this
            // terminal's later output ahead of it.
            for (event, payload) in early {
                let _ = app.emit(&event, tag_remote_payload(payload, connection_id));
            }
            result
        }))
    }

    /// Drop `connection_id` only if it still refers to `transport`. A
    /// reconnect replaces the entry under the same ID, and the old
    /// connection's forwarder must not evict its replacement.
    /// Returns whether an entry was removed.
    async fn remove_if_same(&self, connection_id: &str, transport: &Arc<dyn Transport>) -> bool {
        let mut connections = self.connections.write().await;
        if let Some(idx) = connections
            .iter()
            .position(|c| c.info.id == connection_id && Arc::ptr_eq(&c.transport, transport))
        {
            connections.remove(idx);
            true
        } else {
            false
        }
    }

    /// Remove a connection without closing its socket, handing the
    /// transport to the caller. Its forwarder then sees the socket close as
    /// an explicit disconnect (no `remote-connection-lost`).
    pub async fn take(&self, connection_id: &str) -> Option<Arc<dyn Transport>> {
        let mut connections = self.connections.write().await;
        let idx = connections
            .iter()
            .position(|c| c.info.id == connection_id)?;
        let conn = connections.remove(idx);
        drop(connections);
        self.with_pty_aliases(|a| a.drop_connection(connection_id));
        Some(conn.transport)
    }

    /// Disconnect and remove a remote connection.
    pub async fn remove(&self, connection_id: &str) -> Result<(), String> {
        let mut connections = self.connections.write().await;
        if let Some(idx) = connections.iter().position(|c| c.info.id == connection_id) {
            let conn = connections.remove(idx);
            let _ = conn.transport.close().await;
        }
        drop(connections);
        self.with_pty_aliases(|a| a.drop_connection(connection_id));
        Ok(())
    }

    /// List all active connections.
    pub async fn list_active(&self) -> Vec<RemoteConnectionInfo> {
        let connections = self.connections.read().await;
        connections.iter().map(|c| c.info.clone()).collect()
    }

    /// Check if a connection is active.
    #[allow(dead_code)]
    pub async fn is_connected(&self, connection_id: &str) -> bool {
        let connections = self.connections.read().await;
        connections
            .iter()
            .any(|c| c.info.id == connection_id && c.transport.is_connected())
    }
}

/// The entry a relayed session to one of the account's devices is listed
/// under. It is never saved: relayed sessions have no host, port or token.
pub fn relayed_connection_info(id: String, name: String) -> RemoteConnectionInfo {
    RemoteConnectionInfo {
        id,
        name,
        host: String::new(),
        port: 0,
        session_token: None,
        cert_fingerprint: None,
        auto_connect: false,
        created_at: String::new(),
    }
}

/// A new connection's first call. On failure the transport is closed, so
/// the caller never registers a session it could not load.
pub async fn load_initial_data_or_close(
    transport: &dyn Transport,
) -> Result<serde_json::Value, String> {
    let result = transport
        .send(serde_json::json!({"method": "load_initial_data", "params": {}}))
        .await
        .and_then(rpc_result);
    if result.is_err() {
        let _ = transport.close().await;
    }
    result
}

/// Unwrap a JSON-RPC response envelope into `result` or the server's error
/// message. A response with neither is treated as a `null` result.
pub fn rpc_result(response: serde_json::Value) -> Result<serde_json::Value, String> {
    if let Some(error) = response.get("error") {
        return Err(error
            .get("message")
            .and_then(|m| m.as_str())
            .map(String::from)
            .unwrap_or_else(|| error.to_string()));
    }
    Ok(response
        .get("result")
        .cloned()
        .unwrap_or(serde_json::Value::Null))
}

/// Whether an mDNS-advertised fingerprint prefix belongs to a saved
/// connection. An empty prefix (server advertised none) matches nothing.
pub fn fingerprint_matches_any(prefix: &str, saved: &[String]) -> bool {
    !prefix.is_empty() && saved.iter().any(|fp| fp.starts_with(prefix))
}

/// Event emitted on the local bus when a remote connection drops
/// unexpectedly (not on an explicit disconnect).
pub const REMOTE_CONNECTION_LOST_EVENT: &str = "remote-connection-lost";

/// Re-emit a remote server's events on the local Tauri bus until the
/// connection closes, then tell the frontend and drop the dead entry.
///
/// Events keep their original name and payload so the frontend handles
/// them exactly like local ones (workspace / session IDs are UUIDs, so
/// there's no collision). Object payloads are tagged with
/// `remote_connection_id`, which lets the frontend attribute them and lets
/// a local share-server avoid re-broadcasting events that came from
/// another machine.
async fn forward_remote_events(
    app: AppHandle,
    connection_id: String,
    transport: Arc<dyn Transport>,
    mut event_rx: broadcast::Receiver<claudette::transport::ServerEvent>,
    mut closed_rx: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        match next_event(&mut event_rx, &mut closed_rx).await {
            None => break,
            Some(received) => match received {
                Ok(event) if event.event == claudette::transport::EVENTS_DROPPED_EVENT => {
                    notify_events_lost(&app, &connection_id);
                }
                Ok(event) if !relayed_from_remotes(&event.event) => {}
                Ok(event) => {
                    let manager = app.state::<RemoteConnectionManager>();
                    let Some(payload) = manager.with_pty_aliases(|a| {
                        a.translate_event(&connection_id, &event.event, event.payload)
                    }) else {
                        continue;
                    };
                    let payload = tag_remote_payload(payload, &connection_id);
                    let _ = app.emit(&event.event, payload);
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(
                        target: "claudette::remote",
                        connection_id = %connection_id,
                        skipped,
                        "remote event forwarder lagged; events dropped"
                    );
                    notify_events_lost(&app, &connection_id);
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
        }
    }
    tracing::info!(target: "claudette::remote", connection_id = %connection_id, "event stream ended");

    // An explicit disconnect / replacement removes the entry before
    // closing the socket, so only an unexpected drop finds it still here.
    let manager = app.state::<RemoteConnectionManager>();
    if manager.remove_if_same(&connection_id, &transport).await {
        manager.with_pty_aliases(|a| a.drop_connection(&connection_id));
        let _ = app.emit(
            REMOTE_CONNECTION_LOST_EVENT,
            serde_json::json!({ "connection_id": connection_id }),
        );
    }
}

/// The connection's next event, or `None` once it closed. Queued events come
/// first: a session's last event says why it ended, and it is already queued
/// when `closed` turns true.
async fn next_event(
    event_rx: &mut broadcast::Receiver<claudette::transport::ServerEvent>,
    closed_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> Option<Result<claudette::transport::ServerEvent, broadcast::error::RecvError>> {
    loop {
        tokio::select! {
            biased;
            received = event_rx.recv() => return Some(received),
            changed = closed_rx.changed() => {
                if changed.is_err() || *closed_rx.borrow() {
                    return None;
                }
            }
        }
    }
}

/// Whether a remote server's event is re-emitted locally. `factory-updated`
/// names one of the remote machine's factories, which this app's factory
/// views would try to load as a local one.
fn relayed_from_remotes(event: &str) -> bool {
    event != "factory-updated"
}

/// Event emitted on the local bus when some of a connection's events were
/// lost (by this forwarder or by the server). The frontend resyncs that
/// connection's state from snapshots.
pub const REMOTE_EVENTS_LOST_EVENT: &str = "remote-events-lost";

fn notify_events_lost(app: &AppHandle, connection_id: &str) {
    let _ = app.emit(
        REMOTE_EVENTS_LOST_EVENT,
        serde_json::json!({ "connection_id": connection_id }),
    );
}

fn tag_remote_payload(mut payload: serde_json::Value, connection_id: &str) -> serde_json::Value {
    if let Some(obj) = payload.as_object_mut() {
        // The authenticated connection owns the event and its response route.
        obj.insert("remote_connection_id".into(), connection_id.into());
    }
    payload
}

/// Server discovered via mDNS on the local network.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredServer {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub cert_fingerprint_prefix: String,
    pub is_paired: bool,
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_remote_machines_factory_updates_stay_off_the_local_bus() {
        assert!(!super::relayed_from_remotes("factory-updated"));
        assert!(super::relayed_from_remotes("agent-stream"));
        let src = include_str!("remote.rs");
        let forward = &src[src.find("async fn forward_remote_events(").unwrap()..];
        let skip = forward
            .find("Ok(event) if !relayed_from_remotes(&event.event) => {}")
            .expect("the forwarder skips them");
        assert!(skip < forward.find("app.emit(&event.event, payload)").unwrap());
    }

    /// The transport queues `relay-session-ended` and then closes, so both
    /// are often ready at once. An unordered select would drop the reason
    /// at random, so this runs often enough to catch one.
    #[tokio::test]
    async fn queued_events_are_read_before_the_close() {
        for _ in 0..64 {
            let (events, mut event_rx) = broadcast::channel(4);
            let (closed, mut closed_rx) = tokio::sync::watch::channel(false);
            let ended = claudette::transport::ServerEvent {
                event: "relay-session-ended".into(),
                payload: json!({"reason": "device_revoked"}),
            };
            events.send(ended).unwrap();
            closed.send(true).unwrap();
            let first = next_event(&mut event_rx, &mut closed_rx).await;
            let first = first.expect("the event comes first").unwrap();
            assert_eq!(first.event, "relay-session-ended");
            assert!(next_event(&mut event_rx, &mut closed_rx).await.is_none());
        }
    }

    use super::*;
    use serde_json::json;

    /// A transport that answers every call with `reply` and counts closes.
    struct Scripted {
        reply: Result<serde_json::Value, String>,
        closes: std::sync::atomic::AtomicUsize,
        events: broadcast::Sender<claudette::transport::ServerEvent>,
        closed: tokio::sync::watch::Sender<bool>,
    }

    impl Scripted {
        fn new(reply: Result<serde_json::Value, String>) -> Self {
            Self {
                reply,
                closes: Default::default(),
                events: broadcast::channel(1).0,
                closed: tokio::sync::watch::channel(false).0,
            }
        }
    }

    #[async_trait::async_trait]
    impl Transport for Scripted {
        async fn send(&self, _request: serde_json::Value) -> Result<serde_json::Value, String> {
            self.reply.clone()
        }
        fn event_stream(&self) -> broadcast::Receiver<claudette::transport::ServerEvent> {
            self.events.subscribe()
        }
        async fn close(&self) -> Result<(), String> {
            self.closes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn is_connected(&self) -> bool {
            true
        }
        fn closed(&self) -> tokio::sync::watch::Receiver<bool> {
            self.closed.subscribe()
        }
    }

    #[tokio::test]
    async fn a_failed_first_call_closes_the_transport() {
        use std::sync::atomic::Ordering::SeqCst;
        let rpc_error = Scripted::new(Ok(json!({"id": 1, "error": {"message": "denied"}})));
        let err = load_initial_data_or_close(&rpc_error).await.unwrap_err();
        assert_eq!(err, "denied");
        assert_eq!(rpc_error.closes.load(SeqCst), 1);

        let broken = Scripted::new(Err("pipe closed".into()));
        assert!(load_initial_data_or_close(&broken).await.is_err());
        assert_eq!(broken.closes.load(SeqCst), 1);

        let fine = Scripted::new(Ok(json!({"id": 1, "result": {"repos": []}})));
        let data = load_initial_data_or_close(&fine).await.unwrap();
        assert_eq!(data, json!({"repos": []}));
        assert_eq!(fine.closes.load(SeqCst), 0, "a loaded session stays open");
    }

    #[test]
    fn empty_advertised_fingerprint_never_counts_as_paired() {
        let saved = vec!["abcdef".to_string()];
        assert!(fingerprint_matches_any("abc", &saved));
        assert!(!fingerprint_matches_any("", &saved));
        assert!(!fingerprint_matches_any("zzz", &saved));
    }

    #[test]
    fn rpc_result_returns_result_value() {
        assert_eq!(
            rpc_result(json!({"id": 1, "result": {"ok": true}})).unwrap(),
            json!({"ok": true})
        );
    }

    #[test]
    fn rpc_result_surfaces_server_error_message() {
        let err =
            rpc_result(json!({"id": 1, "error": {"code": -1, "message": "Unknown method: x"}}))
                .unwrap_err();
        assert_eq!(err, "Unknown method: x");
    }

    #[test]
    fn rpc_result_missing_result_is_null() {
        assert_eq!(
            rpc_result(json!({"id": 1})).unwrap(),
            serde_json::Value::Null
        );
    }

    #[test]
    fn tag_remote_payload_adds_connection_id_to_objects_only() {
        assert_eq!(
            tag_remote_payload(json!({"a": 1}), "c1"),
            json!({"a": 1, "remote_connection_id": "c1"})
        );
        assert_eq!(
            tag_remote_payload(json!({"remote_connection_id": "other"}), "c1"),
            json!({"remote_connection_id": "c1"})
        );
        assert_eq!(tag_remote_payload(json!("x"), "c1"), json!("x"));
    }
}
