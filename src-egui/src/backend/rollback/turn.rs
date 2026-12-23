//! Rollback from a message footer. The visible prompt identifies the
//! request. Resolve it again in the database before deleting anything.
use super::{reserve, reset_session, restore_code};
use crate::backend::{ComposerAttachment, Event, Worker, attachments, with_db};
use crate::chat_state::history::History;
use claudette::db::Database;
use claudette::model::{AttachmentOrigin, ChatRole, ConversationCheckpoint};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub workspace_id: String,
    pub session_id: String,
    pub prompt_id: String,
    pub last_id: String,
    pub checkpoint_id: Option<String>,
    pub restore_files: bool,
}

#[derive(Clone, Debug)]
pub struct Draft {
    pub text: String,
    pub files: Vec<ComposerAttachment>,
}

fn prepare(
    db: &Database,
    req: &Request,
) -> Result<(Option<ConversationCheckpoint>, Draft), String> {
    let cs = &req.session_id;
    let messages = db
        .list_chat_messages_page(cs, i64::MAX, None)
        .map_err(|e| e.to_string())?;
    if messages.last().is_none_or(|m| m.id != req.last_id) {
        return Err("The conversation changed. Reopen the turn to roll it back.".into());
    }
    let prompt = messages
        .iter()
        .find(|m| {
            m.id == req.prompt_id && m.role == ChatRole::User && m.workspace_id == req.workspace_id
        })
        .ok_or("This prompt is no longer available.")?;
    let checkpoints = db
        .list_checkpoints_for_session(cs)
        .map_err(|e| e.to_string())?;
    let mut history = History::default();
    history.page(&messages, false, Some(checkpoints));
    let target = history
        .get(&prompt.id)
        .and_then(|t| t.rollback.as_ref())
        .filter(|t| t.checkpoint == req.checkpoint_id && (!req.restore_files || t.files))
        .ok_or("The rollback target changed. Reload the conversation.")?;
    let checkpoint = target
        .checkpoint
        .as_ref()
        .map(|id| {
            db.get_checkpoint(id)
                .map_err(|e| e.to_string())?
                .filter(|cp| cp.workspace_id == req.workspace_id && cp.chat_session_id == *cs)
                .ok_or_else(|| "Checkpoint no longer available for this chat.".to_string())
        })
        .transpose()?;
    // Attachment rows cascade on message deletion. Keep the prompt's data
    // in memory first, without picking up deliveries from the assistant.
    let files = db
        .list_attachments_for_message(&prompt.id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|a| a.origin == AttachmentOrigin::User)
        .map(|a| attachments::input::checked(a.filename, a.media_type, a.data, None))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        checkpoint,
        Draft {
            text: prompt.content.clone(),
            files,
        },
    ))
}

pub(super) async fn run(w: &Worker, req: &Request) -> Result<Draft, String> {
    let _guard = reserve(w, &req.workspace_id, Some(&req.session_id)).await?;
    let copy = req.clone();
    let (checkpoint, draft) = with_db(w, move |db| prepare(db, &copy)).await?;
    if req.restore_files {
        let ws = req.workspace_id.clone();
        if let Some(cp) = checkpoint.as_ref() {
            let worktree = with_db(w, move |db| {
                db.list_workspaces()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|row| row.id == ws)
                    .and_then(|row| row.worktree_path)
                    .ok_or_else(|| "Workspace has no worktree".to_owned())
            })
            .await?;
            restore_code(w, cp, &worktree).await?;
        } else {
            let resolve = with_db(w, move |db| {
                Ok(claudette::diff::resolve_workspace_merge_base(db, &ws))
            })
            .await?;
            let (commit, worktree) = resolve.await?;
            claudette::git::restore_to_commit(&worktree, &commit)
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    reset_session(w, req.session_id.clone(), checkpoint).await?;
    Ok(draft)
}

pub async fn dispatch(w: &Worker, req: Request) {
    let result = run(w, &req).await;
    w.emitter.emit(Event::TurnRolledBack { req, result });
}
