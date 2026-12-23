//! Which child tasks (background `Agent` calls and the like) a process has
//! running, read from its event stream.
//!
//! A child can outlive the turn that started it: the turn's `Result` arrives
//! while the child works on, and the CLI starts another turn by itself once
//! the child reports. Checked against Claude Code 2.1.355: a child opens with
//! `task_started` and ends with a `task_notification` that has a terminal
//! status. For a foreground child that end comes before the tool result, so
//! before the turn's `Result`.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::workflow_progress::is_terminal_task_status;
use super::{AgentEvent, ControlRequestInner, StreamEvent};

/// How long a child may go without a sign of life before it is given up on. A
/// working child reports progress with every tool call; this only has to end
/// the wait for one whose end is never reported.
pub const TASK_SILENCE_LIMIT: Duration = Duration::from_secs(30 * 60);

/// What an event says about a child task: its id and whether it still runs.
pub fn task_change(event: &AgentEvent) -> Option<(&str, bool)> {
    match event {
        AgentEvent::Stream(StreamEvent::System {
            subtype,
            task_id: Some(id),
            status,
            ..
        }) if matches!(
            subtype.as_str(),
            "task_started" | "task_progress" | "task_notification"
        ) =>
        {
            let ended = status.as_deref().is_some_and(is_terminal_task_status);
            Some((id, !ended))
        }
        // Codex names its children only this way. Claude's come from hooks,
        // whose events can lag behind the stream; the events above cover them.
        AgentEvent::SubagentRun(run) if run.harness != "claude" => {
            let status = run.status.as_deref()?;
            Some((&run.run_id, !is_terminal_task_status(status)))
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Live,
    Ended,
    /// Silent for [`TASK_SILENCE_LIMIT`]: it will not report any more.
    Lost,
    /// Never seen here.
    Unknown,
}

/// The child tasks of one process.
#[derive(Debug, Default)]
pub struct LiveTasks {
    /// Running tasks, with the last sign of life.
    live: HashMap<String, Instant>,
    /// Tasks that reported their end, with when.
    ended: HashMap<String, Instant>,
    /// Tasks whose report the CLI answers with a turn of its own. Codex starts
    /// none.
    wakes_parent: HashSet<String>,
    /// Requests of child tasks that wait for the user, by id.
    controls: HashSet<String>,
}

impl LiveTasks {
    pub fn observe(&mut self, event: &AgentEvent, now: Instant) {
        match event {
            AgentEvent::SubagentControl(StreamEvent::ControlRequest {
                request: ControlRequestInner::CanUseTool { tool_use_id, .. },
                ..
            }) => {
                self.controls.insert(tool_use_id.clone());
            }
            AgentEvent::SubagentControlResolved { tool_use_id }
                if self.controls.remove(tool_use_id) =>
            {
                // The waiting child was silent through no fault of its own.
                // The request doesn't always say which child it is.
                self.live.values_mut().for_each(|seen| *seen = now);
            }
            AgentEvent::Stream(_) => {
                if let Some((id, true)) = task_change(event) {
                    self.wakes_parent.insert(id.to_string());
                }
            }
            _ => {}
        }
        match task_change(event) {
            Some((id, true)) => {
                self.ended.remove(id);
                self.live.insert(id.to_string(), now);
            }
            Some((id, false)) => {
                self.live.remove(id);
                self.ended.insert(id.to_string(), now);
            }
            None => {}
        }
    }

    pub fn state(&self, id: &str, now: Instant) -> TaskState {
        match self.live.get(id) {
            Some(seen)
                if self.waits_for_user() || now.duration_since(*seen) < TASK_SILENCE_LIMIT =>
            {
                TaskState::Live
            }
            Some(_) => TaskState::Lost,
            None if self.ended.contains_key(id) => TaskState::Ended,
            None => TaskState::Unknown,
        }
    }

    /// Whether a child task has a request open that only the user can answer.
    /// It reports nothing meanwhile.
    pub fn waits_for_user(&self) -> bool {
        !self.controls.is_empty()
    }

    pub fn wakes_parent(&self, id: &str) -> bool {
        self.wakes_parent.contains(id)
    }

    pub fn ended_at(&self, id: &str) -> Option<Instant> {
        self.ended.get(id).copied()
    }

    /// Whether a task ended less than `within` ago.
    pub fn ended_within(&self, within: Duration, now: Instant) -> bool {
        self.ended
            .values()
            .any(|at| now.duration_since(*at) < within)
    }

    pub fn live(&self, now: Instant) -> impl Iterator<Item = &str> {
        self.live
            .keys()
            .map(String::as_str)
            .filter(move |id| self.state(id, now) == TaskState::Live)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{SubagentRunUpdate, parse_stream_line};

    fn ev(line: &str) -> AgentEvent {
        AgentEvent::Stream(parse_stream_line(line).unwrap())
    }

    /// The lines Claude Code 2.1.355 sent for one background `Agent` call.
    #[test]
    fn a_child_lives_from_its_start_to_its_terminal_notification() {
        let now = Instant::now();
        let mut tasks = LiveTasks::default();
        assert_eq!(tasks.state("a5", now), TaskState::Unknown);
        for line in [
            r#"{"type":"system","subtype":"task_started","task_id":"a5","tool_use_id":"toolu_1","task_type":"local_agent"}"#,
            r#"{"type":"system","subtype":"task_progress","task_id":"a5","tool_use_id":"toolu_1"}"#,
            r#"{"type":"result","subtype":"success"}"#,
        ] {
            tasks.observe(&ev(line), now);
        }
        assert_eq!(tasks.live(now).collect::<Vec<_>>(), ["a5"]);
        tasks.observe(
            &ev(
                r#"{"type":"system","subtype":"task_notification","task_id":"a5","tool_use_id":"toolu_1","status":"completed"}"#,
            ),
            now,
        );
        assert_eq!(tasks.live(now).count(), 0);
        assert_eq!(tasks.state("a5", now), TaskState::Ended);
    }

    #[test]
    fn a_silent_child_is_given_up_on() {
        let start = Instant::now();
        let mut tasks = LiveTasks::default();
        let progress = ev(r#"{"type":"system","subtype":"task_progress","task_id":"a"}"#);
        tasks.observe(&progress, start);
        let later = start + TASK_SILENCE_LIMIT - Duration::from_secs(1);
        assert_eq!(tasks.state("a", later), TaskState::Live);
        // A sign of life starts the wait over.
        tasks.observe(&progress, later);
        assert_eq!(
            tasks.state("a", start + TASK_SILENCE_LIMIT),
            TaskState::Live
        );
        let silent = later + TASK_SILENCE_LIMIT;
        assert_eq!(tasks.state("a", silent), TaskState::Lost);
        assert_eq!(tasks.live(silent).count(), 0);
    }

    #[test]
    fn codex_children_are_read_from_their_run_updates() {
        let run = |harness: &str, status: &str| {
            AgentEvent::SubagentRun(SubagentRunUpdate {
                harness: harness.into(),
                run_id: "c".into(),
                status: Some(status.into()),
                ..Default::default()
            })
        };
        assert_eq!(task_change(&run("codex", "running")), Some(("c", true)));
        assert_eq!(task_change(&run("codex", "completed")), Some(("c", false)));
        assert_eq!(task_change(&run("claude", "running")), None);
    }
}
