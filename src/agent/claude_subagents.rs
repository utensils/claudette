//! Correlate Claude Code `control_request: can_use_tool` events with the
//! background subagent that issued them, and identify which control tools
//! require interactive user attention rather than automatic allow/deny.

use std::collections::{HashMap, HashSet};

use super::{
    AgentEvent, ContentBlock, ControlRequestInner, InnerStreamEvent, StartContentBlock,
    StreamEvent, is_antigravity_acp_control_input, is_codex_approval_tool_name,
};

/// Which subagent a Claude Code `can_use_tool` request belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ClaudeControlAttribution {
    /// Confirmed subagent `run_id` (`can_use_tool.agent_id` or
    /// `task_started.task_id`), matching `subagent_runs.run_id`.
    RunId(String),
    /// Only the parent `Agent`/`Task` `tool_use_id` is known so far (no
    /// `task_id` seen yet). Suitable for labeling the UI card via
    /// `subagent_run_id` (matched against `subagent_runs.tool_use_id`),
    /// without inserting a mismatched `subagent_runs` row.
    ParentToolUseId(String),
}

impl ClaudeControlAttribution {
    pub(super) fn label_id(&self) -> &str {
        match self {
            Self::RunId(id) | Self::ParentToolUseId(id) => id.as_str(),
        }
    }

    pub(super) fn status_run_id(&self) -> Option<&str> {
        match self {
            Self::RunId(id) => Some(id.as_str()),
            Self::ParentToolUseId(_) => None,
        }
    }
}

/// True when a `can_use_tool` request waits on interactive user input (so the
/// worker should transition to `needs_approval` until answered), rather than
/// being auto-answered immediately by `build_permission_response`.
pub fn is_interactive_control_tool(tool_name: &str, input: &serde_json::Value) -> bool {
    matches!(tool_name, "AskUserQuestion" | "ExitPlanMode")
        || is_codex_approval_tool_name(tool_name)
        || is_antigravity_acp_control_input(input)
}

/// Tracks Claude Code subagent tool calls in stdout order for one persistent
/// process so `can_use_tool` requests can be attributed to their originating
/// subagent even when the CLI omits `agent_id`.
#[derive(Debug, Default)]
pub(super) struct ClaudeSubagentControls {
    /// `tool_use_id`s of `Agent`/`Task` invocations launched by this session.
    agent_tools: HashSet<String>,
    /// Parent `Agent`/`Task` `tool_use_id` -> subagent `task_id` (`run_id`).
    parent_tool_to_run_id: HashMap<String, String>,
    /// Subagent-issued `tool_use_id` -> parent `Agent`/`Task` `tool_use_id`.
    child_tool_to_parent: HashMap<String, String>,
}

impl ClaudeSubagentControls {
    /// Observe one event in stdout order. Updates correlation tables for
    /// subagent launches/messages, and returns the subagent attribution if
    /// `event` is a subagent-originated `can_use_tool` control request.
    pub(super) fn observe_and_attribute(
        &mut self,
        event: &AgentEvent,
    ) -> Option<ClaudeControlAttribution> {
        match event {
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
            AgentEvent::Stream(StreamEvent::Assistant {
                message,
                parent_tool_use_id,
            }) => {
                let parent = parent_tool_use_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty());
                for block in &message.content {
                    if let ContentBlock::ToolUse { id, name } = block {
                        if let Some(parent_id) = parent {
                            self.child_tool_to_parent
                                .insert(id.clone(), parent_id.to_owned());
                        }
                        if name == "Agent" || name == "Task" {
                            self.agent_tools.insert(id.clone());
                        }
                    }
                }
                None
            }
            AgentEvent::Stream(StreamEvent::System {
                subtype,
                task_id: Some(task_id),
                tool_use_id: Some(tool_use_id),
                status,
                ..
            }) if matches!(
                subtype.as_str(),
                "task_started" | "task_progress" | "task_notification"
            ) =>
            {
                let is_tracked_agent = self.agent_tools.contains(tool_use_id)
                    || self.parent_tool_to_run_id.contains_key(tool_use_id)
                    || self
                        .child_tool_to_parent
                        .values()
                        .any(|parent| parent == tool_use_id);
                if is_tracked_agent {
                    if matches!(
                        status.as_deref(),
                        Some("completed" | "failed" | "error" | "stopped" | "killed")
                    ) {
                        self.agent_tools.remove(tool_use_id);
                        self.parent_tool_to_run_id.remove(tool_use_id);
                        self.child_tool_to_parent
                            .retain(|_, parent| parent != tool_use_id);
                    } else {
                        self.parent_tool_to_run_id
                            .insert(tool_use_id.clone(), task_id.clone());
                    }
                }
                None
            }
            AgentEvent::Stream(StreamEvent::ControlRequest {
                request:
                    ControlRequestInner::CanUseTool {
                        tool_use_id,
                        agent_id,
                        ..
                    },
                ..
            }) => {
                if let Some(id) = agent_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                {
                    return Some(ClaudeControlAttribution::RunId(id.to_owned()));
                }
                let parent_id = self.child_tool_to_parent.get(tool_use_id)?;
                if let Some(run_id) = self.parent_tool_to_run_id.get(parent_id) {
                    Some(ClaudeControlAttribution::RunId(run_id.clone()))
                } else {
                    Some(ClaudeControlAttribution::ParentToolUseId(parent_id.clone()))
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::parse_stream_line;
    use serde_json::json;

    fn stream(line: &str) -> AgentEvent {
        AgentEvent::Stream(parse_stream_line(line).expect("valid stream line"))
    }

    #[test]
    fn attributes_directly_from_agent_id_without_prior_stream_events() {
        let mut tracker = ClaudeSubagentControls::default();
        let req = stream(
            r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"toolu_child","input":{"command":"ls"},"agent_id":"a123"}}"#,
        );
        assert_eq!(
            tracker.observe_and_attribute(&req),
            Some(ClaudeControlAttribution::RunId("a123".to_string()))
        );
    }

    #[test]
    fn correlates_subagent_tool_use_to_task_id_when_agent_id_is_absent() {
        let mut tracker = ClaudeSubagentControls::default();
        assert!(
            tracker
                .observe_and_attribute(&stream(
                    r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_agent","name":"Agent"}]}}"#
                ))
                .is_none()
        );
        assert!(
            tracker
                .observe_and_attribute(&stream(
                    r#"{"type":"system","subtype":"task_started","task_id":"agent_run_7","tool_use_id":"toolu_agent","description":"Audit auth"}"#
                ))
                .is_none()
        );
        assert!(
            tracker
                .observe_and_attribute(&stream(
                    r#"{"type":"assistant","parent_tool_use_id":"toolu_agent","message":{"content":[{"type":"tool_use","id":"toolu_bash","name":"Bash"}]}}"#
                ))
                .is_none()
        );

        let req = stream(
            r#"{"type":"control_request","request_id":"req-2","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"toolu_bash","input":{"command":"pwd"}}}"#,
        );
        assert_eq!(
            tracker.observe_and_attribute(&req),
            Some(ClaudeControlAttribution::RunId("agent_run_7".to_string()))
        );
    }

    #[test]
    fn falls_back_to_parent_tool_use_id_before_task_started_arrives() {
        let mut tracker = ClaudeSubagentControls::default();
        tracker.observe_and_attribute(&stream(
            r#"{"type":"assistant","parent_tool_use_id":"toolu_agent","message":{"content":[{"type":"tool_use","id":"toolu_ask","name":"AskUserQuestion"}]}}"#,
        ));
        let req = stream(
            r#"{"type":"control_request","request_id":"req-3","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"toolu_ask","input":{"questions":[]}}}"#,
        );
        assert_eq!(
            tracker.observe_and_attribute(&req),
            Some(ClaudeControlAttribution::ParentToolUseId(
                "toolu_agent".to_string()
            ))
        );
    }

    #[test]
    fn main_session_tool_use_is_not_attributed_to_a_subagent() {
        let mut tracker = ClaudeSubagentControls::default();
        tracker.observe_and_attribute(&stream(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_main","name":"Bash"}]}}"#,
        ));
        let req = stream(
            r#"{"type":"control_request","request_id":"req-4","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"toolu_main","input":{"command":"ls"}}}"#,
        );
        assert_eq!(tracker.observe_and_attribute(&req), None);
    }

    #[test]
    fn interactive_control_tool_classification_distinguishes_prompts_from_permissions() {
        assert!(is_interactive_control_tool("AskUserQuestion", &json!({})));
        assert!(is_interactive_control_tool("ExitPlanMode", &json!({})));
        assert!(!is_interactive_control_tool(
            "Bash",
            &json!({"command": "echo hi"})
        ));
    }
}
