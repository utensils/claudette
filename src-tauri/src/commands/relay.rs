//! Relay settings, sign-in, enrolment and own devices (#1121). Thin
//! wrappers over [`claudette::relay::control::RelayControl`]; see
//! [`crate::relay_ui`]. None of these is reachable from a remote client:
//! they are Tauri commands only, listed in
//! `claudette::remote_access::methods::LOCAL_ONLY_METHODS`, and remote
//! writes to `relay_*` settings are refused by the role table.

use serde::Serialize;
use tauri::{AppHandle, State};

use claudette::relay::control::{
    RelayStatus, RelayUiError, SignInView, TicketView, code, parse_revoke_reason,
};
use claudette::relay::enrol::UserConfirmed;

use crate::relay_ui::control;
use std::sync::Arc;

use crate::remote::{
    RemoteConnectionInfo, RemoteConnectionManager, load_initial_data_or_close,
    relayed_connection_info,
};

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
    c.set_direct_connections(enabled).await?;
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
pub async fn relay_create_ticket(app: AppHandle, server: bool) -> R<TicketView> {
    control(&app)?.create_ticket(server).await
}

#[tauri::command]
pub async fn relay_revoke_ticket(app: AppHandle) -> R<()> {
    control(&app)?.revoke_ticket().await
}

/// Approve after the user confirmed the new device's fingerprint.
/// `device_id` is the device shown to them; a request that no longer
/// matches it is refused.
#[tauri::command]
pub async fn relay_approve_request(
    app: AppHandle,
    enrolment_id: String,
    device_id: String,
) -> R<()> {
    control(&app)?
        .approve_request(
            &enrolment_id,
            &device_id,
            UserConfirmed::fingerprints_match(),
        )
        .await
}

#[tauri::command]
pub async fn relay_deny_request(app: AppHandle, enrolment_id: String, device_id: String) -> R<()> {
    control(&app)?.deny_request(&enrolment_id, &device_id).await
}

/// `reason` is `retired`, `lost` or `compromised`; anything else is
/// refused with `invalid_request`.
#[tauri::command]
pub async fn relay_revoke_device(app: AppHandle, device_id: String, reason: String) -> R<()> {
    let reason = parse_revoke_reason(&reason)?;
    control(&app)?.revoke_device(&device_id, reason).await
}

#[tauri::command]
pub async fn relay_sign_out(app: AppHandle) -> R<()> {
    control(&app)?.sign_out().await
}

/// "Remove relay from this device": local only, no relay round trip.
#[tauri::command]
pub async fn relay_remove_here(app: AppHandle) -> R<()> {
    control(&app)?.remove_here().await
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
    let info = relayed_connection_info(relay_connection_id(&device_id), name);
    // A session whose first call fails is closed, not registered.
    let initial_data = load_initial_data_or_close(&transport)
        .await
        .map_err(|e| {
            tracing::warn!(target: "claudette::relay", device_id = %device_id, error = %e, "relayed session failed to load");
            RelayUiError::new(code::PROTOCOL, e)
        })?;
    manager.add(info.clone(), Arc::new(transport), app).await;
    Ok(RelayConnectResult {
        connection: info,
        initial_data: Some(initial_data),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every relay command manages this device's relay account, so none
    /// may be reached by a remote caller, whatever its role.
    #[test]
    fn relay_commands_are_local_only() {
        use claudette::remote_access::methods::{LOCAL_ONLY_METHODS, required_role};
        // Naming each function keeps this list in step with the commands.
        let _ = (
            relay_get_status,
            relay_start,
            relay_set_enabled,
            relay_set_url,
            relay_set_direct_connections,
            relay_clear_error,
            relay_sign_in_invite,
            relay_start_oidc,
            relay_redeem,
            relay_confirm_account,
            relay_cancel_flow,
            relay_create_ticket,
            relay_revoke_ticket,
            relay_approve_request,
            relay_deny_request,
            relay_revoke_device,
            relay_sign_out,
            relay_remove_here,
            relay_connect_device,
            crate::commands::relay_stats::relay_path_stats,
        );
        let names = [
            "relay_get_status",
            "relay_start",
            "relay_set_enabled",
            "relay_set_url",
            "relay_set_direct_connections",
            "relay_clear_error",
            "relay_sign_in_invite",
            "relay_start_oidc",
            "relay_redeem",
            "relay_confirm_account",
            "relay_cancel_flow",
            "relay_create_ticket",
            "relay_revoke_ticket",
            "relay_approve_request",
            "relay_deny_request",
            "relay_revoke_device",
            "relay_sign_out",
            "relay_remove_here",
            "relay_connect_device",
            "relay_path_stats",
        ];
        assert_eq!(names.len(), 20);
        for name in names {
            assert!(
                LOCAL_ONLY_METHODS.contains(&name),
                "{name} is not listed local-only"
            );
            assert!(required_role(name).is_none(), "{name} is remote-callable");
        }
    }
}
