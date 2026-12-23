//! System rows a turn writes into the chat, and the compaction status that
//! goes with them. Codex and Claude Code both report compaction through the
//! stream; the row is what draws the divider after a reload and what the
//! context meter restarts from.

use claudette::agent::{AgentEvent, StreamEvent, UserMessageContent};
use claudette::chat::build_compaction_sentinel;
use claudette::model::{ChatMessage, ChatRole};

use super::{Event, TurnUpdate, Worker, now_secs, recording, with_db};

/// First line of a stored pre-compaction summary.
pub(crate) const SUMMARY: &str = "SYNTHETIC_SUMMARY:\n";
pub(crate) const COMPACTION: &str = "COMPACTION:";

/// The live update for one stream event. A [`TurnUpdate::Note`] carries a
/// row the caller still has to store (a paired machine stores its own).
pub(in crate::backend) fn update(ws: &str, cs: &str, event: &StreamEvent) -> Option<TurnUpdate> {
    match event {
        StreamEvent::System {
            subtype, status, ..
        } if subtype == "status" => match status.as_deref() {
            Some("compacting") => Some(TurnUpdate::Compacting(true)),
            // A compaction that failed has no boundary to end it.
            Some("running") | None => Some(TurnUpdate::Compacting(false)),
            _ => None,
        },
        StreamEvent::System {
            subtype,
            compact_metadata: Some(meta),
            ..
        } if subtype == "compact_boundary" => Some(TurnUpdate::Note(build_compaction_sentinel(
            ws,
            cs,
            meta,
            now_secs(),
        ))),
        // The agent changed its own mode. Only ACP agents report one.
        StreamEvent::System {
            subtype,
            state: Some(mode),
            ..
        } if subtype == "acp_mode_changed" => Some(TurnUpdate::PlanMode(mode == "plan")),
        StreamEvent::User {
            message,
            is_synthetic: true,
            ..
        } if !event.is_subagent_message() => match &message.content {
            UserMessageContent::Text(body) => {
                Some(TurnUpdate::Note(system(ws, cs, format!("{SUMMARY}{body}"))))
            }
            UserMessageContent::Blocks(_) => None,
        },
        _ => None,
    }
}

pub(super) async fn observe(
    w: &Worker,
    ws: &str,
    cs: &str,
    event: &AgentEvent,
) -> Option<TurnUpdate> {
    let AgentEvent::Stream(event) = event else {
        return None;
    };
    let update = update(ws, cs, event)?;
    match &update {
        TurnUpdate::Note(msg) => {
            store(w, msg.clone()).await;
        }
        // The process is in that mode already: the next prompt must not
        // restart it to get there.
        TurnUpdate::PlanMode(on) => {
            if let Some(live) = w.runtime.sessions.lock().await.get_mut(cs) {
                live.sig.plan_mode = *on;
                live.exited_plan = false;
            }
        }
        _ => {}
    }
    Some(update)
}

fn system(ws: &str, cs: &str, content: String) -> ChatMessage {
    ChatMessage {
        role: ChatRole::System,
        ..recording::prompt(ws, cs, content, None, None)
    }
}

async fn store(w: &Worker, msg: ChatMessage) -> bool {
    let saved = with_db(w, move |db| {
        db.insert_chat_message(&msg).map_err(|e| e.to_string())
    })
    .await;
    if let Err(error) = &saved {
        tracing::warn!(target: "claudette::egui", %error, "failed to save a system message");
    }
    saved.is_ok()
}

/// Store a system message and show it in the open chat (and on paired
/// clients).
pub(in crate::backend) async fn post(w: &Worker, ws: &str, cs: &str, content: String) {
    let msg = system(ws, cs, content);
    if store(w, msg.clone()).await {
        w.emitter.emit(Event::SystemMessage(msg));
    }
}

const ENV_TRUST: &str = "**Environment setup needed.**";

/// Say once per chat that an environment provider needs the owner's trust
/// (`direnv allow`, `mise trust`): the agent runs without its variables.
pub(super) async fn env_trust(
    w: &Worker,
    ws: &str,
    cs: &str,
    env: &claudette::env_provider::ResolvedEnv,
) {
    let Some(body) = env.format_trust_message() else {
        return;
    };
    let id = cs.to_owned();
    let posted = with_db(w, move |db| {
        let messages = db
            .list_chat_messages_for_session(&id)
            .map_err(|e| e.to_string())?;
        Ok(messages
            .iter()
            .any(|m| m.role == ChatRole::System && m.content.starts_with(ENV_TRUST)))
    })
    .await;
    if posted == Ok(false) {
        post(w, ws, cs, body).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> StreamEvent {
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn compaction_starts_ends_and_leaves_a_divider() {
        let started = parse(r#"{"type":"system","subtype":"status","status":"compacting"}"#);
        assert!(matches!(
            update("w", "c", &started),
            Some(TurnUpdate::Compacting(true))
        ));
        let aborted = parse(r#"{"type":"system","subtype":"status","status":"running"}"#);
        assert!(matches!(
            update("w", "c", &aborted),
            Some(TurnUpdate::Compacting(false))
        ));
        let ended = parse(
            r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"auto","pre_tokens":100000,"post_tokens":25000,"duration_ms":1234}}"#,
        );
        let Some(TurnUpdate::Note(msg)) = update("w", "c", &ended) else {
            panic!("no divider");
        };
        assert_eq!(msg.content, "COMPACTION:auto:100000:25000:1234");
        assert_eq!(msg.cache_read_tokens, Some(25000));
    }

    #[test]
    fn an_acp_agents_own_mode_change_moves_the_plan_toggle() {
        let mode = |id: &str| {
            let line =
                format!(r#"{{"type":"system","subtype":"acp_mode_changed","state":"{id}"}}"#);
            update(
                "w",
                "cs",
                &claudette::agent::parse_stream_line(&line).unwrap(),
            )
        };
        assert!(matches!(mode("plan"), Some(TurnUpdate::PlanMode(true))));
        assert!(matches!(mode("code"), Some(TurnUpdate::PlanMode(false))));
        let mut s = crate::state::AppState::default();
        for on in [true, false] {
            crate::views::chat::set_plan_mode(&mut s, "cs", on);
            assert_eq!(s.composer("cs").options.plan_mode, on);
            assert_eq!(s.settings["plan_mode:cs"], on.to_string());
        }
    }

    #[tokio::test]
    async fn an_untrusted_environment_is_reported_once_per_chat() {
        use claudette::env_provider::{ResolvedEnv, ResolvedSource};
        let (_dir, w, db) = crate::backend::turn::tests::worker();
        let cs = db.create_chat_session("w").unwrap().id;
        let env = ResolvedEnv {
            vars: Default::default(),
            sources: vec![ResolvedSource {
                plugin_name: "env-direnv".into(),
                detected: true,
                vars_contributed: 0,
                cached: false,
                evaluated_at: std::time::SystemTime::UNIX_EPOCH,
                error: Some("export: direnv export failed: is blocked".into()),
            }],
        };
        env_trust(&w, "w", &cs, &ResolvedEnv::default()).await;
        assert!(db.list_chat_messages_for_session(&cs).unwrap().is_empty());
        for _ in 0..2 {
            env_trust(&w, "w", &cs, &env).await;
        }
        let messages = db.list_chat_messages_for_session(&cs).unwrap();
        assert_eq!(messages.len(), 1);
        assert!(messages[0].content.contains("direnv"));
    }

    #[test]
    fn a_synthetic_prompt_becomes_a_summary_and_a_typed_one_does_not() {
        let line = |synthetic: bool| {
            format!(
                r#"{{"type":"user","isSynthetic":{synthetic},"message":{{"role":"user","content":"Earlier work"}}}}"#
            )
        };
        let Some(TurnUpdate::Note(msg)) = update("w", "c", &parse(&line(true))) else {
            panic!("no summary");
        };
        assert_eq!(msg.content, "SYNTHETIC_SUMMARY:\nEarlier work");
        assert_eq!(msg.role, ChatRole::System);
        assert!(update("w", "c", &parse(&line(false))).is_none());
    }
}
