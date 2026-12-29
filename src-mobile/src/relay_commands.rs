//! Tauri commands for the relay (#1122). Thin: each resolves the app's
//! relay database and calls [`crate::relay::RelayState`]; what they do to
//! the connection registry is in plain functions below so it is tested
//! without a Tauri runtime.

use std::path::PathBuf;
use std::sync::Arc;

use claudette::relay::OwnDevice;
use claudette::relay::push::PushRegistration;
use claudette::transport::Transport;
use serde::Serialize;
use tauri::{Emitter, Manager};
use tokio::task::JoinHandle;

use crate::commands::spawn_event_forwarder;
use crate::relay::{
    EnrolInput, EnrolProgress, EnrolStarted, RelayState, RelayStatus, Scanned, SignInProgress,
    SignInStarted, classify, relay_db_path,
};
use crate::relay_push;
use crate::state::{Connection, ConnectionManager, Route};

fn db_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| format!("app_local_data_dir: {e}"))?;
    relay_db_path(&dir)
}

fn device_name() -> String {
    gethostname::gethostname().to_string_lossy().to_string()
}

/// `"pairing"`, `"relay_enrolment"` or `"unknown"`: which flow a scanned
/// QR code belongs to.
#[tauri::command]
pub fn classify_scan(content: String) -> &'static str {
    match classify(&content) {
        Scanned::Pairing => "pairing",
        Scanned::RelayEnrolment => "relay_enrolment",
        Scanned::Unknown => "unknown",
    }
}

/// Database only; safe on every screen mount.
#[tauri::command]
pub fn relay_status(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<RelayStatus, String> {
    relay.status(&db_path(&app)?)
}

/// Redeem an enrolment link (`code` absent) or a relay URL plus code.
/// Refused on an enrolled phone unless `replace` (remove the relay from
/// this phone first).
#[tauri::command]
pub async fn relay_begin_enrol(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    link_or_url: String,
    code: Option<String>,
    replace: Option<bool>,
) -> Result<EnrolStarted, String> {
    let input = EnrolInput::parse(&link_or_url, code.as_deref())?;
    relay
        .begin_enrol(
            &db_path(&app)?,
            input,
            &device_name(),
            replace.unwrap_or(false),
        )
        .await
}

#[tauri::command]
pub async fn relay_poll_enrol(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<EnrolProgress, String> {
    Ok(relay.poll_enrol(&db_path(&app)?).await)
}

#[tauri::command]
pub async fn relay_confirm_enrol(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    matches: bool,
) -> Result<EnrolProgress, String> {
    Ok(relay.confirm_enrol(&db_path(&app)?, matches).await)
}

#[tauri::command]
pub async fn relay_start_sign_in(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    relay_url: String,
    replace: Option<bool>,
) -> Result<SignInStarted, String> {
    relay
        .start_sign_in(
            &db_path(&app)?,
            &relay_url,
            &device_name(),
            replace.unwrap_or(false),
        )
        .await
}

#[tauri::command]
pub async fn relay_poll_sign_in(
    relay: tauri::State<'_, RelayState>,
) -> Result<SignInProgress, String> {
    Ok(relay.poll_sign_in(&device_name()).await)
}

#[tauri::command]
pub async fn relay_cancel(relay: tauri::State<'_, RelayState>) -> Result<(), String> {
    relay.cancel().await;
    Ok(())
}

/// The account's desktops and servers, with presence.
#[tauri::command]
pub async fn relay_devices(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<Vec<OwnDevice>, String> {
    relay.devices(&db_path(&app)?).await
}

/// What the webview navigates with after a relayed connect: the same
/// `{id, name}` the screens read from a saved direct connection.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ActiveConnection {
    pub id: String,
    pub name: String,
}

/// Connection id of a relayed session to `device_id`.
pub fn relay_connection_id(device_id: &str) -> String {
    format!("relay:{device_id}")
}

/// Register a relayed session to `device_id` under
/// [`relay_connection_id`], closing a previous session to the same
/// device.
pub async fn register_relayed(
    manager: &ConnectionManager,
    device_id: &str,
    origin: String,
    name: String,
    transport: Arc<dyn Transport>,
    forwarder: impl FnOnce(String, Arc<dyn Transport>) -> Option<JoinHandle<()>>,
) -> ActiveConnection {
    let id = relay_connection_id(device_id);
    if let Some(old) = manager.remove(&id).await
        && let Err(e) = old.transport.close().await
    {
        tracing::warn!(target: "claudette::mobile", error = %e, "close prior relayed session");
    }
    let event_forwarder = forwarder(id.clone(), Arc::clone(&transport));
    manager
        .insert(Connection {
            id: id.clone(),
            route: Route::Relay {
                origin,
                device_id: device_id.to_string(),
            },
            server_name: name.clone(),
            transport,
            event_forwarder,
        })
        .await;
    ActiveConnection { id, name }
}

/// Close and drop every relayed connection; direct ones are untouched.
pub async fn close_relayed(manager: &ConnectionManager) {
    for conn in manager.list().await {
        if matches!(conn.route, Route::Relay { .. })
            && let Some(c) = manager.remove(&conn.id).await
        {
            let _ = c.transport.close().await;
        }
    }
}

/// Close and drop one live connection without forgetting anything saved.
pub async fn disconnect_connection(manager: &ConnectionManager, id: &str) -> Result<(), String> {
    if let Some(conn) = manager.remove(id).await {
        conn.transport.close().await?;
    }
    Ok(())
}

/// Open a relayed session to `device_id` and register it like a direct
/// connection, so `send_rpc` and events work unchanged.
#[tauri::command]
pub async fn relay_connect(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
    device_id: String,
) -> Result<ActiveConnection, String> {
    let path = db_path(&app)?;
    open_relayed(&app, &relay, &manager, &path, &device_id).await
}

async fn open_relayed(
    app: &tauri::AppHandle,
    relay: &RelayState,
    manager: &ConnectionManager,
    path: &std::path::Path,
    device_id: &str,
) -> Result<ActiveConnection, String> {
    let (transport, device) = relay.open(path, device_id, &device_name()).await?;
    // The machine a push wake reopens (#1132).
    if let Err(e) = relay_push::remember_host(path, device_id) {
        tracing::warn!(target: "claudette::mobile", error = %e, "could not remember the relayed machine");
    }
    let origin = relay.status(path)?.relay_url.unwrap_or_default();
    let handle = app.clone();
    Ok(register_relayed(
        manager,
        device_id,
        origin,
        device.name,
        Arc::new(transport),
        move |id, t| Some(spawn_event_forwarder(handle, id, t)),
    )
    .await)
}

/// Turn push wake-ups on, after the user asked and the platform granted
/// notification permission: register the platform token (from the native
/// layer) with the relay. `platform` is `apns` or `fcm`; `environment`
/// (`production` or `sandbox`) applies to APNs only.
#[tauri::command]
pub async fn relay_push_enable(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    platform: String,
    token: String,
    environment: Option<String>,
) -> Result<(), String> {
    let registration = PushRegistration::parse(&platform, &token, environment.as_deref())?;
    relay.enable_push(&db_path(&app)?, &registration).await
}

/// Turn push wake-ups off.
#[tauri::command]
pub async fn relay_push_disable(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<(), String> {
    relay.disable_push(&db_path(&app)?).await
}

/// The event the webview gets after a wake reopened a machine:
/// `ActiveConnection`, so it can show that machine and fetch.
pub const RELAY_WOKEN_EVENT: &str = "relay-woken";

/// A push wake arrived (called by the native layer). Connects to the relay
/// and reopens the machine used last if it is online; the webview then
/// fetches as on any connect. Nothing happens when wake-ups are off or the
/// relay is off.
#[tauri::command]
pub async fn relay_push_wake(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
) -> Result<Option<ActiveConnection>, String> {
    let path = db_path(&app)?;
    let Some(host) = relay.on_wake(&path).await? else {
        return Ok(None);
    };
    let id = relay_connection_id(&host.device_id);
    let active = if manager.get(&id).await.is_some() {
        ActiveConnection {
            id,
            name: host.name,
        }
    } else {
        open_relayed(&app, &relay, &manager, &path, &host.device_id).await?
    };
    let _ = app.emit(RELAY_WOKEN_EVENT, &active);
    Ok(Some(active))
}

/// End a live connection without forgetting anything.
#[tauri::command]
pub async fn disconnect(
    manager: tauri::State<'_, ConnectionManager>,
    id: String,
) -> Result<(), String> {
    disconnect_connection(&manager, &id).await
}

/// Turn the relay off on this phone; live relayed sessions end. The
/// enrolment stays ([`RelayState::turn_off`]).
#[tauri::command]
pub async fn relay_turn_off(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
) -> Result<(), String> {
    let path = db_path(&app)?;
    // Unregister first, while the relay is still reachable (#1132).
    relay.disable_push(&path).await?;
    close_relayed(&manager).await;
    relay.turn_off(&path).await
}

/// Turn the relay back on for an enrolled phone.
#[tauri::command]
pub fn relay_turn_on(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<(), String> {
    relay.turn_on(&db_path(&app)?)
}

/// Remove the relay from this phone so it can be added again
/// ([`RelayState::reset`]); live relayed sessions end.
#[tauri::command]
pub async fn relay_reset(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
) -> Result<(), String> {
    let path = db_path(&app)?;
    // Unregister first, while this phone's key still exists (#1132).
    relay.disable_push(&path).await?;
    close_relayed(&manager).await;
    relay.reset(&path).await
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use claudette::transport::ServerEvent;
    use tokio::sync::{broadcast, watch};

    use super::*;

    /// A transport that counts `close` calls.
    struct Counting {
        closes: Arc<AtomicUsize>,
        events: broadcast::Sender<ServerEvent>,
        closed: watch::Sender<bool>,
    }

    fn transport() -> (Arc<dyn Transport>, Arc<AtomicUsize>) {
        let closes = Arc::new(AtomicUsize::new(0));
        let t = Counting {
            closes: Arc::clone(&closes),
            events: broadcast::channel(4).0,
            closed: watch::channel(false).0,
        };
        (Arc::new(t), closes)
    }

    #[async_trait::async_trait]
    impl Transport for Counting {
        async fn send(&self, _request: serde_json::Value) -> Result<serde_json::Value, String> {
            Ok(serde_json::Value::Null)
        }
        fn event_stream(&self) -> broadcast::Receiver<ServerEvent> {
            self.events.subscribe()
        }
        async fn close(&self) -> Result<(), String> {
            self.closes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn is_connected(&self) -> bool {
            true
        }
        fn closed(&self) -> watch::Receiver<bool> {
            self.closed.subscribe()
        }
    }

    async fn direct(manager: &ConnectionManager, id: &str) -> Arc<AtomicUsize> {
        let (t, closes) = transport();
        manager
            .insert(Connection {
                id: id.into(),
                route: Route::Direct {
                    host: "mac.local".into(),
                    port: 7683,
                    fingerprint: "fp".into(),
                },
                server_name: "Mac".into(),
                transport: t,
                event_forwarder: None,
            })
            .await;
        closes
    }

    #[tokio::test]
    async fn a_relayed_session_registers_under_its_device_id() {
        let manager = ConnectionManager::default();
        let (t, first) = transport();
        let mut forwarded = None;
        let active = register_relayed(
            &manager,
            "DEV",
            "https://relay.example.com".into(),
            "Mac".into(),
            t,
            |id, _| {
                forwarded = Some(id);
                None
            },
        )
        .await;
        assert_eq!(
            active,
            ActiveConnection {
                id: "relay:DEV".into(),
                name: "Mac".into()
            }
        );
        assert_eq!(forwarded.as_deref(), Some("relay:DEV"));
        let conn = manager.get("relay:DEV").await.unwrap();
        assert_eq!(
            conn.route,
            Route::Relay {
                origin: "https://relay.example.com".into(),
                device_id: "DEV".into()
            }
        );

        // Connecting again replaces and closes the previous session.
        let (t2, _) = transport();
        register_relayed(&manager, "DEV", String::new(), "Mac".into(), t2, |_, _| {
            None
        })
        .await;
        assert_eq!(first.load(Ordering::SeqCst), 1);
        assert_eq!(manager.list().await.len(), 1);
    }

    #[tokio::test]
    async fn turning_the_relay_off_closes_only_relayed_sessions() {
        let manager = ConnectionManager::default();
        let direct_closes = direct(&manager, "saved-1").await;
        let (t, relayed_closes) = transport();
        register_relayed(&manager, "DEV", String::new(), "Mac".into(), t, |_, _| None).await;

        close_relayed(&manager).await;

        assert_eq!(relayed_closes.load(Ordering::SeqCst), 1);
        assert_eq!(direct_closes.load(Ordering::SeqCst), 0);
        assert!(manager.get("relay:DEV").await.is_none());
        assert!(manager.get("saved-1").await.is_some());
    }

    #[tokio::test]
    async fn disconnect_closes_one_connection_and_tolerates_unknown_ids() {
        let manager = ConnectionManager::default();
        let a = direct(&manager, "a").await;
        let b = direct(&manager, "b").await;
        disconnect_connection(&manager, "a").await.unwrap();
        disconnect_connection(&manager, "missing").await.unwrap();
        assert_eq!(a.load(Ordering::SeqCst), 1);
        assert_eq!(b.load(Ordering::SeqCst), 0);
        assert!(manager.get("a").await.is_none());
        assert!(manager.get("b").await.is_some());
    }
}
