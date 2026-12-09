//! Tauri commands for the relay (#1122). Thin: each resolves the app's
//! relay database and calls [`crate::relay::RelayState`].

use std::path::PathBuf;
use std::sync::Arc;

use claudette::relay::OwnDevice;
use claudette::transport::Transport;
use serde::Serialize;
use tauri::Manager;

use crate::commands::spawn_event_forwarder;
use crate::relay::{
    EnrolInput, EnrolProgress, EnrolStarted, RELAY_DB_FILE, RelayState, RelayStatus, Scanned,
    SignInProgress, SignInStarted, classify,
};
use crate::state::{Connection, ConnectionManager, Route};

fn db_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| format!("app_local_data_dir: {e}"))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("create app data dir: {e}"))?;
    Ok(dir.join(RELAY_DB_FILE))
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
#[tauri::command]
pub async fn relay_begin_enrol(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    link_or_url: String,
    code: Option<String>,
) -> Result<EnrolStarted, String> {
    let input = EnrolInput::parse(&link_or_url, code.as_deref())?;
    relay
        .begin_enrol(&db_path(&app)?, input, &device_name())
        .await
}

#[tauri::command]
pub async fn relay_poll_enrol(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<EnrolProgress, String> {
    relay.poll_enrol(&db_path(&app)?).await
}

#[tauri::command]
pub async fn relay_confirm_enrol(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    matches: bool,
) -> Result<EnrolProgress, String> {
    relay.confirm_enrol(&db_path(&app)?, matches).await
}

#[tauri::command]
pub async fn relay_start_sign_in(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    relay_url: String,
) -> Result<SignInStarted, String> {
    relay
        .start_sign_in(&db_path(&app)?, &relay_url, &device_name())
        .await
}

#[tauri::command]
pub async fn relay_poll_sign_in(
    relay: tauri::State<'_, RelayState>,
) -> Result<SignInProgress, String> {
    relay.poll_sign_in(&device_name()).await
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
#[derive(Debug, Clone, Serialize)]
pub struct ActiveConnection {
    pub id: String,
    pub name: String,
}

/// Connection id of a relayed session to `device_id`.
pub fn relay_connection_id(device_id: &str) -> String {
    format!("relay:{device_id}")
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
    let (transport, device) = relay.open(&path, &device_id, &device_name()).await?;
    let id = relay_connection_id(&device_id);
    let origin = relay.status(&path)?.relay_url.unwrap_or_default();
    if let Some(old) = manager.remove(&id).await
        && let Err(e) = old.transport.close().await
    {
        tracing::warn!(target: "claudette::mobile", error = %e, "close prior relayed session");
    }
    let transport: Arc<dyn Transport> = Arc::new(transport);
    let forwarder = spawn_event_forwarder(app.clone(), id.clone(), Arc::clone(&transport));
    manager
        .insert(Connection {
            id: id.clone(),
            route: Route::Relay {
                origin,
                device_id: device_id.clone(),
            },
            server_name: device.name.clone(),
            transport,
            event_forwarder: Some(forwarder),
        })
        .await;
    Ok(ActiveConnection {
        id,
        name: device.name,
    })
}

/// End a relayed (or direct) live connection without forgetting anything.
#[tauri::command]
pub async fn disconnect(
    manager: tauri::State<'_, ConnectionManager>,
    id: String,
) -> Result<(), String> {
    if let Some(conn) = manager.remove(&id).await {
        conn.transport.close().await?;
    }
    Ok(())
}

/// Turn the relay off on this phone; live relayed sessions end. The
/// enrolment stays ([`RelayState::turn_off`]).
#[tauri::command]
pub async fn relay_turn_off(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
) -> Result<(), String> {
    for conn in manager.list().await {
        if matches!(conn.route, Route::Relay { .. })
            && let Some(c) = manager.remove(&conn.id).await
        {
            let _ = c.transport.close().await;
        }
    }
    relay.turn_off(&db_path(&app)?).await
}

/// Turn the relay back on for an enrolled phone.
#[tauri::command]
pub fn relay_turn_on(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<(), String> {
    relay.turn_on(&db_path(&app)?)
}
