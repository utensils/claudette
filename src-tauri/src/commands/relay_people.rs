//! People this machine is shared with over the relay (#1126): person
//! grants, the people connected now, and "ask me before anyone joins".
//! Thin wrappers over [`claudette::relay::grants::PersonGrants`]; see
//! [`crate::relay_people`].
//!
//! None of these is reachable from a remote client, whatever its role
//! (D30): they are Tauri commands only, listed in
//! `claudette::remote_access::methods::LOCAL_ONLY_METHODS`, never in the
//! remote method table or the CLI's IPC methods.

use serde::Serialize;
use tauri::AppHandle;
use uuid::Uuid;

use claudette::relay::control::{RelayUiError, code, parse_role};
use claudette::relay::grants::{GrantScope, InviteProposal, PersonGrant};
use claudette::relay::session::{JoinRequest, SessionSummary};
use claudette::remote_access::Role;

use crate::relay_people::{approvals, grants};
use crate::relay_ui::control;

/// Errors carry a stable `code` the People UI localizes (#1268).
type R<T> = Result<T, RelayUiError>;

fn id(field: &str, text: &str) -> R<Uuid> {
    Uuid::parse_str(text)
        .map_err(|_| RelayUiError::new(code::INVALID_REQUEST, format!("{field} is not a valid id")))
}

fn account(text: &str) -> R<Uuid> {
    id("account_id", text)
}

fn role(r: &str) -> R<Role> {
    parse_role(r)
}

/// Everything the People controls show.
#[derive(Serialize)]
pub struct RelayPeople {
    pub grants: Vec<PersonGrant>,
    /// Live relayed sessions, on the relay pipe or direct, own devices
    /// included (`own_account`). Each carries the account fingerprint.
    pub connected: Vec<SessionSummary>,
    pub join_requests: Vec<JoinRequest>,
    pub ask_before_join: bool,
    /// Roles and scopes this machine's open invites propose, for the host
    /// to confirm against the teammate who joined (#1128).
    pub proposals: Vec<InviteProposal>,
}

#[tauri::command]
pub async fn relay_list_people(app: AppHandle) -> R<RelayPeople> {
    let (g, sessions) = grants(&app).await?;
    Ok(RelayPeople {
        grants: g.list().map_err(RelayUiError::from)?,
        connected: sessions.map(|s| s.list()).unwrap_or_default(),
        join_requests: approvals(&app).pending(),
        ask_before_join: g.ask_before_join(),
        proposals: g.open_proposals().map_err(RelayUiError::from)?,
    })
}

/// The pinned account's fingerprint, to show before granting.
#[tauri::command]
pub async fn relay_person_fingerprint(app: AppHandle, account_id: String) -> R<String> {
    let (g, _) = grants(&app).await?;
    g.account_fingerprint(account(&account_id)?)
        .map_err(RelayUiError::from)
}

/// Grant (or replace) a person's role and scope. `fingerprint` is the
/// account fingerprint the user compared; a mismatch grants nothing.
#[tauri::command]
pub async fn relay_grant_person(
    app: AppHandle,
    account_id: String,
    fingerprint: String,
    role: String,
    scope: GrantScope,
    display_name: Option<String>,
) -> R<PersonGrant> {
    let (g, sessions) = grants(&app).await?;
    g.grant(
        account(&account_id)?,
        &fingerprint,
        self::role(&role)?,
        scope,
        display_name,
        sessions.as_deref(),
    )
    .map_err(RelayUiError::from)
}

#[tauri::command]
pub async fn relay_set_person_role(
    app: AppHandle,
    account_id: String,
    role: String,
) -> R<PersonGrant> {
    let (g, sessions) = grants(&app).await?;
    g.set_role(
        account(&account_id)?,
        self::role(&role)?,
        sessions.as_deref(),
    )
    .map_err(RelayUiError::from)
}

/// Remove a person's access; their sessions end at once.
#[tauri::command]
pub async fn relay_remove_person(app: AppHandle, account_id: String) -> R<bool> {
    let (g, sessions) = grants(&app).await?;
    g.revoke(account(&account_id)?, sessions.as_deref())
        .map_err(RelayUiError::from)
}

/// End one live session (`ended_by_host`), keeping the person's grant.
#[tauri::command]
pub async fn relay_end_session(app: AppHandle, session_id: String) -> R<bool> {
    let (_, sessions) = grants(&app).await?;
    let id = id("session_id", &session_id)?;
    Ok(sessions.is_some_and(|s| s.end_by_host(&id)))
}

#[tauri::command]
pub async fn relay_set_ask_before_join(app: AppHandle, enabled: bool) -> R<()> {
    let (g, _) = grants(&app).await?;
    g.set_ask_before_join(enabled).map_err(RelayUiError::from)
}

/// Approve or refuse a waiting connect. `false` when it is no longer
/// waiting.
#[tauri::command]
pub async fn relay_answer_join_request(app: AppHandle, id: String, approve: bool) -> R<bool> {
    Ok(approvals(&app).answer(&id, approve))
}

/// Record the role and scope an invite proposes (#1125/#1128 call this
/// when creating the invite).
#[tauri::command]
pub async fn relay_propose_invite_grant(
    app: AppHandle,
    invite_id: String,
    role: String,
    scope: GrantScope,
    expires_at_ms: u64,
) -> R<InviteProposal> {
    let (g, _) = grants(&app).await?;
    let id = id("invite_id", &invite_id)?;
    g.propose_for_invite(id, self::role(&role)?, scope, expires_at_ms)
        .map_err(RelayUiError::from)
}

/// The host user confirms the person who accepted an invite: only now is
/// the grant created. A team invite's proposal is checked against the
/// team as the relay lists it now: its target only, or for a link, only
/// someone who joined after the link was made (#1268). `fingerprint` is
/// the one the host user compared.
#[tauri::command]
pub async fn relay_confirm_invite_grant(
    app: AppHandle,
    invite_id: String,
    account_id: String,
    fingerprint: String,
    display_name: Option<String>,
) -> R<PersonGrant> {
    let (g, sessions) = grants(&app).await?;
    control(&app)?
        .confirm_invite_grant(
            &g,
            sessions.as_deref(),
            &invite_id,
            &account_id,
            &fingerprint,
            display_name,
        )
        .await
}

/// Drop an invite's proposal without granting anything (#1268): the host
/// user does not recognise who joined, or no longer wants to grant it.
/// `false` when there was none.
#[tauri::command]
pub async fn relay_dismiss_invite_proposal(app: AppHandle, invite_id: String) -> R<bool> {
    let (g, _) = grants(&app).await?;
    g.discard_invite(id("invite_id", &invite_id)?)
        .map_err(RelayUiError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Grants are never remotely writable (D30): every people command is
    /// local-only, outside the remote table and the CLI's IPC methods.
    #[test]
    fn people_commands_are_local_only() {
        use claudette::remote_access::methods::{LOCAL_ONLY_METHODS, required_role};
        let _ = (
            relay_list_people,
            relay_person_fingerprint,
            relay_grant_person,
            relay_set_person_role,
            relay_remove_person,
            relay_end_session,
            relay_set_ask_before_join,
            relay_answer_join_request,
            relay_propose_invite_grant,
            relay_confirm_invite_grant,
            relay_dismiss_invite_proposal,
        );
        let names = [
            "relay_list_people",
            "relay_person_fingerprint",
            "relay_grant_person",
            "relay_set_person_role",
            "relay_remove_person",
            "relay_end_session",
            "relay_set_ask_before_join",
            "relay_answer_join_request",
            "relay_propose_invite_grant",
            "relay_confirm_invite_grant",
            "relay_dismiss_invite_proposal",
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
