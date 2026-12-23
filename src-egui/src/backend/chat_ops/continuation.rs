//! Continue a fork or rollback without leaking later prompts to the agent.
use crate::backend::agent_runtime::Runtime;
use claudette::{
    agent::history_seeder::build_migration_prelude,
    db::Database,
    model::{ChatRole, ChatSession, ConversationCheckpoint},
};

/// Only the latest answer can use a harness's whole transcript. For ACP,
/// ask the live process to branch it. The core handles Claude JSONL.
pub(super) async fn fork(
    db: &Database,
    runtime: &Runtime,
    source: &ConversationCheckpoint,
    dest: &str,
) -> rusqlite::Result<()> {
    if claudette::fork::can_resume_at(db, source)? {
        let active = runtime
            .sessions
            .lock()
            .await
            .get(&source.chat_session_id)
            .map(|l| l.session.clone());
        if let Some(agent) = active
            && let Some(Ok(id)) = agent.fork_acp_session().await
            && !id.trim().is_empty()
            && claudette::fork::can_resume_at(db, source)?
        {
            let turns = db
                .get_chat_session(&source.chat_session_id)?
                .map_or(1, |s| s.turn_count.max(1));
            return db.save_chat_session_state(dest, &id, turns);
        }
    }
    // Just like rollback, a fresh id at turn zero marks retained history,
    // including across restarts. The first send will seed it from SQLite.
    db.save_chat_session_state(dest, &uuid::Uuid::new_v4().to_string(), 0)
}

/// Run before inserting the outgoing message. New chats and an explicit
/// reset have no saved id. A normal resume has a positive turn count.
pub(in crate::backend) fn seed(
    db: &Database,
    runtime: &Runtime,
    session: &ChatSession,
) -> rusqlite::Result<()> {
    if session.turn_count != 0 || session.session_id.as_deref().is_none_or(|id| id.is_empty()) {
        return Ok(());
    }
    let Some(last) = db.list_checkpoints_for_session(&session.id)?.pop() else {
        return Ok(());
    };
    let mut messages = db.list_chat_messages_for_session(&session.id)?;
    let Some(boundary) = messages.iter().rposition(|m| m.id == last.message_id) else {
        return Ok(());
    };
    messages.truncate(boundary + 1);
    messages.retain(|m| m.role != ChatRole::System);
    runtime.set_history_prelude(&session.id, build_migration_prelude(&messages));
    Ok(())
}
