//! Mid-turn steering (`steer_queued_chat_message`): a queued message is written into
//! the running turn instead of waiting for it to finish.
//!
//! Shared by the composer, CLI IPC method and the factory orchestrator.

use claudette::chat::{CheckpointArgs, create_turn_checkpoint};
use claudette::model::{ChatMessage, ChatRole, ConversationCheckpoint};

use super::{Event, Worker, with_db};

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub prompt: String,
    pub cli: super::CliSend,
    pub attachments: Vec<super::ComposerAttachment>,
    pub turn: Option<u64>,
}

fn now_secs() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_string()
}

/// A turn is running in the session and its harness can take a message
/// mid-turn.
#[allow(dead_code)] // called by the factory orchestrator
pub async fn steerable(w: &Worker, chat_session_id: &str) -> bool {
    let running = w
        .running
        .lock()
        .map(|r| r.contains_key(chat_session_id))
        .unwrap_or(false);
    if !running {
        return false;
    }
    let sessions = w.runtime.sessions.lock().await;
    sessions
        .get(chat_session_id)
        .is_some_and(|l| l.session.capabilities().steer_turn)
}

/// Steer the running turn with `prompt`.
pub async fn steer(
    w: &Worker,
    chat_session_id: &str,
    message_id: Option<String>,
    prompt: &str,
) -> Result<(), String> {
    steer_with_checkpoint(
        w,
        chat_session_id,
        Request {
            cli: super::CliSend {
                message_id,
                ..Default::default()
            },
            prompt: prompt.into(),
            ..Default::default()
        },
    )
    .await
    .map(|_| ())
}

/// [`steer`], returning the pre-steer checkpoint (the IPC result).
pub async fn steer_with_checkpoint(
    w: &Worker,
    chat_session_id: &str,
    request: Request,
) -> Result<Option<ConversationCheckpoint>, String> {
    let Request {
        prompt,
        cli,
        attachments,
        turn,
    } = request;
    let current = || turn.is_none_or(|id| w.runtime.owns_turn(chat_session_id, id));
    if !current() {
        return Err("The selected turn is no longer running.".into());
    }
    let cs = chat_session_id.to_string();
    let (workspace_id, worktree) = with_db(w, move |db| {
        let session = db
            .get_chat_session(&cs)
            .map_err(|e| e.to_string())?
            .ok_or("Chat session not found")?;
        let ws = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|x| x.id == session.workspace_id)
            .ok_or("Workspace not found")?;
        let wt = ws.worktree_path.ok_or("Workspace has no worktree")?;
        Ok((session.workspace_id, wt))
    })
    .await?;

    let session = {
        let sessions = w.runtime.sessions.lock().await;
        sessions
            .get(chat_session_id)
            .map(|l| l.session.clone())
            .ok_or("No active local Claude session for this chat")?
    };
    let running = w
        .running
        .lock()
        .map(|r| r.contains_key(chat_session_id))
        .unwrap_or(false);
    if !running {
        return Err("No running Claude turn to steer".to_string());
    }
    if !session.capabilities().steer_turn {
        return Err("This agent harness does not support mid-turn steering".to_string());
    }

    let user_msg = ChatMessage {
        id: cli
            .message_id
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        workspace_id: workspace_id.clone(),
        chat_session_id: chat_session_id.to_string(),
        role: ChatRole::User,
        content: prompt.to_string(),
        cost_usd: None,
        duration_ms: None,
        created_at: now_secs(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
    };

    let cs = chat_session_id.to_string();
    let anchor = with_db(w, move |db| {
        db.last_chat_message_id_for_session(&cs)
            .map_err(|e| e.to_string())
    })
    .await?
    .ok_or("Cannot steer before chat history has a message")?;
    let checkpoint = create_turn_checkpoint(CheckpointArgs {
        db_path: &w.db_path,
        workspace_id: &workspace_id,
        chat_session_id,
        anchor_msg_id: &anchor,
        worktree_path: &worktree,
        created_at: now_secs(),
    })
    .await
    .ok_or("Failed to create pre-steer checkpoint")?;
    let checkpoint_id = checkpoint.id.clone();

    let sent = if cli.mentioned_files.is_empty() {
        prompt
    } else {
        claudette::file_expand::expand_file_mentions(
            std::path::Path::new(&worktree),
            &prompt,
            &cli.mentioned_files,
        )
        .await
    };
    let saved = super::chat_ops::save_prompt(w, &user_msg, &attachments).await;
    let inserted = saved.is_ok();
    let outcome = match saved {
        Err(e) => Err(e),
        Ok(metadata) => {
            let files: Vec<_> = attachments
                .iter()
                .map(super::ComposerAttachment::to_file_attachment)
                .collect();
            if current() {
                session
                    .steer_user_message(&sent, &files)
                    .await
                    .map(|()| metadata)
            } else {
                Err("The selected turn finished before steering.".into())
            }
        }
    };
    let metadata = match outcome {
        Ok(items) => items,
        Err(e) => {
            let mid = user_msg.id;
            let _ = with_db(w, move |db| {
                if inserted {
                    let _ = db.delete_chat_message(&mid);
                }
                let _ = db.delete_checkpoint(&checkpoint_id);
                Ok(())
            })
            .await;
            return Err(e);
        }
    };
    w.emitter.emit(Event::UserMessagePersisted {
        attachments: metadata,
        msg: user_msg,
        steering: true,
    });
    Ok(Some(checkpoint))
}
