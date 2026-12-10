//! A chat session's current plan mode, model and backend, as a host reports
//! them to remote callers (`turn_settings` on `get_chat_snapshot`).
//!
//! A remote client (the phone) that sends `send_chat_message` without
//! `plan_mode` / `model` gets plan mode off and the default model: an absent
//! param means "the default", not "keep". To keep a session's settings the
//! client must send them, so it has to know them.
//!
//! The host learns them while it runs, in [`TurnSettingsBook`], from three
//! events, the newest winning per field:
//!
//! - a turn: the plan mode, model and backend the host resolved for it;
//! - an approved plan: plan mode off;
//! - a desktop toolbar choice: a write (or delete) of the per-chat
//!   `app_settings` row `plan_mode:<id>`, `model:<id>` or
//!   `model_provider:<id>`.
//!
//! The book is in memory. After a restart the host reports nothing until one
//! of those happens again: the saved rows are not read back, because a turn
//! sent from the CLI or a phone never updates them, so a row can be older
//! than the last turn and say "plan off" for a chat that last ran in plan
//! mode. A field the host does not know is left out, never filled with a
//! default. Only plan mode, a model id and a backend id are reported: no
//! paths, env or credentials.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Deserializer, Serialize};

/// What a host knows of a chat session's settings. Serialized as the
/// snapshot's `turn_settings` object; a field the host does not know is
/// absent.
///
/// ```json
/// {"plan_mode": true, "model": "haiku", "backend_id": "anthropic"}
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatTurnSettings {
    /// Absent: unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_mode: Option<bool>,
    /// Absent: unknown. `null`: the host's default model (the turn named
    /// none). A string: that model id.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub model: Option<Option<String>>,
    /// The backend id of [`Self::model`]; absent when the host resolved
    /// none. Meaningful only when `model` is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_id: Option<String>,
}

/// `Some(value)` for a present key, `null` included; a missing key stays
/// `None` through `#[serde(default)]`.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

impl ChatTurnSettings {
    fn is_empty(&self) -> bool {
        self.plan_mode.is_none() && self.model.is_none()
    }
}

const PLAN_MODE_KEY: &str = "plan_mode:";
const MODEL_KEY: &str = "model:";
const MODEL_PROVIDER_KEY: &str = "model_provider:";

/// What this host knows of each chat's settings, by chat session id. Cheap
/// to lock: never held across an `.await`.
#[derive(Debug, Default)]
pub struct TurnSettingsBook {
    entries: Mutex<HashMap<String, ChatTurnSettings>>,
}

impl TurnSettingsBook {
    fn with<R>(&self, f: impl FnOnce(&mut HashMap<String, ChatTurnSettings>) -> R) -> R {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut entries)
    }

    /// Record the settings a turn of `chat_session_id` runs with: the
    /// resolved plan mode, model and backend (`None` model: the default).
    pub fn record_turn(
        &self,
        chat_session_id: &str,
        plan_mode: bool,
        model: Option<&str>,
        backend_id: Option<&str>,
    ) {
        let entry = ChatTurnSettings {
            plan_mode: Some(plan_mode),
            model: Some(model.map(str::to_owned)),
            backend_id: backend_id.map(str::to_owned),
        };
        self.with(|m| m.insert(chat_session_id.to_owned(), entry));
    }

    /// A plan of `chat_session_id` was approved: the agent leaves plan mode,
    /// so the next turn must not be sent in it.
    pub fn plan_approved(&self, chat_session_id: &str) {
        self.with(|m| {
            m.entry(chat_session_id.to_owned()).or_default().plan_mode = Some(false);
        });
    }

    /// The `app_settings` row `key` was written with `value` (`None`:
    /// deleted). A desktop toolbar choice of plan mode or model for a chat is
    /// newer than its last turn, so it replaces that field; a deleted row
    /// leaves the field unknown. Other keys are ignored.
    pub fn setting_changed(&self, key: &str, value: Option<&str>) {
        let value = value.map(str::trim).filter(|v| !v.is_empty());
        if let Some(chat) = key.strip_prefix(PLAN_MODE_KEY) {
            let plan = value.and_then(|v| match v {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            });
            self.update(chat, |e| e.plan_mode = plan);
        } else if let Some(chat) = key.strip_prefix(MODEL_KEY) {
            self.update(chat, |e| {
                e.model = value.map(|v| Some(v.to_owned()));
                if value.is_none() {
                    e.backend_id = None;
                }
            });
        } else if let Some(chat) = key.strip_prefix(MODEL_PROVIDER_KEY) {
            self.update(chat, |e| e.backend_id = value.map(str::to_owned));
        }
    }

    fn update(&self, chat_session_id: &str, f: impl FnOnce(&mut ChatTurnSettings)) {
        self.with(|m| {
            let entry = m.entry(chat_session_id.to_owned()).or_default();
            f(entry);
            if entry.is_empty() {
                m.remove(chat_session_id);
            }
        });
    }

    /// What a host reports for `chat_session_id`; `None` when it knows
    /// nothing.
    pub fn report(&self, chat_session_id: &str) -> Option<ChatTurnSettings> {
        self.with(|m| m.get(chat_session_id).cloned())
            .filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The wire shape, pinned: exactly these keys, nothing else. The phone
    /// decodes the same literals (`src/ui-mobile/src/chat/turnSettings.test.ts`).
    #[test]
    fn wire_shape_is_pinned() {
        let book = TurnSettingsBook::default();
        book.record_turn("c1", true, Some("haiku"), Some("anthropic"));
        let v = serde_json::to_value(book.report("c1")).unwrap();
        assert_eq!(
            v,
            json!({"plan_mode": true, "model": "haiku", "backend_id": "anthropic"})
        );
        // The host default model is an explicit null; unknown is absent.
        book.record_turn("c2", false, None, None);
        let v = serde_json::to_value(book.report("c2")).unwrap();
        assert_eq!(v, json!({"plan_mode": false, "model": null}));
        book.plan_approved("c3");
        let v = serde_json::to_value(book.report("c3")).unwrap();
        assert_eq!(v, json!({"plan_mode": false}));
        // Round trip keeps the three model states apart.
        for s in [
            json!({"plan_mode": true, "model": "haiku", "backend_id": "anthropic"}),
            json!({"plan_mode": false, "model": null}),
            json!({"plan_mode": false}),
        ] {
            let back: ChatTurnSettings = serde_json::from_value(s.clone()).unwrap();
            assert_eq!(serde_json::to_value(back).unwrap(), s);
        }
    }

    #[test]
    fn nothing_known_reports_nothing() {
        assert_eq!(TurnSettingsBook::default().report("c1"), None);
    }

    #[test]
    fn plan_approval_turns_reported_plan_mode_off() {
        let book = TurnSettingsBook::default();
        book.record_turn("c1", true, Some("opus"), Some("anthropic"));
        book.plan_approved("c1");
        let r = book.report("c1").unwrap();
        assert_eq!(r.plan_mode, Some(false));
        assert_eq!(r.model, Some(Some("opus".into())));
    }

    #[test]
    fn a_desktop_choice_made_after_the_turn_wins() {
        let book = TurnSettingsBook::default();
        book.record_turn("c1", false, Some("opus"), Some("anthropic"));
        book.setting_changed("plan_mode:c1", Some("true"));
        let r = book.report("c1").unwrap();
        assert_eq!(r.plan_mode, Some(true));
        assert_eq!(r.model, Some(Some("opus".into())));

        book.setting_changed("model:c1", Some("haiku"));
        book.setting_changed("model_provider:c1", Some("anthropic"));
        let r = book.report("c1").unwrap();
        assert_eq!(r.model, Some(Some("haiku".into())));
        assert_eq!(r.backend_id.as_deref(), Some("anthropic"));

        // A deleted row leaves the field unknown.
        book.setting_changed("model:c1", None);
        assert_eq!(
            serde_json::to_value(book.report("c1")).unwrap(),
            json!({"plan_mode": true})
        );

        // Another chat's row, or an unrelated key, changes nothing here.
        book.record_turn("c1", true, Some("opus"), None);
        book.setting_changed("plan_mode:c2", Some("false"));
        book.setting_changed("default_plan_mode", Some("false"));
        book.setting_changed("default_model", Some("sonnet"));
        let r = book.report("c1").unwrap();
        assert_eq!(r.plan_mode, Some(true));
        assert_eq!(r.model, Some(Some("opus".into())));
    }

    /// A row saved before a later turn (here: plan off, then a CLI turn in
    /// plan mode, then a restart) must not be reported: after a restart the
    /// host knows nothing, rather than an old "plan off".
    #[test]
    fn a_restart_forgets_everything_rather_than_report_an_old_row() {
        let book = TurnSettingsBook::default();
        book.setting_changed("plan_mode:c1", Some("false"));
        book.record_turn("c1", true, Some("opus"), None);
        assert_eq!(book.report("c1").unwrap().plan_mode, Some(true));
        let restarted = TurnSettingsBook::default();
        assert_eq!(restarted.report("c1"), None);
    }
}
