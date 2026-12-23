//! Turn ownership for a persistent Claude CLI, including turns it starts on
//! its own.
//!
//! A persistent Claude CLI queues `<task-notification>`s from finished
//! background tasks (backgrounded `Agent` subagents, background Bash,
//! Workflows). When it goes idle it takes one off that queue and runs a new
//! turn without any stdin message from Claudette. Before this module, every
//! turn receiver stopped at the previous turn's `result`, so nothing
//! persisted or emitted that turn: the user never saw what the agent said.
//!
//! [`TurnOwnership`] watches the ordered event stream of one persistent
//! process and decides who owns each turn:
//!
//! - **Hosted:** Claudette sent the prompt. The sender registered the prompt's
//!   UUID and a sink with [`TurnOwnership::reserve`] before writing it, and
//!   the CLI echoes that UUID (`--replay-user-messages`). The sink gets the
//!   turn's events through its `result`.
//! - **External:** the turn opened with an echoed, non-synthetic prompt whose
//!   UUID nobody registered (Claude Remote Control). The Remote Control
//!   monitor owns it unless the shell opts into routing these turns to
//!   the detached receiver.
//! - **Detached:** a turn with no echoed prompt and no registered sender
//!   waiting, in practice a task-notification continuation. Its events go to
//!   the detached-turn consumer as [`DetachedTurnSignal`]s.
//!
//! The CLI does not always run a prompt as its own turn. Written while a turn
//! is running, the prompt either starts a new turn after this one (observed
//! for a text-only turn) or is folded into the running turn at a tool
//! boundary. Keying on the echoed UUID handles both: a registered sender keeps
//! waiting through other turns, and a mid-turn echo of its UUID takes the rest
//! of the turn over.
//!
//! Every decision runs in the stdout reader, under the lock a sender takes to
//! register, so no two consumers ever get the same turn.

use std::collections::VecDeque;

use tokio::sync::mpsc::UnboundedSender;

use super::process::AgentEvent;
use super::types::{StreamEvent, UserContentBlock, UserMessageContent};

/// Events held while deciding who owns a turn. The decision lands on the
/// first main-session message, a handful of events in.
const MAX_PENDING_EVENTS: usize = 64;

/// What the detached-turn consumer receives, in stream order.
#[derive(Debug, Clone)]
// Same trade-off as `StreamEvent`: signals move through the channel one at a
// time, so the size gap costs nothing and boxing would add a deref per event.
#[allow(clippy::large_enum_variant)]
pub enum DetachedTurnSignal {
    /// A self-started turn began. Every following `Event` belongs to it until
    /// `End`.
    Start,
    Event(AgentEvent),
    End(DetachedTurnEnd),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetachedTurnEnd {
    /// The turn's `result` arrived. It was the turn's last `Event`.
    Completed,
    /// The process exited mid-turn. `ProcessExited` was the last `Event`.
    ProcessExited,
    /// A Claudette prompt was folded into the running turn (its echo arrived
    /// mid-turn). That prompt's sender owns every event from here on.
    HandedOff,
}

/// Where a `ControlRequest` event was routed by [`TurnOwnership::observe_event`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlRequestDelivery {
    /// The event was not a `ControlRequest`.
    NotApplicable,
    /// Delivered to the active `Phase::Hosted` sink.
    Hosted,
    /// Returned in `signals` for the active `Phase::Detached` consumer.
    Detached,
    /// Observed during `Phase::External` (owned by Remote Control if its
    /// monitor is active).
    External,
    /// No active turn claimed this `ControlRequest` (`Phase::Idle`,
    /// `Phase::Pending`, or a `Phase::Hosted` whose receiver already closed).
    Unclaimed,
}

/// Where a hosted turn's events go: the sender's per-turn channel.
pub type HostedSink = UnboundedSender<AgentEvent>;

#[derive(Debug, Default)]
enum Phase {
    #[default]
    Idle,
    /// A turn started (e.g. `system init`) but no main-session message has
    /// said whose it is yet.
    Pending(Vec<AgentEvent>),
    Hosted(HostedSink),
    External,
    Detached,
}

/// A sender waiting for its prompt's turn.
#[derive(Debug)]
struct Reservation {
    uuid: String,
    sink: HostedSink,
}

/// Per-process turn ownership state machine. See the module docs.
#[derive(Debug, Default)]
pub struct TurnOwnership {
    phase: Phase,
    waiting: VecDeque<Reservation>,
    detached_turns_started: u64,
    /// Opt-in for consumers recording Remote Control through this router.
    /// The default keeps the app's independent monitor as the sole owner.
    pub(super) forward_external_turns: bool,
}

impl TurnOwnership {
    /// Register a Claudette-sent prompt. Call this under the same lock as
    /// [`Self::observe`] and before writing the prompt to stdin. `sink` gets
    /// the prompt's turn, `result` included; it is dropped after the
    /// `result`, or after `ProcessExited`.
    pub fn reserve(&mut self, uuid: &str, sink: HostedSink) {
        self.waiting.push_back(Reservation {
            uuid: uuid.to_string(),
            sink,
        });
    }

    /// Drop a registration whose prompt never reached the CLI.
    pub fn cancel(&mut self, uuid: &str) {
        self.take_reservation(uuid);
    }

    /// Deliver an event that happens outside any turn to the oldest waiting
    /// sender, as the per-turn receiver always saw those events (e.g. the
    /// redacted `command_line` banner, idle task notifications).
    fn deliver_idle(&self, event: &AgentEvent) {
        if let Some(front) = self.waiting.front() {
            let _ = front.sink.send(event.clone());
        }
    }

    /// How many detached turns this process has started. Lets the background
    /// task wake tell whether the CLI already answered a notification itself.
    pub fn detached_turns_started(&self) -> u64 {
        self.detached_turns_started
    }

    fn take_reservation(&mut self, uuid: &str) -> Option<HostedSink> {
        let index = self.waiting.iter().position(|r| r.uuid == uuid)?;
        self.waiting.remove(index).map(|r| r.sink)
    }

    /// Route one event, in stdout order. Hosted events go straight to their
    /// sink; the returned signals are for the detached-turn consumer.
    pub fn observe(&mut self, event: &AgentEvent) -> Vec<DetachedTurnSignal> {
        self.observe_event(event).0
    }

    /// Route one event, in stdout order, also reporting whether a
    /// `ControlRequest` was claimed by an active turn consumer.
    pub fn observe_event(
        &mut self,
        event: &AgentEvent,
    ) -> (Vec<DetachedTurnSignal>, ControlRequestDelivery) {
        if matches!(event, AgentEvent::ProcessExited(_)) {
            return (
                self.process_exited(event),
                ControlRequestDelivery::NotApplicable,
            );
        }
        let is_result = matches!(event, AgentEvent::Stream(StreamEvent::Result { .. }));
        let is_control_request = matches!(
            event,
            AgentEvent::Stream(StreamEvent::ControlRequest { .. })
        );
        let echoed = echoed_prompt_uuid(event);

        match std::mem::take(&mut self.phase) {
            Phase::Hosted(sink) => {
                // A second registered prompt folded into this turn takes the
                // rest of it; the first sender's receiver closes.
                let sink = echoed
                    .and_then(|uuid| self.take_reservation(uuid))
                    .unwrap_or(sink);
                let sent = sink.send(event.clone()).is_ok();
                if !is_result {
                    self.phase = Phase::Hosted(sink);
                }
                let delivery = if !is_control_request {
                    ControlRequestDelivery::NotApplicable
                } else if sent {
                    ControlRequestDelivery::Hosted
                } else {
                    ControlRequestDelivery::Unclaimed
                };
                (Vec::new(), delivery)
            }
            Phase::External => {
                let mut delivery = if is_control_request {
                    ControlRequestDelivery::External
                } else {
                    ControlRequestDelivery::NotApplicable
                };
                if let Some(sink) = echoed.and_then(|uuid| self.take_reservation(uuid)) {
                    let sent = sink.send(event.clone()).is_ok();
                    if is_control_request {
                        delivery = if sent {
                            ControlRequestDelivery::Hosted
                        } else {
                            ControlRequestDelivery::Unclaimed
                        };
                    }
                    if !is_result {
                        self.phase = Phase::Hosted(sink);
                    }
                } else if !is_result {
                    self.phase = Phase::External;
                }
                (Vec::new(), delivery)
            }
            Phase::Detached => {
                if let Some(sink) = echoed.and_then(|uuid| self.take_reservation(uuid)) {
                    let _ = sink.send(event.clone());
                    if !is_result {
                        self.phase = Phase::Hosted(sink);
                    }
                    return (
                        vec![DetachedTurnSignal::End(DetachedTurnEnd::HandedOff)],
                        ControlRequestDelivery::NotApplicable,
                    );
                }
                let mut out = vec![DetachedTurnSignal::Event(event.clone())];
                if is_result {
                    out.push(DetachedTurnSignal::End(DetachedTurnEnd::Completed));
                } else {
                    self.phase = Phase::Detached;
                }
                let delivery = if is_control_request {
                    ControlRequestDelivery::Detached
                } else {
                    ControlRequestDelivery::NotApplicable
                };
                (out, delivery)
            }
            phase @ (Phase::Idle | Phase::Pending(_)) => {
                let mut buffered = match phase {
                    Phase::Pending(buffered) => Some(buffered),
                    _ => None,
                };
                if is_control_request {
                    // Outside a decided turn (`Idle` or `Pending` before the
                    // first prompt echo / assistant message), a control request
                    // cannot belong to a not-yet-started turn. Leave `buffered`
                    // and `waiting` untouched and report it unclaimed so the
                    // process-lifetime observer answers it exactly once.
                    self.phase = buffered.map_or(Phase::Idle, Phase::Pending);
                    return (Vec::new(), ControlRequestDelivery::Unclaimed);
                }
                if is_result {
                    // A result with no attributable turn. Old behaviour was
                    // "first result after subscribing ends the turn", so the
                    // oldest waiting sender still gets it rather than hanging.
                    if let Some(front) = self.waiting.pop_front() {
                        for event in buffered.into_iter().flatten() {
                            let _ = front.sink.send(event);
                        }
                        let _ = front.sink.send(event.clone());
                    }
                    return (Vec::new(), ControlRequestDelivery::NotApplicable);
                }
                match classify_turn_event(event) {
                    TurnEventKind::NotATurnEvent => {
                        match buffered.as_mut() {
                            Some(buffered) if buffered.len() < MAX_PENDING_EVENTS => {
                                buffered.push(event.clone());
                            }
                            Some(_) => {}
                            None => self.deliver_idle(event),
                        }
                        self.phase = buffered.map_or(Phase::Idle, Phase::Pending);
                        (Vec::new(), ControlRequestDelivery::NotApplicable)
                    }
                    TurnEventKind::TurnPreamble => {
                        let mut buffered = buffered.unwrap_or_default();
                        if buffered.len() < MAX_PENDING_EVENTS {
                            buffered.push(event.clone());
                        }
                        self.phase = Phase::Pending(buffered);
                        (Vec::new(), ControlRequestDelivery::NotApplicable)
                    }
                    TurnEventKind::Prompt => {
                        let owner = echoed.and_then(|uuid| self.take_reservation(uuid));
                        match owner {
                            Some(sink) => {
                                self.start_hosted(sink, buffered, event);
                            }
                            None if self.forward_external_turns => {
                                return (
                                    self.start_detached(buffered, event),
                                    ControlRequestDelivery::NotApplicable,
                                );
                            }
                            None => self.phase = Phase::External,
                        }
                        (Vec::new(), ControlRequestDelivery::NotApplicable)
                    }
                    TurnEventKind::MainMessage => {
                        // No prompt echo. A waiting sender whose prompt the
                        // CLI runs without echoing (e.g. a slash command)
                        // still gets the turn, as before; otherwise the CLI
                        // started it by itself.
                        if let Some(front) = self.waiting.pop_front() {
                            self.start_hosted(front.sink, buffered, event);
                            return (Vec::new(), ControlRequestDelivery::NotApplicable);
                        }
                        self.detached_turns_started += 1;
                        (
                            self.start_detached(buffered, event),
                            ControlRequestDelivery::NotApplicable,
                        )
                    }
                }
            }
        }
    }

    /// The native shell records externally typed prompts through the same
    /// ordered consumer as task notifications. Only task continuations
    /// count toward the background wake counter.
    fn start_detached(
        &mut self,
        buffered: Option<Vec<AgentEvent>>,
        event: &AgentEvent,
    ) -> Vec<DetachedTurnSignal> {
        self.phase = Phase::Detached;
        let buffered = buffered.unwrap_or_default();
        let mut out = Vec::with_capacity(buffered.len() + 2);
        out.push(DetachedTurnSignal::Start);
        out.extend(buffered.into_iter().map(DetachedTurnSignal::Event));
        out.push(DetachedTurnSignal::Event(event.clone()));
        out
    }

    fn start_hosted(
        &mut self,
        sink: HostedSink,
        buffered: Option<Vec<AgentEvent>>,
        event: &AgentEvent,
    ) {
        for buffered in buffered.into_iter().flatten() {
            let _ = sink.send(buffered);
        }
        let _ = sink.send(event.clone());
        self.phase = Phase::Hosted(sink);
    }

    /// Every receiver ends on `ProcessExited`: the running turn's owner and
    /// every sender still waiting for a turn that will never come.
    fn process_exited(&mut self, event: &AgentEvent) -> Vec<DetachedTurnSignal> {
        let phase = std::mem::take(&mut self.phase);
        if let Phase::Hosted(sink) = &phase {
            let _ = sink.send(event.clone());
        }
        for waiting in self.waiting.drain(..) {
            let _ = waiting.sink.send(event.clone());
        }
        match phase {
            Phase::Detached => vec![
                DetachedTurnSignal::Event(event.clone()),
                DetachedTurnSignal::End(DetachedTurnEnd::ProcessExited),
            ],
            _ => Vec::new(),
        }
    }
}

enum TurnEventKind {
    /// Idle-time traffic: task lifecycle, hooks, stderr, sub-agent messages.
    NotATurnEvent,
    /// `system init`: a turn is starting, owner unknown.
    TurnPreamble,
    /// An echoed, typed prompt: Claudette's own (registered UUID) or Remote
    /// Control's.
    Prompt,
    /// Main-session model output, or a synthetic / task-notification user
    /// message.
    MainMessage,
}

fn classify_turn_event(event: &AgentEvent) -> TurnEventKind {
    let AgentEvent::Stream(stream) = event else {
        return TurnEventKind::NotATurnEvent;
    };
    if stream.is_subagent_message() {
        return TurnEventKind::NotATurnEvent;
    }
    match stream {
        StreamEvent::System { subtype, .. } if subtype == "init" => TurnEventKind::TurnPreamble,
        StreamEvent::Assistant { .. } | StreamEvent::Stream { .. } => TurnEventKind::MainMessage,
        StreamEvent::User {
            message,
            is_synthetic,
            ..
        } => {
            if *is_synthetic || is_task_notification(&message.content) {
                TurnEventKind::MainMessage
            } else {
                TurnEventKind::Prompt
            }
        }
        _ => TurnEventKind::NotATurnEvent,
    }
}

/// The UUID of an echoed main-session user message, if this is one.
fn echoed_prompt_uuid(event: &AgentEvent) -> Option<&str> {
    match event {
        AgentEvent::Stream(
            user @ StreamEvent::User {
                uuid: Some(uuid), ..
            },
        ) if !user.is_subagent_message() => Some(uuid.as_str()),
        _ => None,
    }
}

/// True when a user message is a `<task-notification>` the CLI fed back to
/// the model, not a prompt someone typed.
pub fn is_task_notification(content: &UserMessageContent) -> bool {
    let starts = |text: &str| text.trim_start().starts_with("<task-notification>");
    match content {
        UserMessageContent::Text(text) => starts(text),
        UserMessageContent::Blocks(blocks) => blocks.iter().any(|block| match block {
            UserContentBlock::Text { text } => starts(text),
            _ => false,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::parse_stream_line;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    fn ev(line: &str) -> AgentEvent {
        AgentEvent::Stream(parse_stream_line(line).expect("valid stream line"))
    }
    fn result() -> AgentEvent {
        ev(r#"{"type":"result","subtype":"success"}"#)
    }
    fn init() -> AgentEvent {
        ev(r#"{"type":"system","subtype":"init","session_id":"s"}"#)
    }
    fn task_notification() -> AgentEvent {
        ev(r#"{"type":"system","subtype":"task_notification","task_id":"t1","status":"completed"}"#)
    }
    fn assistant(text: &str) -> AgentEvent {
        ev(&format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{text}"}}]}},"parent_tool_use_id":null}}"#
        ))
    }
    fn subagent_assistant() -> AgentEvent {
        ev(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"sub"}]},"parent_tool_use_id":"toolu_1"}"#,
        )
    }
    fn echo(uuid: &str, text: &str) -> AgentEvent {
        ev(&format!(
            r#"{{"type":"user","message":{{"role":"user","content":"{text}"}},"uuid":"{uuid}"}}"#
        ))
    }

    fn label(event: &AgentEvent) -> String {
        match event {
            AgentEvent::Stream(StreamEvent::System { subtype, .. }) => format!("system:{subtype}"),
            AgentEvent::Stream(StreamEvent::Assistant { message, .. }) => {
                let text = message
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        crate::agent::ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<String>();
                format!("assistant:{text}")
            }
            AgentEvent::Stream(StreamEvent::User { uuid, .. }) => {
                format!("user:{}", uuid.as_deref().unwrap_or(""))
            }
            AgentEvent::Stream(StreamEvent::Result { .. }) => "result".to_string(),
            AgentEvent::ProcessExited(_) => "exited".to_string(),
            other => format!("{other:?}"),
        }
    }

    /// Feeds events and returns what the detached consumer got.
    fn run(own: &mut TurnOwnership, events: &[AgentEvent]) -> Vec<String> {
        events
            .iter()
            .flat_map(|e| own.observe(e))
            .map(|s| match s {
                DetachedTurnSignal::Start => "start".to_string(),
                DetachedTurnSignal::End(end) => format!("end:{end:?}"),
                DetachedTurnSignal::Event(event) => label(&event),
            })
            .collect()
    }

    fn reserve(own: &mut TurnOwnership, uuid: &str) -> UnboundedReceiver<AgentEvent> {
        let (tx, rx) = unbounded_channel();
        own.reserve(uuid, tx);
        rx
    }

    /// Everything a sink got; `closed` once its sender was dropped.
    fn drain(rx: &mut UnboundedReceiver<AgentEvent>) -> Vec<String> {
        let mut out = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(event) => out.push(label(&event)),
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    out.push("closed".to_string());
                    break;
                }
            }
        }
        out
    }

    /// The sequence Claude CLI 2.1.337 writes to stdout when a background task
    /// finishes while the session is idle (captured from a real process): no
    /// echoed prompt, just `init` then output.
    #[test]
    fn self_started_turn_after_hosted_turn_is_detached() {
        let mut own = TurnOwnership::default();
        let mut hosted = reserve(&mut own, "u1");
        let got = run(
            &mut own,
            &[
                init(),
                echo("u1", "hosted prompt"),
                assistant("STARTED"),
                result(),
                task_notification(),
                init(),
                assistant("The background probe finished"),
                result(),
            ],
        );
        assert_eq!(
            got,
            [
                "start",
                "system:init",
                "assistant:The background probe finished",
                "result",
                "end:Completed"
            ]
        );
        assert_eq!(
            drain(&mut hosted),
            [
                "system:init",
                "user:u1",
                "assistant:STARTED",
                "result",
                "closed"
            ]
        );
        assert_eq!(own.detached_turns_started(), 1);
    }

    #[test]
    fn consecutive_self_started_turns_are_each_detached() {
        let mut own = TurnOwnership::default();
        let turn = [init(), assistant("a"), result()];
        let mut got = run(&mut own, &turn);
        got.extend(run(&mut own, &turn));
        assert_eq!(got.iter().filter(|s| *s == "start").count(), 2);
        assert_eq!(got.iter().filter(|s| *s == "end:Completed").count(), 2);
        assert_eq!(own.detached_turns_started(), 2);
    }

    /// Observed with Claude CLI 2.1.337: a prompt written while a text-only
    /// turn streams is not folded in. The running turn ends, then the prompt
    /// gets a turn of its own. The sender must get that second turn, not the
    /// tail of the first.
    #[test]
    fn prompt_sent_during_a_detached_turn_gets_its_own_later_turn() {
        let mut own = TurnOwnership::default();
        let mut got = run(&mut own, &[init(), assistant("detached 1")]);
        let mut hosted = reserve(&mut own, "u2");
        got.extend(run(
            &mut own,
            &[
                assistant("detached 2"),
                result(),
                init(),
                echo("u2", "SECOND"),
                assistant("hosted"),
                result(),
            ],
        ));
        assert_eq!(
            got,
            [
                "start",
                "system:init",
                "assistant:detached 1",
                "assistant:detached 2",
                "result",
                "end:Completed"
            ]
        );
        assert_eq!(
            drain(&mut hosted),
            [
                "system:init",
                "user:u2",
                "assistant:hosted",
                "result",
                "closed"
            ]
        );
    }

    /// At a tool boundary the CLI folds a queued prompt into the running
    /// turn and echoes it there. The sender takes the rest of that turn.
    #[test]
    fn prompt_folded_into_a_detached_turn_hands_the_rest_off() {
        let mut own = TurnOwnership::default();
        let mut got = run(&mut own, &[init(), assistant("working")]);
        let mut hosted = reserve(&mut own, "u3");
        got.extend(run(
            &mut own,
            &[echo("u3", "steer"), assistant("after fold"), result()],
        ));
        assert_eq!(
            got,
            ["start", "system:init", "assistant:working", "end:HandedOff"]
        );
        assert_eq!(
            drain(&mut hosted),
            ["user:u3", "assistant:after fold", "result", "closed"]
        );
        // The stream is idle again: the next self-started turn is detached.
        let next = run(&mut own, &[init(), assistant("next"), result()]);
        assert_eq!(next.first().map(String::as_str), Some("start"));
    }

    #[test]
    fn native_remote_turns_share_the_stream_without_consuming_local_reservations() {
        let mut own = TurnOwnership {
            forward_external_turns: true,
            ..Default::default()
        };
        let mut hosted = reserve(&mut own, "local");
        let got = run(
            &mut own,
            &[
                init(),
                echo("external", "remote"),
                assistant("answer"),
                result(),
                init(),
                echo("local", "next"),
                assistant("local"),
                result(),
            ],
        );
        assert_eq!(
            got,
            [
                "start",
                "system:init",
                "user:external",
                "assistant:answer",
                "result",
                "end:Completed"
            ]
        );
        assert_eq!(
            drain(&mut hosted),
            [
                "system:init",
                "user:local",
                "assistant:local",
                "result",
                "closed"
            ]
        );
        assert_eq!(own.detached_turns_started(), 0);
        own.forward_external_turns = false;
        assert!(
            run(
                &mut own,
                &[init(), echo("away", "other"), assistant("answer"), result()]
            )
            .is_empty()
        );
    }

    #[test]
    fn switching_off_remote_delivery_finishes_the_accepted_turn() {
        let mut own = TurnOwnership {
            forward_external_turns: true,
            ..Default::default()
        };
        assert_eq!(
            run(&mut own, &[echo("ext", "question")]),
            ["start", "user:ext"]
        );
        own.forward_external_turns = false;
        assert_eq!(
            run(&mut own, &[assistant("final"), result()]),
            ["assistant:final", "result", "end:Completed"]
        );
        assert_eq!(
            run(
                &mut own,
                &[task_notification(), init(), assistant("wake"), result()]
            ),
            [
                "start",
                "system:init",
                "assistant:wake",
                "result",
                "end:Completed"
            ]
        );
        assert_eq!(own.detached_turns_started(), 1);
    }

    #[test]
    fn remote_control_prompt_turn_is_left_to_its_monitor() {
        let mut own = TurnOwnership::default();
        let got = run(
            &mut own,
            &[
                init(),
                echo("remote-uuid", "typed on claude.ai"),
                assistant("reply"),
                result(),
            ],
        );
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(own.detached_turns_started(), 0);
    }

    /// A hosted prompt the CLI runs without echoing (e.g. a slash command)
    /// still reaches its sender instead of being taken as self-started.
    #[test]
    fn unechoed_turn_goes_to_a_waiting_sender() {
        let mut own = TurnOwnership::default();
        let mut hosted = reserve(&mut own, "u4");
        let got = run(&mut own, &[init(), assistant("compacted"), result()]);
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(
            drain(&mut hosted),
            ["system:init", "assistant:compacted", "result", "closed"]
        );
        assert_eq!(own.detached_turns_started(), 0);
    }

    #[test]
    fn echoed_task_notification_user_message_starts_a_detached_turn() {
        let mut own = TurnOwnership::default();
        let got = run(
            &mut own,
            &[
                init(),
                echo("n1", "<task-notification>\\n<task-id>a1</task-id>"),
                assistant("batch in"),
                result(),
            ],
        );
        assert_eq!(got.first().map(String::as_str), Some("start"));
        assert_eq!(got.last().map(String::as_str), Some("end:Completed"));
    }

    /// Observed with a backgrounded `Agent` under production flags: while the
    /// parent is idle, the subagent's output arrives as `assistant` / `user`
    /// events carrying `parent_tool_use_id`, plus task lifecycle events.
    #[test]
    fn idle_traffic_does_not_open_a_turn() {
        let mut own = TurnOwnership::default();
        let got = run(
            &mut own,
            &[
                task_notification(),
                subagent_assistant(),
                AgentEvent::Stderr("warn".into()),
                result(),
            ],
        );
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(own.detached_turns_started(), 0);
    }

    #[test]
    fn idle_events_reach_the_waiting_sender() {
        let mut own = TurnOwnership::default();
        let mut hosted = reserve(&mut own, "u5");
        run(&mut own, &[task_notification()]);
        assert_eq!(drain(&mut hosted), ["system:task_notification"]);
    }

    #[test]
    fn process_exit_ends_every_receiver() {
        let mut own = TurnOwnership::default();
        let mut got = run(&mut own, &[init(), assistant("half")]);
        let mut waiting = reserve(&mut own, "u6");
        got.extend(run(&mut own, &[AgentEvent::ProcessExited(Some(1))]));
        assert_eq!(got.last().map(String::as_str), Some("end:ProcessExited"));
        assert_eq!(drain(&mut waiting), ["exited", "closed"]);
    }

    #[test]
    fn subagent_events_inside_a_detached_turn_are_forwarded() {
        let mut own = TurnOwnership::default();
        let got = run(
            &mut own,
            &[
                init(),
                assistant("spawning"),
                subagent_assistant(),
                result(),
            ],
        );
        assert_eq!(
            got,
            [
                "start",
                "system:init",
                "assistant:spawning",
                "assistant:sub",
                "result",
                "end:Completed"
            ]
        );
    }

    fn control_request(req_id: &str, tool_name: &str) -> AgentEvent {
        ev(&format!(
            r#"{{"type":"control_request","request_id":"{req_id}","request":{{"subtype":"can_use_tool","tool_name":"{tool_name}","tool_use_id":"toolu_{req_id}","input":{{"command":"ls"}}}}}}"#
        ))
    }

    #[test]
    fn control_request_while_idle_or_pending_is_unclaimed_and_never_buffered() {
        let mut own = TurnOwnership::default();
        let req_idle = control_request("r-idle", "Bash");
        let (signals, delivery) = own.observe_event(&req_idle);
        assert!(signals.is_empty());
        assert_eq!(delivery, ControlRequestDelivery::Unclaimed);

        // Even with a waiting sender reserved (turn about to start), an idle
        // control_request must stay unclaimed rather than going to the waiting
        // sender before its turn begins.
        let mut hosted = reserve(&mut own, "u-start");
        let req_before_init = control_request("r-before-init", "Bash");
        let (signals, delivery) = own.observe_event(&req_before_init);
        assert!(signals.is_empty());
        assert_eq!(delivery, ControlRequestDelivery::Unclaimed);
        assert!(drain(&mut hosted).is_empty());

        // Same during `Phase::Pending` (after `init`, before prompt echo):
        // must stay unclaimed and NOT be buffered into the subsequent turn.
        own.observe(&init());
        let req_pending = control_request("r-pending", "Bash");
        let (signals, delivery) = own.observe_event(&req_pending);
        assert!(signals.is_empty());
        assert_eq!(delivery, ControlRequestDelivery::Unclaimed);

        own.observe(&echo("u-start", "hello"));
        let hosted_events = drain(&mut hosted);
        assert_eq!(hosted_events, ["system:init", "user:u-start"]);
    }

    #[test]
    fn control_request_delivery_tracks_hosted_detached_and_external_phases() {
        let mut own = TurnOwnership::default();
        // Hosted turn with live sink -> Hosted.
        let mut hosted = reserve(&mut own, "u-h");
        own.observe(&init());
        own.observe(&echo("u-h", "hi"));
        let (_, delivery) = own.observe_event(&control_request("r-hosted", "Bash"));
        assert_eq!(delivery, ControlRequestDelivery::Hosted);
        assert_eq!(
            drain(&mut hosted)
                .iter()
                .filter(|s| s.contains("ControlRequest"))
                .count(),
            1
        );
        // Once the hosted receiver drops, a control request becomes Unclaimed.
        drop(hosted);
        let (_, delivery) = own.observe_event(&control_request("r-dropped", "Bash"));
        assert_eq!(delivery, ControlRequestDelivery::Unclaimed);
        own.observe(&result());

        // Detached turn -> Detached.
        own.observe(&init());
        own.observe(&assistant("detached"));
        let (signals, delivery) = own.observe_event(&control_request("r-detached", "Bash"));
        assert_eq!(delivery, ControlRequestDelivery::Detached);
        assert_eq!(signals.len(), 1);
        own.observe(&result());

        // External turn -> External.
        own.observe(&init());
        own.observe(&echo("remote-u1", "from phone"));
        let (signals, delivery) = own.observe_event(&control_request("r-ext", "Bash"));
        assert!(signals.is_empty());
        assert_eq!(delivery, ControlRequestDelivery::External);
    }
}
