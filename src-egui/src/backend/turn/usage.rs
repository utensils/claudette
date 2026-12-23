//! A turn's total belongs in turn_usage. Only its final API call belongs
//! on the last assistant message and in the composer's context meter.

use super::{AgentSettings, ChatMessage, ChatRole, TokenUsage, TurnContext};
use claudette::chat::assistant_usage_fields_from_result;
use claudette::db::Database;
use claudette::usage::turn_attribution::{TurnAttributionContext, TurnUsageRecorder};

pub(super) fn recorder(ctx: &TurnContext, settings: &AgentSettings, cs: &str) -> TurnUsageRecorder {
    TurnUsageRecorder::new(TurnAttributionContext {
        workspace_id: ctx.workspace_id.clone(),
        chat_session_id: cs.to_owned(),
        repository_id: Some(ctx.repo_id.clone()),
        backend_id: settings.backend_runtime.backend_id.clone(),
        backend_kind: Some(ctx.backend.kind),
        harness: settings.backend_runtime.harness,
        model: settings.model.clone(),
        effort: settings.effort.clone(),
    })
}

pub(super) fn fill_missing(db: &Database, id: &str, usage: &TokenUsage) -> rusqlite::Result<()> {
    let call = assistant_usage_fields_from_result(usage);
    db.update_chat_message_usage_if_missing(
        id,
        call.input_tokens,
        call.output_tokens,
        call.cache_read_input_tokens,
        call.cache_creation_input_tokens,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Context {
    pub tokens: u64,
    pub capacity: Option<u64>,
}

impl Context {
    pub(crate) fn new(tokens: u64) -> Self {
        Self {
            tokens,
            capacity: None,
        }
    }

    pub(crate) fn live(u: &TokenUsage) -> Self {
        let (total, capacity, output) = match u.iterations.as_deref().and_then(|list| list.first())
        {
            Some(last) => (
                last.total_tokens,
                last.model_context_window,
                last.output_tokens,
            ),
            None => (u.total_tokens, u.model_context_window, u.output_tokens),
        };
        Self {
            tokens: total.unwrap_or_else(|| super::context_tokens(u).saturating_add(output)),
            capacity,
        }
    }

    pub(crate) fn from_history(messages: &[ChatMessage]) -> Option<Self> {
        let compacted = |m: &ChatMessage| {
            m.role == ChatRole::System && m.content.starts_with(super::notes::COMPACTION)
        };
        let msg = messages
            .iter()
            .rev()
            .find(|m| m.role == ChatRole::Assistant || compacted(m))?;
        if compacted(msg) {
            return Some(Self::new(msg.cache_read_tokens?.try_into().ok()?));
        }
        let tokens = [
            msg.input_tokens?,
            msg.output_tokens?,
            msg.cache_read_tokens.unwrap_or_default(),
            msg.cache_creation_tokens.unwrap_or_default(),
        ]
        .into_iter()
        .try_fold(0_u64, |sum, n| sum.checked_add(n.try_into().ok()?))?;
        Some(Self::new(tokens))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{repository, workspace};
    use claudette::chat::{BuildAssistantArgs, build_assistant_chat_message};

    #[test]
    fn final_call_hydrates_the_meter_without_overwriting_message_deltas() {
        let u: TokenUsage = serde_json::from_value(serde_json::json!({
            "input_tokens": 91000, "output_tokens": 1800,
            "iterations": [{"input_tokens": 4200, "output_tokens": 20, "cache_read_input_tokens": 300, "cache_creation_input_tokens": 9}]
        })).unwrap();
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&repository("r")).unwrap();
        db.insert_workspace(&workspace("w")).unwrap();
        let cs = db.create_chat_session("w").unwrap();
        let msg = build_assistant_chat_message(BuildAssistantArgs {
            workspace_id: "w",
            chat_session_id: &cs.id,
            content: "reply".into(),
            thinking: None,
            usage: None,
            created_at: "2026-12-20 02:03:04".into(),
        });
        db.insert_chat_message(&msg).unwrap();
        let saved = || Context::from_history(&db.list_chat_messages_for_session(&cs.id).unwrap());
        assert_eq!(saved(), None);
        fill_missing(&db, &msg.id, &u).unwrap();
        assert_eq!(saved(), Some(Context::new(4529)));
        assert_eq!(saved(), Some(Context::live(&u)));
        let mut other = u;
        other.iterations = None;
        fill_missing(&db, &msg.id, &other).unwrap();
        assert_eq!(saved(), Some(Context::new(4529)));
    }

    #[test]
    fn reported_totals_and_window_win_over_estimates() {
        let u: TokenUsage = serde_json::from_value(serde_json::json!({
            "input_tokens": 6800, "output_tokens": 990, "total_tokens": 9000,
            "model_context_window": 16000
        }))
        .unwrap();
        assert_eq!(
            Context::live(&u),
            Context {
                tokens: 9000,
                capacity: Some(16000)
            }
        );
    }
}
