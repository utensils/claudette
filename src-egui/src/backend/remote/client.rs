//! The remote client: live connections to other machines, pairing,
//! saved-session reconnects, revocation and forwarded calls.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{RwLock, broadcast};

use claudette::transport::ws::WebSocketTransport;
use claudette::transport::{CONNECTION_CLOSED_CODE, ServerEvent, Transport};

use super::{RemoteUpdate, SavedRemote, emit, feed::Feed, rpc_result, track};
use crate::backend::Worker;

/// How long removing a server may spend revoking its session.
const REVOKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Why a call has no result. A command on a link that dropped may already
/// have taken effect, so the two are never treated alike.
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    /// The machine refused it, or it was never sent.
    Rejected(String),
    /// No answer: it may or may not have happened.
    Lost(String),
}

impl CallError {
    pub fn into_message(self) -> String {
        match self {
            Self::Rejected(e) | Self::Lost(e) => e,
        }
    }
}

struct Conn {
    id: String,
    transport: Arc<WebSocketTransport>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
pub struct Manager {
    conns: RwLock<Vec<Conn>>,
}

pub fn manager() -> &'static Manager {
    static M: OnceLock<Manager> = OnceLock::new();
    M.get_or_init(Manager::default)
}

impl Manager {
    /// `connected` reaches the UI before the machine's events do, and
    /// after calls to it can be made.
    async fn add(
        &'static self,
        w: &Worker,
        id: String,
        transport: WebSocketTransport,
        events: broadcast::Receiver<ServerEvent>,
        connected: RemoteUpdate,
    ) {
        let mut conns = self.conns.write().await;
        if let Some(i) = conns.iter().position(|c| c.id == id) {
            let old = conns.remove(i);
            old.task.abort();
            let _ = old.transport.close().await;
        }
        let transport = Arc::new(transport);
        let task = tokio::spawn(forward(
            w.clone(),
            id.clone(),
            transport.clone(),
            events,
            connected,
        ));
        conns.push(Conn {
            id,
            transport,
            task,
        });
    }

    pub async fn active(&self) -> Vec<String> {
        self.conns
            .read()
            .await
            .iter()
            .map(|c| c.id.clone())
            .collect()
    }

    pub(super) async fn transport(&self, id: &str) -> Option<Arc<WebSocketTransport>> {
        self.conns
            .read()
            .await
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.transport.clone())
    }

    /// One JSON-RPC call on a live connection.
    pub async fn call(&self, id: &str, method: &str, params: Value) -> Result<Value, CallError> {
        let transport = self.transport(id).await.ok_or_else(|| {
            CallError::Rejected("The paired machine is not connected".to_string())
        })?;
        let response = transport
            .send(json!({ "method": method, "params": params }))
            .await
            .map_err(CallError::Lost)?;
        outcome(response)
    }

    /// Take a connection out without closing it (revocation reuses it).
    async fn take(&self, id: &str) -> Option<Arc<WebSocketTransport>> {
        let mut conns = self.conns.write().await;
        let i = conns.iter().position(|c| c.id == id)?;
        let conn = conns.remove(i);
        conn.task.abort();
        Some(conn.transport)
    }

    pub async fn remove(&self, id: &str) {
        if let Some(t) = self.take(id).await {
            let _ = t.close().await;
        }
    }

    async fn remove_if_same(&self, id: &str, transport: &Arc<WebSocketTransport>) -> bool {
        let mut conns = self.conns.write().await;
        match conns
            .iter()
            .position(|c| c.id == id && Arc::ptr_eq(&c.transport, transport))
        {
            Some(i) => {
                conns.remove(i);
                true
            }
            None => false,
        }
    }
}

/// An answer the transport made up for a closed link says nothing about
/// what the host did with the request.
pub(super) fn outcome(response: Value) -> Result<Value, CallError> {
    let lost =
        response.get("id").is_none() && response["error"]["code"] == json!(CONNECTION_CLOSED_CODE);
    rpc_result(response).map_err(if lost {
        CallError::Lost
    } else {
        CallError::Rejected
    })
}

/// Relay followed server events to the UI until the link drops.
async fn forward(
    w: Worker,
    id: String,
    transport: Arc<WebSocketTransport>,
    mut events: broadcast::Receiver<ServerEvent>,
    connected: RemoteUpdate,
) {
    let mut closed = transport.closed();
    let mut feed = Feed::new(&id);
    emit(&w, connected);
    loop {
        tokio::select! {
            received = events.recv() => match received {
                Ok(ev) => {
                    for event in feed.translate(&ev.event, ev.payload) {
                        w.emitter.emit_paired(event);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    track::state().doubt(&id);
                    emit(&w, RemoteUpdate::Resync(id.clone()));
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            changed = closed.changed() => {
                if changed.is_err() || *closed.borrow() {
                    break;
                }
            }
        }
    }
    track::state().forget(&id);
    tracing::info!(target: "claudette::remote", connection_id = %id, "event stream ended");
    if manager().remove_if_same(&id, &transport).await {
        emit(&w, RemoteUpdate::Disconnected { id, lost: true });
    }
}

pub async fn publish_saved(w: &Worker) {
    let saved = crate::backend::with_db(w, |db| {
        db.list_remote_connections().map_err(|e| e.to_string())
    })
    .await;
    match saved {
        Ok(list) => emit(
            w,
            RemoteUpdate::Saved(list.into_iter().map(SavedRemote::from).collect()),
        ),
        Err(error) => emit(w, RemoteUpdate::Failed { id: None, error }),
    }
}

fn hostname() -> String {
    gethostname::gethostname().to_string_lossy().to_string()
}

/// First contact: read the certificate without sending the token.
pub async fn probe(w: &Worker, host: String, port: u16, token: String, advertised: Option<String>) {
    let result = match WebSocketTransport::connect(&host, port, None).await {
        Ok(r) => {
            let _ = r.transport.close().await;
            r.cert_fingerprint
        }
        Err(error) => return emit(w, RemoteUpdate::Failed { id: None, error }),
    };
    let advertised = advertised.filter(|p| !p.is_empty());
    if let Some(prefix) = &advertised
        && !result.starts_with(prefix.as_str())
    {
        return emit(
            w,
            RemoteUpdate::Failed {
                id: None,
                error: format!(
                    "The server's certificate ({}) doesn't match the one it advertised on the \
                     network ({prefix}). Not sending the pairing token.",
                    &result[..result.len().min(16)]
                ),
            },
        );
    }
    // Re-pairing a machine whose pinned certificate is unchanged needs no
    // second confirmation.
    let (h, fp) = (host.clone(), result.clone());
    let known = crate::backend::with_db(w, move |db| {
        Ok(db
            .list_remote_connections()
            .map_err(|e| e.to_string())?
            .into_iter()
            .any(|c| c.host == h && c.port == port && c.cert_fingerprint.as_deref() == Some(&fp)))
    })
    .await
    .unwrap_or(false);
    if known {
        return pair(w, host, port, token, result).await;
    }
    emit(
        w,
        RemoteUpdate::ConfirmTrust {
            host,
            port,
            token,
            matches_advertised: advertised.is_some(),
            fingerprint: result,
        },
    );
}

/// `pair_with_server` with the trusted certificate pinned.
pub async fn pair(w: &Worker, host: String, port: u16, token: String, fingerprint: String) {
    if let Err(error) = pair_inner(w, host, port, token, fingerprint).await {
        emit(w, RemoteUpdate::Failed { id: None, error });
    }
}

async fn pair_inner(
    w: &Worker,
    host: String,
    port: u16,
    token: String,
    fingerprint: String,
) -> Result<(), String> {
    let result = WebSocketTransport::connect(&host, port, Some(&fingerprint)).await?;
    let transport = result.transport;
    let auth = match transport.authenticate_pairing(&token, &hostname()).await {
        Ok(a) => a,
        Err(e) => {
            let _ = transport.close().await;
            return Err(e);
        }
    };
    let Some(session_token) = auth.session_token.clone() else {
        let _ = transport.close().await;
        return Err("Server did not issue a session token".into());
    };
    let name = auth.server_name.clone();
    let (h, fp) = (host.clone(), fingerprint.clone());
    let id = crate::backend::with_db(w, move |db| {
        let existing = db
            .list_remote_connections()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|c| c.host == h && c.port == port);
        match existing {
            Some(c) => {
                db.update_remote_connection_session(&c.id, &session_token, &fp)
                    .map_err(|e| e.to_string())?;
                db.rename_remote_connection(&c.id, &name)
                    .map_err(|e| e.to_string())?;
                Ok(c.id)
            }
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                db.insert_remote_connection(&claudette::model::RemoteConnection {
                    id: id.clone(),
                    name,
                    host: h,
                    port,
                    session_token: Some(session_token),
                    cert_fingerprint: Some(fp),
                    // A server you just paired with is one you want back
                    // on the next launch.
                    auto_connect: true,
                    created_at: String::new(),
                })
                .map_err(|e| e.to_string())?;
                Ok(id)
            }
        }
    })
    .await;
    let id = match id {
        Ok(id) => id,
        Err(e) => {
            let _ = transport.close().await;
            return Err(e);
        }
    };
    finish_connect(w, id, auth.server_name, transport).await;
    publish_saved(w).await;
    Ok(())
}

/// Load the remote's data, then hand the transport to the manager.
async fn finish_connect(w: &Worker, id: String, name: String, transport: WebSocketTransport) {
    // Changes made while the data loads are applied on top of it.
    let events = transport.event_stream();
    let initial = transport
        .send(json!({ "method": "load_initial_data", "params": {} }))
        .await
        .and_then(rpc_result);
    match initial {
        Ok(initial_data) => {
            let connected = RemoteUpdate::Connected {
                id: id.clone(),
                name,
                initial_data,
            };
            manager().add(w, id, transport, events, connected).await;
        }
        Err(error) => {
            let _ = transport.close().await;
            emit(
                w,
                RemoteUpdate::Failed {
                    id: Some(id),
                    error,
                },
            );
        }
    }
}

/// `connect_remote`: the saved session over the pinned certificate.
pub async fn connect_saved(w: &Worker, id: String) {
    if let Err(error) = connect_saved_inner(w, id.clone()).await {
        emit(
            w,
            RemoteUpdate::Failed {
                id: Some(id),
                error,
            },
        );
    }
}

async fn connect_saved_inner(w: &Worker, id: String) -> Result<(), String> {
    let key = id.clone();
    let conn = crate::backend::with_db(w, move |db| {
        db.get_remote_connection(&key)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Remote connection not found".to_string())
    })
    .await?;
    let token = conn
        .session_token
        .clone()
        .ok_or("No session token — pair again")?;
    let fp = conn
        .cert_fingerprint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("No pinned certificate for this server — pair again")?;
    let result = WebSocketTransport::connect(&conn.host, conn.port, Some(fp)).await?;
    let transport = result.transport;
    let auth = match transport.authenticate_session(&token).await {
        Ok(a) => a,
        Err(e) => {
            let _ = transport.close().await;
            return Err(e);
        }
    };
    finish_connect(w, id, auth.server_name, transport).await;
    Ok(())
}

/// Let the desktop schedule the first connection and subsequent retries
/// together so a manual disconnect can cancel both.
pub async fn auto_connect(w: &Worker) {
    let saved = crate::backend::with_db(w, |db| {
        db.list_remote_connections().map_err(|e| e.to_string())
    })
    .await;
    let Ok(saved) = saved else {
        return;
    };
    let live = manager().active().await;
    let ids = saved
        .iter()
        .filter(|c| c.auto_connect && c.session_token.is_some() && !live.contains(&c.id))
        .map(|c| c.id.clone())
        .collect();
    emit(
        w,
        RemoteUpdate::Saved(saved.into_iter().map(SavedRemote::from).collect()),
    );
    emit(w, RemoteUpdate::AutoConnect(ids));
}

/// `remove_remote_connection`: revoke (bounded), close, forget.
pub async fn remove(w: &Worker, id: String) {
    let key = id.clone();
    let conn = crate::backend::with_db(w, move |db| {
        db.get_remote_connection(&key).map_err(|e| e.to_string())
    })
    .await;
    let revoke = match conn {
        Ok(Some(conn)) => revoke_saved_session(&conn).await,
        Ok(None) => Ok(()),
        Err(e) => Err(e),
    };
    manager().remove(&id).await;
    let key = id.clone();
    let deleted = crate::backend::with_db(w, move |db| {
        db.delete_remote_connection(&key).map_err(|e| e.to_string())
    })
    .await;
    match deleted {
        Ok(()) => emit(
            w,
            RemoteUpdate::Removed {
                id,
                revoke_error: revoke.err(),
            },
        ),
        Err(error) => emit(
            w,
            RemoteUpdate::Failed {
                id: Some(id),
                error,
            },
        ),
    }
    publish_saved(w).await;
}

/// Revoke this device's session over the live link, or a short pinned one.
async fn revoke_saved_session(conn: &claudette::model::RemoteConnection) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + REVOKE_TIMEOUT;
    let timed_out = || "timed out".to_string();
    let transport = match manager().take(&conn.id).await {
        Some(live) => live,
        None => {
            let token = conn
                .session_token
                .as_deref()
                .ok_or("no saved session to revoke")?;
            let fp = conn
                .cert_fingerprint
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("no pinned certificate for this server")?;
            let t = tokio::time::timeout_at(
                deadline,
                WebSocketTransport::connect(&conn.host, conn.port, Some(fp)),
            )
            .await
            .map_err(|_| timed_out())??
            .transport;
            let t = Arc::new(t);
            if let Err(e) = tokio::time::timeout_at(deadline, t.authenticate_session(token))
                .await
                .map_err(|_| timed_out())
                .and_then(|r| r.map(|_| ()))
            {
                let _ = t.close().await;
                return Err(e);
            }
            t
        }
    };
    let result = tokio::time::timeout_at(deadline, async {
        let response = transport
            .send(json!({ "method": "revoke_session", "params": {} }))
            .await?;
        let result = rpc_result(response)?;
        if result.get("revoked").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err("the server no longer had this session".to_string())
        }
    })
    .await
    .unwrap_or_else(|_| Err(timed_out()));
    let _ = transport.close().await;
    result
}
