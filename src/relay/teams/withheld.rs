//! The teams this device must not act on: those in quarantine (§12.3, D71)
//! and those a failed redeem left to the next settled sync to quarantine
//! (#1374). Every place that reads `team_list` for itself, sharing and
//! contact sessions included, asks here, so the two are treated alike.

use std::collections::HashSet;

use uuid::Uuid;

use super::wire::TeamList;
use crate::relay::client::Inner;
use crate::relay::error::RelayError;

pub(in crate::relay) struct WithheldTeams {
    quarantined: HashSet<Uuid>,
    /// The teams from before a failed redeem that no sync settled yet:
    /// every team not in it is about to be quarantined.
    baseline: Option<HashSet<Uuid>>,
}

impl WithheldTeams {
    pub fn is_empty(&self) -> bool {
        self.quarantined.is_empty() && self.baseline.is_none()
    }

    pub fn contains(&self, team: &Uuid) -> bool {
        self.quarantined.contains(team) || self.baseline.as_ref().is_some_and(|b| !b.contains(team))
    }

    /// Whether `account` is known only through withheld teams: every team
    /// the relay lists it in is one (D71, D78).
    pub fn only_through(&self, list: &TeamList, account: Uuid) -> bool {
        let mut teams = list
            .teams
            .iter()
            .filter(|t| t.members.iter().any(|m| m.account_id == account))
            .peekable();
        teams.peek().is_some() && teams.all(|t| self.contains(&t.team_id))
    }
}

impl Inner {
    /// What is withheld now.
    pub(in crate::relay) fn withheld_teams(&self) -> Result<WithheldTeams, RelayError> {
        // The baseline first: a sync writes the quarantine before it drops
        // the baseline, so read the other way round a team could be in
        // neither.
        let baseline = self.teams.lock().quarantine_baseline.clone();
        Ok(WithheldTeams {
            quarantined: self.pins.quarantined()?,
            baseline,
        })
    }
}
