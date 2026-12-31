//! `session: <step>`: an agent goes on in the chat of an earlier one.

use super::super::format::Step;
use super::super::store::LoadedRun;
use super::Done;
use super::bot::BotCopy;
use crate::bots::model::handle_key;
use crate::db::Database;
use crate::model::SessionStatus;
use crate::model::workflow::{WorkflowAgentStatus, WorkflowRunAgent};

/// The chat an agent goes on in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Earlier {
    pub session: String,
    /// The last visit of this run that worked there. What is older is known in
    /// that chat.
    pub visit: u32,
}

/// The chat `row`'s agent already has, when an earlier agent of the run worked
/// in it.
pub(super) fn recorded(rows: &[WorkflowRunAgent], row: &WorkflowRunAgent) -> Option<Earlier> {
    let session = row.chat_session_id.clone()?;
    let there = |r: &&WorkflowRunAgent| {
        r.action_id != row.action_id && r.chat_session_id.as_ref() == Some(&session)
    };
    let visit = rows.iter().filter(there).map(|r| r.visit).max()?;
    Some(Earlier { session, visit })
}

/// The chat of the latest finished agent of the step that `row`'s step names,
/// or `None` to begin in a new one:
///
/// - the step names none, or that one has no finished agent with a chat;
/// - its bot was another one;
/// - the chat was closed;
/// - an earlier try of this visit failed there. The chat itself may be what is
///   wrong, and would be again;
/// - the bot may do less now than it could there. Its live agent would keep the
///   higher level for a while.
pub(super) fn earlier(
    db: &Database,
    run: &LoadedRun,
    rows: &[WorkflowRunAgent],
    row: &WorkflowRunAgent,
    copy: &BotCopy,
) -> Done<Option<Earlier>> {
    let Some(Step::Agents(step)) = run.workflow.definition().steps.get(&row.step) else {
        return Ok(None);
    };
    // Bots called from a chat always begin in a new one.
    let (Some(_), Some(named)) = (&run.origin, &step.session) else {
        return Ok(None);
    };
    let finished = |r: &&WorkflowRunAgent| {
        r.step == *named && r.status == WorkflowAgentStatus::Finished && r.visit < row.visit
    };
    let latest = rows.iter().filter(finished).map(|r| r.visit).max();
    let mut there = rows
        .iter()
        .filter(finished)
        .filter(|r| Some(r.visit) == latest && handle_key(&r.bot) == handle_key(&row.bot));
    let Some((then, session)) = there
        .next_back()
        .and_then(|r| Some((r, r.chat_session_id.clone()?)))
    else {
        return Ok(None);
    };
    let failed = |r: &WorkflowRunAgent| {
        r.visit == row.visit
            && r.action_id != row.action_id
            && r.chat_session_id.as_ref() == Some(&session)
    };
    let could = BotCopy::read(&then.bot_config).map(|then| then.bot.permission);
    let chat = db.get_chat_session(&session)?;
    if rows.iter().any(failed)
        || could.is_ok_and(|could| could > copy.bot.permission)
        || chat.is_none_or(|chat| chat.status != SessionStatus::Active)
    {
        return Ok(None);
    }
    let there = |r: &&WorkflowRunAgent| r.chat_session_id.as_ref() == Some(&session);
    let visit = rows.iter().filter(there).map(|r| r.visit).max();
    Ok(visit.map(|visit| Earlier { session, visit }))
}
