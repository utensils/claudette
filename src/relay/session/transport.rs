//! [`RelayTransport`]: the guest's [`Transport`] over a relayed session.
//!
//! It carries the unchanged JSON-RPC envelope (§10.4) and behaves like
//! [`crate::transport::ws::WebSocketTransport`]: request ids, a request
//! backstop, events on a broadcast channel, the `-3` error for requests
//! outstanding when the session ends, and a `closed` watch.
//!
//! The host's `session_ended` and `role_changed` controls are surfaced as
//! the events a direct transport carries for them (§11.5), so a client
//! handles both transports alike.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot, watch};
use uuid::Uuid;

use super::engine::{Inbound, SecureChannel};
use super::{ROLE_CHANGED_EVENT, SESSION_ENDED_EVENT};
use crate::remote_access::Role;
use crate::transport::{ServerEvent, Transport};

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

/// A guest's connection to a host through the relay.
pub struct RelayTransport {
    channel: SecureChannel,
    pending: Pending,
    next_id: AtomicU64,
    request_timeout: Duration,
    event_tx: broadcast::Sender<ServerEvent>,
    connected: Arc<AtomicBool>,
    closed_rx: watch::Receiver<bool>,
    session_id: Uuid,
    resumed: bool,
    server_name: String,
    role: watch::Receiver<Option<Role>>,
    ended_reason: Arc<std::sync::Mutex<Option<String>>>,
    reader: tokio::task::JoinHandle<()>,
}

impl Drop for RelayTransport {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl std::fmt::Debug for RelayTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayTransport")
            .field("session_id", &self.session_id)
            .field("server_name", &self.server_name)
            .finish_non_exhaustive()
    }
}

impl RelayTransport {
    /// Wrap a session whose hellos were exchanged. `host_hello` is the
    /// host's hello.
    pub(crate) fn new(
        channel: SecureChannel,
        inbound: mpsc::Receiver<Inbound>,
        host_hello: &Value,
        session_id: Uuid,
        request_timeout: Duration,
    ) -> Self {
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let (event_tx, _) = broadcast::channel(256);
        let connected = Arc::new(AtomicBool::new(true));
        let (closed_tx, closed_rx) = watch::channel(false);
        let role = host_hello
            .get("role")
            .and_then(Value::as_str)
            .and_then(|r| r.parse::<Role>().ok());
        let (role_tx, role_rx) = watch::channel(role);
        let ended_reason = Arc::new(std::sync::Mutex::new(None));
        let reader = tokio::spawn(read_loop(ReadLoop {
            channel: channel.clone(),
            inbound,
            pending: Arc::clone(&pending),
            event_tx: event_tx.clone(),
            connected: Arc::clone(&connected),
            closed_tx,
            role_tx,
            ended_reason: Arc::clone(&ended_reason),
        }));
        Self {
            channel,
            pending,
            next_id: AtomicU64::new(1),
            request_timeout,
            event_tx,
            connected,
            closed_rx,
            session_id,
            resumed: host_hello.get("resumed").and_then(Value::as_bool) == Some(true),
            server_name: host_hello
                .get("server_name")
                .and_then(Value::as_str)
                .unwrap_or("Unknown")
                .to_string(),
            role: role_rx,
            ended_reason,
            reader,
        }
    }

    /// The logical session id: pass it as `resume_session_id` to resume
    /// within the host's grace period after this transport drops.
    pub fn session_id(&self) -> Uuid {
        self.session_id
    }

    /// Whether the host resumed an existing logical session.
    pub fn resumed(&self) -> bool {
        self.resumed
    }

    /// The host's self-asserted name (for logs; show the verified device
    /// name from the log instead).
    pub fn server_name(&self) -> &str {
        &self.server_name
    }

    /// The role the host says this device holds (informational; the host
    /// enforces it).
    pub fn role(&self) -> watch::Receiver<Option<Role>> {
        self.role.clone()
    }

    /// The `session_ended` reason, once the host ended the session.
    pub fn ended_reason(&self) -> Option<String> {
        self.ended_reason.lock().ok().and_then(|g| g.clone())
    }
}

struct ReadLoop {
    channel: SecureChannel,
    inbound: mpsc::Receiver<Inbound>,
    pending: Pending,
    event_tx: broadcast::Sender<ServerEvent>,
    connected: Arc<AtomicBool>,
    closed_tx: watch::Sender<bool>,
    role_tx: watch::Sender<Option<Role>>,
    ended_reason: Arc<std::sync::Mutex<Option<String>>>,
}

async fn read_loop(mut l: ReadLoop) {
    while let Some(msg) = l.inbound.recv().await {
        match msg {
            Inbound::Message(value) => {
                if let Some(id) = value.get("id").filter(|v| !v.is_null()) {
                    if let Some(id) = id.as_u64()
                        && let Some(tx) = l.pending.lock().await.remove(&id)
                    {
                        let _ = tx.send(value);
                    }
                } else if value.get("event").is_some()
                    && let Ok(event) = serde_json::from_value::<ServerEvent>(value)
                {
                    let _ = l.event_tx.send(event);
                }
            }
            Inbound::Control(c) => match c.get("type").and_then(Value::as_str) {
                Some("role_changed") => {
                    let role = c.get("role").and_then(Value::as_str).unwrap_or_default();
                    if let Ok(r) = role.parse::<Role>() {
                        let _ = l.role_tx.send(Some(r));
                    }
                    let _ = l.event_tx.send(ServerEvent {
                        event: ROLE_CHANGED_EVENT.into(),
                        payload: json!({"role": role}),
                    });
                }
                Some("session_ended") => {
                    let reason = c
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("ended_by_host")
                        .to_string();
                    if let Ok(mut g) = l.ended_reason.lock() {
                        *g = Some(reason.clone());
                    }
                    let _ = l.event_tx.send(ServerEvent {
                        event: SESSION_ENDED_EVENT.into(),
                        payload: json!({"reason": reason}),
                    });
                    l.channel.close().await;
                }
                Some("error") => {
                    let code = c.get("code").and_then(Value::as_str).unwrap_or("");
                    tracing::warn!(target: "claudette::relay", code, "host reported a session error");
                }
                // `transport_moved`, `direct_candidates` (#1120) and
                // unknown types are ignored here.
                _ => {}
            },
        }
    }
    l.connected.store(false, Ordering::Relaxed);
    let mut pending = l.pending.lock().await;
    for (_, tx) in pending.drain() {
        let _ = tx.send(json!({
            "error": {
                "code": -3,
                "message": "Connection closed before the server responded; \
                            the request may still have completed"
            }
        }));
    }
    drop(pending);
    let _ = l.closed_tx.send(true);
}

#[async_trait::async_trait]
impl Transport for RelayTransport {
    async fn send(&self, request: Value) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut req = request;
        if let Some(obj) = req.as_object_mut() {
            obj.insert("id".to_string(), json!(id));
        }
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().await;
            // Under the lock the reader drains with, after clearing
            // `connected`: a request is either drained or refused.
            if !self.connected.load(Ordering::Relaxed) {
                return Err("Connection closed".to_string());
            }
            pending.insert(id, tx);
        }
        if let Err(e) = self.channel.send_json(&req).await {
            self.pending.lock().await.remove(&id);
            return Err(format!("Failed to send: {e}"));
        }
        match tokio::time::timeout(self.request_timeout, rx).await {
            Ok(response) => response.map_err(|_| "Response channel closed".to_string()),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(format!(
                    "No response from the server within {}s; it may still have \
                     completed the request",
                    self.request_timeout.as_secs()
                ))
            }
        }
    }

    fn event_stream(&self) -> broadcast::Receiver<ServerEvent> {
        self.event_tx.subscribe()
    }

    async fn close(&self) -> Result<(), String> {
        self.channel.close().await;
        self.connected.store(false, Ordering::Relaxed);
        Ok(())
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    fn closed(&self) -> watch::Receiver<bool> {
        self.closed_rx.clone()
    }
}
