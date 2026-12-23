//! Message and tool recording shared by foreground and session-initiated turns.
use std::collections::HashMap;

use super::{
    ChatMessage, ChatRole, Event, TurnOutcome, TurnUpdate, Worker, new_activity, now_secs,
    tool_result_text, usage,
};
use claudette::agent::{
    AdvisorResultContent, AgentEvent, Delta, InnerStreamEvent, StartContentBlock, StreamEvent,
    TokenUsage, UserContentBlock, UserMessageContent,
};
use claudette::chat::{
    CheckpointArgs, PersistAssistantArgs, create_turn_checkpoint, persist_main_chat_assistant,
};
use claudette::model::{ConversationCheckpoint, TurnToolActivity};
use claudette::usage::turn_attribution::{PendingTurnUsage, TurnUsageRecorder};

pub(super) fn prompt(
    workspace: &str,
    chat: &str,
    content: String,
    message_id: Option<String>,
    scheduled_task_id: Option<String>,
) -> ChatMessage {
    ChatMessage {
        id: message_id
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        workspace_id: workspace.to_owned(),
        chat_session_id: chat.to_owned(),
        role: ChatRole::User,
        content,
        cost_usd: None,
        duration_ms: None,
        created_at: now_secs(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id,
    }
}

pub(super) struct TurnAnchorGuard<'a> {
    worker: &'a Worker,
    chat_session_id: String,
    pub msg_id: String,
}
impl Drop for TurnAnchorGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut m) = self.worker.runtime.turn_anchor.lock()
            && m.get(&self.chat_session_id).map(String::as_str) == Some(self.msg_id.as_str())
        {
            m.remove(&self.chat_session_id);
        }
    }
}

pub(super) fn anchor<'a>(w: &'a Worker, msg: &ChatMessage) -> TurnAnchorGuard<'a> {
    if let Ok(mut m) = w.runtime.turn_anchor.lock() {
        m.insert(msg.chat_session_id.clone(), msg.id.clone());
    }
    TurnAnchorGuard {
        worker: w,
        chat_session_id: msg.chat_session_id.clone(),
        msg_id: msg.id.clone(),
    }
}

pub(super) async fn checkpoint(
    w: &Worker,
    workspace_id: &str,
    chat_session_id: &str,
    anchor_msg_id: &str,
    worktree_path: &str,
) -> Option<ConversationCheckpoint> {
    let cp = create_turn_checkpoint(CheckpointArgs {
        db_path: &w.db_path,
        workspace_id,
        chat_session_id,
        anchor_msg_id,
        worktree_path,
        created_at: now_secs(),
    })
    .await?;
    crate::backend::remote::forward::checkpoint_created(workspace_id, chat_session_id, &cp);
    Some(cp)
}

pub(super) struct TurnOwnerGuard<'a> {
    pub(super) worker: &'a Worker,
    pub(super) chat_session_id: String,
    pub(super) turn_id: u64,
}
impl Drop for TurnOwnerGuard<'_> {
    fn drop(&mut self) {
        // A subsequent owner cannot publish its pid between releasing
        // our slot and removing our own entry.
        let running = self.worker.running.lock();
        if self
            .worker
            .runtime
            .release_turn(&self.chat_session_id, self.turn_id)
            && let Ok(mut running) = running
        {
            running.remove(&self.chat_session_id);
        }
    }
}

#[derive(Default)]
pub(super) struct Recording {
    suppress_live_updates: bool,
    pending_thinking: Option<String>,
    latest_usage: Option<TokenUsage>,
    last_context: Option<usage::Context>,
    last_assistant_id: Option<String>,
    assistant_ordinal: i32,
    block_tools: HashMap<usize, String>,
    tools: Vec<TurnToolActivity>,
    tool_inputs: HashMap<String, String>,
    pending_usage: Option<PendingTurnUsage>,
    repo: String,
    signed_out: bool,
    /// The context left by a compaction no later request has reported on.
    compacted: Option<usage::Context>,
}

pub(super) struct Recorded {
    /// The agent answered with a sign-in error.
    pub signed_out: bool,
    pub compacted: Option<usage::Context>,
    pub tools: Vec<TurnToolActivity>,
    pub assistant_ordinal: i32,
    pub last_assistant_id: Option<String>,
    pub last_context: Option<usage::Context>,
    pub pending_usage: Option<PendingTurnUsage>,
}

impl Recording {
    pub(super) fn new(repo: &str) -> Self {
        Self {
            repo: repo.to_owned(),
            ..Self::default()
        }
    }

    pub(super) fn for_follow_up(owns_slot: bool, repo: &str) -> Self {
        Self {
            suppress_live_updates: !owns_slot,
            repo: repo.to_owned(),
            ..Self::default()
        }
    }

    /// Persist once and return only events the turn owner still needs
    /// (controls, lifecycle, errors and the final result).
    pub(super) async fn observe(
        &mut self,
        w: &Worker,
        workspace_id: &str,
        chat_session_id: &str,
        attribution: &mut TurnUsageRecorder,
        event: AgentEvent,
    ) -> Option<AgentEvent> {
        let emit = |update| {
            if self.suppress_live_updates {
                return;
            }
            w.emitter.emit(Event::Turn {
                chat_session_id: chat_session_id.to_owned(),
                update,
            })
        };
        if let Some(update) = super::notes::observe(w, workspace_id, chat_session_id, &event).await
        {
            if let TurnUpdate::Note(msg) = &update
                && let Some(after) = msg.cache_read_tokens.filter(|n| *n > 0)
            {
                self.compacted = Some(usage::Context::new(after.max(0) as u64));
            }
            emit(update);
        }
        // Persist main-chat assistant messages.
        if let AgentEvent::Stream(ref stream @ StreamEvent::Assistant { ref message, .. }) = event {
            self.signed_out |= !stream.is_subagent_message()
                && crate::backend::settings::agents::auth::looks_like_auth_failure(
                    &claudette::chat::extract_assistant_text(message),
                );
            let ev = event.clone();
            let db_path = w.db_path.clone();
            let (ws_id, cs_id) = (workspace_id.to_owned(), chat_session_id.to_owned());
            let mut pt = self.pending_thinking.take();
            let mut lu = self.latest_usage.take();
            let joined = crate::backend::blocking(move || {
                let id = persist_main_chat_assistant(
                    &ev,
                    PersistAssistantArgs {
                        db_path: &db_path,
                        workspace_id: &ws_id,
                        chat_session_id: &cs_id,
                        pending_thinking: &mut pt,
                        latest_usage: &mut lu,
                        created_at: now_secs(),
                    },
                );
                let msg = id.as_ref().and_then(|id| {
                    claudette::db::Database::open(&db_path)
                        .ok()?
                        .list_chat_messages_page(&cs_id, 1, None)
                        .ok()?
                        .into_iter()
                        .find(|m| &m.id == id)
                });
                (id, msg, pt, lu)
            })
            .await;
            if let Ok((id, msg, pt, lu)) = joined {
                self.pending_thinking = pt;
                self.latest_usage = lu;
                if let Some(id) = id {
                    self.last_assistant_id = Some(id);
                    self.assistant_ordinal += 1;
                }
                if let Some(msg) = msg {
                    emit(TurnUpdate::AssistantPersisted(msg));
                }
            }
        }

        // The recorder needs the id *after* this event's assistant write.
        // It collects deltas in memory and yields once, on the terminal result.
        if let Some(write) = attribution.take_event(&event, self.last_assistant_id.as_deref()) {
            self.pending_usage = Some(write);
        }
        match event {
            AgentEvent::Stream(StreamEvent::Stream { event }) => match event {
                InnerStreamEvent::ContentBlockStart {
                    index,
                    content_block:
                        Some(
                            StartContentBlock::ToolUse { id, name, .. }
                            | StartContentBlock::ServerToolUse { id, name, .. },
                        ),
                } => {
                    self.block_tools.insert(index, id.clone());
                    self.tools.push(new_activity(
                        &id,
                        &name,
                        self.tools.len(),
                        self.assistant_ordinal,
                    ));
                    emit(TurnUpdate::ToolStart { id, name });
                }
                InnerStreamEvent::ContentBlockStart {
                    content_block:
                        Some(StartContentBlock::AdvisorToolResult {
                            tool_use_id,
                            content,
                        }),
                    ..
                } => {
                    // Saved so the outcome survives a
                    // restart.
                    let saved = serde_json::to_string(&content).unwrap_or_default();
                    let (text, error) = match content {
                        AdvisorResultContent::Result { text, .. } => (Some(text), None),
                        AdvisorResultContent::Redacted { .. } => {
                            (Some("The advisor's answer is encrypted.".to_string()), None)
                        }
                        AdvisorResultContent::Error { error_code } => (None, Some(error_code)),
                        _ => (None, None),
                    };
                    if let Some(t) = self.tools.iter_mut().find(|t| t.tool_use_id == tool_use_id) {
                        t.result_text = saved;
                    }
                    emit(TurnUpdate::Advisor {
                        tool_use_id,
                        text,
                        error,
                    });
                }
                InnerStreamEvent::ContentBlockDelta { index, delta } => match delta {
                    Delta::Text { text } => emit(TurnUpdate::TextDelta(text)),
                    Delta::Thinking { thinking } => emit(TurnUpdate::ThinkingDelta(thinking)),
                    Delta::InputJson {
                        partial_json: Some(p),
                    }
                    | Delta::ToolUse {
                        partial_json: Some(p),
                    } => {
                        if let Some(id) = self.block_tools.get(&index) {
                            self.tool_inputs.entry(id.clone()).or_default().push_str(&p);
                            emit(TurnUpdate::ToolInputDelta {
                                id: id.clone(),
                                partial_json: p,
                            });
                        }
                    }
                    _ => {}
                },
                InnerStreamEvent::ContentBlockStop { index } => {
                    if let Some(id) = self.block_tools.get(&index)
                        && let Some(input) = self.tool_inputs.get(id)
                        && self
                            .tools
                            .iter()
                            .any(|t| &t.tool_use_id == id && t.tool_name == "Agent")
                    {
                        super::team::launched(w, chat_session_id, id, input);
                    }
                }
                InnerStreamEvent::MessageStart {} => self.block_tools.clear(),
                InnerStreamEvent::MessageDelta { usage: Some(u) } => {
                    let context = usage::Context::live(&u);
                    self.last_context = Some(context);
                    self.compacted = None;
                    emit(TurnUpdate::Context(context));
                    self.latest_usage = Some(u);
                }
                _ => {}
            },
            AgentEvent::Stream(ref stream @ StreamEvent::User { ref message, .. })
                if !stream.is_subagent_message() =>
            {
                if let UserMessageContent::Blocks(blocks) = &message.content {
                    for b in blocks {
                        if let UserContentBlock::ToolResult {
                            tool_use_id,
                            content,
                            is_error,
                        } = b
                        {
                            let text = tool_result_text(content);
                            if let Some(t) = self
                                .tools
                                .iter_mut()
                                .find(|t| &t.tool_use_id == tool_use_id)
                            {
                                t.result_text = text.chars().take(20_000).collect();
                                crate::backend::settings::agents::net::tool_failed(
                                    w,
                                    &self.repo,
                                    &t.tool_name,
                                    content,
                                )
                                .await;
                            }
                            emit(TurnUpdate::ToolResult {
                                id: tool_use_id.clone(),
                                content: text,
                                is_error: is_error.unwrap_or(false),
                            });
                        }
                    }
                }
            }
            other => return Some(other),
        }
        None
    }

    pub(super) fn finish(mut self) -> Recorded {
        for t in &mut self.tools {
            if let Some(input) = self.tool_inputs.remove(&t.tool_use_id) {
                t.input_json = input;
            }
        }
        Recorded {
            signed_out: self.signed_out,
            compacted: self.compacted,
            tools: self.tools,
            assistant_ordinal: self.assistant_ordinal,
            last_assistant_id: self.last_assistant_id,
            last_context: self.last_context,
            pending_usage: self.pending_usage,
        }
    }
}

pub(super) fn finished(
    turn_id: u64,
    outcome: TurnOutcome,
    last_context: Option<usage::Context>,
    compacted: Option<usage::Context>,
) -> TurnUpdate {
    let (cost, duration, usage, error) = outcome;
    TurnUpdate::Finished {
        turn_id: Some(turn_id),
        cost_usd: cost,
        duration_ms: duration,
        input_tokens: usage.as_ref().map(|u| u.input_tokens),
        output_tokens: usage.as_ref().map(|u| u.output_tokens),
        context_tokens: compacted
            .or_else(|| usage.as_ref().map(usage::Context::live))
            .or(last_context),
        error,
    }
}
