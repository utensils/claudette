//! One step of the ACP stdout reader: where each parsed message goes.
//! Split out of the reader loop so a test can drive it without a process.

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::broadcast;

use super::subagents::Delegations;
use super::{
    AcpDialect, AcpRpcMessage, AcpSlashCommand, AcpStdin, AcpTurnState, AgentEvent, ChildApprovals,
    PendingAcpRequests, route_acp_message,
};
use crate::agent::review_gate;

pub(super) struct StdoutDispatch {
    pub(super) pid: u32,
    pub(super) dialect: AcpDialect,
    pub(super) review_session: bool,
    pub(super) worktree: PathBuf,
    pub(super) agent_label: String,
    pub(super) harness_name: String,
    pub(super) event_tx: broadcast::Sender<AgentEvent>,
    pub(super) approvals: ChildApprovals,
    pub(super) pending: PendingAcpRequests,
    pub(super) stdin: Option<AcpStdin>,
    pub(super) turn_state: Arc<tokio::sync::Mutex<AcpTurnState>>,
    pub(super) available_commands: Arc<tokio::sync::Mutex<Vec<AcpSlashCommand>>>,
    pub(super) config_options: Arc<tokio::sync::Mutex<Vec<serde_json::Value>>>,
    pub(super) current_mode: Arc<tokio::sync::Mutex<Option<String>>>,
    pub(super) plan_mode: Arc<tokio::sync::Mutex<bool>>,
    pub(super) known_mcp_servers: Arc<Vec<String>>,
    pub(super) root_session: Arc<tokio::sync::Mutex<Option<String>>>,
    pub(super) resume_session: Option<String>,
    pub(super) delegations: Delegations,
}

impl StdoutDispatch {
    /// Route one message: a reviewer's permission requests (child sessions'
    /// too) to the review gate, never the owner; then delegated-session
    /// traffic; then the normal router.
    pub(super) async fn dispatch(&mut self, message: AcpRpcMessage) {
        if review_gate::intercept_acp(
            self.review_session,
            &self.worktree,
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
            .root_session
            .lock()
            .await
            .as_deref()
            .or(self.resume_session.as_deref())
            && self.delegations.route(
                &self.approvals,
                &self.harness_name,
                &self.agent_label,
                root,
                &message,
                &self.event_tx,
            )
        {
            return;
        }
        route_acp_message(
            self.pid,
            self.dialect,
            &self.agent_label,
            &self.event_tx,
            &self.pending,
            self.stdin.as_ref(),
            &self.turn_state,
            &self.available_commands,
            &self.config_options,
            &self.current_mode,
            &self.plan_mode,
            &self.known_mcp_servers,
            message,
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::agent::acp::{AcpRpcId, AcpRpcRequest};
    use crate::agent::{ControlRequestInner, StreamEvent};

    async fn events_for(review_session: bool) -> Vec<AgentEvent> {
        let mut dispatch = StdoutDispatch {
            pid: 1,
            dialect: AcpDialect::Antigravity,
            review_session,
            worktree: std::env::temp_dir(),
            agent_label: "Antigravity".to_string(),
            harness_name: "antigravity".to_string(),
            event_tx: broadcast::channel(16).0,
            approvals: ChildApprovals::default(),
            pending: Arc::new(tokio::sync::Mutex::new(BTreeMap::new())),
            stdin: None,
            turn_state: Arc::new(tokio::sync::Mutex::new(AcpTurnState::default())),
            available_commands: Arc::new(tokio::sync::Mutex::new(Vec::new())),
            config_options: Arc::new(tokio::sync::Mutex::new(Vec::new())),
            current_mode: Arc::new(tokio::sync::Mutex::new(None)),
            plan_mode: Arc::new(tokio::sync::Mutex::new(false)),
            known_mcp_servers: Arc::new(Vec::new()),
            root_session: Arc::new(tokio::sync::Mutex::new(Some("s1".to_string()))),
            resume_session: None,
            delegations: Delegations::default(),
        };
        let mut rx = dispatch.event_tx.subscribe();
        dispatch
            .dispatch(AcpRpcMessage::Request(AcpRpcRequest {
                id: AcpRpcId::Integer(4),
                method: "session/request_permission".to_string(),
                params: Some(json!({
                    "sessionId": "s1",
                    "toolCall": {
                        "toolCallId": "call_1", "kind": "execute", "title": "rm -rf src",
                        "rawInput": { "CommandLine": "rm -rf src" }
                    },
                    "options": [
                        { "optionId": "allow_1", "name": "Allow", "kind": "allow_once" },
                        { "optionId": "deny_1", "name": "Deny", "kind": "reject_once" }
                    ]
                })),
            }))
            .await;
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        events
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

    fn gate_noticed(events: &[AgentEvent]) -> bool {
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Stderr(l) if review_gate::is_review_notice(l)))
    }

    #[tokio::test]
    async fn review_permission_request_is_answered_by_the_gate_not_the_owner() {
        let events = events_for(true).await;
        assert!(!asks_owner(&events), "a review request reached the owner");
        assert!(gate_noticed(&events), "the gate did not answer");
    }

    #[tokio::test]
    async fn other_sessions_still_ask_the_owner() {
        let events = events_for(false).await;
        assert!(
            asks_owner(&events),
            "a non-review request did not reach the owner"
        );
        assert!(!gate_noticed(&events));
    }
}
