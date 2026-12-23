//! Tell the agent that a background task finished. Claude Code normally
//! starts a turn about it by itself, which `follow_up` records. Versions that
//! do not would leave the owner waiting, so an idle chat gets a prompt with
//! the task's result.

use std::sync::Arc;
use std::time::Duration;

use claudette::agent::background::{TaskNotification, parse_task_notification};
use claudette::agent::workflow_progress::is_terminal_task_status;
use claudette::agent::{
    AgentEvent, AgentSession, StreamEvent, UserContentBlock, UserMessageContent,
};
use tokio::sync::broadcast::error::RecvError;

use super::Worker;
use super::follow_up::Process;
use crate::backend::background_tasks::read_tail;

/// How long Claude Code gets to start its own turn.
const GRACE: Duration = Duration::from_millis(1500);
const MAX_OUTPUT: u64 = 24_000;

pub(super) fn watch(w: &Worker, process: &Arc<Process>, session: &Arc<AgentSession>) {
    if !matches!(**session, AgentSession::ClaudeCode(_)) {
        return;
    }
    let (w, process) = (w.clone(), process.clone());
    let mut events = session.subscribe();
    // The process must be able to go away while this waits for events.
    let session = Arc::downgrade(session);
    crate::backend::spawn_detached(async move {
        let mut own_turns = 0;
        loop {
            let event = match events.recv().await {
                Ok(AgentEvent::ProcessExited(_)) | Err(RecvError::Closed) => break,
                Err(RecvError::Lagged(_)) => continue,
                Ok(event) => event,
            };
            let Some(count) = session.upgrade().map(|s| s.detached_turns_started()) else {
                break;
            };
            // The count before this event: Claude Code may already have
            // answered by the time the notification is read here.
            let before = std::mem::replace(&mut own_turns, count);
            let Some(done) = finished_task(&event) else {
                continue;
            };
            // A notification inside a turn reaches the agent in that turn.
            if busy(&w, &process) {
                continue;
            }
            tokio::time::sleep(GRACE).await;
            let answered = session
                .upgrade()
                .is_none_or(|s| s.detached_turns_started() > before);
            if answered || busy(&w, &process) || !process.is_current(&w).await {
                continue;
            }
            let output = match &done.output_file {
                Some(path) => read_tail(path.clone(), done.task_id.clone(), MAX_OUTPUT).await,
                None => None,
            };
            process
                .prompt(&w, prompt(&done, output.as_deref()), false)
                .await;
        }
    });
}

fn busy(w: &Worker, process: &Process) -> bool {
    w.running
        .lock()
        .map_or(true, |live| live.contains_key(process.chat()))
}

fn finished_task(event: &AgentEvent) -> Option<TaskNotification> {
    let AgentEvent::Stream(event) = event else {
        return None;
    };
    let found = match event {
        StreamEvent::System {
            subtype,
            task_id: Some(task_id),
            tool_use_id,
            output_file,
            status,
            summary,
            ..
        } if subtype == "task_notification" => Some(TaskNotification {
            task_id: task_id.clone(),
            tool_use_id: tool_use_id.clone(),
            output_file: output_file.clone(),
            status: status.clone(),
            summary: summary.clone(),
        }),
        StreamEvent::User {
            message,
            is_synthetic: true,
            is_replay: false,
            ..
        } => match &message.content {
            UserMessageContent::Text(text) => parse_task_notification(text),
            UserMessageContent::Blocks(blocks) => blocks.iter().find_map(|b| match b {
                UserContentBlock::Text { text } => parse_task_notification(text),
                _ => None,
            }),
        },
        _ => None,
    }?;
    found
        .status
        .as_deref()
        .is_some_and(is_terminal_task_status)
        .then_some(found)
}

pub(in crate::backend) fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A fence longer than any run of backticks in `text`.
fn fence(text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    "`".repeat(3.max(longest + 1))
}

fn prompt(done: &TaskNotification, output: Option<&str>) -> String {
    let mut text = format!(
        "A background task completed. Respond to the user now with the result.\n\n<task-notification>\n<task-id>{}</task-id>\n<status>{}</status>",
        escape(&done.task_id),
        escape(done.status.as_deref().unwrap_or("completed")),
    );
    for (tag, value) in [
        ("tool-use-id", &done.tool_use_id),
        ("output-file", &done.output_file),
        ("summary", &done.summary),
    ] {
        if let Some(value) = value {
            text.push_str(&format!("\n<{tag}>{}</{tag}>", escape(value)));
        }
    }
    text.push_str("\n</task-notification>");
    if let Some(output) = output {
        let fence = fence(output);
        let end = if output.ends_with('\n') { "" } else { "\n" };
        text.push_str(&format!("\n\nOutput:\n{fence}text\n{output}{end}{fence}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(line: &str) -> AgentEvent {
        AgentEvent::Stream(claudette::agent::parse_stream_line(line).unwrap())
    }

    #[test]
    fn only_a_finished_task_wakes_the_agent() {
        let system = |status: &str| {
            event(&format!(
                r#"{{"type":"system","subtype":"task_notification","task_id":"b1","status":"{status}","summary":"done"}}"#
            ))
        };
        assert_eq!(finished_task(&system("completed")).unwrap().task_id, "b1");
        assert!(finished_task(&system("running")).is_none());
        let typed = r#"{"type":"user","message":{"role":"user","content":"<task-notification><task-id>x</task-id><status>completed</status></task-notification>"}}"#;
        assert!(
            finished_task(&event(typed)).is_none(),
            "the owner's own text"
        );
    }

    #[test]
    fn the_prompt_escapes_fields_and_fences_output() {
        let done = TaskNotification {
            task_id: "a<b".into(),
            tool_use_id: None,
            output_file: None,
            status: Some("completed".into()),
            summary: Some("x & y".into()),
        };
        let text = prompt(&done, Some("```\ncode\n```"));
        assert!(text.contains("<task-id>a&lt;b</task-id>"));
        assert!(text.contains("<summary>x &amp; y</summary>"));
        assert!(text.contains("\n````text\n"));
        assert!(text.ends_with("\n````"));
    }
}
