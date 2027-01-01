//! What a failed command step leaves for the next step's bots.
//!
//! Whoever carries out the command gives its [`CommandResult`] as the `result`
//! of its [`Event::Finished`](super::super::event::Event::Finished), which saves
//! it with the action in the same transaction. This is the only reader of it.

use super::super::command::CommandResult;
use super::Done;
use crate::db::Database;

/// What the command of `action` left, or `None` when nothing readable is kept.
/// The step has its outcome either way.
pub(super) fn of_action(db: &Database, run_id: &str, action: &str) -> Done<Option<CommandResult>> {
    let kept = db.workflow_action_result(run_id, action)?;
    Ok(kept.and_then(|text| serde_json::from_str(&text).ok()))
}
