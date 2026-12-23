//! `get_chat_snapshot`, `load_completed_turns`, `load_attachments_for_session`
//! and `load_attachment_data`: bounded read views of
//! a chat. Attachment lists are previews; full bytes come from
//! `load_attachment_data`.

use std::collections::HashMap;

use claudette::db::Database;
use claudette::model::{
    Attachment, AttachmentOrigin, ChatMessage, ChatRole, ChatSession, CompletedTurnData,
};
use serde::Serialize;
use serde_json::{Value, json};

use super::ipc::{Ctx, LiveSnapshot, db, hydrate, session_id_param, to_value};

pub const METHODS: &[&str] = &[
    "get_chat_snapshot",
    "load_completed_turns",
    "load_attachments_for_session",
    "load_attachment_data",
];

const DEFAULT_CHAT_SNAPSHOT_LIMIT: i64 = 50;
const MAX_CHAT_SNAPSHOT_LIMIT: i64 = 200;
const MAX_TEXT_ATTACHMENT_INLINE_BYTES: usize = 16 * 1024;
const MAX_ATTACHMENT_INLINE_BYTES_PER_RESPONSE: usize = 512 * 1024;

#[derive(Debug, Clone, Serialize)]
struct ChatSnapshot {
    session: ChatSession,
    messages: Vec<ChatMessage>,
    attachments: Vec<IpcAttachment>,
    completed_turns: Vec<CompletedTurnData>,
    pending_controls: Vec<PendingControl>,
    has_more: bool,
    total_count: i64,
}

#[derive(Debug, Clone, Serialize)]
struct IpcAttachment {
    id: String,
    message_id: String,
    filename: String,
    media_type: String,
    text_content: Option<String>,
    width: Option<i32>,
    height: Option<i32>,
    size_bytes: i64,
    created_at: String,
    origin: AttachmentOrigin,
    tool_use_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct PendingControl {
    child_owned: bool,
    tool_use_id: String,
    tool_name: String,
    input: Value,
    kind: PendingControlKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum PendingControlKind {
    AskUserQuestion,
    ExitPlanMode,
    Approval,
    Unknown,
}

fn control_kind(tool_name: &str, input: &Value) -> PendingControlKind {
    if tool_name == "AskUserQuestion" {
        PendingControlKind::AskUserQuestion
    } else if tool_name == "ExitPlanMode" {
        PendingControlKind::ExitPlanMode
    } else if tool_name == "Bash"
        || claudette::agent::is_codex_approval_tool_name(tool_name)
        || claudette::agent::is_acp_control_input(input)
    {
        PendingControlKind::Approval
    } else {
        PendingControlKind::Unknown
    }
}

fn is_text_attachment(media_type: &str) -> bool {
    matches!(
        media_type,
        "text/plain" | "text/csv" | "text/markdown" | "application/json"
    )
}

fn safe_attachment(att: Attachment, remaining: &mut usize) -> IpcAttachment {
    let can_inline = is_text_attachment(&att.media_type)
        && att.data.len() <= MAX_TEXT_ATTACHMENT_INLINE_BYTES
        && att.data.len() <= *remaining;
    let text_content = if can_inline {
        *remaining = remaining.saturating_sub(att.data.len());
        std::str::from_utf8(&att.data).ok().map(str::to_owned)
    } else {
        None
    };
    IpcAttachment {
        id: att.id,
        message_id: att.message_id,
        filename: att.filename,
        media_type: att.media_type,
        text_content,
        width: att.width,
        height: att.height,
        size_bytes: att.size_bytes,
        created_at: att.created_at,
        origin: att.origin,
        tool_use_id: att.tool_use_id,
    }
}

fn load_safe_attachments(
    db: &Database,
    message_ids: &[String],
    carry_over_user_id: Option<&str>,
) -> Result<Vec<IpcAttachment>, String> {
    let order: HashMap<&str, usize> = message_ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let map = db
        .list_attachments_for_messages(message_ids)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut remaining = MAX_ATTACHMENT_INLINE_BYTES_PER_RESPONSE;
    for (msg_id, atts) in map {
        let carry = carry_over_user_id == Some(msg_id.as_str());
        for att in atts {
            if carry && att.origin != AttachmentOrigin::Agent {
                continue;
            }
            out.push(safe_attachment(att, &mut remaining));
        }
    }
    out.sort_by(|a, b| {
        order
            .get(a.message_id.as_str())
            .cmp(&order.get(b.message_id.as_str()))
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.filename.cmp(&b.filename))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

fn snapshot(
    db: &Database,
    session: ChatSession,
    messages: Vec<ChatMessage>,
    has_more: bool,
    pending_controls: Vec<PendingControl>,
) -> Result<ChatSnapshot, String> {
    let total_count = db
        .count_chat_messages_for_session(&session.id)
        .map_err(|e| e.to_string())?;
    let mut ids: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
    let mut carry: Option<String> = None;
    if let Some(first) = messages.first()
        && first.role != ChatRole::User
        && let Some(prev) = db
            .previous_user_message_id(&session.id, &first.id)
            .map_err(|e| e.to_string())?
    {
        ids.push(prev.clone());
        carry = Some(prev);
    }
    let attachments = load_safe_attachments(db, &ids, carry.as_deref())?;
    let completed_turns = db
        .list_completed_turns_for_session(&session.id)
        .map_err(|e| e.to_string())?;
    Ok(ChatSnapshot {
        session,
        messages,
        attachments,
        completed_turns,
        pending_controls,
        has_more,
        total_count,
    })
}

/// The page query asks for one row more than `limit`; that peek is dropped
/// and reported as `has_more`.
fn trim_peeked_page(messages: &mut Vec<ChatMessage>, limit: i64) -> bool {
    let has_more = messages.len() as i64 > limit;
    if has_more {
        messages.remove(0);
    }
    has_more
}

pub async fn dispatch(ctx: &Ctx, method: &str, p: &Value) -> Option<Result<Value, String>> {
    Some(match method {
        "get_chat_snapshot" => get_chat_snapshot(ctx, p).await,
        "load_completed_turns" => {
            let id = match session_id_param(p) {
                Ok(id) => id,
                Err(e) => return Some(Err(e)),
            };
            db(ctx, move |db| {
                db.list_completed_turns_for_session(&id)
                    .map_err(|e| e.to_string())
                    .and_then(to_value)
            })
            .await
        }
        "load_attachments_for_session" => {
            let id = match session_id_param(p) {
                Ok(id) => id,
                Err(e) => return Some(Err(e)),
            };
            db(ctx, move |db| {
                let messages = db
                    .list_chat_messages_for_session(&id)
                    .map_err(|e| e.to_string())?;
                let ids: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
                to_value(load_safe_attachments(db, &ids, None)?)
            })
            .await
        }
        "load_attachment_data" => {
            let Some(id) = p
                .get("attachment_id")
                .or_else(|| p.get("attachmentId"))
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                return Some(Err("missing attachment_id".into()));
            };
            db(ctx, move |db| {
                let att = db
                    .get_attachment(&id)
                    .map_err(|e| e.to_string())?
                    .ok_or("Attachment not found")?;
                Ok(json!(claudette::base64_encode(&att.data)))
            })
            .await
        }
        _ => return None,
    })
}

async fn get_chat_snapshot(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let id = session_id_param(p)?;
    let limit = p
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_CHAT_SNAPSHOT_LIMIT)
        .clamp(1, MAX_CHAT_SNAPSHOT_LIMIT);
    let before = p
        .get("before_message_id")
        .or_else(|| p.get("beforeMessageId"))
        .and_then(Value::as_str)
        .map(String::from);
    let live: LiveSnapshot = ctx.snapshot.lock().map(|s| s.clone()).unwrap_or_default();
    let controls: Vec<PendingControl> = ctx
        .worker
        .runtime
        .pending_snapshot(&id)
        .into_iter()
        .map(|(tool_use_id, tool_name, input)| PendingControl {
            child_owned: false,
            kind: control_kind(&tool_name, &input),
            tool_use_id,
            tool_name,
            input,
        })
        .collect();
    db(ctx, move |db| {
        let session = db
            .get_chat_session(&id)
            .map_err(|e| e.to_string())?
            .ok_or("Session not found")?;
        let mut messages = db
            .list_chat_messages_page(&id, limit + 1, before.as_deref())
            .map_err(|e| e.to_string())?;
        let has_more = trim_peeked_page(&mut messages, limit);
        let session = hydrate(session, &live);
        to_value(snapshot(db, session, messages, has_more, controls)?)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_follow_the_tool() {
        let none = Value::Null;
        assert_eq!(
            control_kind("AskUserQuestion", &none),
            PendingControlKind::AskUserQuestion
        );
        assert_eq!(
            control_kind("ExitPlanMode", &none),
            PendingControlKind::ExitPlanMode
        );
        // A paired client must show a reviewer's post as an approval.
        assert_eq!(control_kind("Bash", &none), PendingControlKind::Approval);
        assert_eq!(control_kind("Write", &none), PendingControlKind::Unknown);
    }
}
