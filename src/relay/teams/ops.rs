//! The team operations of [`RelayClient`] (§12.2, §12.3): create, rename,
//! leave, remove a member, share this device, invite, redeem, decline,
//! compare or re-verify a teammate's fingerprint, and ask a teammate's
//! shared device for a session.

use serde_json::json;
use tokio::sync::watch;
use uuid::Uuid;

use std::collections::HashSet;

use super::invite::{
    CreatedInvite, InviteLink, RedeemReply, Redeemed, check_inviter, check_redeemed_record,
    new_invite,
};
use super::wire::TeamList;
use super::{Contact, ForgetBinding, Proposal, TeamsSnapshot, pin_teammate};
use crate::relay::device_log::{Pin, TrustError, check_fingerprint};
use crate::relay::encoding::b64;
use crate::relay::error::{ErrorCode, RelayError};
use crate::relay::pins::VerifiedBy;
use crate::relay::signaling::{PendingConnect, build_connect_request};
use crate::relay::{AccountStatus, RelayClient};
use crate::remote_access::Role;

/// Whether `e` says that a targeted invite's checks could not be run, not
/// that one failed: the relay did not answer, it limits the rate of our
/// requests (§15, log reads above all), or the local database failed. A
/// relay that answers `rate_limited` on purpose gains nothing over one that
/// does not answer.
fn check_not_run(e: &RelayError) -> bool {
    e.is_transport()
        || matches!(e, RelayError::Db(_))
        || e.remote_code() == Some(&ErrorCode::RateLimited)
}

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
    ///
    /// Refused with [`RelayError::TeamCheckPending`] while an invite is
    /// being checked, or while one that failed waits for a sync to
    /// quarantine the team it may have joined: the new team would look like
    /// that one, and be quarantined and left (#1473). It is not told apart
    /// by the id in the reply, since the relay could name the suspect team
    /// there.
    pub async fn create_team(&self, name: &str) -> Result<Uuid, RelayError> {
        self.teams_account().await?;
        if self.inner.teams.is_redeeming() {
            return Err(RelayError::TeamCheckPending);
        }
        // Another team being created only makes this one wait.
        let _joining = self.inner.teams.joining.lock().await;
        if self.inner.teams.is_quarantine_pending() {
            // The next sync that reads the list settles it.
            self.inner.teams.request_sync();
            return Err(RelayError::TeamCheckPending);
        }
        let teams = &self.inner.teams;
        let mut taken = teams.cached_team_ids();
        taken.extend(self.inner.pins.quarantined()?);
        let _creating = teams.begin_create();
        let r = match self.team_push("team_create", json!({"name": name})).await {
            Err(e) if e.is_transport() => {
                teams.create_lost(name, taken);
                return Err(e);
            }
            r => r?,
        };
        let id = r
            .get("team_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let id = crate::relay::encoding::parse_uuid("team_id", id)?;
        // A new team is known without asking. An old one the relay names
        // here is not new, and would be confirmed by the back door.
        if taken.contains(&id) {
            return Err(RelayError::Mismatch("a new team has the id of another one"));
        }
        self.remember_team(id);
        Ok(id)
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
    ///
    /// If the reply is lost, or the relay says this account is not in the
    /// team (left from another device, or a retry), the error is returned
    /// and the next sync decides, after a restart if need be: a team no
    /// longer listed is forgotten as after a confirmed leave (#1374). An
    /// answer that arrives after a rejoin changes nothing.
    pub async fn leave_team(&self, team_id: Uuid) -> Result<(), RelayError> {
        self.teams_account().await?;
        let ticket = self.inner.teams.leave_sent(&self.inner.pins, team_id);
        if let Err(e) = self
            .team_push("team_leave", json!({"team_id": team_id.to_string()}))
            .await
        {
            if e.is_transport() || e.remote_code() == Some(&ErrorCode::Unauthorized) {
                self.inner.teams.leave_unconfirmed(ticket);
            } else {
                self.inner.teams.leave_refused(&self.inner.pins, ticket);
            }
            return Err(e);
        }
        // The user left: it is no longer one of this account's teams. A
        // sync still holding a list from before the leave is made stale.
        let forgotten = self.inner.teams.forget_left_team(&self.inner.pins, ticket);
        self.inner.teams.request_sync();
        forgotten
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
        if shared {
            self.require_known_team(team_id)?;
        }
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
        self.require_known_team(team_id)?;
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

    /// Redeem a pasted link invite (§12.3, D71, D72).
    ///
    /// Before anything is sent: the link names the inviter account, and
    /// the link's fingerprint is bound to it and persisted, so that account
    /// is pinned on first use only with that fingerprint, whatever the
    /// relay answers. A different fingerprint already bound to it and
    /// confirmed is refused rather than replaced; a tentative binding (one
    /// no passing redeem confirmed, #1256) is replaced by this link's. The
    /// teams already listed are noted.
    ///
    /// After the relay accepts it: the record must not have expired, must
    /// parse exactly and match the link (its inviter and team), the reply
    /// and this relay; `SHA-256(k)` must equal its secret hash; the
    /// inviter's log root must have the link's fingerprint (a hard
    /// failure); and the record must be signed by a device active in that
    /// log. Then the inviter is pinned (or its pin checked).
    ///
    /// If anything fails or cannot be resolved (the relay unreachable
    /// mid-way included), see [`Self::after_failed_redeem`]: nothing the
    /// relay alone named is refused or quarantined. No teammate is pinned
    /// on first use while a redeem runs.
    pub async fn redeem_invite_link(&self, link: &InviteLink) -> Result<JoinedTeam, RelayError> {
        if link.origin != self.inner.origin {
            return Err(RelayError::Mismatch(
                "team invite link is for another relay",
            ));
        }
        let own = self.teams_account().await?;
        if link.inviter_account_id == own {
            return Err(RelayError::Mismatch("team invite from the own account"));
        }
        self.inner
            .pins
            .expect_fingerprint(link.inviter_account_id, &link.inviter_fingerprint)?;
        // Before the teams are noted, so that they include what a redeem or
        // a create still under way joins (#1473).
        let joining = self.inner.teams.joining.lock().await;
        let hold = self.inner.teams.begin_redeem();
        let (before, _) = self.teams_before_redeem().await?;
        let r = self
            .team_push(
                "team_invite_redeem",
                json!({"invite_id": link.invite_id.to_string(), "secret": b64(link.secret())}),
            )
            .await;
        let checked = match r.and_then(|r| RedeemReply::parse(&r)) {
            Ok(reply) => {
                self.verify_redeemed(
                    &reply,
                    &Redeemed::Link(link),
                    own,
                    Some(&link.inviter_fingerprint),
                )
                .await
            }
            Err(e) => Err(e),
        };
        match checked {
            Ok(j) => {
                self.inner.pins.lift_refusal(j.inviter_account_id)?;
                // The checks passed: the link's binding is no longer
                // tentative (#1256).
                self.inner
                    .pins
                    .confirm_fingerprint(link.inviter_account_id, &link.inviter_fingerprint)?;
                self.after_redeem(j)
            }
            Err(e) => {
                // The binding is kept whatever the relay answered: the relay
                // chooses which failure the client sees, so no answer of its
                // own may weaken a link's fingerprint (D74). A made-up link's
                // binding is lifted only by the user's typed comparison
                // (`forget_link_binding`).
                // Only the link's own account is ever refused, and only when
                // its log contradicts the link's fingerprint.
                let contradicted =
                    matches!(e, RelayError::Trust(TrustError::FingerprintMismatch { .. }));
                let refuse = contradicted.then_some(link.inviter_account_id);
                let to_leave = self
                    .after_failed_redeem(before, Some(link.team_id), refuse, &e)
                    .await;
                drop((hold, joining));
                self.leave_quarantined(to_leave).await;
                Err(e)
            }
        }
    }

    /// Accept a targeted invite (`team_invited`, or `team_list`'s
    /// `invites`). The record must target this account, must not have
    /// expired, and must be signed by a device active in the inviter's log.
    /// An inviter seen for the first time is pinned on first use (§6.7). If
    /// a check fails, the teams that appeared since the redeem began are
    /// quarantined and left ([`Self::after_failed_redeem`]); no account is
    /// refused, since no link vouches for the inviter.
    ///
    /// The team is the one the pending invite was shown for: a reply about
    /// another is a failed check, and an invite the relay does not list is
    /// refused unsent. If a check of the reply fails, that team is
    /// quarantined whether or not the relay lists it now, as a link's is, so
    /// leaving it out of the next list does not help it (#1374). Not if the
    /// relay refused the redeem (the team is full, say): then nothing was
    /// joined as far as anyone says, and the user may yet accept on another
    /// device, which this one must not undo.
    ///
    /// A transport error (a dropped reply, a network blip) is not a failed
    /// check: the membership is kept and the next sync pins the inviter on
    /// first use as for any teammate (#1256). A targeted invite carries no
    /// fingerprint (D66), so leaving would protect nothing. The same holds
    /// for the other errors that only say a check could not be run
    /// ([`check_not_run`]).
    pub async fn accept_team_invite(&self, invite_id: Uuid) -> Result<JoinedTeam, RelayError> {
        let own = self.teams_account().await?;
        let shown_for = self.inner.teams.invited_to(invite_id);
        // Before the teams are noted, so that they include what a redeem or
        // a create still under way joins (#1473).
        let joining = self.inner.teams.joining.lock().await;
        let hold = self.inner.teams.begin_redeem();
        let (before, listed) = self.teams_before_redeem().await?;
        let listed_for = || {
            let invite = listed.invites.iter().find(|i| i.invite_id == invite_id)?;
            Some(invite.team_id)
        };
        let team = shown_for
            .or_else(listed_for)
            .ok_or(RelayError::TeamInviteNotOpen)?;
        let r = self
            .team_push(
                "team_invite_redeem",
                json!({"invite_id": invite_id.to_string()}),
            )
            .await;
        let answered = r.is_ok();
        let checked = match r.and_then(|r| RedeemReply::parse(&r)) {
            Ok(reply) if reply.team_id != team => Err(RelayError::Mismatch(
                "team invite team is not the one shown",
            )),
            Ok(reply) => {
                self.verify_redeemed(&reply, &Redeemed::Targeted(invite_id), own, None)
                    .await
            }
            Err(e) => Err(e),
        };
        match checked {
            Ok(j) => self.after_redeem(j),
            Err(e) if check_not_run(&e) => {
                tracing::warn!(target: "claudette::relay", error = %e, "could not finish accepting a team invite; keeping the membership");
                self.inner.teams.void_all_leaves(&self.inner.pins);
                // The user accepted this team here. If the relay joined
                // another one instead, that one is not known. Neither is this
                // one if the relay said that it did not run the redeem.
                let refused = !answered && e.remote_code().is_some();
                if !refused && !self.inner.pins.quarantined()?.contains(&team) {
                    self.remember_team(team);
                }
                Err(e)
            }
            Err(e) => {
                let to_leave = self
                    .after_failed_redeem(before, answered.then_some(team), None, &e)
                    .await;
                drop((hold, joining));
                self.leave_quarantined(to_leave).await;
                Err(e)
            }
        }
    }

    /// A redeem passed its checks: its team is no longer quarantined, and
    /// a pending comparison must not quarantine it. It is known from now on,
    /// not from the next sync that lists it: a relay that hides it until
    /// then could make it look new to a failing redeem (#1473).
    fn after_redeem(&self, j: JoinedTeam) -> Result<JoinedTeam, RelayError> {
        self.inner.pins.unquarantine(j.team_id)?;
        self.inner
            .teams
            .joined_by_redeem(&self.inner.pins, j.team_id);
        // After the earlier leaves were voided, so none of them deletes it.
        self.remember_team(j.team_id);
        Ok(j)
    }

    /// This device created or joined `team`: it needs no confirmation. Only
    /// the table: every sync reads its copy of it anew.
    fn remember_team(&self, team: Uuid) {
        if let Err(e) = self.inner.pins.remember_teams(&HashSet::from([team])) {
            tracing::warn!(target: "claudette::relay", error = %e, "could not remember a joined team");
        }
    }

    /// The teams this account is in before a redeem: the relay's list now,
    /// the client's cached list (#1256) and the persisted known teams
    /// (#1268). A relay that hides one of the
    /// user's teams from this one read cannot make it look new, and so
    /// cannot get it quarantined and left after a garbled reply. Also the
    /// relay's list itself.
    async fn teams_before_redeem(&self) -> Result<(HashSet<Uuid>, TeamList), RelayError> {
        let list = TeamList::parse(&self.push("team_list", json!({})).await?)?;
        let mut before: HashSet<Uuid> = list.teams.iter().map(|t| t.team_id).collect();
        before.extend(self.inner.teams.cached_team_ids());
        // Every team this account was seen in and has not left (#1268), so
        // a team hidden for a whole sync is not new either.
        before.extend(self.inner.pins.known_teams()?);
        Ok((before, list))
    }

    /// The members of `team_id` as the relay lists them now, or `None`
    /// when it does not list the team (#1268).
    pub async fn team_member_ids(&self, team_id: Uuid) -> Result<Option<Vec<Uuid>>, RelayError> {
        self.teams_account().await?;
        let r = self.push("team_list", json!({})).await?;
        Ok(TeamList::parse(&r)?
            .teams
            .into_iter()
            .find(|t| t.team_id == team_id)
            .map(|t| t.members.into_iter().map(|m| m.account_id).collect()))
    }

    /// The ids of the teams the relay lists now.
    async fn listed_team_ids(&self) -> Result<HashSet<Uuid>, RelayError> {
        let r = self.push("team_list", json!({})).await?;
        Ok(TeamList::parse(&r)?
            .teams
            .iter()
            .map(|t| t.team_id)
            .collect())
    }

    /// After a redeem failed or could not be resolved (§12.3, D71, D72):
    /// quarantine every team not in `before` that is listed now or
    /// that a sync showed while the redeem ran, and `invite_team` (the team
    /// of the link, or the one the targeted invite was shown for) unless it
    /// was in `before`; refuse `refuse` (the link's account, whose log
    /// contradicted the link) persistently. Nothing the reply or its record
    /// alone named is quarantined or refused, so a rewritten reply can
    /// neither take this account out of one of its teams nor lock out a
    /// third account. If the list cannot be read now, the worker compares it
    /// with `before` at its next sync. Best effort: each step is logged,
    /// none hides the redeem's own error. Returns the teams to leave
    /// ([`Self::leave_quarantined`]).
    async fn after_failed_redeem(
        &self,
        before: HashSet<Uuid>,
        invite_team: Option<Uuid>,
        refuse: Option<Uuid>,
        error: &RelayError,
    ) -> HashSet<Uuid> {
        tracing::warn!(target: "claudette::relay", error = %error, "refused a redeemed team invite; leaving the team");
        // Known by id now, so persisted now: the relay cannot save one of
        // these by leaving it out of the next list (#1374).
        let mut quarantine = self.inner.teams.seen_team_ids();
        quarantine.extend(invite_team);
        quarantine.retain(|t| !before.contains(t));
        match self.listed_team_ids().await {
            Ok(now) => quarantine.extend(now.difference(&before)),
            Err(e) => {
                tracing::warn!(target: "claudette::relay", error = %e, "could not list teams after a failed redeem; quarantining at the next sync");
                self.inner.teams.quarantine_new_since(before);
            }
        }
        if let Some(a) = refuse {
            if let Err(e) = self.inner.pins.refuse(a, &error.to_string()) {
                tracing::warn!(target: "claudette::relay", error = %e, "could not persist a refused inviter");
            }
            self.inner.teams.show_refused(a, error.clone());
        }
        for t in &quarantine {
            if let Err(e) = self.inner.pins.quarantine(*t) {
                tracing::warn!(target: "claudette::relay", error = %e, "could not persist a quarantined team");
            }
            self.inner.teams.quarantined_by_redeem(*t);
        }
        quarantine
    }

    /// Leave teams that were just quarantined. A relay may answer none of
    /// these, and there may be many, so other redeems wait for one leave at
    /// most. One of them may have joined such a team properly by now. Leaves
    /// that fail are tried again by every sync that lists the team.
    pub(in crate::relay) async fn leave_quarantined(&self, teams: HashSet<Uuid>) {
        for t in teams {
            let _joining = self.inner.teams.joining.lock().await;
            if !matches!(self.inner.pins.quarantined(), Ok(q) if q.contains(&t)) {
                continue;
            }
            if let Err(e) = self
                .team_push("team_leave", json!({"team_id": t.to_string()}))
                .await
            {
                tracing::warn!(target: "claudette::relay", team = %t, error = %e, "could not leave a quarantined team");
            }
        }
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

    async fn verify_redeemed(
        &self,
        reply: &RedeemReply,
        how: &Redeemed<'_>,
        own: Uuid,
        link_fingerprint: Option<&str>,
    ) -> Result<JoinedTeam, RelayError> {
        let now = (self.inner.clock)();
        let rec = check_redeemed_record(reply, how, &self.inner.origin, own, now)?;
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
        check_inviter(
            &rec,
            &reply.record,
            &reply.signature,
            log,
            link_fingerprint,
            now,
        )?;
        let fingerprint = log.account_fingerprint();
        let verified = match status {
            AccountStatus::Pinned(_) => {
                if link_fingerprint.is_some() {
                    self.inner.pins.set_verified_by(inviter, VerifiedBy::Link)?;
                    self.inner.teams.set_verified_by(inviter, VerifiedBy::Link);
                }
                true
            }
            // A link's fingerprint (checked above) authenticated the account
            // out of band; a targeted invite is trust on first use.
            AccountStatus::FirstContact(c) => {
                if link_fingerprint.is_some() {
                    // The checks above passed: this log vouches for the
                    // account, so an earlier refusal (a tampered redeem)
                    // no longer stands in the way of pinning it.
                    self.inner.pins.lift_refusal(inviter)?;
                }
                let (pin, how) =
                    pin_teammate(&self.inner, inviter, c.log(), c.display_name.as_deref())?;
                self.inner.teams.set_contact(inviter, Contact::Pinned(pin));
                how == VerifiedBy::Link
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

    /// The fingerprint a link bound to `account_id`, if any, and whether a
    /// passing redeem confirmed it (#1256).
    pub fn link_binding(&self, account_id: Uuid) -> Result<Option<(String, bool)>, RelayError> {
        let trust = self.inner.pins.trust(account_id)?;
        Ok(trust
            .expected_fingerprint
            .map(|fp| (fp, trust.expected_confirmed)))
    }

    /// The user's "forget this binding" (#1256, D74). It takes the
    /// fingerprint the person read out (`typed`), and acts only when it is
    /// the fingerprint of the log the relay serves for `account_id` now:
    /// then any refusal is lifted, that fingerprint is bound as confirmed
    /// and the account is recorded as compared. A refusal exists only when
    /// a served log contradicted a link, which is what a relay substituting
    /// a key looks like, so nothing short of that typed match lifts it.
    /// Nothing is sent but the log read.
    pub async fn forget_link_binding(
        &self,
        account_id: Uuid,
        typed: &str,
    ) -> Result<ForgetBinding, RelayError> {
        let trust = self.inner.pins.trust(account_id)?;
        if trust.expected_fingerprint.is_none() && trust.refused_reason.is_none() {
            return Ok(ForgetBinding::NothingBound);
        }
        let served = match self.check_account(account_id).await? {
            AccountStatus::Pinned(pin) => pin.log().account_fingerprint(),
            AccountStatus::FirstContact(c) => c.log().account_fingerprint(),
        };
        if check_fingerprint(typed, &served).is_ok() {
            self.inner.pins.trust_compared(account_id, &served)?;
            self.inner
                .teams
                .set_verified_by(account_id, VerifiedBy::Compared);
            tracing::info!(target: "claudette::relay", account = %account_id, "replaced a link's fingerprint binding with a compared one");
            self.inner.teams.request_sync();
            return Ok(ForgetBinding::Trusted);
        }
        let names_link = trust
            .expected_fingerprint
            .as_deref()
            .is_some_and(|bound| check_fingerprint(typed, bound).is_ok());
        Ok(if names_link {
            ForgetBinding::ServedDiffers
        } else {
            ForgetBinding::NoMatch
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
        let matches = check_fingerprint(typed, &pin.log().account_fingerprint()).is_ok();
        if matches {
            self.inner
                .pins
                .set_verified_by(account_id, VerifiedBy::Compared)?;
            self.inner
                .teams
                .set_verified_by(account_id, VerifiedBy::Compared);
        }
        Ok(matches)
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
        // A link binding to the old fingerprint would refuse the person's
        // next genuine link (#1268): bind the one the user just compared.
        self.inner
            .pins
            .rebind_confirmed(account_id, &change.new_fingerprint)?;
        self.inner
            .pins
            .set_verified_by(account_id, VerifiedBy::Compared)?;
        self.inner
            .teams
            .set_verified_by(account_id, VerifiedBy::Compared);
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
    ///   `host_device_id` shared to it (a quarantined team, or one about to
    ///   be, does not count);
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
        let withheld = self.inner.withheld_teams()?;
        let shared = list.teams.iter().any(|t| {
            !withheld.contains(&t.team_id)
                && t.members.iter().any(|m| m.account_id == host_account)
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
