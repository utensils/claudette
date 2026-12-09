//! Paired devices and roles for "Share this machine".
//!
//! Local-only by construction: these are Tauri commands for this window,
//! never methods of the remote RPC surface
//! (`claudette::remote_access::methods::LOCAL_ONLY_METHODS`), so a paired
//! device can't change its own role or another device's. The logic lives
//! in `claudette_server::Pairing`; these wrappers only find the running
//! server and parse the role.

use claudette::remote_access::Role;
use tauri::State;

#[cfg(feature = "server")]
use tauri::{AppHandle, Emitter};

#[cfg(feature = "server")]
use claudette_server::auth::PairedDevice;

use crate::commands::remote::LocalServerInfo;
use crate::state::AppState;

/// Emitted to the webview whenever pairing changes (a device paired, which
/// uses up the connection string; a role changed; a device was revoked or
/// was seen). Payload: `{ "connection_string": "claudette://…" }`.
#[cfg_attr(not(feature = "server"), allow(dead_code))]
pub const PAIRING_CHANGED_EVENT: &str = "local-server-pairing-changed";

/// Emitted when a device pairs. Payload: a `PairedDevice` (id, name,
/// role, times; never a token).
#[cfg_attr(not(feature = "server"), allow(dead_code))]
pub const DEVICE_PAIRED_EVENT: &str = "local-server-device-paired";

/// Device list entry sent to the webview. Never carries a session token.
#[cfg(not(feature = "server"))]
#[derive(serde::Serialize)]
pub struct PairedDevice {}

const SHARING_OFF: &str = "Sharing is off";

fn parse_role(role: &str) -> Result<Role, String> {
    role.parse()
}

/// Forward the running server's pairing changes as
/// [`PAIRING_CHANGED_EVENT`]. Ends when the server is dropped; the
/// returned task is also aborted when sharing stops.
#[cfg(feature = "server")]
pub fn forward_pairing_changes(
    app: &AppHandle,
    handle: &claudette_server::ServerHandle,
) -> tauri::async_runtime::JoinHandle<()> {
    let app = app.clone();
    let mut changes = handle.pairing().subscribe();
    let mut paired = handle.pairing().subscribe_paired();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                changed = changes.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let connection_string = changes.borrow_and_update().clone();
                    let _ = app.emit(
                        PAIRING_CHANGED_EVENT,
                        serde_json::json!({ "connection_string": connection_string }),
                    );
                }
                device = paired.recv() => match device {
                    Ok(device) => {
                        let _ = app.emit(DEVICE_PAIRED_EVENT, device);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
            }
        }
    })
}

/// The running server's pairing state, or an error when sharing is off.
#[cfg(feature = "server")]
async fn pairing(state: &AppState) -> Result<std::sync::Arc<claudette_server::Pairing>, String> {
    state
        .local_server
        .read()
        .await
        .as_ref()
        .map(|srv| std::sync::Arc::clone(srv.handle.pairing()))
        .ok_or_else(|| SHARING_OFF.to_string())
}

/// Devices paired with this machine. Empty when sharing is off.
#[tauri::command]
pub async fn list_local_server_devices(
    state: State<'_, AppState>,
) -> Result<Vec<PairedDevice>, String> {
    #[cfg(feature = "server")]
    {
        match pairing(&state).await {
            Ok(pairing) => pairing.devices().await.map_err(|e| e.to_string()),
            Err(_) => Ok(Vec::new()),
        }
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = state;
        Ok(Vec::new())
    }
}

/// Change a paired device's role. Its open connections end; the new role
/// applies when it reconnects.
#[tauri::command]
pub async fn set_local_server_device_role(
    id: String,
    role: String,
    state: State<'_, AppState>,
) -> Result<PairedDevice, String> {
    let role = parse_role(&role)?;
    #[cfg(feature = "server")]
    {
        pairing(&state)
            .await?
            .set_device_role(&id, role)
            .await
            .map_err(|e| e.to_string())
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (id, role, state);
        Err(SHARING_OFF.to_string())
    }
}

/// Revoke a paired device; its open connections end.
#[tauri::command]
pub async fn revoke_local_server_device(
    id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    #[cfg(feature = "server")]
    {
        pairing(&state)
            .await?
            .revoke_device(&id)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (id, state);
        Err(SHARING_OFF.to_string())
    }
}

/// Set the role the next device to pair gets. A change issues a new
/// connection string, so one shown earlier can't pair with the new role.
#[tauri::command]
pub async fn set_local_server_pairing_role(
    role: String,
    state: State<'_, AppState>,
) -> Result<LocalServerInfo, String> {
    let role = parse_role(&role)?;
    #[cfg(feature = "server")]
    {
        let server = state.local_server.read().await;
        let srv = server.as_ref().ok_or_else(|| SHARING_OFF.to_string())?;
        srv.handle
            .pairing()
            .set_pairing_role(role)
            .await
            .map_err(|e| e.to_string())?;
        Ok(LocalServerInfo::running(&srv.handle).await)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (role, state);
        Err(SHARING_OFF.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The commands that manage pairing are the ones the core lists as
    /// local-only, and none of them is in the remote method table, so the
    /// in-process host's IPC fall-through can't reach them either.
    #[test]
    fn pairing_commands_are_local_only() {
        use claudette::remote_access::methods::{LOCAL_ONLY_METHODS, required_role};
        // Naming each function keeps this list in step with the commands.
        let _ = (
            list_local_server_devices,
            set_local_server_device_role,
            revoke_local_server_device,
            set_local_server_pairing_role,
            crate::commands::remote::reset_local_server_pairing,
            crate::commands::remote::start_local_server,
            crate::commands::remote::stop_local_server,
            crate::commands::remote::get_local_server_status,
        );
        for name in [
            "list_local_server_devices",
            "set_local_server_device_role",
            "revoke_local_server_device",
            "set_local_server_pairing_role",
            "reset_local_server_pairing",
            "start_local_server",
            "stop_local_server",
            "get_local_server_status",
        ] {
            assert!(
                LOCAL_ONLY_METHODS.contains(&name),
                "{name} is not listed local-only"
            );
            assert!(required_role(name).is_none(), "{name} is remote-callable");
        }
    }

    #[test]
    fn roles_from_the_webview_parse_and_unknown_ones_are_refused() {
        assert_eq!(parse_role("viewer"), Ok(Role::Viewer));
        assert_eq!(parse_role("owner"), Ok(Role::Owner));
        assert!(parse_role("admin").is_err());
    }
}
