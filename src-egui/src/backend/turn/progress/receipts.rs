//! Some harnesses give us a workflow binding only in the tool result and
//! the eventual task notification only as synthetic user text.
use super::{AgentEvent, Signal, StreamEvent, is_terminal_task_status};
use claudette::agent::background::{parse_task_notification, parse_workflow_task_binding};
use claudette::agent::{ContentBlock, UserContentBlock, UserMessageContent};
use std::collections::HashSet;

#[derive(Default)]
pub(crate) struct Receipts {
    workflows: HashSet<String>,
}

impl Receipts {
    pub(crate) fn read(&mut self, event: &AgentEvent, mut send: impl FnMut(Signal)) {
        let AgentEvent::Stream(stream) = event else {
            return;
        };
        if let Some(signal) = Signal::capture(event) {
            if let Signal::Begin(id, true) = &signal {
                self.workflows.insert(id.clone());
            }
            send(signal);
        }
        match stream {
            StreamEvent::Assistant {
                message,
                parent_tool_use_id: None,
            } => {
                for c in &message.content {
                    if let ContentBlock::ToolUse { id, name } = c
                        && matches!(name.as_str(), "Workflow" | "Agent" | "Task")
                    {
                        let workflow = name == "Workflow";
                        if workflow {
                            self.workflows.insert(id.clone());
                        }
                        send(Signal::Begin(id.clone(), workflow));
                    }
                }
            }
            StreamEvent::User {
                message,
                is_replay: false,
                parent_tool_use_id: None,
                is_synthetic,
                ..
            } => {
                let notification = |text: &str| {
                    if *is_synthetic && text.trim_start().starts_with("<task-notification>") {
                        parse_task_notification(text)
                            .filter(|n| n.status.as_deref().is_some_and(is_terminal_task_status))
                            .map(Signal::Notification)
                    } else {
                        None
                    }
                };
                match &message.content {
                    UserMessageContent::Text(text) => {
                        if let Some(n) = notification(text) {
                            send(n)
                        }
                    }
                    UserMessageContent::Blocks(blocks) => {
                        for block in blocks {
                            match block {
                                UserContentBlock::Text { text } => {
                                    if let Some(n) = notification(text) {
                                        send(n)
                                    }
                                }
                                UserContentBlock::ToolResult {
                                    tool_use_id,
                                    content,
                                    is_error,
                                } if self.workflows.remove(tool_use_id) => {
                                    let result = super::super::tool_result_text(content);
                                    send(Signal::Receipt(
                                        tool_use_id.clone(),
                                        parse_workflow_task_binding(&result),
                                        is_error.unwrap_or(false),
                                    ));
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            StreamEvent::Result { .. } => self.workflows.clear(),
            _ => {}
        }
    }
}
