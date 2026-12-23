//! What a subagent did itself, from Claude Code's hooks: its tool calls, its
//! thinking and its last message (`agent-hook-event`). The stream only says how many calls there were.
use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::{Activity, State, now};
use crate::chat_state::steps::Step;

/// Tools whose calls make up a task list.
const TASKS: &[&str] = &[
    "TaskCreate",
    "TaskUpdate",
    "TaskStop",
    "TodoWrite",
    "update_steps",
    "update_plan",
];

#[derive(Default)]
pub(super) struct Nested {
    calls: Vec<Value>,
    thinking: Vec<String>,
    /// The agent's own last message is the result; a summary must not
    /// replace it.
    pub(super) reported: bool,
}

/// Calls of agents whose launching call is not known yet.
pub(super) type Pending = HashMap<String, Vec<Value>>;

fn text<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input[key].as_str().filter(|s| !s.trim().is_empty())
}

/// `AgentToolCall`, as the saved row stores it.
fn call(input: &Value, hook: &str) -> Option<Value> {
    let status = match hook {
        "PreToolUse" => "running",
        "PostToolUse" => "completed",
        "PostToolUseFailure" => "failed",
        _ => return None,
    };
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut call = json!({
        "toolUseId": text(input, "tool_use_id")?,
        "toolName": text(input, "tool_name")?,
        "agentId": text(input, "agent_id")?,
        "agentType": input["agent_type"],
        "error": input["error"],
        "status": status,
        "startedAt": now,
        "completedAt": (hook != "PreToolUse").then_some(&now),
    });
    for (key, from) in [("input", "tool_input"), ("response", "tool_response")] {
        if let Some(value) = input.get(from) {
            call[key] = value.clone();
        }
    }
    Some(call)
}

impl Nested {
    fn upsert(&mut self, mut call: Value) -> &Value {
        let id = &call["toolUseId"];
        let at = match self.calls.iter().position(|c| c["toolUseId"] == *id) {
            Some(at) => {
                let old = &mut self.calls[at];
                call["startedAt"] = old["startedAt"].take();
                if let (Some(old), Value::Object(new)) = (old.as_object_mut(), call) {
                    old.extend(new);
                }
                at
            }
            None => {
                self.calls.push(call);
                self.calls.len() - 1
            }
        };
        &self.calls[at]
    }

    pub(super) fn calls_json(&self) -> Option<String> {
        (!self.calls.is_empty()).then(|| Value::from(self.calls.as_slice()).to_string())
    }

    pub(super) fn thinking_json(&self) -> Option<String> {
        (!self.thinking.is_empty()).then(|| json!(self.thinking).to_string())
    }

    /// The saved row has them now.
    pub(super) fn clear(&mut self) {
        self.calls = Vec::new();
        self.thinking = Vec::new();
    }
}

impl Activity {
    fn record(&mut self, call: Value) {
        let name = call["toolName"].as_str().unwrap_or_default().to_owned();
        let lists = TASKS.contains(&name.as_str());
        if let Some(step) = Step::read(self.nested.upsert(call)) {
            // Only this call is read again; the rest are shared.
            let mut steps = self.card.steps.to_vec();
            match steps.iter_mut().find(|s| s.id == step.id) {
                Some(slot) => *slot = Arc::new(step),
                None => steps.push(Arc::new(step)),
            }
            self.card.steps = steps.into();
        }
        self.card.seen = Some(now());
        let count = i32::try_from(self.nested.calls.len()).unwrap_or(i32::MAX);
        let meta = &mut self.card.meta;
        meta.agent_tool_use_count = Some(meta.agent_tool_use_count.unwrap_or(0).max(count));
        self.card.last_tool = Some(name);
        if lists {
            let calls = &self.nested.calls;
            let lists: Vec<&Value> = calls
                .iter()
                .filter(|c| c["toolName"].as_str().is_some_and(|n| TASKS.contains(&n)))
                .collect();
            self.card.nested = Arc::from(json!(lists).to_string());
        }
    }
}

/// What a hook did to the activity it belongs to.
pub(super) enum Change {
    /// The live card only: the row is written once the agent stops.
    Call(String),
    Stopped(String),
}

impl State {
    fn owner(&self, agent: &str, tool: Option<&str>) -> Option<String> {
        self.activities
            .iter()
            .find(|(id, a)| {
                a.card.task.as_deref() == Some(agent)
                    || id.as_str() == agent
                    || Some(id.as_str()) == tool
            })
            .map(|(id, _)| id.clone())
    }

    pub(super) fn hook(&mut self, input: &Value) -> Option<Change> {
        let agent = text(input, "agent_id")?;
        let hook = text(input, "hook_event_name")?;
        if hook == "SubagentStop" {
            self.pending.remove(agent);
            let id = self.owner(agent, text(input, "tool_use_id"))?;
            let activity = self.activities.get_mut(&id)?;
            let failed =
                !matches!(&input["error"], Value::Null) && input["error"].as_str() != Some("");
            activity.card.meta.agent_status =
                Some(if failed { "failed" } else { "completed" }.into());
            let result = text(input, "last_assistant_message")
                .or_else(|| text(input, "claudette_agent_final_result"));
            if let Some(result) = result {
                activity.card.meta.agent_result_text = Some(result.to_owned());
                activity.nested.reported = true;
            }
            if let Some(blocks) = input["claudette_agent_thinking_blocks"].as_array() {
                activity.nested.thinking = blocks
                    .iter()
                    .filter_map(|b| b.as_str().map(str::to_owned))
                    .collect();
                activity.card.thinking = activity.nested.thinking.as_slice().into();
            }
            activity.card.seen = Some(now());
            activity.reconcile();
            return Some(Change::Stopped(id));
        }
        let call = call(input, hook)?;
        // Calls carry their own id, so only the agent's names the owner.
        let Some(id) = self.owner(agent, None) else {
            let waiting = self.pending.entry(agent.to_owned()).or_default();
            waiting.retain(|c| c["toolUseId"] != call["toolUseId"]);
            waiting.push(call);
            return None;
        };
        self.activities.get_mut(&id)?.record(call);
        Some(Change::Call(id))
    }

    /// Hand waiting calls to activities whose agent has become known.
    pub(super) fn adopt(&mut self) -> Vec<String> {
        let mut adopted = Vec::new();
        if self.pending.is_empty() {
            return adopted;
        }
        for (id, activity) in &mut self.activities {
            let Some(calls) = activity
                .card
                .task
                .as_ref()
                .and_then(|t| self.pending.remove(t))
            else {
                continue;
            };
            for call in calls {
                activity.record(call);
            }
            adopted.push(id.clone());
        }
        adopted
    }
}
