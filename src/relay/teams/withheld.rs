//! The teams this device must not act on: those in quarantine (§12.3, D71),
//! those a failed redeem left to the next settled sync to quarantine
//! (#1374), and those the user has not confirmed (D105). Every place that
//! reads `team_list` for itself asks here. Sharing and contact sessions
//! treat them all alike. Receiving does not: what comes from a quarantined
//! team is dropped, what comes from the others is held ([`Withheld`]).

use std::collections::HashSet;

use uuid::Uuid;

use super::TeamsState;
use super::wire::{Team, TeamList};
use crate::relay::client::Inner;
use crate::relay::error::RelayError;
use crate::relay::pins::PinStore;

pub(in crate::relay) struct WithheldTeams {
    quarantined: HashSet<Uuid>,
    /// The teams from before a failed redeem that no sync settled yet:
    /// every team not in it is about to be quarantined.
    baseline: Option<HashSet<Uuid>>,
    known: HashSet<Uuid>,
}

/// How the teams an account is known through are withheld.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::relay) enum Withheld {
    /// All of them are quarantined.
    Quarantined,
    /// At least one only waits for a sync to settle it or for the user to
    /// confirm it, and may yet turn out fine.
    Pending,
}

/// The teams `list` has `account` in.
pub(in crate::relay) fn teams_of(list: &TeamList, account: Uuid) -> HashSet<Uuid> {
    let with = |t: &&Team| t.members.iter().any(|m| m.account_id == account);
    list.teams.iter().filter(with).map(|t| t.team_id).collect()
}

impl WithheldTeams {
    pub fn contains(&self, team: &Uuid) -> bool {
        self.quarantined.contains(team)
            || !self.known.contains(team)
            || self.awaits_quarantine(team)
    }

    /// Whether `team` still counts for an account the list no longer has in
    /// it: it is quarantined, so this device leaves it, or about to be. Any
    /// other team counts only while the account is listed in it.
    pub fn outlasts_the_list(&self, team: &Uuid) -> bool {
        self.quarantined.contains(team) || self.awaits_quarantine(team)
    }

    fn awaits_quarantine(&self, team: &Uuid) -> bool {
        self.baseline.as_ref().is_some_and(|b| !b.contains(team))
    }

    /// Whether `account` is known only through withheld teams: every team
    /// the relay lists it in is one (D71, D78).
    pub fn only_through(&self, list: &TeamList, account: Uuid) -> bool {
        self.all_of(&teams_of(list, account)).is_some()
    }

    /// Whether `teams`, all that an account is in, are all withheld, and
    /// whether that is final. `None` if one is not, or there are none.
    pub fn all_of(&self, teams: &HashSet<Uuid>) -> Option<Withheld> {
        if teams.is_empty() || !teams.iter().all(|t| self.contains(t)) {
            return None;
        }
        Some(if teams.is_subset(&self.quarantined) {
            Withheld::Quarantined
        } else {
            Withheld::Pending
        })
    }

    fn read(teams: &TeamsState, pins: &PinStore) -> Result<Self, RelayError> {
        // The baseline first: a sync writes the quarantine before it drops
        // the baseline, so read the other way round a team could be in
        // neither.
        let baseline = teams.lock().quarantine_baseline.clone();
        Ok(Self {
            quarantined: pins.quarantined()?,
            baseline,
            known: pins.known_teams()?,
        })
    }
}

impl Inner {
    /// What is withheld now.
    pub(in crate::relay) fn withheld_teams(&self) -> Result<WithheldTeams, RelayError> {
        WithheldTeams::read(&self.teams, &self.pins)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;
    use crate::relay::tests::origin;

    /// One team that is only pending makes it undecided; one that is not
    /// withheld means the account is not withheld at all.
    #[test]
    fn an_account_is_only_withheld_for_good_if_every_team_is_quarantined() {
        let [quarantined, pending, fine] = [(); 3].map(|()| Uuid::new_v4());
        let w = WithheldTeams {
            quarantined: HashSet::from([quarantined]),
            baseline: Some(HashSet::from([fine])),
            known: HashSet::from([pending, fine]),
        };
        let all_of = |teams: &[Uuid]| w.all_of(&teams.iter().copied().collect());
        assert_eq!(all_of(&[quarantined]), Some(Withheld::Quarantined));
        assert_eq!(all_of(&[pending]), Some(Withheld::Pending));
        assert_eq!(all_of(&[quarantined, pending]), Some(Withheld::Pending));
        assert_eq!(all_of(&[quarantined, pending, fine]), None);
        assert_eq!(all_of(&[]), None);
        let unconfirmed = Uuid::new_v4();
        assert_eq!(all_of(&[unconfirmed]), Some(Withheld::Pending));
        assert_eq!(all_of(&[unconfirmed, quarantined]), Some(Withheld::Pending));
    }

    /// A sync settles a comparison (quarantines the team, then drops the
    /// baseline) while another task asks what is withheld: the team is
    /// withheld whichever of the two it sees.
    #[test]
    fn a_team_being_quarantined_is_withheld_throughout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        crate::db::Database::open(&path).unwrap();
        let pins = PinStore::new(path, origin());
        let teams = TeamsState::new();
        let team = Uuid::new_v4();
        pins.remember_teams(&HashSet::from([team])).unwrap();
        let mut st = teams.lock();
        st.quarantine_baseline = Some(HashSet::new());
        std::thread::scope(|s| {
            let (tx, rx) = mpsc::channel();
            let (reading, pins) = (&teams, &pins);
            s.spawn(move || {
                let read = WithheldTeams::read(reading, pins).unwrap();
                assert!(tx.send(read).is_ok(), "nobody waits for the read");
            });
            // The reader waits for the state lock. Were the quarantine read
            // first, it would have been by now, without the team.
            let early = rx.recv_timeout(Duration::from_millis(500));
            assert!(early.is_err(), "read without the state lock");
            pins.quarantine(team).unwrap();
            st.quarantine_baseline = None;
            drop(st);
            let seen = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(seen.contains(&team), "in neither");
        });
    }
}
