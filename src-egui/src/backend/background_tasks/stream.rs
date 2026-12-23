//! Reduce a live session's stream to shell operations, including notifications
//! that arrive after the turn receiver has seen its Result.
use std::collections::HashMap;

use claudette::agent::background::{
    BackgroundTaskBinding, BashStart, parse_background_task_binding, parse_bash_start,
    parse_task_notification,
};
use claudette::agent::workflow_progress::is_terminal_task_status;
use claudette::agent::{
    AgentEvent, Delta, InnerStreamEvent, StartContentBlock, StreamEvent, UserContentBlock,
    UserMessageContent,
};

#[derive(Debug, PartialEq)]
pub(super) enum Change {
    Start {
        tool: String,
        bash: BashStart,
    },
    Bound {
        tool: String,
        binding: BackgroundTaskBinding,
    },
    Result {
        tool: String,
        text: String,
        error: bool,
    },
    Done {
        task: String,
        tool: Option<String>,
        status: String,
        summary: Option<String>,
    },
    Exit,
}

#[derive(Default)]
struct Input {
    json: String,
    background: Option<bool>,
}

#[derive(Default)]
pub(super) struct Tracker {
    indices: HashMap<usize, String>,
    inputs: HashMap<String, Input>,
}

impl Tracker {
    fn start(&mut self, tool: &str, out: &mut Vec<Change>) {
        if let Some(input) = self.inputs.get_mut(tool)
            && input.background.is_none()
            && let Some(bash) = parse_bash_start(&input.json)
        {
            input.background = Some(bash.run_in_background);
            input.json.clear();
            out.push(Change::Start {
                tool: tool.to_owned(),
                bash,
            });
        }
    }

    fn notify(text: &str, out: &mut Vec<Change>) {
        if text.trim_start().starts_with("<task-notification>")
            && let Some(n) = parse_task_notification(text)
            && let Some(status) = n.status.filter(|s| is_terminal_task_status(s))
        {
            out.push(Change::Done {
                task: n.task_id,
                tool: n.tool_use_id,
                status,
                summary: n.summary,
            });
        }
    }

    pub(super) fn observe(&mut self, event: AgentEvent) -> Vec<Change> {
        let mut out = Vec::new();
        let AgentEvent::Stream(event) = event else {
            return out;
        };
        match event {
            StreamEvent::Stream { event } => match event {
                InnerStreamEvent::MessageStart {} => self.indices.clear(),
                InnerStreamEvent::ContentBlockStart {
                    index,
                    content_block,
                } => {
                    self.indices.remove(&index);
                    if let Some(StartContentBlock::ToolUse { id, name, .. }) = content_block
                        && name == "Bash"
                    {
                        self.indices.insert(index, id.clone());
                        self.inputs.entry(id).or_default();
                    }
                }
                InnerStreamEvent::ContentBlockDelta {
                    index,
                    delta:
                        Delta::InputJson {
                            partial_json: Some(part),
                        }
                        | Delta::ToolUse {
                            partial_json: Some(part),
                        },
                } => {
                    if let Some(input) = self
                        .indices
                        .get(&index)
                        .and_then(|id| self.inputs.get_mut(id))
                    {
                        input.json.push_str(&part);
                    }
                }
                InnerStreamEvent::ContentBlockStop { index } => {
                    if let Some(id) = self.indices.remove(&index) {
                        self.start(&id, &mut out);
                    }
                }
                _ => {}
            },
            StreamEvent::User {
                message,
                is_replay: false,
                parent_tool_use_id: None,
                is_synthetic,
                ..
            } => match message.content {
                UserMessageContent::Blocks(blocks) => {
                    for block in blocks {
                        match block {
                            UserContentBlock::ToolResult {
                                tool_use_id: tool,
                                content,
                                is_error,
                            } => {
                                self.start(&tool, &mut out);
                                let Some(background) =
                                    self.inputs.remove(&tool).and_then(|i| i.background)
                                else {
                                    continue;
                                };
                                let text = crate::backend::turn::tool_result_text(&content);
                                let error = is_error.unwrap_or(false);
                                if background
                                    && !error
                                    && let Some(binding) = parse_background_task_binding(&text)
                                {
                                    out.push(Change::Bound { tool, binding });
                                } else {
                                    out.push(Change::Result { tool, text, error });
                                }
                            }
                            UserContentBlock::Text { text } if is_synthetic => {
                                Self::notify(&text, &mut out)
                            }
                            _ => {}
                        }
                    }
                }
                UserMessageContent::Text(text) if is_synthetic => Self::notify(&text, &mut out),
                _ => {}
            },
            StreamEvent::System {
                subtype,
                task_id: Some(task),
                tool_use_id: tool,
                status: Some(status),
                summary,
                ..
            } if subtype == "task_notification" && is_terminal_task_status(&status) => {
                out.push(Change::Done {
                    task,
                    tool,
                    status,
                    summary,
                });
            }
            StreamEvent::Result { .. } => {
                self.indices.clear();
                for (tool, input) in self.inputs.drain() {
                    if input.background.is_some() {
                        out.push(Change::Result {
                            tool,
                            text: String::new(),
                            error: true,
                        });
                    }
                }
            }
            _ => {}
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn event(v: Value) -> AgentEvent {
        AgentEvent::Stream(serde_json::from_value(v).unwrap())
    }

    fn block(t: &mut Tracker, e: Value) -> Vec<Change> {
        t.observe(event(json!({"type":"stream_event","event":e})))
    }

    fn begin(t: &mut Tracker, background: bool) {
        block(
            t,
            json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"tool","name":"Bash"}}),
        );
        let input = json!({"run_in_background":background, "command":"build"}).to_string();
        for part in [&input[..5], &input[5..]] {
            block(
                t,
                json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":part}}),
            );
        }
        let changes = block(t, json!({"type":"content_block_stop","index":2}));
        assert_eq!(
            changes,
            [Change::Start {
                tool: "tool".into(),
                bash: BashStart {
                    command: Some("build".into()),
                    run_in_background: background
                }
            }]
        );
    }

    #[test]
    fn only_live_matching_background_results_may_bind_once() {
        let mut t = Tracker::default();
        let result = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool",
            "content":"Command running in background with ID: job1. Output is being written to: /tmp/tasks/job1.output"}]}});
        assert!(t.observe(event(result.clone())).is_empty());
        begin(&mut t, false);
        assert!(matches!(
            &t.observe(event(result.clone()))[..],
            [Change::Result { .. }]
        ));
        begin(&mut t, true);
        for key in ["isReplay", "parent_tool_use_id"] {
            let mut untrusted = result.clone();
            untrusted[key] = if key == "isReplay" {
                json!(true)
            } else {
                json!("other")
            };
            assert!(t.observe(event(untrusted)).is_empty());
        }
        assert!(
            matches!(&t.observe(event(result.clone()))[..],[Change::Bound {binding,..}] if binding.task_id=="job1")
        );
        assert!(t.observe(event(result)).is_empty());
        assert!(
            t.observe(event(json!({"type":"result","subtype":"success"})))
                .is_empty()
        );
        let done = json!({"type":"system","subtype":"task_notification","task_id":"job1","status":"completed","summary":"ok"});
        assert!(
            matches!(&t.observe(event(done))[..],[Change::Done {task,status,..}] if task=="job1" && status=="completed")
        );
    }

    #[test]
    fn a_prompt_cannot_become_a_task_notification() {
        let mut t = Tracker::default();
        let mut v = json!({"type":"user","message":{"content":"<task-notification><task-id>t</task-id><status>failed</status></task-notification>"}});
        assert!(t.observe(event(v.clone())).is_empty());
        v["isSynthetic"] = json!(true);
        assert!(
            matches!(&t.observe(event(v))[..],[Change::Done {task,status,..}] if task=="t" && status=="failed")
        );
    }
}
