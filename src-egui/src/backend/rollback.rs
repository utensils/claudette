//! Checkpoint restore and rollback (`rollback_to_checkpoint`).
//!
//! - **Restore files only**: the worktree goes back to the checkpoint (its
//!   SQLite snapshot, or the legacy git commit); the conversation is kept.
//! - **Restore files & chat**: the same, then the session's messages and
//!   checkpoints after it are deleted, its agent process is stopped, the
//!   prior agent session is ended as rolled back, and a fresh session id
//!   (turn count 0) is recorded. The surviving messages become a history
//!   prelude the next turn sends ahead of the user's text, so the agent
//!   still remembers them (the prior transcript can't be resumed: it holds
//!   the deleted turns).
//!
//! Files are restored before any DB write, so a failed restore leaves the
//! conversation intact. A session with a turn running is refused.

use claudette::agent::history_seeder::build_migration_prelude;
use claudette::db::Database;
use claudette::model::{ChatRole, ConversationCheckpoint, EndReason};
use claudette::ops::OpsError;
use claudette::ops::code_trust::restore_saved;

use super::code_trust::{TrustHooks, WorkspaceSessions, on_db};
use super::{Event, ToastKind, Worker, with_db};

mod clear;
pub mod turn;
pub use clear::ClearRequest;
pub(super) use clear::clear_conversation;

#[derive(Debug, Clone, PartialEq)]
pub struct RestoreRequest {
    pub workspace_id: String,
    pub worktree: String,
    pub checkpoint_id: String,
    /// `Some`: also roll this chat session back to the checkpoint.
    pub chat_session_id: Option<String>,
}

/// A checkpoint belongs to the session it was taken in; legacy rows (no
/// session id) are accepted for whichever session asks.
pub fn check_owner(cp: &ConversationCheckpoint, chat_session_id: &str) -> Result<(), String> {
    if !cp.chat_session_id.is_empty() && cp.chat_session_id != chat_session_id {
        return Err("Checkpoint does not belong to this session".into());
    }
    Ok(())
}

/// The destructive half of a chat rollback, after the files are restored.
/// Returns the prelude for the next turn (`None`: nothing survived).
pub fn rollback_chat(
    db: &Database,
    chat_session_id: &str,
    cp: &ConversationCheckpoint,
    new_session_id: &str,
) -> Result<Option<String>, String> {
    enum TxErr {
        Db(rusqlite::Error),
        Msg(String),
    }
    impl From<rusqlite::Error> for TxErr {
        fn from(e: rusqlite::Error) -> Self {
            Self::Db(e)
        }
    }
    db.in_transaction(|db| {
        let session = db
            .get_chat_session(chat_session_id)?
            .ok_or_else(|| TxErr::Msg("Chat session not found".to_string()))?;
        db.delete_session_messages_after(chat_session_id, &cp.message_id)?;
        db.delete_session_checkpoints_after(chat_session_id, cp.turn_index)?;
        let surviving: Vec<_> = db
            .list_chat_messages_for_session(chat_session_id)?
            .into_iter()
            // Control-flow rows carry no conversation context.
            .filter(|m| !matches!(m.role, ChatRole::System))
            .collect();
        let prelude = build_migration_prelude(&surviving);
        if let Some(prior) = session.session_id.as_deref().filter(|s| !s.is_empty()) {
            let _ = db.end_agent_session(prior, EndReason::RolledBack);
        }
        db.save_chat_session_state(chat_session_id, new_session_id, 0)?;
        Ok(prelude)
    })
    .map_err(|e| match e {
        TxErr::Db(e) => e.to_string(),
        TxErr::Msg(s) => s,
    })
}

async fn restore_files(
    w: &Worker,
    cp: &ConversationCheckpoint,
    worktree: &str,
) -> Result<(), String> {
    if cp.has_file_state {
        // Core `restore_snapshot` atomically rejects empty/pruned snapshots
        // immediately after loading `checkpoint_files`, avoiding any TOCTOU
        // race with concurrent retention pruning.
        claudette::snapshot::restore_snapshot(&w.db_path, &cp.id, worktree)
            .await
            .map_err(|e| e.to_string())
    } else if let Some(commit) = &cp.commit_hash {
        claudette::git::restore_to_commit(worktree, commit)
            .await
            .map_err(|e| e.to_string())
    } else {
        Err("This checkpoint has no saved file state".to_string())
    }
}

/// [`restore_files`], and a workspace whose fork code the user allowed only
/// later is untrusted again.
async fn restore_code(
    w: &Worker,
    cp: &ConversationCheckpoint,
    worktree: &str,
) -> Result<(), String> {
    let (w2, cp, worktree) = (w.clone(), cp.clone(), worktree.to_owned());
    on_db(w, async move |db| {
        let (hooks, sessions) = (TrustHooks(w2.clone()), WorkspaceSessions(&w2));
        let files = async {
            restore_files(&w2, &cp, &worktree)
                .await
                .map_err(OpsError::Other)
        };
        let (id, saved_at) = (&cp.workspace_id, &cp.created_at);
        restore_saved(db, &hooks, &sessions, id, saved_at, files)
            .await
            .map_err(|e| e.to_string())
    })
    .await
}

struct WsOpGuard<'a> {
    worker: &'a Worker,
    workspace_id: String,
}

impl Drop for WsOpGuard<'_> {
    fn drop(&mut self) {
        self.worker.runtime.release_workspace_op(&self.workspace_id);
    }
}

/// Reserve the entire workspace before inspecting either the message tail
/// or a file snapshot. A different chat may be writing to the same checkout.
async fn reserve<'a>(w: &'a Worker, ws: &str, cs: Option<&str>) -> Result<WsOpGuard<'a>, String> {
    let id = ws.to_owned();
    let sessions = with_db(w, move |db| {
        Ok(db
            .list_chat_sessions_for_workspace(&id, true)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|s| s.id)
            .collect::<Vec<_>>())
    })
    .await?;
    if cs.is_some_and(|cs| !sessions.iter().any(|s| s == cs)) {
        return Err("Chat session does not belong to this workspace".into());
    }
    let extra_running = w
        .running
        .lock()
        .map_err(|_| "Cannot check running agents")?
        .keys()
        .any(|sid| sessions.contains(sid));
    w.runtime
        .reserve_workspace_op(ws, extra_running)
        .map_err(|_| "Cannot rollback while an agent is running in this workspace".to_string())?;
    Ok(WsOpGuard {
        worker: w,
        workspace_id: ws.into(),
    })
}

fn clear_chat(db: &Database, cs: &str) -> Result<(), String> {
    db.in_transaction(|db| -> rusqlite::Result<()> {
        let session = db
            .get_chat_session(cs)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        db.delete_chat_messages_for_session(cs)?;
        db.delete_session_checkpoints_after(cs, -1)?;
        if let Some(prior) = session.session_id.filter(|id| !id.is_empty()) {
            db.end_agent_session(&prior, EndReason::RolledBack)?;
        }
        db.clear_chat_session_state(cs)
    })
    .map_err(|e| e.to_string())
}

async fn reset_session(
    w: &Worker,
    cs: String,
    checkpoint: Option<ConversationCheckpoint>,
) -> Result<(), String> {
    // A persistent process still holds the old turns. Retire it before
    // creating the fresh session, and resolve any open prompts.
    let ids = w.runtime.close(&cs).await;
    super::mcp_bridge::resolved(w, &cs, ids);
    let cs_db = cs.clone();
    let prelude = with_db(w, move |db| match checkpoint {
        Some(cp) => rollback_chat(db, &cs_db, &cp, &uuid::Uuid::new_v4().to_string()),
        None => clear_chat(db, &cs_db).map(|()| None),
    })
    .await?;
    super::remote::forward::runs_invalidated(&cs);
    w.runtime.set_history_prelude(&cs, prelude);
    Ok(())
}

async fn run(w: &Worker, req: &RestoreRequest) -> Result<(), String> {
    let _guard = reserve(w, &req.workspace_id, req.chat_session_id.as_deref()).await?;
    let id = req.checkpoint_id.clone();
    let cp = with_db(w, move |db| {
        db.get_checkpoint(&id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Checkpoint not found".to_string())
    })
    .await?;
    if cp.workspace_id != req.workspace_id {
        return Err("Checkpoint does not belong to this workspace".into());
    }
    if let Some(cs) = &req.chat_session_id {
        check_owner(&cp, cs)?;
    }
    restore_code(w, &cp, &req.worktree).await?;
    if let Some(cs) = req.chat_session_id.clone() {
        reset_session(w, cs, Some(cp)).await?;
    }
    Ok(())
}

pub async fn restore(w: &Worker, req: RestoreRequest) {
    let result = run(w, &req).await;
    match &result {
        Ok(()) if req.chat_session_id.is_some() => w.emitter.toast(
            ToastKind::Success,
            "Restored files and chat to the checkpoint",
        ),
        Ok(()) => w
            .emitter
            .toast(ToastKind::Success, "Restored files to the checkpoint"),
        Err(e) => w
            .emitter
            .toast(ToastKind::Error, format!("Restore failed: {e}")),
    }
    w.emitter.emit(Event::CheckpointRestored {
        workspace_id: req.workspace_id,
        checkpoint_id: req.checkpoint_id,
        chat_session_id: req.chat_session_id,
        ok: result.is_ok(),
    });
}

/// `Changes` → Checkpoints for the active session: its own checkpoints
/// plus legacy rows with no session id (taken before sessions existed).
pub fn scope_to_session(
    list: Vec<ConversationCheckpoint>,
    chat_session_id: Option<&str>,
) -> Vec<ConversationCheckpoint> {
    match chat_session_id {
        Some(cs) => list
            .into_iter()
            .filter(|c| c.chat_session_id.is_empty() || c.chat_session_id == cs)
            .collect(),
        None => list,
    }
}

#[cfg(test)]
#[path = "rollback_tests.rs"]
mod tests;
