//! A paired machine's events as the same [`Event`]s a local turn produces,
//! with machine-scoped ids, so the ordinary chat, sidebar and agent views
//! draw a remote workspace. Nothing here touches the local database.
use std::collections::HashMap;
use std::time::Instant;

use serde::de::DeserializeOwned;
use serde_json::Value;

use claudette::agent::{
    Delta, InnerStreamEvent, StartContentBlock, StreamEvent, UserContentBlock, UserMessageContent,
};
use claudette::model::{AgentConclusion, ChatMessage, ChatRole, ChildRun, SubagentRun, Workspace};
use claudette::transport::EVENTS_DROPPED_EVENT;

use claudette::ops::review_runs::ReviewLinkView;

use super::{RemoteUpdate, TurnSettings, WorkspaceChange, ids, track};
use crate::backend::review::ReviewUpdate;
use crate::backend::turn::{TurnUpdate, tool_result_text, usage};
use crate::backend::{Event, PromptInfo, PromptKind};

pub(super) struct Feed {
    conn: String,
    /// Tool call per content block, for each chat's current message.
    blocks: HashMap<String, HashMap<usize, String>>,
}

pub(super) fn read<T: DeserializeOwned>(v: Value) -> Result<T, String> {
    serde_json::from_value(v).map_err(|e| format!("Unexpected reply from the paired machine: {e}"))
}

fn text<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| v.get(k)?.as_str())
        .filter(|s| !s.is_empty())
}

/// A pending prompt from a live event or a snapshot. A worker's own prompt
/// stays with the worker.
pub(super) fn prompt(v: &Value) -> Option<PromptInfo> {
    if v.get("child_owned").is_some_and(|owned| owned != false) {
        return None;
    }
    let tool_name = text(v, &["tool_name"])?;
    let input = v.get("input").filter(|i| i.is_object())?;
    let kind = match tool_name {
        "AskUserQuestion" => {
            if crate::views::chat::interactions::parse_questions(input).is_empty() {
                return None;
            }
            PromptKind::Question
        }
        "ExitPlanMode" => PromptKind::Plan,
        _ => PromptKind::Permission,
    };
    Some(PromptInfo {
        tool_name: tool_name.into(),
        tool_use_id: text(v, &["tool_use_id"])?.into(),
        input: input.clone(),
        kind,
        via_mcp: v["origin"] == "claudette_mcp",
    })
}

impl Feed {
    pub fn new(conn: &str) -> Self {
        Self {
            conn: conn.to_owned(),
            blocks: HashMap::new(),
        }
    }

    fn tag(&self, raw: &str) -> String {
        ids::tag(&self.conn, raw)
    }

    pub fn translate(&mut self, name: &str, payload: Value) -> Vec<Event> {
        let cs = text(
            &payload,
            &["chat_session_id", "chatSessionId", "session_id"],
        )
        .map(|id| self.tag(id));
        let ws = text(&payload, &["workspace_id", "workspaceId"]).map(|id| self.tag(id));
        let one = |u: RemoteUpdate| vec![Event::Remote(Box::new(u))];
        match (name, cs, ws) {
            ("agent-stream", Some(cs), ws) => self.stream(&cs, ws.as_deref(), payload),
            ("agent-permission-prompt", Some(cs), Some(ws)) => prompt(&payload)
                .filter(|p| track::state().prompt(&cs, p))
                .map(|prompt| Event::Prompt {
                    workspace_id: ws,
                    chat_session_id: cs,
                    prompt,
                })
                .into_iter()
                .collect(),
            ("chat-turn-started", Some(cs), Some(ws)) => {
                self.blocks.remove(&cs);
                let mut track = track::state();
                track.ended.remove(&cs);
                // Our own send is confirmed by its reply, which also puts
                // the message in the transcript.
                if track.sending.contains(&cs) {
                    return vec![];
                }
                vec![started(ws, cs)]
            }
            ("session-renamed", Some(cs), _) => text(&payload, &["name"])
                .map(|name| Event::SessionRenamed {
                    chat_session_id: cs,
                    name: name.to_owned(),
                })
                .into_iter()
                .collect(),
            ("chat-session-created", _, Some(ws)) => one(RemoteUpdate::ChatsChanged(ws)),
            ("workspace-renamed", _, Some(ws)) => {
                one(RemoteUpdate::Workspace(WorkspaceChange::Renamed {
                    workspace_id: ws,
                    name: text(&payload, &["name"]).unwrap_or_default().to_owned(),
                    branch: text(&payload, &["branch_name"]).map(str::to_owned),
                }))
            }
            ("workspace-scm-link-updated", _, Some(_)) => read::<ReviewLinkView>(payload)
                .map(|link| {
                    let link = Box::new(scoped_link(&self.conn, link));
                    Event::Review(Box::new(ReviewUpdate::Link(link)))
                })
                .into_iter()
                .collect(),
            ("workspaces-changed", _, Some(ws)) => {
                let row = payload
                    .get("workspace")
                    .cloned()
                    .and_then(|v| read::<Workspace>(v).ok());
                match (payload["kind"].as_str(), row) {
                    (Some("deleted"), _) => {
                        one(RemoteUpdate::Workspace(WorkspaceChange::Deleted(ws)))
                    }
                    (_, Some(row)) => one(RemoteUpdate::Workspace(WorkspaceChange::Row {
                        workspace: Box::new(scoped(&self.conn, row)),
                        select: false,
                    })),
                    (Some("archived"), None) => {
                        one(RemoteUpdate::Workspace(WorkspaceChange::Archived(ws)))
                    }
                    _ => vec![],
                }
            }
            ("chat-turn-settings", Some(cs), _) => read::<TurnSettings>(payload)
                .map(|mut settings| {
                    settings.chat_session_id = cs;
                    let update = RemoteUpdate::TurnSettings(Box::new(settings));
                    Event::Remote(Box::new(update))
                })
                .into_iter()
                .collect(),
            ("subagent-runs-invalidated", Some(cs), _) => one(RemoteUpdate::AgentsChanged(cs)),
            ("subagent-run-updated", Some(cs), _) => read::<SubagentRun>(payload)
                .map(|mut run| {
                    run.session_id = cs;
                    Event::SubagentRun(run)
                })
                .into_iter()
                .collect(),
            (super::bus::CHILD_RUN_UPDATED_EVENT, Some(cs), _) => {
                if read::<ChildRun>(payload).is_err() {
                    return vec![];
                }
                one(RemoteUpdate::AgentsChanged(cs))
            }
            ("subagent-control-resolved", Some(cs), _) => text(&payload, &["tool_use_id"])
                .map(|tool| self.resolved(&cs, tool))
                .unwrap_or_default(),
            ("agent-conclusion-created", Some(cs), Some(ws)) => read::<AgentConclusion>(payload)
                .map(|mut card| {
                    card.chat_session_id = cs;
                    card.workspace_id = ws;
                    Event::AgentConclusion(Box::new(card))
                })
                .into_iter()
                .collect(),
            (claudette::process_watch::EVENT_NAME, Some(cs), _) => {
                read::<claudette::process_watch::ChildProcessSnapshot>(payload)
                    .map(|mut snapshot| {
                        snapshot.chat_session_id = cs;
                        Event::ChildProcesses(snapshot)
                    })
                    .into_iter()
                    .collect()
            }
            (EVENTS_DROPPED_EVENT, ..) => {
                track::state().doubt(&self.conn);
                one(RemoteUpdate::Resync(self.conn.clone()))
            }
            _ => vec![],
        }
    }

    fn resolved(&self, cs: &str, tool: &str) -> Vec<Event> {
        if !track::state().resolve(cs, tool) {
            return vec![];
        }
        vec![Event::PromptResolved {
            chat_session_id: cs.to_owned(),
            tool_use_id: tool.to_owned(),
        }]
    }

    fn stream(&mut self, cs: &str, ws: Option<&str>, mut payload: Value) -> Vec<Event> {
        let event = payload["event"].take();
        if let Some(code) = event.get("ProcessExited") {
            let error = match code.as_i64() {
                Some(0) => "Agent exited without a result".to_owned(),
                Some(code) => format!("Agent exited with code {code}"),
                None => "Agent was stopped".to_owned(),
            };
            return self.finish(cs, ws, Some(error), None, None, None);
        }
        if let Some(tool) = event
            .get("SubagentControlResolved")
            .and_then(|v| text(v, &["tool_use_id"]))
        {
            return self.resolved(cs, tool);
        }
        let Some(stream) = event
            .get("Stream")
            .cloned()
            .and_then(|v| read::<StreamEvent>(v).ok())
        else {
            return vec![];
        };
        let turn = |update| {
            vec![Event::Turn {
                chat_session_id: cs.to_owned(),
                update,
            }]
        };
        if stream.is_subagent_message() {
            return vec![];
        }
        if let Some(update) =
            crate::backend::turn::notes::update(ws.unwrap_or_default(), cs, &stream)
        {
            return turn(update);
        }
        match stream {
            StreamEvent::Stream { event } => self.block(cs, event).map(turn).unwrap_or_default(),
            StreamEvent::Assistant { message, .. } => {
                let content = claudette::chat::extract_assistant_text(&message);
                if content.trim().is_empty() {
                    return vec![];
                }
                turn(TurnUpdate::AssistantPersisted(message_row(
                    ws.unwrap_or_default(),
                    cs,
                    uuid::Uuid::new_v4().to_string(),
                    ChatRole::Assistant,
                    content,
                )))
            }
            StreamEvent::User { message, .. } => {
                let UserMessageContent::Blocks(blocks) = message.content else {
                    return vec![];
                };
                let mut out = Vec::new();
                for block in blocks {
                    if let UserContentBlock::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    } = block
                    {
                        // The answer may have come from the other machine.
                        out.extend(self.resolved(cs, &tool_use_id));
                        out.extend(turn(TurnUpdate::ToolResult {
                            id: tool_use_id,
                            content: tool_result_text(&content),
                            is_error: is_error.unwrap_or(false),
                        }));
                    }
                }
                out
            }
            StreamEvent::Result {
                subtype,
                result,
                total_cost_usd,
                duration_ms,
                usage,
                is_error,
                ..
            } => {
                let failed = is_error.unwrap_or(false) || subtype.starts_with("error");
                let error = failed.then(|| result.unwrap_or(subtype));
                self.finish(cs, ws, error, total_cost_usd, duration_ms, usage)
            }
            _ => vec![],
        }
    }

    fn block(&mut self, cs: &str, event: InnerStreamEvent) -> Option<TurnUpdate> {
        match event {
            InnerStreamEvent::MessageStart {} => {
                self.blocks.remove(cs);
                None
            }
            InnerStreamEvent::ContentBlockStart {
                index,
                content_block:
                    Some(
                        StartContentBlock::ToolUse { id, name, .. }
                        | StartContentBlock::ServerToolUse { id, name, .. },
                    ),
            } => {
                self.blocks
                    .entry(cs.to_owned())
                    .or_default()
                    .insert(index, id.clone());
                Some(TurnUpdate::ToolStart { id, name })
            }
            InnerStreamEvent::ContentBlockDelta { index, delta } => match delta {
                Delta::Text { text } => Some(TurnUpdate::TextDelta(text)),
                Delta::Thinking { thinking } => Some(TurnUpdate::ThinkingDelta(thinking)),
                Delta::InputJson {
                    partial_json: Some(partial_json),
                }
                | Delta::ToolUse {
                    partial_json: Some(partial_json),
                } => Some(TurnUpdate::ToolInputDelta {
                    id: self.blocks.get(cs)?.get(&index)?.clone(),
                    partial_json,
                }),
                _ => None,
            },
            InnerStreamEvent::MessageDelta { usage: Some(u) } => {
                Some(TurnUpdate::Context(usage::Context::live(&u)))
            }
            _ => None,
        }
    }

    fn finish(
        &mut self,
        cs: &str,
        ws: Option<&str>,
        error: Option<String>,
        cost_usd: Option<f64>,
        duration_ms: Option<i64>,
        used: Option<claudette::agent::TokenUsage>,
    ) -> Vec<Event> {
        self.blocks.remove(cs);
        let stale = {
            let mut track = track::state();
            track.ended.insert(cs.to_owned(), Instant::now());
            track.prompts.remove(cs).unwrap_or_default()
        };
        let mut out: Vec<Event> = stale
            .into_iter()
            .map(|(p, _)| Event::PromptResolved {
                chat_session_id: cs.to_owned(),
                tool_use_id: p.tool_use_id,
            })
            .collect();
        out.push(Event::Turn {
            chat_session_id: cs.to_owned(),
            update: TurnUpdate::Finished {
                turn_id: None,
                cost_usd,
                duration_ms,
                input_tokens: used.as_ref().map(|u| u.input_tokens),
                output_tokens: used.as_ref().map(|u| u.output_tokens),
                context_tokens: used.as_ref().map(usage::Context::live),
                error,
            },
        });
        if let Some(ws) = ws {
            out.push(Event::Remote(Box::new(RemoteUpdate::Workspace(
                WorkspaceChange::Idle(ws.to_owned()),
            ))));
        }
        out
    }
}

/// A turn on another machine has no local process or turn number.
pub(super) fn started(workspace_id: String, chat_session_id: String) -> Event {
    Event::TurnStarted {
        workspace_id,
        chat_session_id,
        pid: 0,
        turn_id: 0,
    }
}

pub(super) fn message_row(
    ws: &str,
    cs: &str,
    id: String,
    role: ChatRole,
    content: String,
) -> ChatMessage {
    ChatMessage {
        id,
        workspace_id: ws.to_owned(),
        chat_session_id: cs.to_owned(),
        role,
        content,
        cost_usd: None,
        duration_ms: None,
        created_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs().to_string())
            .unwrap_or_default(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
    }
}

/// Every id on the row, and its worktree, belong to `conn`.
pub fn scoped(conn: &str, mut ws: Workspace) -> Workspace {
    ws.id = ids::tag(conn, &ws.id);
    ws.repository_id = ids::tag(conn, &ws.repository_id);
    ws.worktree_path = ws
        .worktree_path
        .filter(|p| !p.is_empty())
        .map(|p| ids::tag(conn, &p));
    ws
}

/// Every id on a review link belongs to `conn`.
pub fn scoped_link(conn: &str, mut view: ReviewLinkView) -> ReviewLinkView {
    view.link.workspace_id = ids::tag(conn, &view.link.workspace_id);
    view.link.repo_id = ids::tag(conn, &view.link.repo_id);
    if let Some(run) = view.review_run.as_mut() {
        run.chat_session_id = ids::tag(conn, &run.chat_session_id);
    }
    view
}

#[cfg(test)]
#[path = "feed_tests.rs"]
mod tests;
