//! Prompts for runs that met a bot editing files in the workspace, kept until
//! the bot is done, also across a restart of the app.
//!
//! - A prompt is kept only for a run that is open, and dropped when the run
//!   settles.
//! - It is claimed before it is sent, so it is sent at most once. One that was
//!   claimed when the app died may have gone out: [`recover`] drops it, and the
//!   reconcile that follows fails the run, which tells the lead.
//! - The prompts of one run go out in order.
//! - A run with a prompt that waits has no live session, or an idle one. The
//!   app asks [`waiting_or_sending_runs`] before it takes that for a failure
//!   or for silence.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::Result;
use super::recipe::ResolvedRole;
use crate::agent_host::SendSpec;
use crate::db::Database;
use crate::model::RecipeAgent;

/// What a reviewer's fallback agent needs, kept with the reviewer's first
/// prompt: if that cannot be sent, the fallback gets it instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standby {
    pub role: ResolvedRole,
    /// The agent the prompt is for.
    pub agent: RecipeAgent,
    pub text: String,
    /// The prompt for an agent that cannot run slash commands.
    pub without_commands: Option<String>,
}

/// The next prompt of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingSend {
    pub id: i64,
    pub run_id: String,
    pub chat_session_id: String,
    pub prompt: String,
    /// `None` when it cannot be read. Then nothing may be sent.
    pub spec: Option<SendSpec>,
    pub standby: Option<Standby>,
}

fn json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value)
        .map_err(|e| super::FactoryError::Invalid(format!("unreadable send settings: {e}")))
}

/// Keep a prompt until the workspace is free. `false` when the run was settled
/// meanwhile, and nothing is kept.
pub fn put_off(
    db: &Database,
    run_id: &str,
    chat_session_id: &str,
    prompt: &str,
    spec: &SendSpec,
    standby: Option<&Standby>,
) -> Result<bool> {
    let standby = standby.map(json).transpose()?;
    Ok(db.insert_factory_waiting_send(
        run_id,
        chat_session_id,
        prompt,
        &json(spec)?,
        standby.as_deref(),
    )?)
}

/// The prompts to try now: the first of each open run.
pub fn due(db: &Database) -> Result<Vec<WaitingSend>> {
    let rows = db.due_factory_waiting_sends()?.into_iter();
    let sends = rows.map(|row| WaitingSend {
        spec: serde_json::from_str(&row.spec_json).ok(),
        standby: row
            .standby_json
            .and_then(|json| serde_json::from_str(&json).ok()),
        id: row.id,
        run_id: row.run_id,
        chat_session_id: row.chat_session_id,
        prompt: row.prompt,
    });
    Ok(sends.collect())
}

/// Take a prompt to send it. `false` when another caller has it, or the run is
/// settled.
pub fn claim(db: &Database, id: i64) -> Result<bool> {
    Ok(db.claim_factory_waiting_send(id)?)
}

/// The bot still edits files: the prompt waits on.
pub fn give_back(db: &Database, id: i64) -> Result<()> {
    Ok(db.unclaim_factory_waiting_send(id)?)
}

/// The run moved to its fallback agent: the claimed prompt `id` waits again, as
/// `prompt` for the new session. Later prompts of the run follow it there.
pub fn hand_over(
    db: &Database,
    id: i64,
    chat_session_id: &str,
    prompt: &str,
    spec: &SendSpec,
) -> Result<()> {
    Ok(db.move_factory_waiting_sends(id, chat_session_id, prompt, &json(spec)?)?)
}

/// Whether the prompt is still kept. It goes with its run.
pub fn is_kept(db: &Database, id: i64) -> Result<bool> {
    Ok(db.has_factory_waiting_send(id)?)
}

/// The prompt was sent.
pub fn sent(db: &Database, id: i64) -> Result<()> {
    Ok(db.delete_factory_waiting_send(id)?)
}

/// The open runs with a prompt that waits and is not being sent. For the end of
/// a turn: one that ends while the prompt is sent may be the prompt's own.
pub fn waiting_runs(db: &Database) -> Result<HashSet<String>> {
    Ok(db.factory_runs_with_waiting_sends(false)?)
}

/// [`waiting_runs`], and the runs whose prompt is being sent right now: their
/// session may not be live yet. None of them is silent or out of work.
pub fn waiting_or_sending_runs(db: &Database) -> Result<HashSet<String>> {
    Ok(db.factory_runs_with_waiting_sends(true)?)
}

/// Call once when the app starts, before runs are reconciled. See the module
/// docs. Returns how many prompts were dropped.
pub fn recover(db: &Database) -> Result<usize> {
    Ok(db.drop_interrupted_factory_sends()?)
}

#[cfg(test)]
#[path = "waiting_sends/tests.rs"]
mod tests;
