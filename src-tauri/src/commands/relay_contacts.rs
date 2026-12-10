//! The People UI's teammate commands beyond #1125's (#1128, #1256): look at
//! an invite link before redeeming it, forget a link's fingerprint binding,
//! invite with a proposed role and scope, and connect to a teammate's shared
//! device. Thin wrappers over [`claudette::relay::control::RelayControl`].
//! Like every relay command they are Tauri commands only, listed in
//! `claudette::remote_access::methods::LOCAL_ONLY_METHODS`, so no remote
//! caller reaches them whatever its role.

use std::sync::Arc;

use tauri::{AppHandle, State};

use claudette::relay::control::{InviteView, LinkPreview, RelayUiError, code};
use claudette::relay::grants::GrantScope;

use super::relay::{RelayConnectResult, relay_connection_id};
use crate::relay_ui::control;
use crate::remote::{RemoteConnectionManager, load_initial_data_or_close, relayed_connection_info};

type R<T> = Result<T, RelayUiError>;

/// Read a pasted invite link without redeeming it. The reply holds no
/// secret.
#[tauri::command]
pub async fn relay_team_inspect_link(app: AppHandle, link: String) -> R<LinkPreview> {
    control(&app)?.team_inspect_link(&link)
}

/// "Forget this binding" (#1256, D74): `fingerprint` is the one the
/// person read out. Only a fingerprint equal to the log the relay serves
/// now lifts a refusal and replaces the binding. Local apart from reading
/// that log.
#[tauri::command]
pub async fn relay_contact_forget_binding(
    app: AppHandle,
    account_id: String,
    fingerprint: String,
) -> R<bool> {
    control(&app)?
        .contact_forget_binding(&account_id, &fingerprint)
        .await
}

/// Invite to a team (by link, or `account_id`) and record the role and
/// scope the invite proposes on this machine. A role above Viewer for
/// chosen workspaces or repositories is refused before anything is sent
/// (D67). The URL in the reply is the only copy of a link's secret.
#[tauri::command]
pub async fn relay_team_invite(
    app: AppHandle,
    team_id: String,
    account_id: Option<String>,
    role: String,
    scope: GrantScope,
) -> R<InviteView> {
    control(&app)?
        .team_invite(&team_id, account_id.as_deref(), &role, scope)
        .await
}

/// Open a relayed session to a device a teammate shares with one of this
/// account's teams, and register it like a paired server's connection.
/// Refused while the teammate's identity changed or its log is refused.
#[tauri::command]
pub async fn relay_connect_contact(
    app: AppHandle,
    account_id: String,
    device_id: String,
    manager: State<'_, RemoteConnectionManager>,
) -> R<RelayConnectResult> {
    let (transport, name) = control(&app)?
        .connect_to_contact(&account_id, &device_id)
        .await?;
    let info = relayed_connection_info(relay_connection_id(&device_id), name);
    let initial_data = load_initial_data_or_close(&transport)
        .await
        .map_err(|e| {
            tracing::warn!(target: "claudette::relay", device_id = %device_id, error = %e, "relayed session to a teammate failed to load");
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

    /// None of the People commands is reachable from a remote caller or
    /// the CLI's IPC, whatever its role.
    #[test]
    fn relay_contact_commands_are_local_only() {
        use claudette::remote_access::methods::{LOCAL_ONLY_METHODS, required_role};
        let _ = (
            relay_team_inspect_link,
            relay_contact_forget_binding,
            relay_team_invite,
            relay_connect_contact,
        );
        let names = [
            "relay_team_inspect_link",
            "relay_contact_forget_binding",
            "relay_team_invite",
            "relay_connect_contact",
        ];
        for name in names {
            assert!(
                LOCAL_ONLY_METHODS.contains(&name),
                "{name} is not listed local-only"
            );
            assert!(required_role(name).is_none(), "{name} is remote-callable");
            assert!(
                !crate::ipc::METHODS.contains(&name),
                "{name} is reachable over the CLI's IPC"
            );
        }
    }
}
