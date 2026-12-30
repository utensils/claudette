//! What an agent's turn end means for the run it belongs to. Pure: the
//! caller reads the run and the session, acts, and stores the result.
//!
//! Acting on a turn end, in order, under the session's turn-end lock:
//! 1. [`decide_turn_end`] on the run as it is now;
//! 2. for [`TurnAction::RemindOrSettle`], unless [`may_remind`] says a newer
//!    turn decides, claim the run's one reminder in storage and send
//!    [`report_reminder`]; a run whose reminder was spent settles;
//! 3. before settling for any reason but a person's stop, read the session
//!    again and leave the run open if a [`newer_turn_running`].

use serde::Serialize;

use super::SessionLiveness;

/// How a chat turn ended, as the stream loop saw it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct TurnEnd {
    /// The turn ended with a successful result.
    pub completed_ok: bool,
    /// A person stopped the turn.
    pub stopped_by_user: bool,
    /// The session is waiting on a question, plan or approval.
    pub needs_attention: bool,
}

/// What a run was doing when its session's turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunPhase {
    /// Not started yet, or settled already: a turn end changes nothing.
    NotRunning,
    Running,
    /// Flagged as waiting on a person.
    NeedsAttention,
}

/// What to do about a turn end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnAction {
    Ignore,
    /// Flag the run for attention.
    MarkAttention,
    /// Settle the run as stopped by a person.
    SettleStopped,
    /// Settle the run as failed: its turn ended in an error.
    SettleFailed,
    /// The turn ended normally with no report: send the one reminder, or
    /// settle the run as missing its report if that was sent already.
    RemindOrSettle,
}

/// [`decide_turn_end`]'s answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnPlan {
    /// The run is flagged for attention and the turn ended without a
    /// pending prompt: clear the flag before acting.
    pub clear_attention: bool,
    pub action: TurnAction,
}

/// Decide what a turn end means for a run in `phase`.
pub fn decide_turn_end(phase: RunPhase, end: TurnEnd) -> TurnPlan {
    let plan = |action| TurnPlan {
        clear_attention: false,
        action,
    };
    if phase == RunPhase::NotRunning {
        return plan(TurnAction::Ignore);
    }
    if end.stopped_by_user {
        return plan(TurnAction::SettleStopped);
    }
    if end.needs_attention {
        return plan(if phase == RunPhase::Running {
            TurnAction::MarkAttention
        } else {
            TurnAction::Ignore
        });
    }
    TurnPlan {
        clear_attention: phase == RunPhase::NeedsAttention,
        action: if end.completed_ok {
            TurnAction::RemindOrSettle
        } else {
            TurnAction::SettleFailed
        },
    }
}

/// Whether the report reminder may be sent into the session now. When not,
/// a newer turn, a pending prompt or background work is in the way: leave
/// the run open, and its end decides.
pub fn may_remind(session: Option<SessionLiveness>) -> bool {
    session.is_none_or(SessionLiveness::idle)
}

/// Whether a turn is in flight right now. Two stream loops can end on one
/// shared result, so a run whose session is still working is not settled.
pub fn newer_turn_running(session: Option<SessionLiveness>) -> bool {
    session.is_some_and(|s| s.busy)
}

/// The reminder for a turn that ended with no report, with the caller's
/// `instructions` for writing one.
pub fn report_reminder(instructions: &str) -> String {
    format!(
        "Your turn ended without a report. Finish by calling `report_submit` now; \
         this is the only reminder, and the run is recorded as failed (missing report) \
         if the next turn also ends without one.\n\n{instructions}"
    )
}
