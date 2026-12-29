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

use claudette::ops::photos::{self, PhotoInput, SendOnce, SendOutcome};
use claudette::ops::usage as ops_usage;
use claudette::usage::anthropic_oauth::{self, CredentialRead};
use claudette::usage::plan_limits::{self, PlanLimitSources};
use serde::Deserialize;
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

/// The Usage panel's providers: no credential read, no CLI probe, no
/// sign-in. Claude's may call the usage API with the cached token (see
/// `claudette::usage::plan_limits`).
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
    let state = state(app)?;
    let gates = provider_gates(&state.db_path)?;
    let list = crate::commands::agent_backends::list_agent_backends(state).await?;
    to_value(ops_usage::model_list(
        &list.backends,
        &list.default_backend_id,
        gates,
    ))
}

/// The provider switches the desktop's picker applies, read the way the
/// backend enforces them at send time.
#[cfg(feature = "alternative-backends")]
fn provider_gates(db_path: &std::path::Path) -> Result<ops_usage::ProviderGates, String> {
    let db = claudette::db::Database::open(db_path).map_err(|e| e.to_string())?;
    crate::commands::agent_backends::provider_gates(&db)
}

/// Without alternative backends compiled in, every switch reads as off,
/// as the desktop's picker reads them.
#[cfg(not(feature = "alternative-backends"))]
fn provider_gates(_db_path: &std::path::Path) -> Result<ops_usage::ProviderGates, String> {
    Ok(ops_usage::ProviderGates::default())
}

/// `send_chat_message`'s params with the checked photos as its
/// attachments. Refuses raw `attachments`: this method carries only
/// photos the host has inspected. Cheap checks (ids, photo count) run
/// before any photo is decoded.
fn parse_photo_send(params: &Value) -> Result<crate::ipc::SendChatParams, String> {
    if params.get("attachments").is_some() {
        return Err("send_chat_photos takes `photos`, not `attachments`".into());
    }
    // The desktop reads the chat as `session_id`, else `chat_session_id`;
    // the relay records the prompted chat as `chat_session_id`, else
    // `session_id`, and a present null stops it there. So every spelling
    // present must be a non-empty string, and two must agree, or the chat
    // prompted and the chat recorded (and stopped on revoke) could differ.
    let mut chat = None;
    for key in ["session_id", "chat_session_id"] {
        match params.get(key) {
            None => {}
            Some(Value::String(id)) if !id.is_empty() => {
                if chat.is_some_and(|c: &String| c != id) {
                    return Err("session_id and chat_session_id name different chats".into());
                }
                chat = Some(id);
            }
            Some(_) => return Err(format!("{key} must be a chat id")),
        }
    }
    let message_id = params
        .get("message_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    photos::check_message_id(message_id).map_err(|e| e.to_string())?;
    let inputs: Vec<PhotoInput> = match params.get("photos") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) if list.len() > photos::MAX_PHOTOS => {
            return Err(format!(
                "Too many photos: {} (at most {} per message)",
                list.len(),
                photos::MAX_PHOTOS
            ));
        }
        // A fixed message: serde's would echo the offending value (bytes).
        Some(v) => Vec::<PhotoInput>::deserialize(v)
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
/// `photos: [{data_base64}]`; `message_id` is required. A repeat of a send
/// that reached the agent answers `{"ok": true, "duplicate": true}`; a
/// repeat while the first is still running gets
/// [`photos::SEND_IN_PROGRESS`]; a failed send leaves nothing behind.
async fn send_chat_photos(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let parsed = parse_photo_send(params)?;
    let state = state(app)?;
    let db_path = state.db_path.clone();
    run_photo_send(&SEND_ONCE, &db_path, parsed, |parsed| {
        // As the plain send's handler does (`ipc.rs`).
        crate::commands::factory::orchestrator::as_ipc_caller(
            params,
            crate::commands::chat::send::send_chat_message(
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
                // Nor a factory wake: completion notifies as usual (as IPC sends).
                None,
                None,
                None,
                app.clone(),
                state,
            ),
        )
    })
    .await
}

/// The send, run through the exactly-once guard. `send` is the core send
/// (injected so tests can stand in for it).
async fn run_photo_send<F, Fut>(
    once: &SendOnce,
    db_path: &std::path::Path,
    parsed: crate::ipc::SendChatParams,
    send: F,
) -> Result<Value, String>
where
    F: FnOnce(crate::ipc::SendChatParams) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let chat = parsed.session_id.clone();
    let message_id = parsed.message_id.clone().unwrap_or_default();
    match photos::send_once(once, db_path, &chat, &message_id, || send(parsed))
        .await
        .map_err(|e| e.to_string())?
    {
        SendOutcome::Sent => Ok(json!({ "ok": true })),
        SendOutcome::AlreadySent => Ok(photos::duplicate_reply()),
    }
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

    /// The handler's send runs through the guard: a repeat of a sent
    /// message is a duplicate and the core send runs once.
    #[tokio::test]
    async fn the_handler_sends_through_the_guard() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let db = claudette::db::Database::open(&path).unwrap();
        db.insert_repository(&claudette::model::Repository {
            id: "r1".into(),
            path: "/tmp/r1".into(),
            name: "r1".into(),
            path_slug: "r1".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        })
        .unwrap();
        db.insert_workspace(&claudette::model::Workspace {
            id: "w1".into(),
            repository_id: "r1".into(),
            name: "w1".into(),
            branch_name: "b".into(),
            worktree_path: None,
            status: claudette::model::WorkspaceStatus::Active,
            agent_status: claudette::model::AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        })
        .unwrap();
        let chat = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        drop(db);

        let once = SendOnce::new();
        let runs = AtomicUsize::new(0);
        let (runs_ref, path_ref) = (&runs, path.as_path());
        let params = json!({"chat_session_id": chat, "message_id": "m1", "content": "hi"});
        let mut replies = Vec::new();
        for _ in 0..2 {
            let parsed = parse_photo_send(&params).unwrap();
            let reply = run_photo_send(&once, &path, parsed, |p| async move {
                runs_ref.fetch_add(1, Ordering::SeqCst);
                // What the core send does first: persist the message.
                let db = claudette::db::Database::open(path_ref).unwrap();
                db.insert_chat_message(&claudette::model::ChatMessage {
                    id: p.message_id.clone().unwrap(),
                    workspace_id: "w1".into(),
                    chat_session_id: p.session_id.clone(),
                    role: claudette::model::ChatRole::User,
                    content: p.content.clone(),
                    cost_usd: None,
                    duration_ms: None,
                    created_at: String::new(),
                    thinking: None,
                    input_tokens: None,
                    output_tokens: None,
                    cache_read_tokens: None,
                    cache_creation_tokens: None,
                    scheduled_task_id: None,
                    author: None,
                })
                .map_err(|e| e.to_string())
            })
            .await
            .unwrap();
            replies.push(reply);
        }
        assert_eq!(replies[0], json!({"ok": true}));
        assert_eq!(replies[1], json!({"ok": true, "duplicate": true}));
        assert_eq!(runs.into_inner(), 1);
    }

    /// A present null, or a non-string, under either spelling is refused:
    /// the relay would record no chat and could not stop it on revoke.
    #[test]
    fn a_null_or_non_string_chat_id_is_refused() {
        for ids in [
            json!({"chat_session_id": null, "session_id": "b"}),
            json!({"session_id": null, "chat_session_id": "b"}),
            json!({"chat_session_id": 7}),
            json!({"chat_session_id": ""}),
        ] {
            let mut params = ids.clone();
            params["message_id"] = json!("m1");
            params["content"] = json!("x");
            assert!(parse_photo_send(&params).is_err(), "{ids}");
        }
    }

    /// Source guard: `send_once` keeps the message on
    /// `photos::SESSION_LOST` because `send.rs` returns that exact text
    /// after handing the prompt to the agent. If the text there changes,
    /// this fails rather than letting a retry run the prompt twice.
    #[test]
    fn session_lost_matches_the_send_paths_text() {
        let src = include_str!("../commands/chat/send.rs");
        let lost = format!("ok_or(\"{}\")", photos::SESSION_LOST);
        // Split so the scan for places that start a turn does not match it.
        let hand_off = ["ps.send_turn_with_uuid", "("].concat();
        let handed_off: Vec<usize> = src.match_indices(&hand_off).map(|(i, _)| i).collect();
        assert!(
            handed_off.len() >= 2,
            "send_turn_with_uuid call sites moved"
        );
        for at in &handed_off[1..] {
            let after = &src[*at..];
            let next_lookup = after
                .find("agents.get_mut(&chat_session_id)")
                .expect("a session lookup after the hand-off");
            assert!(
                after[next_lookup..]
                    .starts_with(&format!("agents.get_mut(&chat_session_id).{lost}")),
                "send.rs no longer returns {lost} after the hand-off"
            );
        }
    }

    #[test]
    fn message_id_and_count_are_checked_before_decoding() {
        let five: Vec<_> = (0..5).map(|_| json!({"data_base64": "!!"})).collect();
        let err = parse_photo_send(&json!({
            "chat_session_id": "c1", "message_id": "m1", "content": "x", "photos": five,
        }))
        .err()
        .unwrap();
        assert!(err.contains("Too many"), "{err}");
        let err = parse_photo_send(&json!({
            "chat_session_id": "c1", "content": "x", "photos": [{"data_base64": "!!"}],
        }))
        .err()
        .unwrap();
        assert!(err.contains("message_id"), "{err}");
    }
}
