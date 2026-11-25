//! Glue between the chat stream loop and per-turn usage attribution
//! (`claudette::usage::turn_attribution`). Gathers inputs, writes the row,
//! announces it. The rules live in the core crate.

use std::path::Path;

use serde::Serialize;

use claudette::agent::{AgentEvent, AgentSettings, StreamEvent};
use claudette::db::Database;
use claudette::model::TurnUsage;
use claudette::usage::turn_attribution::{TurnAttributionContext, TurnUsageRecorder};

/// Emitted after a turn's `turn_usage` row is written. The dashboard keeps
/// its 30 s poll; this lets it refresh sooner.
pub(crate) const METRICS_UPDATED_EVENT: &str = "metrics-updated";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct MetricsUpdatedPayload {
    pub workspace_id: String,
    pub chat_session_id: String,
    pub message_id: String,
}

/// Owns usage attribution for one turn's stream loop. The loop calls
/// [`Self::on_event`] once per event, at the end of the event's handling.
pub(super) struct TurnUsageTracker {
    recorder: TurnUsageRecorder,
}

impl TurnUsageTracker {
    /// A tracker for the turn about to run, from its resolved settings.
    pub(super) fn new(
        db: &Database,
        settings: &AgentSettings,
        workspace_id: &str,
        chat_session_id: &str,
        repository_id: &str,
    ) -> Self {
        let runtime = &settings.backend_runtime;
        let backend_kind = runtime
            .backend_id
            .as_deref()
            .and_then(|id| crate::commands::agent_backends::backend_kind_for_id(db, id));
        Self::from_context(TurnAttributionContext {
            workspace_id: workspace_id.to_string(),
            chat_session_id: chat_session_id.to_string(),
            repository_id: Some(repository_id.to_string()),
            backend_id: runtime.backend_id.clone(),
            backend_kind,
            harness: runtime.harness,
            model: settings.model.clone(),
            effort: settings.effort.clone(),
        })
    }

    fn from_context(ctx: TurnAttributionContext) -> Self {
        Self {
            recorder: TurnUsageRecorder::new(ctx),
        }
    }

    /// Note the loop's last persisted assistant message; on `Result`, write
    /// the turn's usage row and call `emit` once for it. Must run after the
    /// loop has persisted this event's message and cost. Failures are
    /// logged, never surfaced: attribution must not break a chat turn.
    pub(super) fn on_event(
        &mut self,
        db_path: &Path,
        event: &AgentEvent,
        last_assistant_msg_id: Option<&str>,
        emit: impl FnOnce(&MetricsUpdatedPayload),
    ) {
        self.recorder.observe_event(event);
        self.recorder.observe(last_assistant_msg_id);
        if !matches!(event, AgentEvent::Stream(StreamEvent::Result { .. })) {
            return;
        }
        let written = match Database::open(db_path) {
            Ok(db) => self.recorder.finish_turn(&db, event),
            Err(e) => {
                self.recorder.discard_turn();
                Err(e)
            }
        };
        announce(written, &self.recorder.context().chat_session_id, emit);
    }
}

/// Emit once for a written row; log a failure; stay silent otherwise.
fn announce<E: std::fmt::Display>(
    written: Result<Option<TurnUsage>, E>,
    chat_session_id: &str,
    emit: impl FnOnce(&MetricsUpdatedPayload),
) {
    match written {
        Ok(Some(row)) => emit(&MetricsUpdatedPayload {
            workspace_id: row.workspace_id,
            chat_session_id: row.chat_session_id,
            message_id: row.message_id,
        }),
        Ok(None) => {}
        Err(e) => tracing::warn!(
            target: "claudette::chat",
            chat_session_id = %chat_session_id,
            error = %e,
            "failed to record turn usage"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::agent_backend::{AgentBackendKind, AgentBackendRuntimeHarness};
    use claudette::model::{
        AgentStatus, ChatMessage, ChatRole, Repository, Workspace, WorkspaceStatus,
    };

    fn ctx(session: &str) -> TurnAttributionContext {
        TurnAttributionContext {
            workspace_id: "w1".into(),
            chat_session_id: session.into(),
            repository_id: Some("r1".into()),
            backend_id: Some("anthropic".into()),
            backend_kind: Some(AgentBackendKind::Anthropic),
            harness: AgentBackendRuntimeHarness::ClaudeCode,
            model: None,
            effort: None,
        }
    }

    fn result() -> AgentEvent {
        AgentEvent::Stream(StreamEvent::Result {
            subtype: "success".into(),
            result: None,
            total_cost_usd: Some(0.25),
            duration_ms: Some(10),
            usage: None,
        })
    }

    /// A file database with workspace `w1` and assistant message `m1` in its
    /// default chat session. Returns the dir guard, path and session id.
    fn db_with_message() -> (tempfile::TempDir, std::path::PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let db = Database::open(&path).unwrap();
        db.insert_repository(&Repository {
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
        db.insert_workspace(&Workspace {
            id: "w1".into(),
            repository_id: "r1".into(),
            name: "w1".into(),
            branch_name: "claudette/w1".into(),
            worktree_path: Some("/tmp/w1".into()),
            status: WorkspaceStatus::Active,
            agent_status: AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
        })
        .unwrap();
        let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        db.insert_chat_message(&ChatMessage {
            id: "m1".into(),
            workspace_id: "w1".into(),
            chat_session_id: session.clone(),
            role: ChatRole::Assistant,
            content: "done".into(),
            cost_usd: None,
            duration_ms: None,
            created_at: String::new(),
            thinking: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            scheduled_task_id: None,
        })
        .unwrap();
        (dir, path, session)
    }

    #[test]
    fn a_completed_turn_writes_its_row_and_emits_once() {
        let (_dir, path, session) = db_with_message();
        let mut tracker = TurnUsageTracker::from_context(ctx(&session));
        let mut emitted = Vec::new();
        // The assistant message is persisted on an earlier event.
        tracker.on_event(&path, &AgentEvent::Stderr("x".into()), Some("m1"), |p| {
            emitted.push(p.clone())
        });
        assert!(emitted.is_empty());
        tracker.on_event(&path, &result(), Some("m1"), |p| emitted.push(p.clone()));
        assert_eq!(
            emitted,
            vec![MetricsUpdatedPayload {
                workspace_id: "w1".into(),
                chat_session_id: session.clone(),
                message_id: "m1".into(),
            }]
        );
        let row = Database::open(&path)
            .unwrap()
            .get_turn_usage("m1")
            .unwrap()
            .expect("row written");
        assert_eq!(row.cost_usd, Some(0.25));

        // Another Result with no new message this turn: no row, no event.
        tracker.on_event(&path, &result(), Some("m1"), |p| emitted.push(p.clone()));
        assert_eq!(emitted.len(), 1);
    }

    #[test]
    fn a_codex_call_usage_arriving_after_its_message_is_counted() {
        let (_dir, path, session) = db_with_message();
        let mut c = ctx(&session);
        c.harness = AgentBackendRuntimeHarness::CodexAppServer;
        c.backend_kind = Some(AgentBackendKind::CodexNative);
        c.model = Some("gpt-5.4".into());
        let mut tracker = TurnUsageTracker::from_context(c);
        let delta = AgentEvent::Stream(StreamEvent::Stream {
            event: claudette::agent::InnerStreamEvent::MessageDelta {
                usage: Some(claudette::agent::TokenUsage {
                    total_tokens: None,
                    input_tokens: 1_000,
                    output_tokens: 100,
                    cache_creation_input_tokens: None,
                    cache_read_input_tokens: None,
                    model_context_window: None,
                    iterations: None,
                }),
            },
        });
        let codex_result = AgentEvent::Stream(StreamEvent::Result {
            subtype: "success".into(),
            result: None,
            total_cost_usd: None,
            duration_ms: None,
            usage: None,
        });
        tracker.on_event(&path, &AgentEvent::Stderr("x".into()), Some("m1"), |_| {});
        tracker.on_event(&path, &delta, Some("m1"), |_| {});
        tracker.on_event(&path, &codex_result, Some("m1"), |_| {});
        let row = Database::open(&path)
            .unwrap()
            .get_turn_usage("m1")
            .unwrap()
            .unwrap();
        assert_eq!(
            (row.input_tokens, row.output_tokens),
            (Some(1_000), Some(100))
        );
    }

    #[test]
    fn a_turn_without_a_message_emits_nothing() {
        let (_dir, path, session) = db_with_message();
        let mut tracker = TurnUsageTracker::from_context(ctx(&session));
        let mut emits = 0;
        tracker.on_event(&path, &result(), None, |_| emits += 1);
        assert_eq!(emits, 0);
    }

    #[test]
    fn a_failed_write_emits_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let bad_path = dir.path().join("missing-dir").join("claudette.db");
        let mut tracker = TurnUsageTracker::from_context(ctx("s1"));
        let mut emits = 0;
        tracker.on_event(&bad_path, &result(), Some("m1"), |_| emits += 1);
        assert_eq!(emits, 0);
        announce(Err("disk I/O error"), "s1", |_: &MetricsUpdatedPayload| {
            emits += 1
        });
        assert_eq!(emits, 0);
    }

    /// The stream loop in `send.rs` cannot run in a unit test, so pin its
    /// one call: at the end of each event's handling, after the message and
    /// cost writes, right before the event is forwarded to the webview.
    #[test]
    fn the_send_loop_calls_the_tracker_once_at_the_end_of_each_event() {
        let send = include_str!("../send.rs");
        let call = "turn_usage_tracker.on_event(";
        assert_eq!(send.matches(call).count(), 1, "exactly one call site");
        let at = send.find(call).unwrap();
        let after = &send[at..];
        let forward = after
            .find("let payload = AgentStreamPayload {")
            .expect("the call precedes the agent-stream forward");
        assert!(
            !after[..forward].contains("if let AgentEvent"),
            "nothing handles the event between the call and the forward"
        );
        let before = &send[..at];
        let loop_start = before
            .rfind("while let Some(event) = rx.recv().await")
            .expect("the call is inside the stream loop");
        assert!(
            before[loop_start..].contains("update_chat_message_cost"),
            "the call follows the loop's cost write"
        );
    }
}
