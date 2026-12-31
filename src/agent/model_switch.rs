//! Notices for a provider answering with a different model than the chat's.
//!
//! Both providers can move a turn to another model when their safeguards flag
//! it: Claude Code sends a `model_refusal_fallback` system event, Codex a
//! `model/rerouted` notification (mapped here to a `model_rerouted` system
//! event). Without a notice the chat keeps naming the model the user picked
//! while another one answers.

use serde::{Deserialize, Serialize};

use super::types::StreamEvent;
use crate::model::{ChatMessage, ChatRole};

const CLAUDE_FALLBACK: &str = "model_refusal_fallback";
const CODEX_REROUTED: &str = "model_rerouted";

/// The model fields of a switch event. Flattened into
/// [`StreamEvent::System`], so the names are Claude Code's wire names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSwitch {
    pub original_model: String,
    pub fallback_model: String,
    /// What the safeguards flagged, e.g. `cyber`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_refusal_category: Option<String>,
}

impl StreamEvent {
    /// The event for Codex moving a turn from `from` to `to`.
    pub fn codex_model_rerouted(from: &str, to: &str, reason: &str) -> Self {
        let mut event = Self::system(CODEX_REROUTED);
        if let Self::System { model_switch, .. } = &mut event {
            *model_switch = Some(ModelSwitch {
                original_model: from.to_string(),
                fallback_model: to.to_string(),
                api_refusal_category: (reason == "highRiskCyberActivity")
                    .then(|| "cyber".to_string()),
            });
        }
        event
    }
}

/// The chat message to show for `event`, or `None` when it isn't a model
/// switch.
pub fn notice(
    event: &StreamEvent,
    workspace_id: &str,
    chat_session_id: &str,
    created_at: String,
) -> Option<ChatMessage> {
    Some(ChatMessage {
        id: uuid::Uuid::new_v4().to_string(),
        workspace_id: workspace_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
        role: ChatRole::System,
        content: notice_text(event)?,
        cost_usd: None,
        duration_ms: None,
        created_at,
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
        author: None,
    })
}

fn notice_text(event: &StreamEvent) -> Option<String> {
    let StreamEvent::System {
        subtype,
        model_switch: Some(switch),
        ..
    } = event
    else {
        return None;
    };
    let provider = match subtype.as_str() {
        CLAUDE_FALLBACK => "Anthropic",
        CODEX_REROUTED => "OpenAI",
        _ => return None,
    };
    if switch.original_model == switch.fallback_model {
        return None;
    }
    let what = match switch.api_refusal_category.as_deref() {
        Some("cyber") => "flagged this turn as possible cybersecurity work",
        _ => "flagged this turn",
    };
    Some(format!(
        "**Model switched.** {provider}'s safeguards {what}, so `{}` is answering instead of `{}`.",
        switch.fallback_model, switch.original_model
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(value: serde_json::Value) -> StreamEvent {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn claude_fallback_becomes_a_notice() {
        let event = parse(json!({
            "type": "system",
            "subtype": "model_refusal_fallback",
            "session_id": "s",
            "original_model": "claude-fable-5-2",
            "fallback_model": "claude-opus-5-6",
            "api_refusal_category": "cyber",
            "api_refusal_explanation": null,
            "direction": "retry",
            "content": "",
        }));
        let message = notice(&event, "ws", "chat", "now".into()).unwrap();
        assert_eq!(message.role, ChatRole::System);
        assert_eq!(
            message.content,
            "**Model switched.** Anthropic's safeguards flagged this turn as possible \
             cybersecurity work, so `claude-opus-5-6` is answering instead of `claude-fable-5-2`."
        );
    }

    #[test]
    fn codex_reroute_becomes_a_notice() {
        let event = StreamEvent::codex_model_rerouted("gpt-6.3-astra", "gpt-6-sol", "other");
        assert_eq!(
            notice_text(&event).unwrap(),
            "**Model switched.** OpenAI's safeguards flagged this turn, so `gpt-6-sol` is \
             answering instead of `gpt-6.3-astra`."
        );
    }

    #[test]
    fn other_events_have_no_notice_and_keep_their_wire_shape() {
        for value in [
            json!({"type": "system", "subtype": "init", "session_id": "s"}),
            // Named models, but not a switch we know.
            json!({"type": "system", "subtype": "new_event",
                   "original_model": "a", "fallback_model": "b"}),
            // The fallback event without its model names.
            json!({"type": "system", "subtype": "model_refusal_fallback"}),
        ] {
            assert_eq!(notice_text(&parse(value.clone())), None, "{value}");
        }
        let init = parse(json!({"type": "system", "subtype": "init", "session_id": "s"}));
        let wire = serde_json::to_value(&init).unwrap();
        assert_eq!(wire["type"], "system");
        assert!(wire.get("model_switch").is_none());
        assert!(wire.get("original_model").is_none());
    }
}
