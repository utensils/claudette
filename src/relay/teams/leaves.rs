//! The teams the user asked to leave on this device, until the relay's
//! answer or a later `team_list` settles it (#1374, #1473).
//!
//! Each `team_leave` has its own ticket, so two overlapping leaves of one
//! team are answered separately. A rejoin voids every ticket of that team:
//! an answer that arrives after it is about the membership before.
//!
//! `relay_unconfirmed_leaves` holds the same teams on disk, from before the
//! leave is sent, so quitting or switching the relay off does not lose one.
//! Its rows are written and deleted outside the state lock. Where that can
//! race, a row is lost rather than left behind: a stale row could forget a
//! team the user has since rejoined.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::TeamsState;
use crate::relay::error::RelayError;
use crate::relay::pins::PinStore;

/// One `team_leave` this device sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::relay) struct LeaveTicket(u64);

#[derive(Default)]
pub(super) struct Leaves {
    next: u64,
    /// Sent and not answered here yet.
    sent: HashMap<LeaveTicket, Uuid>,
    /// Sent without the relay confirming it: the reply was lost, or it says
    /// this account is not a member. The next settled sync that started
    /// after the attempt decides: a team no longer listed was left and is
    /// forgotten; one still listed was not, and stays known.
    unconfirmed: HashSet<Uuid>,
}

impl Leaves {
    fn send(&mut self, team: Uuid) -> LeaveTicket {
        self.next += 1;
        let ticket = LeaveTicket(self.next);
        self.sent.insert(ticket, team);
        ticket
    }

    /// The team `ticket` was for, unless a rejoin voided it.
    fn answered(&mut self, ticket: LeaveTicket) -> Option<Uuid> {
        self.sent.remove(&ticket)
    }

    fn void(&mut self, team: Uuid) {
        self.sent.retain(|_, t| *t != team);
        self.unconfirmed.remove(&team);
    }

    fn is_pending(&self, team: Uuid) -> bool {
        self.unconfirmed.contains(&team) || self.sent.values().any(|t| *t == team)
    }

    /// Settle the unconfirmed leaves with a list read after them: the teams
    /// that were left, and those that were not and have no other leave
    /// under way (their rows go).
    pub(super) fn settle(&mut self, listed: &HashSet<Uuid>) -> (Vec<Uuid>, Vec<Uuid>) {
        let (stayed, left): (Vec<Uuid>, Vec<Uuid>) =
            self.unconfirmed.drain().partition(|t| listed.contains(t));
        let over = stayed.into_iter().filter(|t| !self.is_pending(*t));
        (left, over.collect())
    }
}

impl TeamsState {
    /// Take up the leaves an earlier run, or this client before it was
    /// stopped, left unconfirmed. Called before the worker starts, so no
    /// redeem can be voiding one meanwhile.
    pub(super) fn restore_leaves(&self, pins: &PinStore) {
        match pins.unconfirmed_leaves() {
            Ok(teams) => self.lock().leaves.unconfirmed.extend(teams),
            Err(e) => {
                tracing::warn!(target: "claudette::relay", error = %e, "could not read the unconfirmed team leaves");
            }
        }
    }

    /// A `team_leave` for `team_id` is about to be sent.
    pub(super) fn leave_sent(&self, pins: &PinStore, team_id: Uuid) -> LeaveTicket {
        // Before the ticket, so that a rejoin which voids the ticket also
        // deletes the row.
        if let Err(e) = pins.record_leave(team_id) {
            tracing::warn!(target: "claudette::relay", error = %e, "could not record a team leave; quitting before it is answered loses it");
        }
        self.lock().leaves.send(team_id)
    }

    /// The user left the team of `ticket` (the relay confirmed it): it is no
    /// longer one of this account's teams, cached or known (#1268). The
    /// epoch is bumped under the lock a sync commits and remembers under,
    /// so a sync that read `team_list` before the leave commits nothing,
    /// whether or not the relay pushes `team_member_left`, and cannot
    /// remember the team again. The relay's close of the team topic is
    /// forgotten too, so that a rejoin joins the topic again. The row is
    /// deleted outside the lock. Does nothing if the account joined the
    /// team again since the leave was sent.
    pub(super) fn forget_left_team(
        &self,
        pins: &PinStore,
        ticket: LeaveTicket,
    ) -> Result<(), RelayError> {
        let team_id = {
            let mut st = self.lock();
            let Some(team_id) = st.leaves.answered(ticket) else {
                return Ok(());
            };
            st.epoch += 1;
            st.list.teams.retain(|t| t.team_id != team_id);
            st.drop_unconfirmed(team_id);
            st.presence.remove(&team_id);
            st.live.remove(&team_id);
            st.closed.remove(&team_id);
            st.join_refused.remove(&team_id);
            st.leaves.unconfirmed.remove(&team_id);
            st.known.forget(team_id);
            self.publish(&st);
            team_id
        };
        self.forget_known(pins, team_id)
    }

    /// Delete `team_id` from the known teams, and its leave, outside the
    /// lock.
    pub(super) fn forget_known(&self, pins: &PinStore, team_id: Uuid) -> Result<(), RelayError> {
        let forgotten = pins.forget_known_team(team_id);
        // After the delete too, for a sync that listed the team anew
        // meanwhile: the copy never holds a team the table does not.
        self.lock().known.forget(team_id);
        forgotten
    }

    /// The relay refused the leave, and the account is still in the team.
    pub(super) fn leave_refused(&self, pins: &PinStore, ticket: LeaveTicket) {
        let over = {
            let mut st = self.lock();
            st.leaves
                .answered(ticket)
                .filter(|t| !st.leaves.is_pending(*t))
        };
        if let Some(team) = over {
            clear_row(pins, team);
        }
    }

    /// The user asked to leave a team and the relay did not confirm it
    /// ([`Leaves::unconfirmed`]). The epoch is bumped so that only a sync
    /// that starts from here on settles it. Nothing is recorded if the
    /// account joined the team again since the leave was sent.
    pub(super) fn leave_unconfirmed(&self, ticket: LeaveTicket) {
        let mut st = self.lock();
        let Some(team) = st.leaves.answered(ticket) else {
            return;
        };
        st.epoch += 1;
        st.leaves.unconfirmed.insert(team);
        drop(st);
        self.request_sync();
    }

    /// The account joined `team_id` again: no earlier leave of it counts
    /// any more.
    pub(super) fn void_leaves(&self, pins: &PinStore, team_id: Uuid) {
        self.lock().leaves.void(team_id);
        clear_row(pins, team_id);
    }
}

impl TeamsState {
    /// An accepted invite may have joined a team, and its checks did not
    /// run. Only the relay said which team, and it could name another than
    /// the one it joined: were just that one's leaves voided, it could then
    /// hide a team the user is back in and have it forgotten. So no earlier
    /// leave of any team counts any more.
    pub(super) fn void_all_leaves(&self, pins: &PinStore) {
        {
            let mut st = self.lock();
            st.leaves.sent.clear();
            st.leaves.unconfirmed.clear();
        }
        if let Err(e) = pins.clear_leaves() {
            tracing::warn!(target: "claudette::relay", error = %e, "could not clear the voided team leaves");
        }
    }
}

/// Delete the row of a leave that is over.
pub(super) fn clear_row(pins: &PinStore, team_id: Uuid) {
    if let Err(e) = pins.clear_leave(team_id) {
        tracing::warn!(target: "claudette::relay", team = %team_id, error = %e, "could not clear a settled team leave");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two leaves of one team: the first went unconfirmed, the second is
    /// still under way. A list that has the team settles the first, but its
    /// row belongs to the second too, and must stay for it.
    #[test]
    fn settling_a_leave_keeps_the_row_another_one_still_needs() {
        let (team, stayed, gone) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let mut leaves = Leaves::default();
        leaves.unconfirmed.extend([team, stayed, gone]);
        let second = leaves.send(team);
        let listed = HashSet::from([team, stayed]);
        assert_eq!(leaves.settle(&listed), (vec![gone], vec![stayed]));
        assert_eq!(leaves.answered(second), Some(team), "still under way");
    }
}
