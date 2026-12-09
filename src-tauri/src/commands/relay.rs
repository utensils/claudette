//! Relay settings, sign-in, enrolment and own devices (#1121). Thin
//! wrappers over [`claudette::relay::control::RelayControl`]; see
//! [`crate::relay_ui`]. None of these is reachable from a remote client
//! (they are Tauri commands only, and remote writes to `relay_*` settings
//! are refused by the role table).

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, State};

use claudette::relay::CreatedTicket;
use claudette::relay::control::{RelayStatus, RelayUiError, SignInView};
use claudette::relay::device_log::RevokeReason;
use claudette::relay::enrol::UserConfirmed;

use crate::relay_ui::control;
use crate::remote::{RemoteConnectionInfo, RemoteConnectionManager};

type R<T> = Result<T, RelayUiError>;

#[tauri::command]
pub async fn relay_get_status(app: AppHandle) -> R<RelayStatus> {
    Ok(control(&app)?.status())
}

/// Start the client (keychain, network) if the relay is enabled. Called
/// when the user opens the relay settings, never at launch.
#[tauri::command]
pub async fn relay_start(app: AppHandle) -> R<RelayStatus> {
    let c = control(&app)?;
    c.start().await?;
    Ok(c.status())
}

#[tauri::command]
pub async fn relay_set_enabled(app: AppHandle, enabled: bool) -> R<RelayStatus> {
    let c = control(&app)?;
    c.set_enabled(enabled).await?;
    Ok(c.status())
}

#[tauri::command]
pub async fn relay_set_url(app: AppHandle, url: String) -> R<RelayStatus> {
    let c = control(&app)?;
    c.set_url(&url).await?;
    Ok(c.status())
}

#[tauri::command]
pub async fn relay_set_direct_connections(app: AppHandle, enabled: bool) -> R<RelayStatus> {
    let c = control(&app)?;
    c.set_direct_connections(enabled)?;
    Ok(c.status())
}

#[tauri::command]
pub async fn relay_clear_error(app: AppHandle) -> R<()> {
    control(&app)?.clear_error();
    Ok(())
}

#[tauri::command]
pub async fn relay_sign_in_invite(app: AppHandle, code: String, display_name: String) -> R<()> {
    control(&app)?
        .sign_in_with_invite(&code, &display_name)
        .await
}

/// Start an OIDC sign-in. The webview opens `browser_url` and shows the
/// user code; the control polls on its own.
#[tauri::command]
pub async fn relay_start_oidc(app: AppHandle) -> R<SignInView> {
    control(&app)?.start_oidc().await
}

/// Redeem a code or enrolment link from another device.
#[tauri::command]
pub async fn relay_redeem(app: AppHandle, code: String) -> R<()> {
    control(&app)?.redeem(&code).await
}

/// The user compared the account fingerprint: `matches` is their answer.
#[tauri::command]
pub async fn relay_confirm_account(app: AppHandle, matches: bool) -> R<()> {
    let confirmed = matches.then(UserConfirmed::fingerprints_match);
    control(&app)?.confirm_account(confirmed).await
}

#[tauri::command]
pub async fn relay_cancel_flow(app: AppHandle) -> R<()> {
    control(&app)?.cancel_flow().await;
    Ok(())
}

#[tauri::command]
pub async fn relay_create_ticket(app: AppHandle, server: bool) -> R<CreatedTicket> {
    control(&app)?.create_ticket(server).await
}

#[tauri::command]
pub async fn relay_revoke_ticket(app: AppHandle) -> R<()> {
    control(&app)?.revoke_ticket().await
}

/// Approve after the user confirmed the new device's fingerprint.
#[tauri::command]
pub async fn relay_approve_request(app: AppHandle, enrolment_id: String) -> R<()> {
    control(&app)?
        .approve_request(&enrolment_id, UserConfirmed::fingerprints_match())
        .await
}

#[tauri::command]
pub async fn relay_deny_request(app: AppHandle, enrolment_id: String) -> R<()> {
    control(&app)?.deny_request(&enrolment_id).await
}

#[tauri::command]
pub async fn relay_revoke_device(app: AppHandle, device_id: String, reason: String) -> R<()> {
    let reason = match reason.as_str() {
        "lost" => RevokeReason::Lost,
        "compromised" => RevokeReason::Compromised,
        _ => RevokeReason::Retired,
    };
    control(&app)?.revoke_device(&device_id, reason).await
}

#[tauri::command]
pub async fn relay_sign_out(app: AppHandle) -> R<()> {
    control(&app)?.sign_out().await
}

#[derive(Serialize)]
pub struct RelayConnectResult {
    pub connection: RemoteConnectionInfo,
    pub initial_data: Option<serde_json::Value>,
}

/// The remote connection id of a relayed session to `device_id`.
pub fn relay_connection_id(device_id: &str) -> String {
    format!("relay:{device_id}")
}

/// Open a relayed session to one of the account's devices and register
/// it like a paired server's connection, so the existing remote sections
/// show its repositories and workspaces.
#[tauri::command]
pub async fn relay_connect_device(
    app: AppHandle,
    device_id: String,
    manager: State<'_, RemoteConnectionManager>,
) -> R<RelayConnectResult> {
    let (transport, name) = control(&app)?.connect_to(&device_id).await?;
    let info = RemoteConnectionInfo {
        id: relay_connection_id(&device_id),
        name,
        host: String::new(),
        port: 0,
        session_token: None,
        cert_fingerprint: None,
        auto_connect: false,
        created_at: String::new(),
    };
    use claudette::transport::Transport;
    let initial_data = transport
        .send(serde_json::json!({"method": "load_initial_data", "params": {}}))
        .await
        .and_then(crate::remote::rpc_result)
        .ok();
    manager.add(info.clone(), Arc::new(transport), app).await;
    Ok(RelayConnectResult {
        connection: info,
        initial_data,
    })
}
