//! Holding the lead's wakes after the owner stops it.
//!
//! When the owner presses Stop in the lead's session, wakes would otherwise
//! re-wake the lead seconds later whenever items are pending. Instead a
//! [`LEAD_WAKES_HELD`] note is written and wakes are held until the owner
//! next sends a message in the lead's session or resumes the factory, which
//! writes [`LEAD_WAKES_RELEASED`]. The newest of the two notes decides, so
//! the hold survives a restart and the supervisor tick respects it.

use crate::db::Database;
use crate::model::{Factory, RoleKind};

use super::Result;

pub const LEAD_WAKES_HELD: &str = "lead_wakes_held";
pub const LEAD_WAKES_RELEASED: &str = "lead_wakes_released";
const KEYS: &[&str] = &[LEAD_WAKES_HELD, LEAD_WAKES_RELEASED];

/// The held note's text, which the board shows.
pub const HELD_BODY: &str = "Lead stopped by you; wakes held";

/// Whether the factory's lead wakes are held.
pub fn wakes_held(db: &Database, factory_id: &str) -> Result<bool> {
    Ok(db.latest_factory_note_key(factory_id, KEYS)?.as_deref() == Some(LEAD_WAKES_HELD))
}

/// The id the notes are filed under: the factory's lead run, or the
/// factory itself when it has none.
fn lead_run_id(db: &Database, factory: &Factory) -> Result<String> {
    Ok(db
        .list_factory_runs(&factory.id)?
        .into_iter()
        .find(|r| r.role_kind == RoleKind::Lead)
        .map_or_else(|| factory.id.clone(), |r| r.id))
}

/// Hold the lead's wakes (the owner stopped the lead). Returns whether this
/// call started the hold.
pub fn hold_wakes(db: &Database, factory: &Factory) -> Result<bool> {
    Ok(db
        .insert_factory_toggle_note(
            &factory.id,
            &lead_run_id(db, factory)?,
            KEYS,
            LEAD_WAKES_HELD,
            None,
            HELD_BODY,
            &serde_json::json!({}),
        )?
        .is_some())
}

/// Release held wakes; `why` is the owner's act ("message" or "resume").
/// Returns whether wakes were held.
pub fn release_wakes(db: &Database, factory: &Factory, why: &str) -> Result<bool> {
    Ok(db
        .insert_factory_toggle_note(
            &factory.id,
            &lead_run_id(db, factory)?,
            KEYS,
            LEAD_WAKES_RELEASED,
            Some(LEAD_WAKES_HELD),
            &format!("Lead wakes resumed ({why})"),
            &serde_json::json!({ "reason": why }),
        )?
        .is_some())
}

#[cfg(test)]
mod tests;
