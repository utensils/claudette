//! An in-memory copy of this account's known teams (`relay_known_teams`,
//! #1268), kept in the teams state for a sync, which shows only these
//! (D105) and commits under the state lock. Every sync reads the copy anew,
//! outside the lock, since another process may share the database (#1374).
//!
//! The copy never holds a team the table does not: one the user left would
//! be shown again without being confirmed. So every removal from the table (a leave, a
//! quarantine) is followed by [`KnownTeams::forget`], and a copy read
//! before such a removal is dropped ([`KnownTeams::loaded`]). The table
//! stays the truth: a redeem's baseline is read from it.

use std::collections::HashSet;

use uuid::Uuid;

#[derive(Default)]
pub(super) struct KnownTeams {
    /// `None` until read from the table.
    teams: Option<HashSet<Uuid>>,
    /// Bumped by every removal, so a read that began before one is not
    /// installed.
    removals: u64,
}

impl KnownTeams {
    /// A ticket for [`Self::loaded`] when the table has yet to be read.
    pub fn wants_load(&self) -> Option<u64> {
        self.teams.is_none().then_some(self.removals)
    }

    /// Install what was read from the table since `ticket` was taken,
    /// unless a team was removed meanwhile.
    pub fn loaded(&mut self, ticket: u64, teams: HashSet<Uuid>) {
        if self.teams.is_none() && self.removals == ticket {
            self.teams = Some(teams);
        }
    }

    /// Whether every team of `listed` is already in the table. `false`
    /// while the table has not been read.
    pub fn covers(&self, listed: &HashSet<Uuid>) -> bool {
        self.teams.as_ref().is_some_and(|k| listed.is_subset(k))
    }

    pub fn all(&self) -> Option<&HashSet<Uuid>> {
        self.teams.as_ref()
    }

    /// Whether the table was read and holds no team.
    pub fn is_empty(&self) -> bool {
        self.teams.as_ref().is_some_and(HashSet::is_empty)
    }

    /// `listed` was written to the table.
    pub fn remembered(&mut self, listed: &HashSet<Uuid>) {
        if let Some(k) = self.teams.as_mut() {
            k.extend(listed);
        }
    }

    /// `team` was, or is about to be, removed from the table.
    pub fn forget(&mut self, team: Uuid) {
        self.removals += 1;
        if let Some(k) = self.teams.as_mut() {
            k.remove(&team);
        }
    }

    /// The table may have changed behind this copy: read it again.
    pub fn invalidate(&mut self) {
        self.removals += 1;
        self.teams = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(ids: &[Uuid]) -> HashSet<Uuid> {
        ids.iter().copied().collect()
    }

    #[test]
    fn covers_nothing_until_loaded_then_only_what_the_table_holds() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut k = KnownTeams::default();
        assert!(!k.covers(&set(&[])));
        let ticket = k.wants_load().unwrap();
        k.loaded(ticket, set(&[a]));
        assert_eq!(k.wants_load(), None);
        assert!(k.covers(&set(&[a])));
        assert!(!k.covers(&set(&[a, b])));
        k.remembered(&set(&[a, b]));
        assert!(k.covers(&set(&[a, b])));
        k.forget(b);
        assert!(!k.covers(&set(&[a, b])));
    }

    /// A read that began before a team was removed still has it: it is
    /// not installed.
    #[test]
    fn a_read_overtaken_by_a_removal_is_dropped() {
        let a = Uuid::new_v4();
        let mut k = KnownTeams::default();
        let ticket = k.wants_load().unwrap();
        k.forget(a);
        k.loaded(ticket, set(&[a]));
        assert!(!k.covers(&set(&[a])));
        assert!(k.wants_load().is_some());
    }

    #[test]
    fn invalidating_asks_for_another_read() {
        let a = Uuid::new_v4();
        let mut k = KnownTeams::default();
        let ticket = k.wants_load().unwrap();
        k.loaded(ticket, set(&[a]));
        k.invalidate();
        assert!(!k.covers(&set(&[a])));
        assert!(k.wants_load().is_some());
    }
}
