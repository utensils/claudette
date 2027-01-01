//! Correlate Claude task events only after observing an Agent tool. Bash and
//! Workflow share the same task notification protocol.
use crate::agent::{
    AgentEvent, ContentBlock, InnerStreamEvent, StartContentBlock, StreamEvent, SubagentRunUpdate,
    UserContentBlock, UserMessageContent,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Claude acknowledges background resumes in the SendMessage result, including
/// after a restart when the original Agent call is absent from this process.
/// Correlate at the reader so a single user message can resume several workers.
#[derive(Default)]
pub(super) struct ClaudeResumes {
    pending: HashSet<String>,
}

impl ClaudeResumes {
    pub(super) fn observe(
        &mut self,
        event: &AgentEvent,
        tx: &tokio::sync::broadcast::Sender<AgentEvent>,
    ) {
        match event {
            AgentEvent::Stream(StreamEvent::Assistant { message, .. }) => {
                for block in &message.content {
                    if let ContentBlock::ToolUse { id, name } = block
                        && name == "SendMessage"
                    {
                        self.pending.insert(id.clone());
                    }
                }
            }
            AgentEvent::Stream(StreamEvent::Stream {
                event:
                    InnerStreamEvent::ContentBlockStart {
                        content_block: Some(StartContentBlock::ToolUse { id, name, .. }),
                        ..
                    },
            }) if name == "SendMessage" => {
                self.pending.insert(id.clone());
            }
            AgentEvent::Stream(StreamEvent::User {
                message,
                is_replay,
                is_synthetic,
                ..
            }) => {
                let UserMessageContent::Blocks(blocks) = &message.content else {
                    return;
                };
                for block in blocks {
                    let UserContentBlock::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    } = block
                    else {
                        continue;
                    };
                    if !self.pending.remove(tool_use_id)
                        || *is_replay
                        || *is_synthetic
                        || *is_error == Some(true)
                    {
                        continue;
                    }
                    if let Some(update) = claude_resume(tool_use_id, content) {
                        let _ = tx.send(AgentEvent::SubagentRun(update));
                    }
                }
            }
            _ => {}
        }
    }
}

fn claude_resume(tool: &str, content: &Value) -> Option<SubagentRunUpdate> {
    let text = content
        .as_str()
        .or_else(|| content.as_array()?.iter().find(|b| b["type"] == "text")?["text"].as_str());
    let parsed: Value;
    let result = if let Some(text) = text {
        parsed = serde_json::from_str(text).ok()?;
        &parsed
    } else {
        content
    };
    if result["success"] != true || result["queuedForAgent"] == true {
        return None;
    }
    let id = result["resumedAgentId"].as_str()?.trim();
    if id.is_empty() || tool.is_empty() {
        return None;
    }
    Some(SubagentRunUpdate {
        harness: "claude".into(),
        run_id: id.into(),
        status: Some("resumed".into()),
        resume_tool_use_id: Some(tool.into()),
        ..Default::default()
    })
}

#[derive(Default)]
pub struct SubagentTracker {
    resumed: HashMap<String, String>,
    seen_resumes: HashSet<String>,
    agent_tools: HashSet<String>,
}

impl SubagentTracker {
    pub fn observe(&mut self, event: &AgentEvent) -> Option<SubagentRunUpdate> {
        match event {
            AgentEvent::SubagentRun(update) => {
                if update.harness == "claude"
                    && let Some(attempt) = &update.resume_tool_use_id
                {
                    if !self.seen_resumes.insert(attempt.clone()) {
                        return None;
                    }
                    self.resumed.insert(update.run_id.clone(), attempt.clone());
                }
                Some(update.clone())
            }
            AgentEvent::Stream(StreamEvent::Stream {
                event:
                    InnerStreamEvent::ContentBlockStart {
                        content_block: Some(StartContentBlock::ToolUse { id, name, .. }),
                        ..
                    },
            }) if name == "Agent" || name == "Task" => {
                self.agent_tools.insert(id.clone());
                None
            }
            AgentEvent::Stream(StreamEvent::Assistant { message, .. }) => {
                for block in &message.content {
                    if let ContentBlock::ToolUse { id, name } = block
                        && (name == "Agent" || name == "Task")
                    {
                        self.agent_tools.insert(id.clone());
                    }
                }
                None
            }
            AgentEvent::Stream(StreamEvent::System {
                subtype,
                task_id: Some(id),
                tool_use_id: tool,
                description,
                summary,
                status,
                ..
            }) if (self.resumed.contains_key(id)
                || tool.as_ref().is_some_and(|t| self.agent_tools.contains(t)))
                && matches!(
                    subtype.as_str(),
                    "task_started" | "task_progress" | "task_notification"
                ) =>
            {
                // Claude can identify a task by the original launch, the
                // SendMessage call or only the agent ID. Ignore notifications
                // that explicitly belong to a different, older SendMessage.
                let attempt = self.resumed.get(id);
                if let Some(tool) = tool
                    && self.seen_resumes.contains(tool)
                    && attempt != Some(tool)
                {
                    return None;
                }
                let resumed = attempt.is_some();
                let status = match status.as_deref() {
                    Some("completed") => "completed",
                    Some("failed" | "error") => "failed",
                    Some("stopped" | "killed") => "stopped",
                    None if resumed && subtype == "task_notification" => "completed",
                    Some("running" | "starting") | None => "running",
                    _ => return None,
                };
                if matches!(status, "completed" | "stopped" | "failed") {
                    self.resumed.remove(id);
                    if let Some(tool) = tool {
                        self.agent_tools.remove(tool);
                    }
                }
                Some(SubagentRunUpdate {
                    harness: "claude".into(),
                    run_id: id.clone(),
                    tool_use_id: if resumed { None } else { tool.clone() },
                    assignment: (subtype == "task_started")
                        .then(|| description.clone())
                        .flatten(),
                    summary: summary.clone().or_else(|| {
                        if subtype == "task_progress" {
                            description.clone()
                        } else {
                            None
                        }
                    }),
                    status: Some(status.into()),
                    ..Default::default()
                })
            }
            _ => None,
        }
    }
}

pub fn claude_subagent_hook(input: &Value) -> Option<SubagentRunUpdate> {
    let field = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    // PostToolUse can arrive before the stdout result. The database deduplicates
    // the two observations by the SendMessage tool ID.
    if field("hook_event_name") == Some("PostToolUse") && field("tool_name") == Some("SendMessage")
    {
        return claude_resume(field("tool_use_id")?, input.get("tool_response")?);
    }
    let run_id = field("agent_id")?.to_owned();
    let (status, summary) = match field("hook_event_name")? {
        "SubagentStart" => ("running", None),
        "SubagentStop" => (
            if input
                .get("error")
                .is_some_and(|e| !e.is_null() && e != false && e != "")
            {
                "failed"
            } else {
                "completed"
            },
            field("last_assistant_message").or_else(|| field("claudette_agent_final_result")),
        ),
        _ => return None,
    };
    Some(SubagentRunUpdate {
        run_id,
        harness: "claude".into(),
        status: Some(status.into()),
        tool_use_id: field("tool_use_id").map(str::to_owned),
        summary: summary.map(str::to_owned),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_confirmed_resume_tracks_the_worker_even_without_a_launch_in_this_process() {
        let mut tracker = SubagentTracker::default();
        let hook = |response: Value| {
            claude_subagent_hook(&json!({
                "hook_event_name":"PostToolUse","tool_name":"SendMessage","tool_use_id":"send",
                "tool_response":response
            }))
        };
        assert!(hook(json!({"success":true,"queuedForAgent":true})).is_none());
        let update = hook(json!({"success":true,"resumedAgentId":"worker"})).unwrap();
        assert_eq!(update.resume_tool_use_id.as_deref(), Some("send"));
        tracker.observe(&AgentEvent::SubagentRun(update));
        let task = |subtype: &str, tool: Option<&str>| {
            AgentEvent::Stream(
                serde_json::from_value(json!({
                    "type":"system","subtype":subtype,"task_id":"worker","tool_use_id":tool
                }))
                .unwrap(),
            )
        };
        let progress = tracker
            .observe(&task("task_progress", Some("send")))
            .unwrap();
        assert!(progress.tool_use_id.is_none());
        let another =
            claude_resume("next", &json!({"success":true,"resumedAgentId":"worker"})).unwrap();
        tracker.observe(&AgentEvent::SubagentRun(another));
        assert!(
            tracker
                .observe(&task("task_notification", Some("send")))
                .is_none()
        );
        let end = tracker.observe(&task("task_notification", None)).unwrap();
        assert_eq!(end.status.as_deref(), Some("completed"));
        assert!(
            tracker
                .observe(&task("task_progress", Some("send")))
                .is_none()
        );
    }

    #[test]
    fn shell_tasks_do_not_create_workers_and_only_explicit_stops_complete_them() {
        let task = |tool: &str| {
            AgentEvent::Stream(serde_json::from_value(json!({"type":"system","subtype":"task_started","task_id":"a","tool_use_id":tool,"description":"Review docs"})).unwrap())
        };
        let mut tracker = SubagentTracker::default();
        assert!(tracker.observe(&task("bash")).is_none());
        let start=AgentEvent::Stream(serde_json::from_value(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"agent","name":"Agent"}}})).unwrap());
        tracker.observe(&start);
        let update = tracker.observe(&task("agent")).unwrap();
        assert_eq!(update.assignment.as_deref(), Some("Review docs"));
        assert_eq!(update.status.as_deref(), Some("running"));
        let stop=claude_subagent_hook(&json!({"hook_event_name":"SubagentStop","agent_id":"a","last_assistant_message":"Reviewed"})).unwrap();
        assert_eq!(stop.run_id, update.run_id);
        assert_eq!(stop.status.as_deref(), Some("completed"));
    }
}
