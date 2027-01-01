//! Relay teams, invites and teammates (#1125). Thin wrappers over
//! [`claudette::relay::control::RelayControl`]; the snapshot they change is
//! `RelayStatus::teams`. Like every relay command they are Tauri commands
//! only, listed in `claudette::remote_access::methods::LOCAL_ONLY_METHODS`,
//! so no remote caller reaches them whatever its role.

use tauri::AppHandle;

use claudette::relay::control::{InviteView, RelayUiError};
use claudette::relay::teams::JoinedTeam;

use crate::relay_ui::control;

type R<T> = Result<T, RelayUiError>;

/// Settings > Relay was opened: re-read the teams in the background. Nothing
/// happens unless the relay client runs.
#[tauri::command]
pub async fn relay_teams_refresh(app: AppHandle) -> R<()> {
    control(&app)?.refresh_teams();
    Ok(())
}

/// Create a team owned by this account. Returns its id.
#[tauri::command]
pub async fn relay_team_create(app: AppHandle, name: String) -> R<String> {
    control(&app)?.team_create(&name).await
}

/// Rename a team (owner only).
#[tauri::command]
pub async fn relay_team_rename(app: AppHandle, team_id: String, name: String) -> R<()> {
    control(&app)?.team_rename(&team_id, &name).await
}

#[tauri::command]
pub async fn relay_team_leave(app: AppHandle, team_id: String) -> R<()> {
    control(&app)?.team_leave(&team_id).await
}

/// Confirm teams the relay lists that this device did not recognise.
#[tauri::command]
pub async fn relay_team_confirm(app: AppHandle, team_ids: Vec<String>) -> R<()> {
    control(&app)?.team_confirm(&team_ids)
}

/// Remove another member (owner only).
#[tauri::command]
pub async fn relay_team_remove_member(
    app: AppHandle,
    team_id: String,
    account_id: String,
) -> R<()> {
    control(&app)?
        .team_remove_member(&team_id, &account_id)
        .await
}

/// Show this device to a team, or stop.
#[tauri::command]
pub async fn relay_team_share_device(app: AppHandle, team_id: String, shared: bool) -> R<()> {
    control(&app)?.team_share_device(&team_id, shared).await
}

/// Create a link invite. The URL in the reply is the only copy of its
/// secret. `role` (`viewer` ... `owner`) is a proposal for this account's
/// hosts; an unknown role is refused.
#[tauri::command]
pub async fn relay_team_invite_link(
    app: AppHandle,
    team_id: String,
    role: Option<String>,
) -> R<InviteView> {
    control(&app)?
        .team_invite_link(&team_id, role.as_deref())
        .await
}

/// Invite another account by id.
#[tauri::command]
pub async fn relay_team_invite_account(
    app: AppHandle,
    team_id: String,
    account_id: String,
    role: Option<String>,
) -> R<InviteView> {
    control(&app)?
        .team_invite_account(&team_id, &account_id, role.as_deref())
        .await
}

/// Redeem a pasted invite link.
#[tauri::command]
pub async fn relay_team_redeem_link(app: AppHandle, link: String) -> R<JoinedTeam> {
    control(&app)?.team_redeem_link(&link).await
}

/// Accept a targeted invite.
#[tauri::command]
pub async fn relay_team_accept_invite(app: AppHandle, invite_id: String) -> R<JoinedTeam> {
    control(&app)?.team_accept_invite(&invite_id).await
}

#[tauri::command]
pub async fn relay_team_decline_invite(app: AppHandle, invite_id: String) -> R<()> {
    control(&app)?.team_decline_invite(&invite_id).await
}

#[tauri::command]
pub async fn relay_contact_reverify(
    app: AppHandle,
    account_id: String,
    new_fingerprint: String,
) -> R<()> {
    control(&app)?
        .contact_reverify(&account_id, &new_fingerprint)
        .await
}

/// Whether `fingerprint` is the teammate's (out-of-band comparison).
#[tauri::command]
pub async fn relay_contact_compare_fingerprint(
    app: AppHandle,
    account_id: String,
    fingerprint: String,
) -> R<bool> {
    control(&app)?.contact_compare_fingerprint(&account_id, &fingerprint)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Teams and teammates belong to this device's relay account: no
    /// remote caller may reach them, whatever its role.
    #[test]
    fn relay_team_commands_are_local_only() {
        use claudette::remote_access::methods::{LOCAL_ONLY_METHODS, required_role};
        // Naming each function keeps this list in step with the commands.
        let _ = (
            relay_teams_refresh,
            relay_team_create,
            relay_team_rename,
            relay_team_leave,
            relay_team_confirm,
            relay_team_remove_member,
            relay_team_share_device,
            relay_team_invite_link,
            relay_team_invite_account,
            relay_team_redeem_link,
            relay_team_accept_invite,
            relay_team_decline_invite,
            relay_contact_reverify,
            relay_contact_compare_fingerprint,
        );
        let names = [
            "relay_teams_refresh",
            "relay_team_create",
            "relay_team_rename",
            "relay_team_leave",
            "relay_team_confirm",
            "relay_team_remove_member",
            "relay_team_share_device",
            "relay_team_invite_link",
            "relay_team_invite_account",
            "relay_team_redeem_link",
            "relay_team_accept_invite",
            "relay_team_decline_invite",
            "relay_contact_reverify",
            "relay_contact_compare_fingerprint",
        ];
        assert_eq!(names.len(), 14);
        for name in names {
            assert!(
                LOCAL_ONLY_METHODS.contains(&name),
                "{name} is not listed local-only"
            );
            assert!(required_role(name).is_none(), "{name} is remote-callable");
        }
    }
}
