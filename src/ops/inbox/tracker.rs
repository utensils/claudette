//! What the hosts do not store but the Inbox shows: when a prompt started
//! waiting, when a run started, a running agent's latest tool, and when the
//! feed changed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;

use serde_json::Value;

use super::{LatestTool, LiveSession, tool_target};

/// Most bytes of a tool's streamed input kept while looking for its target.
/// The target keys come first in every tool's input, so a long `content`
/// (a file being written) is never buffered whole.
const TOOL_INPUT_BUFFER_LIMIT: usize = 4096;

#[derive(Debug, Default)]
struct StreamingTool {
    index: u64,
    name: String,
    input: String,
}

#[derive(Debug, Default)]
struct Inner {
    /// `(chat_session_id, tool_use_id)` -> first seen waiting (Unix ms).
    waiting_since: HashMap<(String, String), i64>,
    /// `chat_session_id` -> first seen running (Unix ms).
    running_since: HashMap<String, i64>,
    latest_tool: HashMap<String, LatestTool>,
    streaming: HashMap<String, StreamingTool>,
}

/// Per-host memory of first-seen times and latest tools. Shared by the
/// host's `get_inbox` handler and its change watcher.
#[derive(Debug, Default)]
pub struct InboxTracker {
    inner: Mutex<Inner>,
}

impl InboxTracker {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A panic while holding this lock leaves only timestamps behind.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stamp what is newly waiting or running at `now`, forgetting nothing.
    /// For `get_inbox`, whose snapshot may be older than the watcher's.
    pub fn stamp(&self, live: &[LiveSession], now: i64) {
        let mut inner = self.lock();
        for s in live {
            for p in &s.pending {
                inner
                    .waiting_since
                    .entry((s.chat_session_id.clone(), p.tool_use_id.clone()))
                    .or_insert(now);
            }
            if s.running {
                inner
                    .running_since
                    .entry(s.chat_session_id.clone())
                    .or_insert(now);
            }
        }
    }

    /// Stamp what is newly waiting or running at `now`, and forget what no
    /// longer is (a prompt answered and asked again is a new wait).
    pub fn observe(&self, live: &[LiveSession], now: i64) {
        let mut inner = self.lock();
        let mut waiting = BTreeSet::new();
        let mut running = BTreeSet::new();
        for s in live {
            for p in &s.pending {
                waiting.insert((s.chat_session_id.clone(), p.tool_use_id.clone()));
            }
            if s.running {
                running.insert(s.chat_session_id.clone());
            }
        }
        inner.waiting_since.retain(|k, _| waiting.contains(k));
        for key in waiting {
            inner.waiting_since.entry(key).or_insert(now);
        }
        inner.running_since.retain(|k, _| running.contains(k));
        inner.latest_tool.retain(|k, _| running.contains(k));
        inner.streaming.retain(|k, _| running.contains(k));
        for chat in running {
            inner.running_since.entry(chat).or_insert(now);
        }
    }

    pub fn waiting_since(&self, chat_session_id: &str, tool_use_id: &str) -> Option<i64> {
        self.lock()
            .waiting_since
            .get(&(chat_session_id.to_string(), tool_use_id.to_string()))
            .copied()
    }

    pub fn running_since(&self, chat_session_id: &str) -> Option<i64> {
        self.lock().running_since.get(chat_session_id).copied()
    }

    pub fn latest_tool(&self, chat_session_id: &str) -> Option<LatestTool> {
        self.lock().latest_tool.get(chat_session_id).cloned()
    }

    /// Read an `agent-stream` payload (`{"chat_session_id", "event"}`,
    /// `event` a serialized `AgentEvent`) for the session's latest tool.
    /// Anything else is ignored.
    pub fn observe_stream_payload(&self, payload: &Value) {
        // A stream relayed from another machine is not this host's agent.
        if payload.get("remote_connection_id").is_some() {
            return;
        }
        let Some(chat) = payload
            .get("chat_session_id")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
        else {
            return;
        };
        // Main-session stream events only (`AgentEvent::Stream`).
        let Some(inner_event) = payload
            .get("event")
            .and_then(|e| e.get("Stream"))
            .filter(|s| s.get("type").and_then(Value::as_str) == Some("stream_event"))
            .and_then(|s| s.get("event"))
        else {
            return;
        };
        let index = inner_event.get("index").and_then(Value::as_u64);
        let mut inner = self.lock();
        match inner_event.get("type").and_then(Value::as_str) {
            Some("content_block_start") => {
                let block = inner_event.get("content_block");
                if block.and_then(|b| b.get("type")).and_then(Value::as_str) != Some("tool_use") {
                    return;
                }
                let Some(name) = block.and_then(|b| b.get("name")).and_then(Value::as_str) else {
                    return;
                };
                let target = block.and_then(|b| b.get("input")).and_then(tool_target);
                inner.latest_tool.insert(
                    chat.to_string(),
                    LatestTool {
                        name: name.to_string(),
                        target,
                    },
                );
                inner.streaming.insert(
                    chat.to_string(),
                    StreamingTool {
                        index: index.unwrap_or(0),
                        name: name.to_string(),
                        input: String::new(),
                    },
                );
            }
            Some("content_block_delta") => {
                let partial = inner_event
                    .get("delta")
                    .and_then(|d| d.get("partial_json"))
                    .and_then(Value::as_str);
                let Some(partial) = partial else { return };
                let Some(tool) = inner.streaming.get_mut(chat) else {
                    return;
                };
                if Some(tool.index) != index || tool.input.len() >= TOOL_INPUT_BUFFER_LIMIT {
                    return;
                }
                tool.input.push_str(partial);
                let name = tool.name.clone();
                if let Some(target) = target_from_partial_json(&tool.input) {
                    inner.latest_tool.insert(
                        chat.to_string(),
                        LatestTool {
                            name,
                            target: Some(target),
                        },
                    );
                }
            }
            Some("content_block_stop")
                if inner
                    .streaming
                    .get(chat)
                    .is_some_and(|t| Some(t.index) == index) =>
            {
                inner.streaming.remove(chat);
            }
            _ => {}
        }
    }
}

/// The first target key's string value in a (possibly unfinished) JSON
/// object, once that string is complete.
fn target_from_partial_json(partial: &str) -> Option<String> {
    super::TARGET_KEYS
        .iter()
        .find_map(|key| string_field(partial, key))
        .and_then(|s| super::target_text(&Value::String(s)))
}

/// The value of `"key": "<string>"` in `text`, if the string has closed.
pub(super) fn string_field(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut from = 0;
    while let Some(found) = text[from..].find(&needle) {
        let after = from + found + needle.len();
        let rest = text[after..].trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let rest = rest.trim_start();
            if !rest.starts_with('"') {
                return None;
            }
            // Find the closing quote, skipping escaped characters.
            let bytes = rest.as_bytes();
            let mut i = 1;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i += 2,
                    b'"' => return serde_json::from_str(&rest[..=i]).ok(),
                    _ => i += 1,
                }
            }
            return None;
        }
        from = after;
    }
    None
}

/// What the change watcher compares: per workspace, its waiting prompts and
/// running chats. A running agent's latest tool is left out, or the event
/// would fire continuously while any agent works.
type Signature = BTreeSet<String>;

/// Ticks a change may wait for the workspace to settle before it is
/// announced anyway.
const MAX_SETTLE_TICKS: u32 = 4;

/// Decides, once per sample, which workspaces' feed changed. A change is
/// announced once the workspace has been unchanged for one sample (so a
/// burst of prompts or answers is one event), or after
/// [`MAX_SETTLE_TICKS`] samples if it keeps changing. Pure: the host's
/// timer is the clock.
#[derive(Debug, Default)]
pub struct ChangeDetector {
    announced: BTreeMap<String, Signature>,
    previous: BTreeMap<String, Signature>,
    unsettled_ticks: BTreeMap<String, u32>,
}

impl ChangeDetector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take a sample; returns the workspaces to announce now.
    pub fn sample(&mut self, live: &[LiveSession]) -> Vec<String> {
        let mut current: BTreeMap<String, Signature> = BTreeMap::new();
        for s in live {
            if (!s.running && s.pending.is_empty()) || s.workspace_id.is_empty() {
                continue;
            }
            let sig = current.entry(s.workspace_id.clone()).or_default();
            if s.running {
                sig.insert(format!("run:{}", s.chat_session_id));
            }
            for p in &s.pending {
                sig.insert(format!("ask:{}:{}", s.chat_session_id, p.tool_use_id));
            }
        }
        let empty = Signature::new();
        let workspaces: BTreeSet<String> = current
            .keys()
            .chain(self.announced.keys())
            .chain(self.unsettled_ticks.keys())
            .cloned()
            .collect();
        let mut announce = Vec::new();
        for ws in workspaces {
            let now = current.get(&ws).unwrap_or(&empty);
            let announced = self.announced.get(&ws).unwrap_or(&empty);
            if now == announced {
                self.unsettled_ticks.remove(&ws);
                continue;
            }
            let settled = self.previous.get(&ws).unwrap_or(&empty) == now;
            let ticks = self.unsettled_ticks.entry(ws.clone()).or_insert(0);
            *ticks += 1;
            if settled || *ticks > MAX_SETTLE_TICKS {
                self.unsettled_ticks.remove(&ws);
                if now.is_empty() {
                    self.announced.remove(&ws);
                } else {
                    self.announced.insert(ws.clone(), now.clone());
                }
                announce.push(ws);
            }
        }
        self.previous = current;
        announce
    }
}
