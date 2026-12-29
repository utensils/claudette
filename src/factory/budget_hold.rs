//! Holding the lead's wakes once spend reaches the budget (D44).
//!
//! A lead turn spends, so a factory at or over `budget_usd` stops waking
//! its lead: pending items stay pending until the owner raises or clears
//! the budget. Spend is the spawn gate's figure
//! (`Database::factory_spawn_decision`); a factory with no budget is never
//! held.
//!
//! Everything is keyed to the budget value and kept in the event log, so
//! it survives a restart and a higher budget starts afresh:
//! - [`BUDGET_HOLD_STARTED`]: written the first time the hold is observed
//!   for a budget value, together with the `budget_reached` owner action
//!   (the one a refused run plan opens). Once per value, so the action is
//!   not re-opened after the owner closes it. A budget change that ends
//!   the hold closes the open action in the same transaction
//!   (`owner_review::BUDGET_RAISED_REASON`).
//! - [`BUDGET_FINAL_WAKE`]: the claim on the one wake still sent after the
//!   budget is reached, so the lead can record where things stand. It is
//!   claimed before the send (at most one per budget value); a send that
//!   returns an error gives it back with [`BUDGET_FINAL_WAKE_UNSENT`].

use crate::db::Database;
use crate::model::{Factory, FactoryStatus, SpawnDecision};

use super::Result;
use super::runs::BUDGET_REACHED;

/// `data.event` of the note written when the hold begins for a budget.
pub const BUDGET_HOLD_STARTED: &str = "budget_hold_started";
/// `data.event` of the note claiming the final wake for a budget.
pub const BUDGET_FINAL_WAKE: &str = "budget_final_wake";
/// `data.event` of the note giving a claimed final wake back: its send
/// returned an error.
pub const BUDGET_FINAL_WAKE_UNSENT: &str = "budget_final_wake_unsent";

/// How many sends of the final wake are tried for one budget value.
pub const FINAL_WAKE_ATTEMPTS: i64 = 3;

/// Spend at or over the budget.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverBudget {
    pub spent_usd: f64,
    pub budget_usd: f64,
}

impl OverBudget {
    /// The budget as the notes are keyed: fixed-point text, so two reads
    /// of one stored budget always match.
    fn key(&self) -> String {
        format!("{:.4}", self.budget_usd)
    }

    fn data(&self, event: &str) -> serde_json::Value {
        serde_json::json!({
            "event": event,
            "budget_key": self.key(),
            "budget_usd": self.budget_usd,
            "spent_usd": self.spent_usd,
        })
    }

    fn figures(&self) -> String {
        format!("${:.2} spent of ${:.2}", self.spent_usd, self.budget_usd)
    }
}

/// The one definition of "over budget": spend at or above a set budget.
/// Read from the gate's figures, never from `blocked_by`, which reports a
/// paused factory or a full one first.
pub fn over(decision: &SpawnDecision) -> Option<OverBudget> {
    decision
        .budget_usd
        .filter(|budget| decision.spent_usd >= *budget)
        .map(|budget_usd| OverBudget {
            spent_usd: decision.spent_usd,
            budget_usd,
        })
}

/// Whether this factory's wakes are held for its budget. An ended factory
/// sends no wakes, so none is held.
pub fn holds(factory: &Factory, decision: &SpawnDecision) -> Option<OverBudget> {
    matches!(
        factory.status,
        FactoryStatus::Active | FactoryStatus::Paused
    )
    .then(|| over(decision))
    .flatten()
}

/// The text of the `budget_reached` owner action.
pub fn owner_action_body(spent_usd: f64, budget_usd: f64) -> String {
    format!(
        "Budget reached: ${spent_usd:.2} spent of ${budget_usd:.2}. No new run starts and the \
         lead is no longer woken. Raise or clear the budget to continue, or stop the factory."
    )
}

/// Read whether `factory`'s wakes are held for its budget and, the first
/// time that is seen for this budget value, record it and open the
/// `budget_reached` owner action. Returns the hold, and whether this call
/// began it.
pub fn observe(db: &Database, factory: &Factory) -> Result<(Option<OverBudget>, bool)> {
    let Some(decision) = db.factory_spawn_decision(&factory.id)? else {
        return Ok((None, false));
    };
    let Some(hold) = holds(factory, &decision) else {
        return Ok((None, false));
    };
    let began = db.begin_factory_budget_hold(
        &factory.id,
        BUDGET_HOLD_STARTED,
        BUDGET_REACHED,
        &hold.key(),
        &format!("Budget reached ({}); lead wakes held", hold.figures()),
        &owner_action_body(hold.spent_usd, hold.budget_usd),
        &hold.data(BUDGET_HOLD_STARTED),
    )?;
    Ok((Some(hold), began))
}

/// Whether the final wake for this budget value has been claimed.
pub fn final_wake_claimed(db: &Database, factory_id: &str, hold: &OverBudget) -> Result<bool> {
    Ok(db.factory_budget_note_stands(
        factory_id,
        BUDGET_FINAL_WAKE,
        BUDGET_FINAL_WAKE_UNSENT,
        &hold.key(),
    )?)
}

/// What [`claim_final_wake`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalWakeClaim {
    /// This caller has the one final wake for the budget value: it sends.
    Claimed,
    /// Another caller, or an earlier run of the app, has it: hold.
    Taken,
    /// The factory is no longer held for this budget value: the owner
    /// raised, cleared or changed the budget since the hold was read.
    /// Nothing was claimed; read the hold again.
    Stale,
}

/// Claim the one final wake for this budget value. Exactly one caller gets
/// [`FinalWakeClaim::Claimed`], across restarts and processes; it sends
/// the wake. The hold is read again inside the claim's transaction, so a
/// budget raised since `hold` was read claims nothing and no "budget
/// reached" wake goes out for a budget that no longer holds.
pub fn claim_final_wake(
    db: &Database,
    factory_id: &str,
    hold: &OverBudget,
) -> Result<FinalWakeClaim> {
    let claimed = db.claim_factory_budget_note(
        factory_id,
        BUDGET_FINAL_WAKE,
        BUDGET_FINAL_WAKE_UNSENT,
        &hold.key(),
        &format!("Final lead wake at the budget ({})", hold.figures()),
        &hold.data(BUDGET_FINAL_WAKE),
        |factory, decision| holds(factory, decision).map(|h| h.key()),
    )?;
    Ok(match claimed {
        Some(true) => FinalWakeClaim::Claimed,
        Some(false) => FinalWakeClaim::Taken,
        None => FinalWakeClaim::Stale,
    })
}

/// Give a claimed final wake back: its send returned an error, so the lead
/// never got it and a later delivery may try again. After
/// [`FINAL_WAKE_ATTEMPTS`] failed sends the claim stands instead, so a
/// backend that stays down is not retried (and logged) every supervisor
/// tick; the items then wait for a higher budget like the rest. Returns
/// whether the claim was given back.
pub fn unclaim_final_wake(db: &Database, factory_id: &str, hold: &OverBudget) -> Result<bool> {
    let given_back =
        db.count_factory_budget_notes(factory_id, BUDGET_FINAL_WAKE_UNSENT, &hold.key())?;
    if given_back + 1 >= FINAL_WAKE_ATTEMPTS {
        return Ok(false);
    }
    Ok(db.toggle_factory_budget_note(
        factory_id,
        BUDGET_FINAL_WAKE_UNSENT,
        BUDGET_FINAL_WAKE,
        &hold.key(),
        "Final lead wake at the budget was not sent; it will be tried again",
        &hold.data(BUDGET_FINAL_WAKE_UNSENT),
    )?)
}

/// What the final wake adds after the usual message.
pub fn final_wake_notice(hold: &OverBudget) -> String {
    let body = format!(
        "Budget reached: {}. No run can be planned, and no further update will reach you until \
         the owner raises the budget. This is the last one: record where things stand \
         (`decision_record`, `task_update`), start nothing new, and stop.",
        hold.figures()
    );
    super::xml::block("budget_reached", &body)
}

#[cfg(test)]
mod tests;
