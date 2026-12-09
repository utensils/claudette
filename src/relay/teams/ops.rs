//! The team operations of [`RelayClient`] (§12.2, §12.3): create, rename,
//! leave, remove a member, share this device, invite, redeem, decline,
//! compare or re-verify a teammate's fingerprint, and ask a teammate's
//! shared device for a session.

use serde_json::json;
use tokio::sync::watch;
use uuid::Uuid;

use super::invite::{
    CreatedInvite, InviteLink, RedeemReply, Redeemed, check_inviter, check_redeemed_record,
    new_invite,
};
use super::wire::TeamList;
use super::{Contact, Proposal, TeamsSnapshot, pin_teammate};
use crate::relay::device_log::{Pin, check_fingerprint};
use crate::relay::encoding::b64;
use crate::relay::error::RelayError;
use crate::relay::signaling::{PendingConnect, build_connect_request};
use crate::relay::{AccountStatus, RelayClient};
use crate::remote_access::Role;

/// A team this device just joined through an invite.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct JoinedTeam {
    #[serde(serialize_with = "crate::relay::encoding::serialize_uuid")]
    pub team_id: Uuid,
    pub name: String,
    #[serde(serialize_with = "crate::relay::encoding::serialize_uuid")]
    pub inviter_account_id: Uuid,
    pub inviter_display_name: String,
    /// The inviter's account fingerprint (its root, §4.3).
    pub inviter_fingerprint: String,
    /// True when the inviter was already pinned, or the link's fingerprint
    /// matched. False for a targeted invite from an account seen for the
    /// first time: it is pinned on first use (§6.7), and the fingerprint
    /// is there for the user to compare.
    pub inviter_verified: bool,
}

/// Whether an error after a redeem is a failed check (leave the team
/// again) rather than the relay being unreachable (keep the membership).
fn is_transport(e: &RelayError) -> bool {
    matches!(
        e,
        RelayError::Network(_)
            | RelayError::Timeout
            | RelayError::NotConnected
            | RelayError::Closed
    )
}

impl RelayClient {
    /// Teams, team presence and teammates, republished on every change.
    pub fn teams(&self) -> watch::Receiver<TeamsSnapshot> {
        self.inner.teams.subscribe()
    }

    /// The current teams snapshot.
    pub fn teams_snapshot(&self) -> TeamsSnapshot {
        self.inner.teams.snapshot()
    }

    /// Re-read `team_list` and re-check every teammate in the background.
    pub fn refresh_teams(&self) {
        self.inner.teams.request_sync();
    }

    /// The own account, once the relay is known to offer teams.
    async fn teams_account(&self) -> Result<Uuid, RelayError> {
        let own = self.own_account().ok_or(RelayError::NotEnrolled)?;
        self.require_feature(|d| d.features.teams, "teams").await?;
        Ok(own)
    }

    async fn team_push(
        &self,
        event: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, RelayError> {
        let r = self.push(event, payload).await;
        self.inner.teams.request_sync();
        r
    }

    /// `team_create`: a new team with this account as owner and only
    /// member. `name` is 1 to 64 bytes.
    pub async fn create_team(&self, name: &str) -> Result<Uuid, RelayError> {
        self.teams_account().await?;
        let r = self.team_push("team_create", json!({"name": name})).await?;
        let id = r
            .get("team_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        Ok(crate::relay::encoding::parse_uuid("team_id", id)?)
    }

    /// `team_rename` (owner only, #1166).
    pub async fn rename_team(&self, team_id: Uuid, name: &str) -> Result<(), RelayError> {
        self.teams_account().await?;
        self.team_push(
            "team_rename",
            json!({"team_id": team_id.to_string(), "name": name}),
        )
        .await
        .map(|_| ())
    }

    /// `team_leave`. An owner who leaves hands the team to the
    /// longest-standing member (D50). Pins of teammates are kept.
    pub async fn leave_team(&self, team_id: Uuid) -> Result<(), RelayError> {
        self.teams_account().await?;
        self.team_push("team_leave", json!({"team_id": team_id.to_string()}))
            .await
            .map(|_| ())
    }

    /// `team_remove_member` (owner only, #1166). The relay ends the
    /// member's team presence and access at once (D51); their pin here is
    /// kept, so a return with another key is refused.
    pub async fn remove_team_member(
        &self,
        team_id: Uuid,
        account_id: Uuid,
    ) -> Result<(), RelayError> {
        self.teams_account().await?;
        self.team_push(
            "team_remove_member",
            json!({"team_id": team_id.to_string(), "account_id": account_id.to_string()}),
        )
        .await
        .map(|_| ())
    }

    /// `team_share_device`: show this device to the team, or stop.
    pub async fn share_device_with_team(
        &self,
        team_id: Uuid,
        shared: bool,
    ) -> Result<(), RelayError> {
        self.teams_account().await?;
        self.team_push(
            "team_share_device",
            json!({"team_id": team_id.to_string(), "shared": shared}),
        )
        .await
        .map(|_| ())
    }

    /// Create a link invite. The returned [`CreatedInvite::url`] carries
    /// the secret and this account's fingerprint; it is returned once and
    /// kept nowhere. `role` is a proposal for this account's hosts (#1126),
    /// held in memory here and never sent to the relay.
    pub async fn create_link_invite(
        &self,
        team_id: Uuid,
        role: Option<Role>,
    ) -> Result<CreatedInvite, RelayError> {
        self.create_invite(team_id, None, role).await
    }

    /// Create a targeted invite: `team_invited` reaches every device of
    /// `account_id`, which redeems it without a secret.
    pub async fn create_targeted_invite(
        &self,
        team_id: Uuid,
        account_id: Uuid,
        role: Option<Role>,
    ) -> Result<CreatedInvite, RelayError> {
        self.create_invite(team_id, Some(account_id), role).await
    }

    async fn create_invite(
        &self,
        team_id: Uuid,
        target: Option<Uuid>,
        role: Option<Role>,
    ) -> Result<CreatedInvite, RelayError> {
        let own = self.teams_account().await?;
        if target == Some(own) {
            return Err(RelayError::Mismatch("an invite to the own account"));
        }
        let pin = self.own_pin()?.ok_or(RelayError::NotEnrolled)?;
        let new = new_invite(
            &self.inner.identity,
            &self.inner.origin,
            team_id,
            own,
            &pin.log().account_fingerprint(),
            target,
            (self.inner.clock)(),
        );
        let r = self.push("team_invite_create", new.payload).await?;
        let echoed = r.get("invite_id").and_then(serde_json::Value::as_str);
        if echoed != Some(new.record.invite_id.to_string().as_str()) {
            return Err(RelayError::Mismatch("team invite id"));
        }
        if let Some(role) = role {
            self.inner.teams.propose(
                new.record.invite_id,
                Proposal {
                    team_id,
                    target,
                    role,
                    expires_at: new.record.expires_at,
                },
            );
        }
        Ok(CreatedInvite {
            invite_id: new.record.invite_id,
            team_id,
            url: new.link.as_ref().map(InviteLink::url),
            expires_at: new.record.expires_at,
        })
    }

    /// Redeem a pasted link invite (§12.3). After the relay accepts it:
    /// the record must parse exactly and match the link, the reply and
    /// this relay; `SHA-256(k)` must equal its secret hash; the inviter's
    /// log root must have the link's fingerprint (a hard failure); and the
    /// record must be signed by a device active in that log. Then the
    /// inviter is pinned (or its pin checked). If a check fails, this
    /// account leaves the team again, nothing is pinned, and the inviter is
    /// never pinned on first use through a team in this process. If only
    /// the relay is unreachable mid-way, the membership is kept and the
    /// error returned; the inviter is then pinned through the team only if
    /// its log has the link's fingerprint. No teammate is pinned on first
    /// use while a redeem runs.
    pub async fn redeem_invite_link(&self, link: &InviteLink) -> Result<JoinedTeam, RelayError> {
        if link.origin != self.inner.origin {
            return Err(RelayError::Mismatch(
                "team invite link is for another relay",
            ));
        }
        let own = self.teams_account().await?;
        let _hold = self.inner.teams.begin_redeem();
        let r = self
            .team_push(
                "team_invite_redeem",
                json!({"invite_id": link.invite_id.to_string(), "secret": b64(link.secret())}),
            )
            .await?;
        let reply = RedeemReply::parse(&r);
        let checked = match &reply {
            Ok(reply) => {
                // Also binds a first-use pin through the team, should the
                // checks below not complete.
                self.inner
                    .teams
                    .expect_fingerprint(reply.inviter.account_id, &link.inviter_fingerprint);
                self.verify_redeemed(
                    reply,
                    &Redeemed::Link(link),
                    own,
                    Some(&link.inviter_fingerprint),
                )
                .await
            }
            Err(e) => Err(e.clone()),
        };
        self.after_redeem(reply.ok(), checked).await
    }

    /// Accept a targeted invite (`team_invited`, or `team_list`'s
    /// `invites`). The record must target this account and be signed by a
    /// device active in the inviter's log. An inviter seen for the first
    /// time is pinned on first use (§6.7); if a check fails it never is,
    /// in this process.
    pub async fn accept_team_invite(&self, invite_id: Uuid) -> Result<JoinedTeam, RelayError> {
        let own = self.teams_account().await?;
        let _hold = self.inner.teams.begin_redeem();
        let r = self
            .team_push(
                "team_invite_redeem",
                json!({"invite_id": invite_id.to_string()}),
            )
            .await?;
        let reply = RedeemReply::parse(&r);
        let checked = match &reply {
            Ok(reply) => {
                self.verify_redeemed(reply, &Redeemed::Targeted(invite_id), own, None)
                    .await
            }
            Err(e) => Err(e.clone()),
        };
        self.after_redeem(reply.ok(), checked).await
    }

    /// `team_invite_decline` (target only, #1166).
    pub async fn decline_team_invite(&self, invite_id: Uuid) -> Result<(), RelayError> {
        self.teams_account().await?;
        self.team_push(
            "team_invite_decline",
            json!({"invite_id": invite_id.to_string()}),
        )
        .await
        .map(|_| ())
    }

    async fn after_redeem(
        &self,
        reply: Option<RedeemReply>,
        checked: Result<JoinedTeam, RelayError>,
    ) -> Result<JoinedTeam, RelayError> {
        match checked {
            Ok(j) => Ok(j),
            Err(e) if is_transport(&e) => Err(e),
            Err(e) => {
                tracing::warn!(target: "claudette::relay", error = %e, "refused a redeemed team invite; leaving the team");
                if let Some(r) = &reply {
                    self.inner
                        .teams
                        .refuse_inviter(r.inviter.account_id, e.clone());
                }
                if let Some(t) = reply.map(|r| r.team_id)
                    && let Err(le) = self.leave_team(t).await
                {
                    tracing::warn!(target: "claudette::relay", error = %le, "could not leave the team after a refused invite");
                }
                Err(e)
            }
        }
    }

    async fn verify_redeemed(
        &self,
        reply: &RedeemReply,
        how: &Redeemed<'_>,
        own: Uuid,
        link_fingerprint: Option<&str>,
    ) -> Result<JoinedTeam, RelayError> {
        let rec = check_redeemed_record(reply, how, &self.inner.origin, own)?;
        let inviter = reply.inviter.account_id;
        if inviter == own {
            return Err(RelayError::Mismatch("team invite from the own account"));
        }
        let status = self
            .check_account_named(inviter, Some(reply.inviter.display_name.clone()))
            .await?;
        let log = match &status {
            AccountStatus::Pinned(pin) => pin.log(),
            AccountStatus::FirstContact(c) => c.log(),
        };
        check_inviter(&rec, &reply.record, &reply.signature, log, link_fingerprint)?;
        // A link whose fingerprint this log matches vouches for it, so an
        // earlier refusal of this inviter (a tampered redeem) is lifted.
        if link_fingerprint.is_some() {
            self.inner.teams.lift_refusal(inviter);
        }
        let fingerprint = log.account_fingerprint();
        let verified = match status {
            AccountStatus::Pinned(_) => true,
            // A link's fingerprint (checked above) authenticated the account
            // out of band; a targeted invite is trust on first use.
            AccountStatus::FirstContact(c) => {
                let pin = pin_teammate(&self.inner, inviter, c.log(), c.display_name.as_deref())?;
                self.inner.teams.set_contact(inviter, Contact::Pinned(pin));
                link_fingerprint.is_some()
            }
        };
        Ok(JoinedTeam {
            team_id: reply.team_id,
            name: reply.name.clone(),
            inviter_account_id: inviter,
            inviter_display_name: reply.inviter.display_name.clone(),
            inviter_fingerprint: fingerprint,
            inviter_verified: verified,
        })
    }

    /// Out-of-band comparison: whether `typed` (spaces optional) is the
    /// pinned fingerprint of `account_id`.
    pub fn contact_fingerprint_matches(
        &self,
        account_id: Uuid,
        typed: &str,
    ) -> Result<bool, RelayError> {
        let pin = self
            .pin(account_id)?
            .ok_or(RelayError::Mismatch("this account is not pinned here"))?;
        Ok(check_fingerprint(typed, &pin.log().account_fingerprint()).is_ok())
    }

    /// After the user re-verified a teammate's changed identity out of
    /// band: pin the new root, but only if the relay still serves the one
    /// whose fingerprint they compared.
    pub async fn reverify_contact(
        &self,
        account_id: Uuid,
        new_fingerprint: &str,
    ) -> Result<Pin, RelayError> {
        let change = self
            .identity_change(account_id)
            .await?
            .ok_or(RelayError::Mismatch(
                "this account's identity did not change",
            ))?;
        check_fingerprint(new_fingerprint, &change.new_fingerprint)?;
        let pin = self.replace_pin_after_reverification(&change, None).await?;
        self.inner
            .teams
            .set_contact(account_id, Contact::Pinned(pin.clone()));
        self.inner.teams.request_sync();
        Ok(pin)
    }

    /// As a guest, ask `host_device_id`, a device of another account,
    /// for a session (phase 2; [`crate::relay::session::connect_to_contact`]).
    /// Checked here, not trusted from the caller:
    ///
    /// - the relay's current `team_list` (re-read now, not the cached one)
    ///   lists `host_account` as a member of a team of this account, with
    ///   `host_device_id` shared to it;
    /// - `host_account` is pinned on this device (pins are kept per relay
    ///   origin and account), and its log, fetched now, extends the pin: a
    ///   substituted key, a rollback or a new root is refused;
    /// - `host_device_id` is active in that refreshed log.
    ///
    /// The host then decides from its own grants (#1126).
    pub async fn send_contact_connect_request(
        &self,
        host_account: Uuid,
        host_device_id: [u8; 32],
        resume_session_id: Option<Uuid>,
    ) -> Result<PendingConnect, RelayError> {
        let own = self.teams_account().await?;
        if host_account == own {
            return Err(RelayError::Mismatch(
                "a device of the own account is not a contact",
            ));
        }
        let list = TeamList::parse(&self.team_push("team_list", json!({})).await?)?;
        let shared = list.teams.iter().any(|t| {
            t.members.iter().any(|m| m.account_id == host_account)
                && t.shared_devices
                    .iter()
                    .any(|d| d.account_id == host_account && d.device_id == host_device_id)
        });
        if !shared {
            return Err(RelayError::Mismatch(
                "the device is not shared with a team of this account",
            ));
        }
        let pin = match self.check_account(host_account).await? {
            AccountStatus::Pinned(pin) => pin,
            AccountStatus::FirstContact(_) => {
                return Err(RelayError::Mismatch("host account not pinned"));
            }
        };
        pin.require_active(&host_device_id)?;
        let (payload, pending) = build_connect_request(
            &self.inner.identity,
            &self.inner.origin,
            own,
            host_device_id,
            resume_session_id,
            (self.inner.clock)(),
        );
        self.push("connect_request", payload).await?;
        Ok(pending)
    }
}
