//! Persist and stream turns that no Claudette prompt started.
//!
//! The Claude CLI answers a finished background task's `<task-notification>`
//! by starting a turn by itself once it is idle. `claudette::agent::
//! detached_turn` routes those turns' events to a per-process channel; the
//! watcher here persists their assistant messages and emits them to the
//! webview, as the per-turn loop in `send.rs` does for a turn the user sent.
//! [`TurnRecorder`] is the shared per-event body, also used by the background
//! task wake's injected turn.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use claudette::agent::detached_turn::{DetachedTurnEnd, DetachedTurnSignal};
use claudette::agent::{AgentEvent, AgentSession, InnerStreamEvent, StreamEvent, TokenUsage};
use claudette::chat::{
    PersistAssistantArgs, assistant_usage_fields_from_result, persist_main_chat_assistant,
};
use claudette::db::Database;

use super::background_tasks::apply_stream_task_notification;
use super::turn_usage::TurnUsageTracker;
use crate::commands::chat::{AgentStreamPayload, now_iso};
use crate::commands::factory::orchestrator::TurnObserver;
use crate::state::AppState;

/// Persists and emits the events of one turn that has no `send.rs` loop.
pub(super) struct TurnRecorder {
    app: AppHandle,
    db_path: PathBuf,
    workspace_id: String,
    chat_session_id: String,
    last_assistant_msg_id: Option<String>,
    pending_thinking: Option<String>,
    latest_usage: Option<TokenUsage>,
    /// Writes the turn's `turn_usage` row, attributed to the session's last
    /// launch settings.
    turn_usage: TurnUsageTracker,
    /// Reports the turn's end to the factory; see [`Self::into_factory_turn`].
    factory_turn: TurnObserver,
}

impl TurnRecorder {
    pub(super) fn new(
        app: AppHandle,
        db_path: PathBuf,
        workspace_id: String,
        chat_session_id: String,
    ) -> Self {
        let turn_usage = TurnUsageTracker::for_running_session(&workspace_id, &chat_session_id);
        let factory_turn = TurnObserver::for_session(&chat_session_id);
        Self {
            app,
            db_path,
            workspace_id,
            chat_session_id,
            last_assistant_msg_id: None,
            pending_thinking: None,
            latest_usage: None,
            turn_usage,
            factory_turn,
        }
    }

    /// The turn's factory observer, to report the turn end once the caller
    /// has released the turn (`active_pid`, wake flags), so the factory sees
    /// the session's real state.
    pub(super) fn into_factory_turn(self) -> TurnObserver {
        self.factory_turn
    }

    /// Handle one event of the turn. Returns true when it ended the turn
    /// (`Result` or `ProcessExited`).
    pub(super) async fn record(&mut self, event: AgentEvent) -> bool {
        apply_stream_task_notification(
            &event,
            &self.app,
            &self.db_path,
            &self.workspace_id,
            &self.chat_session_id,
        )
        .await;

        super::route_turn_control_request(
            &self.app,
            &self.workspace_id,
            &self.chat_session_id,
            &event,
        )
        .await;

        if let AgentEvent::Stream(StreamEvent::Stream {
            event: InnerStreamEvent::MessageDelta { usage: Some(u) },
        }) = &event
        {
            self.latest_usage = Some(u.clone());
        }

        if let Some(msg_id) = persist_main_chat_assistant(
            &event,
            PersistAssistantArgs {
                db_path: &self.db_path,
                workspace_id: &self.workspace_id,
                chat_session_id: &self.chat_session_id,
                pending_thinking: &mut self.pending_thinking,
                latest_usage: &mut self.latest_usage,
                created_at: now_iso(),
            },
        ) {
            self.last_assistant_msg_id = Some(msg_id);
        }

        if let AgentEvent::Stream(StreamEvent::Result {
            total_cost_usd,
            duration_ms,
            usage,
            ..
        }) = &event
            && let Ok(db) = Database::open(&self.db_path)
            && let Some(ref msg_id) = self.last_assistant_msg_id
        {
            if let Some(usage) = usage {
                let usage = assistant_usage_fields_from_result(usage);
                let _ = db.update_chat_message_usage_if_missing(
                    msg_id,
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.cache_read_input_tokens,
                    usage.cache_creation_input_tokens,
                );
            }
            let reported_cost = if claudette::usage::turn_attribution::ignore_reported_cost(
                self.turn_usage.backend_kind(),
            ) {
                None
            } else {
                *total_cost_usd
            };
            let _ = db.update_chat_message_cost_and_duration(msg_id, reported_cost, *duration_ms);
        }

        self.factory_turn.observe(&event);
        let usage_write = self
            .turn_usage
            .on_event(&event, self.last_assistant_msg_id.as_deref());
        let is_done = matches!(
            &event,
            AgentEvent::Stream(StreamEvent::Result { .. }) | AgentEvent::ProcessExited(_)
        );

        let payload = AgentStreamPayload {
            workspace_id: self.workspace_id.clone(),
            chat_session_id: self.chat_session_id.clone(),
            event,
        };
        let _ = self.app.emit("agent-stream", &payload);
        super::turn_usage::write_after_forward(usage_write, &self.app, &self.db_path);
        is_done
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ChatTurnStartedPayload<'a> {
    workspace_id: &'a str,
    chat_session_id: &'a str,
}

/// Start persisting this process's self-started turns for the chat session.
/// Idempotent: only the first call per process takes its detached-turn
/// receiver, so calling it on every send is cheap. A no-op for harnesses
/// that never start turns by themselves.
pub(crate) fn watch(
    app: &AppHandle,
    db_path: PathBuf,
    workspace_id: String,
    chat_session_id: String,
    ps: &Arc<AgentSession>,
) {
    let Some(mut rx) = ps.take_detached_turns() else {
        return;
    };
    let pid = ps.pid();
    let app = app.clone();
    tokio::spawn(async move {
        let mut recorder: Option<TurnRecorder> = None;
        while let Some(signal) = rx.recv().await {
            match signal {
                DetachedTurnSignal::Start => {
                    if !claim_turn(&app, &chat_session_id, pid).await {
                        // The session moved on to another process (or was
                        // removed); this process's output is no longer its.
                        break;
                    }
                    tracing::info!(
                        target: "claudette::chat",
                        chat_session_id = %chat_session_id,
                        pid,
                        "agent started a turn on its own; recording it"
                    );
                    let _ = app.emit(
                        "chat-turn-started",
                        &ChatTurnStartedPayload {
                            workspace_id: &workspace_id,
                            chat_session_id: &chat_session_id,
                        },
                    );
                    crate::tray::rebuild_tray(&app);
                    recorder = Some(TurnRecorder::new(
                        app.clone(),
                        db_path.clone(),
                        workspace_id.clone(),
                        chat_session_id.clone(),
                    ));
                }
                DetachedTurnSignal::Event(event) => {
                    if let Some(recorder) = recorder.as_mut() {
                        recorder.record(event).await;
                    }
                }
                DetachedTurnSignal::End(end) => {
                    let factory_turn = recorder.take().map(TurnRecorder::into_factory_turn);
                    // On a hand-off the sender's turn now owns `active_pid`,
                    // and its loop reports the turn end to the factory.
                    if end != DetachedTurnEnd::HandedOff {
                        release_turn(&app, &chat_session_id, pid).await;
                        if let Some(factory_turn) = factory_turn {
                            factory_turn.finish(&app, &chat_session_id);
                        }
                    }
                    if end == DetachedTurnEnd::ProcessExited {
                        break;
                    }
                }
            }
        }
    });
}

/// How long a self-started turn waits for the previous turn's loop to let go
/// of `active_pid`. The router signals a detached turn as soon as the CLI
/// writes it, while the hosted turn's loop in `send.rs` may still be draining
/// its own `Result`, after which it clears `active_pid`. Claiming first would
/// let that clear mark the session idle while this turn streams.
const PREVIOUS_TURN_RELEASE_WAIT: Duration = Duration::from_secs(2);
const PREVIOUS_TURN_RELEASE_POLL: Duration = Duration::from_millis(50);

async fn claim_turn(app: &AppHandle, chat_session_id: &str, pid: u32) -> bool {
    // Refused, its process is gone, and nothing is left to watch.
    let Some(_begun) =
        crate::commands::workflow::turn::begin_observed_turn(app, chat_session_id, pid).await
    else {
        return false;
    };
    let app_state = app.state::<AppState>();
    let deadline = tokio::time::Instant::now() + PREVIOUS_TURN_RELEASE_WAIT;
    loop {
        {
            let mut agents = app_state.agents.write().await;
            let Some(session) = agents.get_mut(chat_session_id) else {
                return false;
            };
            if session
                .persistent_session
                .as_ref()
                .is_none_or(|ps| ps.pid() != pid)
            {
                return false;
            }
            if session.active_pid != Some(pid) || tokio::time::Instant::now() >= deadline {
                session.active_pid = Some(pid);
                return true;
            }
        }
        tokio::time::sleep(PREVIOUS_TURN_RELEASE_POLL).await;
    }
}

async fn release_turn(app: &AppHandle, chat_session_id: &str, pid: u32) {
    {
        let app_state = app.state::<AppState>();
        let mut agents = app_state.agents.write().await;
        if let Some(session) = agents.get_mut(chat_session_id)
            && session.active_pid == Some(pid)
        {
            session.active_pid = None;
        }
    }
    crate::tray::rebuild_tray(app);
}
