//! The People UI's operations that go beyond one client call (#1128,
//! #1256): look at an invite link before redeeming it, forget a link's
//! fingerprint binding, create an invite together with the role and scope
//! it proposes, and open a session to a teammate's shared device.
//!
//! None of these keeps or returns an invite secret except
//! [`RelayControl::team_invite`], whose URL is the only copy (as with
//! [`RelayControl::team_invite_link`]).

use serde::Serialize;
use uuid::Uuid;

use super::error::{RelayUiError, code};
use super::teams::{InviteView, parse_role};
use super::{RelayControl, client_app_version, open_db};
use crate::relay::device_log::format_fingerprint;
use crate::relay::grants::{GrantScope, PersonGrants};
use crate::relay::session::{ConnectOptions, RelayTransport, SessionTimings};
use crate::relay::teams::{ContactStatus, InviteLink};
use crate::relay::{RelayError, direct_connections_enabled};

/// What a pasted invite link says, and what this device already knows
/// about its inviter. Holds no secret: the link's `k` is never returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkPreview {
    pub invite_id: String,
    pub team_id: String,
    pub inviter_account_id: String,
    /// The inviter's account fingerprint the link names, six groups of
    /// five digits.
    pub link_fingerprint: String,
    /// The link is for the relay this device uses.
    pub for_this_relay: bool,
    /// A fingerprint an earlier link bound to the inviter, if any.
    pub bound_fingerprint: Option<String>,
    /// That binding was confirmed by a redeem whose checks passed: a link
    /// naming another fingerprint is refused until the user forgets it.
    pub bound_confirmed: bool,
    /// The inviter's pinned account fingerprint, if pinned here.
    pub pinned_fingerprint: Option<String>,
}

impl LinkPreview {
    /// The link would be refused with `fingerprint_bound`.
    pub fn conflicts(&self) -> bool {
        self.bound_confirmed
            && self
                .bound_fingerprint
                .as_ref()
                .is_some_and(|b| b != &self.link_fingerprint)
    }
}

fn id(field: &str, text: &str) -> Result<Uuid, RelayUiError> {
    crate::relay::encoding::parse_uuid("id", text)
        .map_err(|_| RelayUiError::new(code::INVALID_REQUEST, format!("{field} is not a valid id")))
}

impl RelayControl {
    /// Read a pasted invite link without redeeming it, for the user to see
    /// the inviter's fingerprint first and, when an earlier link bound
    /// another one, both side by side (#1256).
    pub fn team_inspect_link(&self, link: &str) -> Result<LinkPreview, RelayUiError> {
        let client = self.client()?;
        let link = InviteLink::parse(link).map_err(RelayUiError::from)?;
        let account = link.inviter_account_id;
        let binding = client.link_binding(account).map_err(RelayUiError::from)?;
        let pinned = client
            .pin(account)
            .map_err(RelayUiError::from)?
            .map(|p| p.log().account_fingerprint());
        Ok(LinkPreview {
            invite_id: link.invite_id.to_string(),
            team_id: link.team_id.to_string(),
            inviter_account_id: account.to_string(),
            link_fingerprint: format_fingerprint(&link.inviter_fingerprint),
            for_this_relay: &link.origin == client.origin(),
            bound_confirmed: binding.as_ref().is_some_and(|(_, c)| *c),
            bound_fingerprint: binding.map(|(fp, _)| format_fingerprint(&fp)),
            pinned_fingerprint: pinned,
        })
    }

    /// "Forget this binding" with the fingerprint the person read out
    /// (D74): only a fingerprint equal to the log the relay serves now
    /// lifts a refusal and replaces the binding. `false` when nothing was
    /// bound. Local apart from reading the log.
    pub async fn contact_forget_binding(
        &self,
        account_id: &str,
        fingerprint: &str,
    ) -> Result<bool, RelayUiError> {
        use crate::relay::teams::ForgetBinding;
        let client = self.client()?;
        let account = id("account_id", account_id)?;
        self.wait_joined(&client).await?;
        match client
            .forget_link_binding(account, fingerprint)
            .await
            .map_err(|e| self.fail(e))?
        {
            ForgetBinding::Trusted => Ok(true),
            ForgetBinding::NothingBound => Ok(false),
            ForgetBinding::ServedDiffers => Err(RelayUiError::new(
                code::SERVED_KEY_DIFFERS,
                "the relay is serving a different key than the link; nothing was changed",
            )),
            ForgetBinding::NoMatch => Err(RelayUiError::new(
                code::FINGERPRINT_NOT_SERVED,
                "that fingerprint is not the one the relay serves for this person; nothing was changed",
            )),
        }
    }

    /// Create a link invite (`account_id` `None`) or a targeted invite,
    /// and record the role and scope it proposes for this machine, to be
    /// confirmed when someone joins (#1126, #1128). The D67 cap and the
    /// targets are checked before anything is sent, so a refused proposal
    /// never leaves a live invite behind.
    pub async fn team_invite(
        &self,
        team_id: &str,
        account_id: Option<&str>,
        role: &str,
        scope: GrantScope,
    ) -> Result<InviteView, RelayUiError> {
        let client = self.client()?;
        if client.own_account().is_none() {
            return Err(self.fail(RelayError::NotEnrolled));
        }
        let team = id("team_id", team_id)?;
        let target = account_id.map(|a| id("account_id", a)).transpose()?;
        let role = parse_role(role)?;
        let grants = PersonGrants::new(self.db_path.clone(), client.origin().clone());
        grants
            .check_proposal(role, &scope)
            .map_err(RelayUiError::from)?;
        self.wait_joined(&client).await?;
        // Who is in the team before the invite exists (#1268): none of them
        // can be the person who uses a link. Read fresh, with the cached
        // list as well, so a member missing from one read still counts.
        let prior = if target.is_none() {
            let mut members: std::collections::HashSet<Uuid> = client
                .team_member_ids(team)
                .await
                .map_err(|e| self.fail(e))?
                .unwrap_or_default()
                .into_iter()
                .collect();
            if let Some(t) = client
                .teams_snapshot()
                .teams
                .iter()
                .find(|t| t.team_id == team)
            {
                members.extend(t.members.iter().map(|m| m.account_id));
            }
            if let Some(own) = client.own_account() {
                members.insert(own);
            }
            members.into_iter().collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let created = match target {
            Some(a) => client.create_targeted_invite(team, a, None).await,
            None => client.create_link_invite(team, None).await,
        }
        .map_err(|e| self.fail(e))?;
        grants
            .propose_for_team_invite(
                created.invite_id,
                team,
                target,
                &prior,
                role,
                scope,
                created.expires_at,
            )
            .map_err(RelayUiError::from)?;
        Ok(InviteView {
            invite_id: created.invite_id.to_string(),
            team_id: created.team_id.to_string(),
            url: created.url.as_ref().map(|u| u.expose().to_string()),
            expires_at_ms: created.expires_at,
        })
    }

    /// The host user confirms `account_id` for invite `invite_id`'s proposal
    /// after comparing `fingerprint` with them (#1126, #1268). For a team
    /// invite, the team's members are read fresh from the relay: the
    /// proposal is for its target, or for someone who joined after a link
    /// was created, and never for anyone else
    /// ([`PersonGrants::confirm_invite`]).
    pub async fn confirm_invite_grant(
        &self,
        grants: &PersonGrants,
        sessions: Option<&crate::relay::session::SessionRegistry>,
        invite_id: &str,
        account_id: &str,
        fingerprint: &str,
        display_name: Option<String>,
    ) -> Result<crate::relay::grants::PersonGrant, RelayUiError> {
        let invite = id("invite_id", invite_id)?;
        let account = id("account_id", account_id)?;
        // An expired or missing proposal: `confirm_invite` names which.
        let proposal = grants.invite_proposal(invite).map_err(RelayUiError::from)?;
        let members = match proposal.as_ref().and_then(|p| p.team_id.as_deref()) {
            Some(team) => {
                let team = id("team_id", team)?;
                let client = self.joined_client().await?;
                client
                    .team_member_ids(team)
                    .await
                    .map_err(|e| self.fail(e))?
            }
            None => None,
        };
        grants
            .confirm_invite(
                invite,
                account,
                fingerprint,
                display_name,
                sessions,
                members.as_deref(),
            )
            .map_err(RelayUiError::from)
    }

    /// Open a relayed session to `device_id`, a device a teammate,
    /// `account_id`, shares with one of this account's teams. Refused while
    /// the teammate is not pinned and verified here: an identity change
    /// must be re-verified first (§6.7), a refused log is never connected
    /// to. The client re-checks the team list and the pin before asking
    /// ([`crate::relay::RelayClient::send_contact_connect_request`]).
    /// Returns the transport and the device's name from the pinned log.
    pub async fn connect_to_contact(
        &self,
        account_id: &str,
        device_id: &str,
    ) -> Result<(RelayTransport, String), RelayUiError> {
        let client = self.client()?;
        if client.own_account().is_none() {
            return Err(RelayError::NotEnrolled.into());
        }
        let account = id("account_id", account_id)?;
        let device = crate::relay::encoding::b64_decode_fixed::<32>("device_id", device_id)
            .map_err(RelayError::from)?;
        let snapshot = client.teams_snapshot();
        let contact = snapshot
            .contacts
            .iter()
            .find(|c| c.account_id == account)
            .ok_or_else(|| {
                RelayUiError::new(code::UNKNOWN_DEVICE, "that person is not in your teams")
            })?;
        match &contact.status {
            ContactStatus::Pinned => {}
            ContactStatus::IdentityChanged { .. } => {
                return Err(RelayUiError::new(
                    "identity_changed",
                    "this person's identity changed: compare and accept the new fingerprint first",
                ));
            }
            ContactStatus::Refused { code, message, .. } => {
                return Err(RelayUiError::new(code, message.clone()));
            }
            ContactStatus::Unavailable { message } => {
                return Err(RelayUiError::new("device_log_unavailable", message.clone()));
            }
        }
        let name = client
            .pin(account)
            .map_err(RelayUiError::from)?
            .and_then(|p| {
                p.log()
                    .state()
                    .active_device(&device)
                    .map(|d| d.name.clone())
            })
            .ok_or_else(|| {
                RelayUiError::new(code::UNKNOWN_DEVICE, "that device is not shared with you")
            })?;
        let direct_wss = direct_connections_enabled(&open_db(&self.db_path)?);
        self.wait_joined(&client).await?;
        let transport = crate::relay::session::connect_to_contact(
            client.as_ref(),
            account,
            device,
            None,
            &self.device_name,
            &client_app_version(),
            SessionTimings::default(),
            ConnectOptions { direct_wss },
        )
        .await?;
        // Path counters, as for an own-device connect (#1130).
        self.record_paths(&transport);
        Ok((transport, name))
    }
}

#[cfg(test)]
mod tests {
    use super::LinkPreview;

    fn preview(bound: Option<&str>, confirmed: bool) -> LinkPreview {
        LinkPreview {
            invite_id: "i".into(),
            team_id: "t".into(),
            inviter_account_id: "a".into(),
            link_fingerprint: "11111 11111 11111 11111 11111 11111".into(),
            for_this_relay: true,
            bound_fingerprint: bound.map(str::to_string),
            bound_confirmed: confirmed,
            pinned_fingerprint: None,
        }
    }

    #[test]
    fn only_a_confirmed_other_binding_conflicts() {
        let other = "22222 22222 22222 22222 22222 22222";
        let same = "11111 11111 11111 11111 11111 11111";
        assert!(!preview(None, false).conflicts());
        assert!(!preview(Some(other), false).conflicts(), "tentative");
        assert!(!preview(Some(same), true).conflicts());
        assert!(preview(Some(other), true).conflicts());
    }
}
