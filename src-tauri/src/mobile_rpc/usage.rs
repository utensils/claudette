//! Usage (A3) on the desktop host: arms for the methods this area declares
//! (`claudette::model::capabilities::usage`) with the desktop among their
//! hosts. Only this area's work edits this file.
//!
//! Each arm calls the desktop's existing source (the dashboard query, the
//! Usage panel's caches, `list_agent_backends`, the chat send path) and
//! shapes the result in `claudette::ops::usage` / `claudette::usage`.

#![cfg_attr(not(feature = "server"), allow(dead_code))]

use std::sync::LazyLock;
use std::sync::atomic::Ordering;

use claudette::db::Database;
use claudette::ops::photos::{self, Begin, PhotoInput, SendOnce};
use claudette::ops::usage as ops_usage;
use claudette::usage::anthropic_oauth::{self, CredentialRead};
use claudette::usage::plan_limits::{self, PlanLimitSources};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use crate::commands::chat::AttachmentInput;
use crate::state::AppState;

/// Serve `method` if this area owns it on this host; `None` otherwise.
pub(super) async fn dispatch(
    app: &AppHandle,
    method: &str,
    params: &Value,
) -> Option<Result<Value, String>> {
    let result = match method {
        "get_usage_summary" => usage_summary(app),
        "get_plan_limits" => plan_limits(app).await,
        "list_models" => list_models(app).await,
        "send_chat_photos" => send_chat_photos(app, params).await,
        _ => return None,
    };
    Some(result)
}

fn state(app: &AppHandle) -> Result<tauri::State<'_, AppState>, String> {
    app.try_state::<AppState>()
        .ok_or_else(|| "AppState not initialised".to_string())
}

fn to_value<T: serde::Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

fn usage_summary(app: &AppHandle) -> Result<Value, String> {
    let state = state(app)?;
    to_value(ops_usage::usage_summary(&state.db_path).map_err(|e| e.to_string())?)
}

/// The Usage panel's providers, from its caches only: no keychain read,
/// no CLI probe, no sign-in (see `claudette::usage::plan_limits`).
async fn plan_limits(app: &AppHandle) -> Result<Value, String> {
    let state = state(app)?;
    let claude =
        anthropic_oauth::get_usage_with(&state.usage_cache, CredentialRead::CacheOnly).await;
    let codex = state.codex_rate_limits.read().await.clone();
    let probed_at = state.codex_rate_limits_probed_at_ms.load(Ordering::SeqCst);
    let antigravity = state.antigravity_usage_cache.read().await.clone();
    to_value(plan_limits::plan_limits(PlanLimitSources {
        claude,
        codex: codex.as_ref().map(|c| (c, probed_at)),
        antigravity: antigravity.as_ref().map(|(at, s)| (*at, s)),
        now_ms: chrono::Utc::now().timestamp_millis(),
    }))
}

async fn list_models(app: &AppHandle) -> Result<Value, String> {
    let list = crate::commands::agent_backends::list_agent_backends(state(app)?).await?;
    to_value(ops_usage::model_list(
        &list.backends,
        &list.default_backend_id,
    ))
}

/// `send_chat_message`'s params with the checked photos as its
/// attachments. Refuses raw `attachments`: this method carries only
/// photos the host has inspected.
fn parse_photo_send(params: &Value) -> Result<crate::ipc::SendChatParams, String> {
    if params.get("attachments").is_some() {
        return Err("send_chat_photos takes `photos`, not `attachments`".into());
    }
    // The chat is read as `session_id`, else `chat_session_id`, while the
    // relay records the prompted chat the other way round; two spellings
    // naming different chats could check one and prompt the other.
    let spelled = |key: &str| params.get(key).filter(|v| !v.is_null());
    if let (Some(a), Some(b)) = (spelled("session_id"), spelled("chat_session_id"))
        && a != b
    {
        return Err("session_id and chat_session_id name different chats".into());
    }
    let inputs: Vec<PhotoInput> = match params.get("photos") {
        None | Some(Value::Null) => Vec::new(),
        // A fixed message: serde's would echo the offending value (bytes).
        Some(v) => serde_json::from_value(v.clone())
            .map_err(|_| "photos must be a list of {data_base64} objects".to_string())?,
    };
    let photos = photos::validate_photos(&inputs).map_err(|e| e.to_string())?;
    let mut parsed = crate::ipc::parse_send_chat_params(params)?;
    parsed.attachments = (!photos.is_empty()).then(|| {
        photos
            .into_iter()
            .map(|p| AttachmentInput {
                filename: p.filename,
                media_type: p.media_type.to_string(),
                data_base64: p.data_base64,
                text_content: None,
            })
            .collect()
    });
    Ok(parsed)
}

/// Retries of one `message_id` share this, so a send runs once.
static SEND_ONCE: LazyLock<SendOnce> = LazyLock::new(SendOnce::new);

/// `send_chat_message` with photos checked on the host
/// (`claudette::ops::photos`). Takes `send_chat_message`'s params plus
/// `photos: [{data_base64}]`; `message_id` is required, and a repeat of
/// one already sent answers `{"ok": true, "duplicate": true}` without
/// sending again.
async fn send_chat_photos(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let parsed = parse_photo_send(params)?;
    let message_id = parsed.message_id.clone().unwrap_or_default();
    let state = state(app)?;

    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let guard = match SEND_ONCE
        .begin(&db, &parsed.session_id, &message_id)
        .map_err(|e| e.to_string())?
    {
        Begin::AlreadySent => return Ok(json!({ "ok": true, "duplicate": true })),
        Begin::Proceed(guard) => guard,
    };
    drop(db);

    let result = crate::commands::chat::send::send_chat_message(
        parsed.session_id,
        parsed.message_id,
        parsed.content,
        parsed.mentioned_files,
        parsed.permission_level,
        parsed.model,
        parsed.fast_mode,
        parsed.thinking_enabled,
        parsed.plan_mode,
        parsed.effort,
        parsed.chrome_enabled,
        parsed.disable_1m_context,
        parsed.backend_id,
        parsed.attachments,
        // A remote send is user-driven, never scheduler-fired.
        None,
        app.clone(),
        state,
    )
    .await;
    drop(guard);
    result.map(|()| json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// An accepted photo becomes the same `AttachmentInput` the desktop
    /// composer sends, typed from its bytes and named by the host.
    #[test]
    fn accepted_photos_become_desktop_attachments() {
        let png = b"\x89PNG\r\n\x1a\nIHDR".to_vec();
        let parsed = parse_photo_send(&json!({
            "chat_session_id": "c1",
            "message_id": "m1",
            "content": "look",
            "photos": [{"data_base64": b64(&png), "filename": "../x", "media_type": "image/gif"}],
        }))
        .unwrap();
        assert_eq!(parsed.session_id, "c1");
        let att = &parsed.attachments.unwrap()[0];
        assert_eq!(att.media_type, "image/png");
        assert_eq!(att.filename, "photo-1.png");
        assert_eq!(att.data_base64, b64(&png));
        assert!(att.text_content.is_none());
    }

    #[test]
    fn non_images_and_raw_attachments_are_refused() {
        let pdf = json!({
            "chat_session_id": "c1", "message_id": "m1", "content": "x",
            "photos": [{"data_base64": b64(b"%PDF-1.7")}],
        });
        assert!(parse_photo_send(&pdf).err().unwrap().contains("not a PNG"));
        let raw = json!({
            "chat_session_id": "c1", "message_id": "m1", "content": "x",
            "attachments": [],
        });
        assert!(parse_photo_send(&raw).err().unwrap().contains("photos"));
        // A bare string is refused without echoing it.
        let bare = json!({
            "chat_session_id": "c1", "message_id": "m1", "content": "x",
            "photos": "SECRETBYTES",
        });
        assert!(
            !parse_photo_send(&bare)
                .err()
                .unwrap()
                .contains("SECRETBYTES")
        );
    }

    /// Two spellings naming different chats are refused; the same chat
    /// under both is fine.
    #[test]
    fn differing_chat_spellings_are_refused() {
        let photo = json!([{"data_base64": b64(b"\xFF\xD8\xFF\xE0")}]);
        let both = json!({
            "session_id": "c1", "chat_session_id": "c2",
            "message_id": "m1", "content": "x", "photos": photo,
        });
        assert!(
            parse_photo_send(&both)
                .err()
                .unwrap()
                .contains("different chats")
        );
        let same = json!({
            "session_id": "c1", "chat_session_id": "c1",
            "message_id": "m1", "content": "x", "photos": photo,
        });
        assert!(parse_photo_send(&same).is_ok());
    }
}
