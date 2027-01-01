//! Teams the relay lists that this device does not recognise (D105, #1542).
//!
//! A relay could list an invite as team A, join the account to B, garble the
//! reply and list B later, as if B had been joined on another of the user's
//! devices. So the list alone makes no team known: only creating one or
//! passing an invite's checks here does, or the user confirming it. Until
//! then a team is only named in Settings. Its members are not looked up or
//! pinned, its topic is not joined, nothing is shared with it, and items
//! from its members are held.
//!
//! What is known is the `relay_known_teams` table, so a confirmation lasts
//! as long as those rows: across restarts and turning the relay off, until
//! the user leaves the team or removes this device from the relay. Earlier
//! builds wrote every team they showed there, so an update hides none.

use std::collections::HashSet;
use std::sync::Arc;

use serde::Serialize;
use uuid::Uuid;

use super::wire::{Team, TeamList};
use super::{St, TeamsState};
use crate::relay::RelayClient;
use crate::relay::encoding::serialize_uuid;
use crate::relay::error::RelayError;
use crate::relay::pins::PinStore;

/// A listed team that waits for the user to confirm or leave it. The names
/// are the relay's, unauthenticated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnconfirmedTeam {
    #[serde(serialize_with = "serialize_uuid")]
    pub team_id: Uuid,
    pub name: String,
    pub owner_name: Option<String>,
    /// The relay says this account owns it. Leaving hands it to the
    /// longest-standing member (D50), or deletes it if there is none.
    pub owned: bool,
    pub only_member: bool,
}

/// A `team_create` whose reply was lost: the team may exist.
#[derive(Debug)]
pub(super) struct LostCreate {
    name: String,
    /// The teams from before, none of which is the new one.
    taken: HashSet<Uuid>,
}

impl LostCreate {
    /// The team it made, if exactly one of `unknown` can be it: new, with its
    /// name, owned by `own` and with nobody else in it. A relay that lies
    /// about this gains nothing over one that answers the create with an id
    /// of its choice, and nobody is pinned through it.
    fn find(&self, unknown: &[Team], own: Uuid) -> Option<Uuid> {
        let mut made = unknown.iter().filter(|t| {
            !self.taken.contains(&t.team_id)
                && t.name == self.name
                && t.owner_account_id == Some(own)
                && t.members.len() == 1
                && t.members[0].account_id == own
        });
        let first = made.next()?;
        made.next().is_none().then_some(first.team_id)
    }
}

impl UnconfirmedTeam {
    fn of(team: &Team, own: Option<Uuid>) -> Self {
        let is_owner = |id: &Uuid| team.owner_account_id == Some(*id);
        let owner = team.members.iter().find(|m| is_owner(&m.account_id));
        Self {
            team_id: team.team_id,
            name: team.name.clone(),
            owner_name: owner.map(|m| m.display_name.clone()),
            owned: own.is_some() && team.owner_account_id == own,
            only_member: team.members.iter().all(|m| Some(m.account_id) == own),
        }
    }
}

/// Take the teams not in `known` out of `list`.
pub(super) fn take_unknown(list: &mut TeamList, known: &HashSet<Uuid>) -> Vec<Team> {
    let (kept, unknown) = std::mem::take(&mut list.teams)
        .into_iter()
        .partition(|t| known.contains(&t.team_id));
    list.teams = kept;
    unknown
}

impl St {
    /// A sync commits the `unknown` teams its list had. `decided`: no invite
    /// was being checked and no team created meanwhile. Otherwise one of them
    /// may be the team that is being joined, so a new one is only noted.
    pub(super) fn commit_unknown(&mut self, unknown: &[Team], decided: bool) {
        if decided && self.creating == 0 {
            self.unconfirmed = (unknown.iter())
                .map(|t| UnconfirmedTeam::of(t, self.own))
                .collect();
            self.unsettled.clear();
        } else {
            let listed = |id| unknown.iter().any(|t| t.team_id == id);
            self.unconfirmed.retain(|t| listed(t.team_id));
            self.unsettled.extend(unknown.iter().map(|t| t.team_id));
        }
    }

    /// The teams among `unknown` that lost creates made. Only the first list
    /// read after a create is asked: a later team is not it.
    pub(super) fn take_created(&mut self, unknown: &[Team], own: Uuid) -> HashSet<Uuid> {
        let lost = std::mem::take(&mut self.lost_creates);
        let made = lost.iter().filter_map(|c| c.find(unknown, own));
        made.filter(|t| !self.awaits_quarantine(t)).collect()
    }

    pub(super) fn drop_unconfirmed(&mut self, team: Uuid) {
        self.unconfirmed.retain(|t| t.team_id != team);
    }
}

/// Keeps a team that is being created from being offered for confirmation
/// before its id is known.
pub(super) struct CreateGuard(Arc<TeamsState>);

impl Drop for CreateGuard {
    fn drop(&mut self) {
        let mut st = self.0.lock();
        st.creating = st.creating.saturating_sub(1);
        drop(st);
        self.0.request_sync();
    }
}

impl TeamsState {
    pub(super) fn begin_create(self: &Arc<Self>) -> CreateGuard {
        self.lock().creating += 1;
        CreateGuard(Arc::clone(self))
    }

    /// A create ended without an answer. Called before its guard drops.
    pub(in crate::relay) fn create_lost(&self, name: &str, taken: HashSet<Uuid>) {
        let name = name.to_string();
        self.lock().lost_creates.push(LostCreate { name, taken });
    }

    /// The user confirmed `teams`. Only ones shown as unconfirmed count: a
    /// team that is gone by now is skipped.
    fn confirm(&self, pins: &PinStore, teams: &[Uuid]) -> Result<(), RelayError> {
        let quarantined = pins.quarantined()?;
        let mut st = self.lock();
        let confirmed: HashSet<Uuid> = (st.unconfirmed.iter())
            .map(|t| t.team_id)
            .filter(|t| teams.contains(t) && !quarantined.contains(t))
            .collect();
        if confirmed.is_empty() {
            return Err(RelayError::TeamNotWaiting);
        }
        pins.remember_teams(&confirmed)?;
        st.known.remembered(&confirmed);
        st.unconfirmed.retain(|t| !confirmed.contains(&t.team_id));
        // A sync that began before this does not commit; the next one
        // pins the members and then asks for their items.
        st.epoch += 1;
        self.publish(&st);
        drop(st);
        self.request_sync();
        Ok(())
    }
}

impl RelayClient {
    /// The user confirmed `teams`, by the ids they were shown (D105): they are
    /// known on this device from now on. Local only: nothing is sent.
    pub fn confirm_teams(&self, teams: &[Uuid]) -> Result<(), RelayError> {
        self.own_account().ok_or(RelayError::NotEnrolled)?;
        self.inner.teams.confirm(&self.inner.pins, teams)
    }

    /// Refuse to show anything of this account to a team the user has not
    /// confirmed.
    pub(super) fn require_known_team(&self, team: Uuid) -> Result<(), RelayError> {
        if self.inner.pins.known_teams()?.contains(&team) {
            return Ok(());
        }
        Err(RelayError::TeamUnconfirmed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A lost create vouches for no team if two could be it, and not for one
    /// that is about to be quarantined.
    #[test]
    fn a_lost_create_finds_one_team_that_is_not_withheld() {
        let own = Uuid::new_v4();
        let mine = |id: Uuid| {
            let member = json!({"account_id": own.to_string(), "display_name": "Kim"});
            json!({"team_id": id.to_string(), "name": "Mine", "members": [member],
                   "owner_account_id": own.to_string(), "shared_devices": []})
        };
        let ids = [Uuid::new_v4(), Uuid::new_v4()];
        let list = TeamList::parse(&json!({"teams": ids.map(mine), "invites": []})).unwrap();
        let created = |unknown: &[Team], baseline: Option<HashSet<Uuid>>| {
            let teams = TeamsState::new();
            teams.create_lost("Mine", HashSet::new());
            let mut st = teams.lock();
            st.quarantine_baseline = baseline;
            st.take_created(unknown, own)
        };
        let one = &list.teams[..1];
        assert_eq!(created(one, None), HashSet::from([one[0].team_id]));
        assert!(created(&list.teams, None).is_empty(), "either could be it");
        assert!(created(one, Some(HashSet::new())).is_empty(), "suspect");
    }
}
