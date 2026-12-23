//! `send_chat_message` / `stop_agent` over the CLI socket, with
//! their param parsing and attachment checks.
//!
//! A CLI send starts from the session's *persisted* model, backend and
//! permission level only. The composer's live toggles (plan mode, fast,
//! thinking, effort) are UI state the CLI cannot see, so an omitted flag is
//! off ("omitted agent-setting booleans default to false").

use std::collections::HashMap;

use base64::Engine;
use serde::Deserialize;
use serde_json::Value;

use crate::backend::{CliSend, ComposerAttachment, TurnOptions};

/// One parsed `send_chat_message`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SendParams {
    pub chat_session_id: String,
    pub content: String,
    pub message_id: Option<String>,
    pub mentioned_files: Vec<String>,
    pub model: Option<String>,
    pub backend_id: Option<String>,
    pub effort: Option<String>,
    pub plan_mode: Option<bool>,
    pub thinking: Option<bool>,
    pub fast: Option<bool>,
    pub chrome: Option<bool>,
    pub disable_1m_context: Option<bool>,
    pub permission_level: Option<String>,
    pub attachments: Vec<ComposerAttachment>,
}

/// One attachment in the request params.
#[derive(Debug, Deserialize)]
struct AttachmentInput {
    filename: String,
    media_type: String,
    data_base64: String,
    #[serde(default)]
    text_content: Option<String>,
}

/// IPC supplies an encoded payload. Validation is shared with file
/// drops and clipboard input, without changing these API errors.
fn attachment(input: AttachmentInput) -> Result<ComposerAttachment, String> {
    use crate::backend::attachments::input;
    input::supported(&input.media_type)?;
    let data = base64::engine::general_purpose::STANDARD
        .decode(input.data_base64.trim())
        .map_err(|e| format!("Bad base64: {e}"))?;
    input::checked(input.filename, input.media_type, data, input.text_content)
}

fn optional<T: serde::de::DeserializeOwned>(p: &Value, keys: &[&str]) -> Result<Option<T>, String> {
    let Some((key, value)) = keys.iter().find_map(|k| p.get(*k).map(|v| (*k, v))) else {
        return Ok(None);
    };
    serde_json::from_value(value.clone())
        .map(Some)
        .map_err(|e| format!("invalid {key}: {e}"))
}

/// `parse_send_chat_params`, plus the aliases the egui CLI path already
/// accepted (`thinking`, `fast`, `agent_backend_id`, `effort_level`).
pub fn parse(p: &Value) -> Result<SendParams, String> {
    let s = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| p.get(*k).and_then(Value::as_str))
            .map(str::to_string)
    };
    let b = |keys: &[&str]| keys.iter().find_map(|k| p.get(*k).and_then(Value::as_bool));
    let chat_session_id = s(&["session_id", "chat_session_id"]).ok_or("missing session_id")?;
    let content = s(&["content"]).ok_or("missing content")?;
    let permission_level = s(&["permission_level"]);
    if let Some(lvl) = &permission_level
        && !claudette::permissions::is_known_level(lvl)
    {
        return Err(format!("Unknown permission_level: {lvl}"));
    }
    let mentioned_files: Option<Vec<String>> = optional(p, &["mentioned_files", "mentionedFiles"])?;
    let inputs: Option<Vec<AttachmentInput>> = optional(p, &["attachments"])?;
    let attachments = inputs
        .unwrap_or_default()
        .into_iter()
        .map(attachment)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SendParams {
        chat_session_id,
        content,
        message_id: s(&["message_id", "messageId"]),
        mentioned_files: mentioned_files.unwrap_or_default(),
        model: s(&["model"]),
        backend_id: s(&[
            "backend_id",
            "backendId",
            "agent_backend_id",
            "model_provider",
            "modelProvider",
        ]),
        effort: s(&["effort", "effort_level"]),
        plan_mode: b(&["plan_mode"]),
        thinking: b(&["thinking_enabled", "thinking"]),
        fast: b(&["fast_mode", "fast"]),
        chrome: b(&["chrome_enabled"]),
        disable_1m_context: b(&["disable_1m_context"]),
        permission_level,
        attachments,
    })
}

/// The options a CLI send runs with: the session's persisted model,
/// backend and permission level (`TurnOptions::from_settings`), every
/// toggle off, then whatever the call set.
pub fn options(settings: &HashMap<String, String>, p: &SendParams) -> TurnOptions {
    let seeded = TurnOptions::from_settings(settings, &p.chat_session_id);
    let mut o = TurnOptions {
        model: seeded.model,
        backend_id: seeded.backend_id,
        permission_level: seeded.permission_level,
        effort: None,
        ..TurnOptions::default()
    };
    if let Some(m) = &p.model {
        o.model = Some(m.clone());
    }
    if let Some(b) = &p.backend_id {
        o.backend_id = Some(b.clone());
    }
    if let Some(e) = &p.effort {
        o.effort = (!e.is_empty() && e != "auto").then(|| e.clone());
    }
    o.plan_mode = p.plan_mode.unwrap_or(false);
    o.thinking = p.thinking.unwrap_or(false);
    o.fast = p.fast.unwrap_or(false);
    o.chrome = p.chrome.unwrap_or(false);
    o.disable_1m_context = p.disable_1m_context.unwrap_or(false);
    if let Some(lvl) = &p.permission_level {
        o.permission_level = lvl.clone();
    }
    o
}

/// The CLI-only extras the backend applies to the turn.
pub fn cli(p: &SendParams) -> CliSend {
    CliSend {
        message_id: p.message_id.clone(),
        mentioned_files: p.mentioned_files.clone(),
        unattended: true,
        send_ack_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn parse_threads_every_setting_through() {
        let p = parse(&json!({
            "session_id": "s", "content": "hi", "message_id": "m1",
            "mentioned_files": ["src/a.rs"], "model": "sonnet", "backend_id": "b",
            "effort": "high", "plan_mode": true, "thinking_enabled": true,
            "fast_mode": true, "chrome_enabled": true, "disable_1m_context": true,
            "permission_level": "readonly", "caller_session_id": "agent",
            "attachments": [{"filename": "a.txt", "media_type": "text/plain",
                             "data_base64": b64(b"hello")}],
        }))
        .unwrap();
        assert_eq!(p.message_id.as_deref(), Some("m1"));
        assert_eq!(p.mentioned_files, vec!["src/a.rs".to_string()]);
        assert_eq!(p.chrome, Some(true));
        assert_eq!(p.disable_1m_context, Some(true));
        assert_eq!(p.attachments.len(), 1);
        assert_eq!(p.attachments[0].text.as_deref(), Some("hello"));
        assert_eq!(p.attachments[0].data.as_slice(), b"hello");
    }

    #[test]
    fn parse_rejects_bad_input() {
        assert!(parse(&json!({"content": "x"})).is_err());
        assert!(parse(&json!({"session_id": "s"})).is_err());
        assert!(
            parse(&json!({"session_id": "s", "content": "x", "permission_level": "root"})).is_err()
        );
        assert!(
            parse(&json!({"session_id": "s", "content": "x", "mentioned_files": "a"})).is_err()
        );
        let att = |m: &str, d: &[u8]| {
            json!({"session_id": "s", "content": "x",
                   "attachments": [{"filename": "f", "media_type": m, "data_base64": b64(d)}]})
        };
        assert!(parse(&att("application/x-sh", b"echo")).is_err());
        assert!(parse(&att("application/pdf", b"not a pdf")).is_err());
        assert!(parse(&att("text/plain", b"a\0b")).is_err());
        assert!(parse(&att("text/plain", &[0xff, 0xfe])).is_err());
        assert!(parse(&att("image/png", &vec![0u8; 3_932_161])).is_err());
        assert!(parse(&att("image/png", b"\x89PNG")).is_ok());
        let bad = json!({"session_id": "s", "content": "x",
            "attachments": [{"filename": "f", "media_type": "image/png", "data_base64": "@@"}]});
        assert!(parse(&bad).unwrap_err().contains("base64"));
    }

    #[test]
    fn omitted_toggles_are_off_and_only_persisted_model_and_level_inherit() {
        let settings: HashMap<String, String> = [
            ("model:s", "sonnet"),
            ("model_provider:s", "prov"),
            ("permission_level:s", "readonly"),
            ("plan_mode:s", "true"),
            ("fast_mode:s", "true"),
            ("thinking_enabled:s", "true"),
            ("effort_level:s", "high"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let p = parse(&json!({"session_id": "s", "content": "x"})).unwrap();
        let o = options(&settings, &p);
        assert_eq!(o.model.as_deref(), Some("sonnet"));
        assert_eq!(o.backend_id.as_deref(), Some("prov"));
        assert_eq!(o.permission_level, "readonly");
        assert!(!o.plan_mode && !o.fast && !o.thinking && !o.chrome && !o.disable_1m_context);
        assert!(o.effort.is_none());

        let p = parse(
            &json!({"session_id": "s", "content": "x", "plan_mode": true,
            "fast": true, "effort": "auto", "permission_level": "full"}),
        )
        .unwrap();
        let o = options(&settings, &p);
        assert!(o.plan_mode && o.fast);
        assert!(o.effort.is_none(), "auto clears effort");
        assert_eq!(o.permission_level, "full");
    }
}
