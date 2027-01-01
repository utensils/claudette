//! Teams and teammates as the desktop drives them (#1125; the People UI is
//! #1128). Thin wrappers over the client's team operations: they parse the
//! UI's strings, and record a failure as the status error. The status
//! carries the teams snapshot ([`super::RelayStatus::teams`]), never an
//! invite secret: a link is returned once, from
//! [`RelayControl::team_invite_link`], and kept nowhere.

use std::sync::Arc;

use serde::Serialize;
use uuid::Uuid;

use super::RelayControl;
use super::error::{RelayUiError, code};
use crate::relay::teams::{InviteLink, JoinedTeam};
use crate::relay::{RelayClient, RelayError};
use crate::remote_access::Role;

/// An invite this device created. `url` is set for a link invite only:
/// it holds the secret, so the UI shows it once and stores it nowhere.
/// `Debug` leaves the URL out.
#[derive(Clone, Serialize)]
pub struct InviteView {
    pub invite_id: String,
    pub team_id: String,
    pub url: Option<String>,
    /// Unix time in milliseconds.
    pub expires_at_ms: u64,
}

impl std::fmt::Debug for InviteView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InviteView")
            .field("invite_id", &self.invite_id)
            .field("team_id", &self.team_id)
            .field("url", &self.url.as_ref().map(|_| "<redacted>"))
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// Parse a role proposal from the UI (`viewer` ... `owner`). Anything else
/// is refused rather than read as a default.
pub fn parse_role(role: &str) -> Result<Role, RelayUiError> {
    role.parse::<Role>()
        .map_err(|_| RelayUiError::new(code::INVALID_REQUEST, format!("unknown role {role:?}")))
}

fn id(field: &str, text: &str) -> Result<Uuid, RelayUiError> {
    crate::relay::encoding::parse_uuid("id", text)
        .map_err(|_| RelayUiError::new(code::INVALID_REQUEST, format!("{field} is not a valid id")))
}

impl RelayControl {
    /// The running client of an enrolled device.
    fn team_client(&self) -> Result<Arc<RelayClient>, RelayUiError> {
        let client = self.client()?;
        if client.own_account().is_none() {
            return Err(self.fail(RelayError::NotEnrolled));
        }
        Ok(client)
    }

    /// Re-read the teams in the background: the relay does not tell this
    /// device when another one of the account creates a team. Only with a
    /// client that runs; this never starts one.
    pub fn refresh_teams(&self) {
        let client = self.client().ok();
        if let Some(client) = client.filter(|c| c.own_account().is_some()) {
            client.refresh_teams();
        }
    }

    pub async fn team_create(&self, name: &str) -> Result<String, RelayUiError> {
        let client = self.team_client()?;
        self.wait_joined(&client).await?;
        let team = client.create_team(name).await.map_err(|e| self.fail(e))?;
        Ok(team.to_string())
    }

    pub async fn team_rename(&self, team_id: &str, name: &str) -> Result<(), RelayUiError> {
        let client = self.team_client()?;
        let team = id("team_id", team_id)?;
        self.wait_joined(&client).await?;
        client
            .rename_team(team, name)
            .await
            .map_err(|e| self.fail(e))
    }

    pub async fn team_leave(&self, team_id: &str) -> Result<(), RelayUiError> {
        let client = self.team_client()?;
        let team = id("team_id", team_id)?;
        self.wait_joined(&client).await?;
        client.leave_team(team).await.map_err(|e| self.fail(e))
    }

    /// Confirm teams this device did not recognise (D105), by the ids the
    /// user was shown.
    pub fn team_confirm(&self, team_ids: &[String]) -> Result<(), RelayUiError> {
        let client = self.team_client()?;
        let teams = team_ids.iter().map(|t| id("team_id", t));
        let teams = teams.collect::<Result<Vec<_>, _>>()?;
        client.confirm_teams(&teams).map_err(|e| self.fail(e))
    }

    pub async fn team_remove_member(
        &self,
        team_id: &str,
        account_id: &str,
    ) -> Result<(), RelayUiError> {
        let client = self.team_client()?;
        let (team, account) = (id("team_id", team_id)?, id("account_id", account_id)?);
        self.wait_joined(&client).await?;
        client
            .remove_team_member(team, account)
            .await
            .map_err(|e| self.fail(e))
    }

    /// Show this device to the team, or stop showing it.
    pub async fn team_share_device(&self, team_id: &str, shared: bool) -> Result<(), RelayUiError> {
        let client = self.team_client()?;
        let team = id("team_id", team_id)?;
        self.wait_joined(&client).await?;
        client
            .share_device_with_team(team, shared)
            .await
            .map_err(|e| self.fail(e))
    }

    /// Create a link invite. The returned URL is the only copy of its
    /// secret. `role` is a proposal for this account's hosts (#1126).
    pub async fn team_invite_link(
        &self,
        team_id: &str,
        role: Option<&str>,
    ) -> Result<InviteView, RelayUiError> {
        let client = self.team_client()?;
        let team = id("team_id", team_id)?;
        let role = role.map(parse_role).transpose()?;
        self.wait_joined(&client).await?;
        let created = client
            .create_link_invite(team, role)
            .await
            .map_err(|e| self.fail(e))?;
        Ok(InviteView {
            invite_id: created.invite_id.to_string(),
            team_id: created.team_id.to_string(),
            url: created.url.as_ref().map(|u| u.expose().to_string()),
            expires_at_ms: created.expires_at,
        })
    }

    /// Invite another account by its id.
    pub async fn team_invite_account(
        &self,
        team_id: &str,
        account_id: &str,
        role: Option<&str>,
    ) -> Result<InviteView, RelayUiError> {
        let client = self.team_client()?;
        let (team, account) = (id("team_id", team_id)?, id("account_id", account_id)?);
        let role = role.map(parse_role).transpose()?;
        self.wait_joined(&client).await?;
        let created = client
            .create_targeted_invite(team, account, role)
            .await
            .map_err(|e| self.fail(e))?;
        Ok(InviteView {
            invite_id: created.invite_id.to_string(),
            team_id: created.team_id.to_string(),
            url: None,
            expires_at_ms: created.expires_at,
        })
    }

    /// Redeem a pasted invite link. The inviter is pinned only if the
    /// link's fingerprint matches its account; otherwise this fails and
    /// the team is left again.
    pub async fn team_redeem_link(&self, link: &str) -> Result<JoinedTeam, RelayUiError> {
        let client = self.team_client()?;
        let link = InviteLink::parse(link).map_err(|e| self.fail(e))?;
        self.wait_joined(&client).await?;
        client
            .redeem_invite_link(&link)
            .await
            .map_err(|e| self.fail(e))
    }

    /// Accept a targeted invite. A first-time inviter is pinned on first
    /// use; its fingerprint is in the teams snapshot to compare.
    pub async fn team_accept_invite(&self, invite_id: &str) -> Result<JoinedTeam, RelayUiError> {
        let client = self.team_client()?;
        let invite = id("invite_id", invite_id)?;
        self.wait_joined(&client).await?;
        client
            .accept_team_invite(invite)
            .await
            .map_err(|e| self.fail(e))
    }

    pub async fn team_decline_invite(&self, invite_id: &str) -> Result<(), RelayUiError> {
        let client = self.team_client()?;
        let invite = id("invite_id", invite_id)?;
        self.wait_joined(&client).await?;
        client
            .decline_team_invite(invite)
            .await
            .map_err(|e| self.fail(e))
    }

    /// Accept a teammate's changed identity after re-verifying
    /// `new_fingerprint` out of band.
    pub async fn contact_reverify(
        &self,
        account_id: &str,
        new_fingerprint: &str,
    ) -> Result<(), RelayUiError> {
        let client = self.team_client()?;
        let account = id("account_id", account_id)?;
        self.wait_joined(&client).await?;
        client
            .reverify_contact(account, new_fingerprint)
            .await
            .map(|_| ())
            .map_err(|e| self.fail(e))
    }

    /// Whether `typed` is the teammate's fingerprint (out-of-band check).
    pub fn contact_compare_fingerprint(
        &self,
        account_id: &str,
        typed: &str,
    ) -> Result<bool, RelayUiError> {
        let client = self.team_client()?;
        let account = id("account_id", account_id)?;
        client
            .contact_fingerprint_matches(account, typed)
            .map_err(|e| self.fail(e))
    }
}

#[cfg(test)]
mod tests {
    use super::InviteView;

    #[test]
    fn an_invite_view_never_prints_its_url() {
        let v = InviteView {
            invite_id: "i".into(),
            team_id: "t".into(),
            url: Some("https://relay.example/invite/x#k=SECRETSECRET&fp=ab".into()),
            expires_at_ms: 1,
        };
        let shown = format!("{v:?} {v:#?}");
        assert!(!shown.contains("SECRETSECRET"), "{shown}");
        assert!(!shown.contains("relay.example"), "{shown}");
        assert!(shown.contains("<redacted>"), "{shown}");
    }
}
