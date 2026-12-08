//! One step of the Codex stdout reader: where each parsed message goes.
//! Split out of the reader loop so a test can drive it without a process.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use tokio::sync::broadcast;

use super::subagents::ChildThreads;
use super::{
    AgentEvent, CodexPermissionLevel, CodexRateLimitSnapshot, CodexStdin, JsonRpcMessage,
    PendingRequests, TurnOutputBuffer, review_gate, route_app_server_message,
};

pub(super) struct StdoutDispatch {
    pub(super) pid: u32,
    pub(super) level: CodexPermissionLevel,
    pub(super) worktree: PathBuf,
    pub(super) lead_asks: Option<Arc<crate::factory::member_asks::LeadAskCeiling>>,
    pub(super) event_tx: broadcast::Sender<AgentEvent>,
    pub(super) rate_limits_tx: broadcast::Sender<CodexRateLimitSnapshot>,
    pub(super) pending: PendingRequests,
    pub(super) stdin: Option<CodexStdin>,
    pub(super) active_turn_id: Arc<tokio::sync::Mutex<Option<String>>>,
    pub(super) manual_compaction_in_flight: Arc<AtomicBool>,
    pub(super) turn_output: TurnOutputBuffer,
    pub(super) thread_id: Arc<tokio::sync::Mutex<Option<String>>>,
    pub(super) resume_thread: Option<String>,
    pub(super) children: ChildThreads,
}

impl StdoutDispatch {
    /// Route one message: a reviewer's approvals (child threads' too) to the
    /// review gate, never the owner; then child-thread traffic; then the
    /// normal router.
    pub(super) async fn dispatch(&mut self, message: JsonRpcMessage) {
        if review_gate::intercept_codex(
            self.level,
            &self.worktree,
            self.lead_asks.as_deref(),
            &message,
            self.pid,
            self.stdin.as_deref(),
            &self.event_tx,
        )
        .await
        {
            return;
        }
        if let Some(root) = self
            .thread_id
            .lock()
            .await
            .as_deref()
            .or(self.resume_thread.as_deref())
            && self.children.route(root, &message, &self.event_tx)
        {
            return;
        }
        route_app_server_message(
            self.pid,
            &self.event_tx,
            &self.rate_limits_tx,
            &self.pending,
            self.stdin.as_ref(),
            Some(&self.active_turn_id),
            Some(&self.manual_compaction_in_flight),
            Some(&self.turn_output),
            message,
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::super::{CodexTurnOutput, JsonRpcId, JsonRpcRequest};
    use super::*;
    use crate::agent::provider_subagents::ChildApprovals;
    use crate::agent::{ControlRequestInner, StreamEvent};

    fn dispatcher(level: CodexPermissionLevel) -> StdoutDispatch {
        StdoutDispatch {
            pid: 1,
            level,
            worktree: std::env::temp_dir(),
            lead_asks: None,
            event_tx: broadcast::channel(16).0,
            rate_limits_tx: broadcast::channel(4).0,
            pending: Arc::new(tokio::sync::Mutex::new(BTreeMap::new())),
            stdin: None,
            active_turn_id: Arc::new(tokio::sync::Mutex::new(None)),
            manual_compaction_in_flight: Arc::new(AtomicBool::new(false)),
            turn_output: Arc::new(tokio::sync::Mutex::new(CodexTurnOutput::default())),
            thread_id: Arc::new(tokio::sync::Mutex::new(Some("t1".to_string()))),
            resume_thread: None,
            children: ChildThreads::new(ChildApprovals::default()),
        }
    }

    /// The events one command approval produces at `level`.
    async fn events_for(level: CodexPermissionLevel) -> Vec<AgentEvent> {
        let mut dispatch = dispatcher(level);
        let mut rx = dispatch.event_tx.subscribe();
        dispatch
            .dispatch(JsonRpcMessage::Request(JsonRpcRequest {
                id: JsonRpcId::Integer(3),
                method: "item/commandExecution/requestApproval".to_string(),
                params: Some(json!({
                    "threadId": "t1", "turnId": "u1", "itemId": "i1", "startedAtMs": 0,
                    "command": "/bin/zsh -lc 'rm -rf src'"
                })),
            }))
            .await;
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        events
    }

    /// The events one command approval for `command` in `cwd` produces at
    /// the review level, in a gate for `worktree` armed with `lead_asks`.
    async fn review_events_with(
        lead_asks: Option<crate::factory::member_asks::LeadAskCeiling>,
        worktree: &std::path::Path,
        command: &str,
        cwd: &std::path::Path,
    ) -> Vec<AgentEvent> {
        let mut dispatch = dispatcher(CodexPermissionLevel::Review);
        dispatch.worktree = worktree.to_path_buf();
        dispatch.lead_asks = lead_asks.map(Arc::new);
        let mut rx = dispatch.event_tx.subscribe();
        dispatch
            .dispatch(JsonRpcMessage::Request(JsonRpcRequest {
                id: JsonRpcId::Integer(4),
                method: "item/commandExecution/requestApproval".to_string(),
                params: Some(json!({
                    "threadId": "t1", "turnId": "u1", "itemId": "i2", "startedAtMs": 0,
                    "command": format!("/bin/zsh -lc '{command}'"),
                    "cwd": cwd.to_string_lossy(),
                })),
            }))
            .await;
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        events
    }

    fn gate_answered(events: &[AgentEvent]) -> bool {
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Stderr(l) if review_gate::is_review_notice(l)))
    }

    #[tokio::test]
    async fn an_armed_gate_defers_only_an_allowable_command_and_refuses_the_rest() {
        use crate::factory::member_asks::LeadAskCeiling;
        let worktree = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let wt = worktree.path();
        let armed = || Some(LeadAskCeiling::from_commands(["cargo test"]));

        // Deferred: it reaches the control-request hook (where the app holds
        // it for the lead), and the gate does not answer it.
        let events = review_events_with(armed(), wt, "cargo test", wt).await;
        assert!(asks_owner(&events), "an allowable command was not deferred");
        assert!(
            !gate_answered(&events),
            "the gate answered a deferred command"
        );

        // Refused by the gate as before: over the ceiling, an unarmed gate,
        // or a cwd outside the member's worktree.
        for (lead_asks, command, cwd) in [
            (armed(), "rm -rf src", wt),
            (None, "cargo test", wt),
            (armed(), "cargo test", elsewhere.path()),
        ] {
            let label = format!("{command} in {cwd:?}, armed={}", lead_asks.is_some());
            let events = review_events_with(lead_asks, wt, command, cwd).await;
            assert!(!asks_owner(&events), "{label} reached the hook");
            assert!(
                gate_answered(&events),
                "{label} was not answered by the gate"
            );
        }
    }

    fn asks_owner(events: &[AgentEvent]) -> bool {
        events.iter().any(|e| {
            matches!(
                e,
                AgentEvent::Stream(StreamEvent::ControlRequest {
                    request: ControlRequestInner::CanUseTool { .. },
                    ..
                })
            )
        })
    }

    #[tokio::test]
    async fn review_approval_is_answered_by_the_gate_not_the_owner() {
        let events = events_for(CodexPermissionLevel::Review).await;
        assert!(!asks_owner(&events), "a review approval reached the owner");
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::Stderr(l) if review_gate::is_review_notice(l))),
            "the gate did not answer"
        );
    }

    #[tokio::test]
    async fn other_levels_still_ask_the_owner() {
        for level in [
            CodexPermissionLevel::Readonly,
            CodexPermissionLevel::Standard,
            CodexPermissionLevel::Full,
        ] {
            let events = events_for(level).await;
            assert!(asks_owner(&events), "{level:?} did not reach the owner");
            assert!(
                !events.iter().any(
                    |e| matches!(e, AgentEvent::Stderr(l) if review_gate::is_review_notice(l))
                ),
                "{level:?} went through the gate"
            );
        }
    }
}
