//! Waking the lead. After a run settles or its attention changes, the lead
//! gets ONE short message the next time it is idle, listing everything
//! since the last wake. What is pending comes from the event log
//! (`claudette::factory::orchestration::pending_wake`), so nothing is lost
//! across a restart; this module only decides when to deliver.
//!
//! - [`enqueue`] schedules a delivery after the debounce (3 s). Triggers
//!   during the debounce share it.
//! - Delivery runs under a per-factory lock, reads the batch, and sends it
//!   only if the factory is active and the lead session is free: not
//!   mid-turn and not waiting on a question. Background tasks the lead left
//!   running do not count. Then it moves the cursor.
//! - A lead session that no longer exists opens one owner action and is
//!   then skipped quietly.
//! - A busy lead is not queued for: the lead's own turn end calls
//!   [`enqueue`] again, and the supervisor re-triggers pending wakes every
//!   30 s. Sending into a busy session is avoided because a new send denies
//!   a pending question and, without a persistent process, stops the turn.
//! - After the owner stops the lead, wakes are held (`lead_hold`) until the
//!   owner messages the lead or resumes the factory.
//! - A factory whose spend has reached its budget is not woken either
//!   (`budget_hold`, D44), because a lead turn spends: its items stay
//!   pending until the owner raises or clears the budget. One wake is still
//!   sent per budget value, with the pending items and a line telling the
//!   lead to record where things stand and stop. Every other rule comes
//!   first, so that wake also waits for a paused factory, a stopped lead
//!   and a busy one.
//! - A paused, completed or archived factory keeps its items pending.
//!   `resume_factory` callers (T6a) call [`enqueue`]; the supervisor tick
//!   also picks them up.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::AppHandle;

use claudette::factory::budget_hold;
use claudette::factory::orchestration as orch;
use claudette::factory::recipe;
use claudette::factory::runs;
use claudette::factory::state as fstate;
use claudette::model::{RoleKind, SessionStatus};

use super::host::{Host, SendSpec, TauriHost};
use super::orchestrator::{
    OrchResult, OrchestratorError, codes, db_ok, open, send_spec, send_spec_for_run,
};

/// One factory's delivery state.
#[derive(Default)]
pub(crate) struct WakeSlot {
    /// A delivery is scheduled and has not started yet.
    scheduled: AtomicBool,
    /// Held while delivering, so two deliveries never overlap.
    delivering: tokio::sync::Mutex<()>,
}

#[derive(Default)]
pub(crate) struct WakeSlots {
    slots: Mutex<HashMap<String, Arc<WakeSlot>>>,
}

impl WakeSlots {
    fn slot(&self, factory_id: &str) -> Arc<WakeSlot> {
        self.slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(factory_id.to_string())
            .or_default()
            .clone()
    }
}

/// Schedule delivery of the factory's pending wake. Safe to call from any
/// async context, as often as you like.
// Entry point for the MCP tools (T10), IPC/CLI (T9) and resume_factory (T6a).
#[allow(dead_code)]
pub(crate) fn enqueue(app: &AppHandle, factory_id: &str) {
    enqueue_with(&TauriHost::for_app(app), factory_id);
}

pub(crate) fn enqueue_with(host: &Host, factory_id: &str) {
    let slot = host.runtime().wake.slot(factory_id);
    if slot.scheduled.swap(true, Ordering::SeqCst) {
        return;
    }
    let host = host.clone();
    let factory_id = factory_id.to_string();
    // Not `tokio::spawn`: callers include plain threads (a report submitted
    // from a blocking IPC handler) with no runtime of their own.
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(host.runtime().wake_debounce).await;
        slot.scheduled.store(false, Ordering::SeqCst);
        // Every settle enqueues a wake, so this is where a review group whose
        // last member just settled resolves (and its merge run starts), then
        // the deterministic state machine advances any mechanical handoffs
        // before deciding whether the lead still needs to be woken.
        if !host.runtime().auto_advance {
            super::review::resolve_groups_with(&host, &factory_id).await;
        }
        if let Err(e) = deliver_with(&host, &factory_id).await {
            tracing::warn!(
                target: "claudette::factory",
                factory_id = %factory_id,
                error = %e,
                "lead wake not delivered; it stays pending"
            );
        }
    });
}

/// What one delivery attempt did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// The message went out and the cursor moved.
    Sent,
    /// Nothing pending (or only lead events, which move the cursor).
    Nothing,
    /// Items are pending but the factory is not active or has no lead
    /// session.
    NotAllowed,
    /// Items are pending but the owner stopped the lead; they wait until
    /// the owner messages the lead or resumes the factory.
    Held,
    /// Items are pending but the lead is mid-turn or waiting on a person.
    LeadBusy,
    /// Items are pending but the lead's session no longer exists. One owner
    /// action says so; later attempts stay quiet.
    LeadMissing,
    /// Items are pending but spend has reached the budget and the one
    /// final wake for this budget went out already; they wait until the
    /// owner raises or clears the budget.
    BudgetHeld,
}

/// Deliver the pending wake now, if the lead is idle. Serialized per
/// factory; the cursor makes a second delivery of the same batch a no-op.
pub(crate) async fn deliver_with(host: &Host, factory_id: &str) -> OrchResult<Delivery> {
    let slot = host.runtime().wake.slot(factory_id);
    let _delivering = slot.delivering.lock().await;
    let (factory, batch, spec, over_budget) = {
        let mut attempt = 0usize;
        loop {
            let mut progressed = false;
            if host.runtime().auto_advance {
                super::review::resolve_groups_with(host, factory_id).await;
                progressed = super::state_machine::advance_with(host, factory_id).await;
            }
            let lead_busy = if host.runtime().auto_advance {
                super::state_machine::is_lead_busy(host, factory_id).await
            } else {
                false
            };
            let db = open(host)?;
            let factory = fstate::get_factory(&db, factory_id)?;
            // Seen on every attempt, also with nothing pending: the owner
            // action exists as soon as the hold starts.
            let (over_budget, began) = budget_hold::observe(&db, &factory)?;
            if began {
                host.emit_factory_updated(factory_id);
                if let Some(hold) = &over_budget {
                    host.notify_owner_action(
                        factory_id,
                        &format!(
                            "Budget reached: ${:.2} spent of ${:.2}",
                            hold.spent_usd, hold.budget_usd
                        ),
                        false,
                    );
                }
            }
            let Some(batch) = orch::pending_wake(&db, factory_id)? else {
                return Ok(Delivery::Nothing);
            };
            if batch.items.is_empty() {
                orch::advance_wake(&db, &batch)?;
                return Ok(Delivery::Nothing);
            }
            // Check AFTER reading `pending_wake` on the same connection so any
            // run that settled between `advance_with` and `pending_wake` is
            // guaranteed to be seen here and handled deterministically instead
            // of leaking into a spurious lead wake.
            if host.runtime().auto_advance
                && attempt < 5
                && (attempt == 0 || progressed)
                && claudette::factory::state_machine::has_pending_automation(
                    &db,
                    factory_id,
                    lead_busy,
                    super::orchestrator::case_insensitive_paths(),
                )
                .unwrap_or(false)
            {
                attempt += 1;
                continue;
            }
            if !orch::wake_allowed(&factory) {
                return Ok(Delivery::NotAllowed);
            }
            let lead_session_open = factory
                .lead_session_id
                .as_deref()
                .map(|s| db_ok(db.get_chat_session(s)))
                .transpose()?
                .flatten()
                .is_some_and(|s| s.status == SessionStatus::Active);
            if !lead_session_open {
                if orch::report_lead_session_missing(&db, &factory)? {
                    host.emit_factory_updated(factory_id);
                    host.notify_owner_action(factory_id, "Lead session is missing", false);
                }
                return Ok(Delivery::LeadMissing);
            }
            if claudette::factory::lead_hold::wakes_held(&db, factory_id)? {
                return Ok(Delivery::Held);
            }
            // Before the lead's liveness is read, so a held factory costs no
            // more than this.
            if let Some(hold) = &over_budget
                && budget_hold::final_wake_claimed(&db, factory_id, hold)?
            {
                return Ok(Delivery::BudgetHeld);
            }
            let mut spec = lead_send_spec(&db, &factory)?;
            spec.quiet_completion = true;
            break (factory, batch, spec, over_budget);
        }
    };
    let lead_session = factory.lead_session_id.clone().unwrap_or_default();
    // Background tasks do not hold the wake back: a lead's watcher may never
    // end. Only a running turn or a pending question does.
    if host
        .session(&lead_session)
        .await
        .is_some_and(|s| !s.accepts_wake())
    {
        return Ok(Delivery::LeadBusy);
    }
    // Again right before sending, still under the delivery lock: an owner
    // Stop that landed since the first check keeps the batch pending.
    if claudette::factory::lead_hold::wakes_held(&open(host)?, factory_id)? {
        return Ok(Delivery::Held);
    }
    let mut message = orch::format_wake_message(&batch);
    // The budget is the last gate: the final wake is claimed only when it
    // is about to be sent, and only the caller that wins the claim sends.
    let over_budget = claim_final_wake(host, &factory, over_budget)?;
    match &over_budget {
        FinalWake::Held => return Ok(Delivery::BudgetHeld),
        FinalWake::Claimed(hold) => {
            message = format!("{message}\n\n{}", budget_hold::final_wake_notice(hold));
        }
        FinalWake::NotOver => {}
    }
    let over_budget = match over_budget {
        FinalWake::Claimed(hold) => Some(hold),
        _ => None,
    };
    let sent =
        super::orchestrator::not_the_owner(host.send_prompt(&lead_session, &message, &spec)).await;
    if let Err(e) = sent {
        // The lead never got it: give the claim back so it is tried again.
        if let Some(hold) = &over_budget
            && let Err(e) = open(host)
                .and_then(|db| Ok(budget_hold::unclaim_final_wake(&db, factory_id, hold)?))
        {
            tracing::warn!(
                target: "claudette::factory",
                factory_id = %factory_id,
                error = %e,
                "could not give back the final wake at the budget; it will not be retried"
            );
        }
        return Err(OrchestratorError::new(codes::SEND_FAILED, e));
    }
    orch::advance_wake(&open(host)?, &batch)?;
    host.emit_factory_updated(factory_id);
    Ok(Delivery::Sent)
}

/// Whether the wake about to be sent is the final one at the budget.
enum FinalWake {
    /// The factory is not over its budget: an ordinary wake.
    NotOver,
    /// This delivery has the final wake for this hold.
    Claimed(budget_hold::OverBudget),
    /// The final wake for the budget went out already (or is another
    /// delivery's): nothing is sent.
    Held,
}

/// Claim the final wake for `hold`, read at the top of the delivery. The
/// claim re-reads the budget in its own transaction; when the owner
/// changed it meanwhile the hold is read once more, so a raised budget
/// sends an ordinary wake and a still insufficient one is claimed as
/// itself. A budget that changes yet again holds this delivery; the next
/// one sorts it out.
fn claim_final_wake(
    host: &Host,
    factory: &claudette::model::Factory,
    hold: Option<budget_hold::OverBudget>,
) -> OrchResult<FinalWake> {
    use budget_hold::FinalWakeClaim;
    let Some(hold) = hold else {
        return Ok(FinalWake::NotOver);
    };
    let db = open(host)?;
    match budget_hold::claim_final_wake(&db, &factory.id, &hold)? {
        FinalWakeClaim::Claimed => return Ok(FinalWake::Claimed(hold)),
        FinalWakeClaim::Taken => return Ok(FinalWake::Held),
        FinalWakeClaim::Stale => {}
    }
    let factory = fstate::get_factory(&db, &factory.id)?;
    let (hold, began) = budget_hold::observe(&db, &factory)?;
    if began {
        host.emit_factory_updated(&factory.id);
        if let Some(h) = &hold {
            host.notify_owner_action(
                &factory.id,
                &format!(
                    "Budget reached: ${:.2} spent of ${:.2}",
                    h.spent_usd, h.budget_usd
                ),
                false,
            );
        }
    }
    let Some(hold) = hold else {
        return Ok(FinalWake::NotOver);
    };
    Ok(
        match budget_hold::claim_final_wake(&db, &factory.id, &hold)? {
            FinalWakeClaim::Claimed => FinalWake::Claimed(hold),
            FinalWakeClaim::Taken | FinalWakeClaim::Stale => FinalWake::Held,
        },
    )
}

/// The lead's send settings: from its unsettled lead run, else the recipe's
/// lead role. Without a run the level is always the lead's (`full`, D40),
/// whatever the stored recipe says.
fn lead_send_spec(
    db: &claudette::db::Database,
    factory: &claudette::model::Factory,
) -> OrchResult<SendSpec> {
    if let Some(session) = factory.lead_session_id.as_deref()
        && let Some(run) = runs::run_for_session(db, session)?
        && run.role_kind == RoleKind::Lead
    {
        return Ok(send_spec_for_run(&run));
    }
    Ok(no_run_lead_spec(&factory.recipe))
}

/// The lead's send settings when it has no lead run to read them from.
fn no_run_lead_spec(recipe: &claudette::model::Recipe) -> SendSpec {
    let agent = recipe
        .roles
        .iter()
        .find(|r| r.kind == RoleKind::Lead)
        .and_then(|r| recipe::resolve_role(recipe, &r.id).ok())
        .and_then(|role| role.agents.first().cloned())
        .unwrap_or_default();
    send_spec(&agent, super::manage::LEAD_PERMISSION.to_string())
}

#[cfg(test)]
#[path = "wake/budget_tests.rs"]
mod budget_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::model::{Recipe, RecipeAgent, RecipeRole};

    /// D40: a stored recipe whose lead role names a lower level (written
    /// before validation refused it) still wakes the lead at `full`.
    #[test]
    fn the_no_run_fallback_sends_at_the_lead_level_whatever_the_recipe_says() {
        let recipe = Recipe {
            roles: vec![RecipeRole {
                id: "lead".into(),
                kind: RoleKind::Lead,
                agents: vec![RecipeAgent {
                    model: Some("m".into()),
                    ..Default::default()
                }],
                permission: "standard".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let spec = no_run_lead_spec(&recipe);
        assert_eq!(spec.permission, "full");
        assert_eq!(spec.model.as_deref(), Some("m"));
        assert_eq!(no_run_lead_spec(&Recipe::default()).permission, "full");
    }
}
