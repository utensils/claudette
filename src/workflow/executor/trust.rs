//! A repository's bot is only sent to while its workspace is trusted.

use super::bot::BotCopy;
use super::reason;
use crate::bots::{self, BotSource, WorkspaceTrust};
use crate::db::Database;

/// Why `copy` may not be sent to in `workspace_id` now, or `None` when it may.
/// Your own and built-in bots always may: the agent launch limits them in an
/// untrusted workspace, as it does every agent ([`crate::code_trust::agent`]).
pub(super) fn refusal(db: &Database, copy: &BotCopy, workspace_id: &str) -> Option<&'static str> {
    let trusted = copy.source != BotSource::Repository
        || bots::trust::of_workspace(db, workspace_id) == WorkspaceTrust::Trusted;
    (!trusted).then_some(reason::WORKSPACE_NOT_TRUSTED)
}

/// [`refusal`] for the workspace `session` is in.
pub(super) fn refusal_in(db: &Database, copy: &BotCopy, session: &str) -> Option<&'static str> {
    let chat = db.get_chat_session(session).ok().flatten();
    // No workspace has an empty id, so an unknown one is not trusted.
    let workspace_id = chat.map(|chat| chat.workspace_id).unwrap_or_default();
    refusal(db, copy, &workspace_id)
}
