//! ACP v1 subagent child-session routing.
//!
//! Handles two ways ACP agents report delegated work:
//! 1. **Standard ACP v1 Subagents** (`subagent_update` + `session_message` /
//!    `session_message_chunk`), enabled by advertising `clientCapabilities.subagents: {}`.
//! 2. **Tool-call delegation fallback** (`invoke_subagent` on the parent session,
//!    used by `agy 1.5.x` before `subagent_update` is emitted).
//!
//! Foreign child sessions' ordinary updates are intercepted so they never
//! pollute the parent chat transcript, while child permission / elicitation
//! requests are forwarded through [`ChildApprovals`].

use std::collections::HashSet;
use tokio::sync::broadcast;

use super::protocol::{AcpRpcMessage, acp_server_request_to_control_event_with_label};
use crate::agent::{AgentEvent, SubagentRunUpdate, provider_subagents::ChildApprovals};

#[derive(Default)]
pub(super) struct Delegations {
    /// `(sessionId, toolCallId)` pairs for `invoke_subagent` calls still in flight.
    pending_tool_calls: HashSet<(String, String)>,
    /// Child session IDs announced via standard ACP `subagent_update`.
    announced_children: HashSet<String>,
}

impl Delegations {
    /// Inspect the wire envelope before its `sessionId` is discarded by turn decoding.
    /// Returns `true` when the message was fully handled and must not enter the
    /// parent turn stream.
    pub(super) fn route(
        &mut self,
        approvals: &ChildApprovals,
        harness: &str,
        agent_label: &str,
        root: &str,
        message: &AcpRpcMessage,
        tx: &broadcast::Sender<AgentEvent>,
    ) -> bool {
        match message {
            AcpRpcMessage::Notification(n) if n.method == "session/update" => {
                let Some(params) = &n.params else {
                    return false;
                };
                let Some(sid) = params["sessionId"].as_str() else {
                    return false;
                };
                let update = &params["update"];
                let kind = update["sessionUpdate"].as_str();

                // 1. Standard ACP v1 `subagent_update` on the parent (or nested parent).
                if kind == Some("subagent_update")
                    && let Some(child_id) = update["sessionId"].as_str().filter(|s| !s.is_empty())
                {
                    self.announced_children.insert(child_id.to_owned());
                    let assignment = update["title"]
                        .as_str()
                        .or_else(|| update["description"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let status = update["state"]
                        .as_str()
                        .or_else(|| update["status"].as_str())
                        .and_then(map_subagent_state);
                    let summary = update["summary"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    emit(
                        tx,
                        SubagentRunUpdate {
                            run_id: child_id.to_owned(),
                            harness: harness.to_owned(),
                            parent_run_id: (sid != root).then(|| sid.to_owned()),
                            assignment,
                            status: status.map(str::to_owned),
                            summary,
                            ..Default::default()
                        },
                    );
                    return true;
                }

                // 2. Standard ACP v1 `session_message` / `session_message_chunk`:
                //    keep inter-session messages out of the parent transcript.
                if matches!(kind, Some("session_message" | "session_message_chunk")) {
                    return true;
                }

                // 3. Tool-call delegation fallback (`invoke_subagent`).
                if matches!(kind, Some("tool_call" | "tool_call_update"))
                    && let Some(call) = update["toolCallId"].as_str().filter(|s| !s.is_empty())
                {
                    let key = (sid.to_owned(), call.to_owned());
                    if update["name"] == "invoke_subagent" {
                        self.pending_tool_calls.insert(key.clone());
                    } else if !self.pending_tool_calls.contains(&key) {
                        return sid != root;
                    }
                    if matches!(update["status"].as_str(), Some("completed" | "failed")) {
                        self.pending_tool_calls.remove(&key);
                    }
                    let args = update.get("rawInput").or_else(|| update.get("args"));
                    let assignment = args
                        .and_then(|a| a["Prompt"].as_str().or_else(|| a["Role"].as_str()))
                        .map(str::to_owned);
                    let status = match update["status"].as_str() {
                        Some("failed") => Some("failed"),
                        Some("pending" | "in_progress") => Some("delegated"),
                        Some("completed") => Some("delegated"),
                        _ => None,
                    };
                    let id = if sid == root {
                        call.to_owned()
                    } else {
                        format!("{sid}/{call}")
                    };
                    emit(
                        tx,
                        SubagentRunUpdate {
                            run_id: id,
                            harness: harness.to_owned(),
                            parent_run_id: (sid != root).then(|| sid.to_owned()),
                            assignment,
                            status: status.map(str::to_owned),
                            tool_use_id: Some(call.to_owned()),
                            ..Default::default()
                        },
                    );
                }

                // Parent tool results still render in the ordinary transcript.
                // A foreign session's messages/usage must never feed this turn.
                sid != root
            }
            AcpRpcMessage::Request(r) => {
                let sid = r.params.as_ref().and_then(|p| p["sessionId"].as_str());
                if let Some(sid) = sid.filter(|s| *s != root)
                    && let Ok(Some(event)) =
                        acp_server_request_to_control_event_with_label(r, agent_label)
                    && approvals.forward(event, harness, sid, tx)
                {
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}

fn map_subagent_state(state: &str) -> Option<&'static str> {
    match state {
        "running" | "in_progress" | "active" => Some("running"),
        "idle" | "completed" | "done" => Some("completed"),
        "failed" | "error" => Some("failed"),
        "cancelled" | "canceled" | "stopped" => Some("stopped"),
        "requires_action" | "needs_approval" => Some("needs_approval"),
        _ => None,
    }
}

fn emit(tx: &broadcast::Sender<AgentEvent>, update: SubagentRunUpdate) {
    let _ = tx.send(AgentEvent::SubagentRun(update));
}

#[cfg(test)]
mod tests {
    use super::super::protocol::{AcpRpcId, AcpRpcNotification, AcpRpcRequest};
    use super::*;
    use crate::agent::{ControlRequestInner, StreamEvent};
    use serde_json::{Value, json};

    fn notification(session: &str, update: Value) -> AcpRpcMessage {
        AcpRpcMessage::Notification(AcpRpcNotification {
            method: "session/update".into(),
            params: Some(json!({"sessionId":session,"update":update})),
        })
    }

    #[test]
    fn standard_acp_v1_subagent_update_tracks_child_lifecycle() {
        let (tx, mut rx) = broadcast::channel(8);
        let approvals = ChildApprovals::default();
        let mut delegations = Delegations::default();

        // Announce child session
        assert!(delegations.route(
            &approvals,
            "acp",
            "Gemini CLI",
            "parent",
            &notification(
                "parent",
                json!({
                    "sessionUpdate": "subagent_update",
                    "sessionId": "child_1",
                    "title": "Test investigator",
                    "state": "running"
                })
            ),
            &tx,
        ));
        let AgentEvent::SubagentRun(run) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(run.run_id, "child_1");
        assert_eq!(run.harness, "acp");
        assert_eq!(run.assignment.as_deref(), Some("Test investigator"));
        assert_eq!(run.status.as_deref(), Some("running"));
        assert_eq!(run.parent_run_id, None);

        // Inter-session message is intercepted cleanly
        assert!(delegations.route(
            &approvals,
            "acp",
            "Gemini CLI",
            "parent",
            &notification(
                "child_1",
                json!({
                    "sessionUpdate": "session_message",
                    "content": {"type": "text", "text": "handing off task"}
                })
            ),
            &tx,
        ));

        // Transition to idle -> completed
        assert!(delegations.route(
            &approvals,
            "acp",
            "Gemini CLI",
            "parent",
            &notification(
                "parent",
                json!({
                    "sessionUpdate": "subagent_update",
                    "sessionId": "child_1",
                    "state": "idle"
                })
            ),
            &tx,
        ));
        let AgentEvent::SubagentRun(done) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(done.run_id, "child_1");
        assert_eq!(done.status.as_deref(), Some("completed"));
    }

    #[test]
    fn captured_agy_delegation_return_leaves_the_worker_delegated() {
        let (tx, mut rx) = broadcast::channel(8);
        let approvals = ChildApprovals::default();
        let mut delegations = Delegations::default();
        for (kind, status) in [
            ("tool_call", "in_progress"),
            ("tool_call_update", "completed"),
        ] {
            let message = notification(
                "parent",
                json!({"sessionUpdate":kind,"toolCallId":"call_2188173920729769838","name":"invoke_subagent","rawInput":{"Role":"Short Reply Assistant","TypeName":"self","Prompt":"Reply with blue."},"kind":"other","status":status,"title":"Run invoke_subagent"}),
            );
            assert!(!delegations.route(
                &approvals,
                "antigravity",
                "Antigravity",
                "parent",
                &message,
                &tx
            ));
            let AgentEvent::SubagentRun(run) = rx.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!(run.run_id, "call_2188173920729769838");
            assert_eq!(run.assignment.as_deref(), Some("Reply with blue."));
            assert_eq!(run.status.as_deref(), Some("delegated"));
        }
        assert!(delegations.route(
            &approvals,
            "antigravity",
            "Antigravity",
            "parent",
            &notification(
                "child",
                json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"private child output"}})
            ),
            &tx
        ));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_sparse_failed_patch_only_changes_the_matching_delegation() {
        let (tx, mut rx) = broadcast::channel(4);
        let approvals = ChildApprovals::default();
        let mut delegations = Delegations::default();
        for update in [
            json!({"sessionUpdate":"tool_call","toolCallId":"delegate","name":"invoke_subagent","status":"in_progress"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"ordinary","status":"failed"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"delegate","status":"failed"}),
        ] {
            assert!(!delegations.route(
                &approvals,
                "antigravity",
                "Antigravity",
                "parent",
                &notification("parent", update),
                &tx
            ));
        }
        for expected in ["delegated", "failed"] {
            let AgentEvent::SubagentRun(run) = rx.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!(run.run_id, "delegate");
            assert_eq!(run.status.as_deref(), Some(expected));
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn child_approval_keeps_rpc_reply_id_and_session_identity() {
        let (tx, mut rx) = broadcast::channel(8);
        let approvals = ChildApprovals::default();
        let mut delegations = Delegations::default();
        let request = AcpRpcMessage::Request(AcpRpcRequest {
            id: AcpRpcId::Integer(4),
            method: "session/request_permission".into(),
            params: Some(
                json!({"sessionId":"child","toolCall":{"toolCallId":"t","kind":"execute"},"options":[]}),
            ),
        });
        assert!(delegations.route(
            &approvals,
            "antigravity",
            "Antigravity",
            "parent",
            &request,
            &tx
        ));
        let AgentEvent::SubagentRun(run) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(run.status.as_deref(), Some("needs_approval"));
        let AgentEvent::SubagentControl(StreamEvent::ControlRequest {
            request_id,
            request: ControlRequestInner::CanUseTool { input, .. },
        }) = rx.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(request_id, "4");
        assert_eq!(input["subagent_run_id"], "child");
        let AcpRpcMessage::Request(mut second) = request else {
            panic!()
        };
        second.id = AcpRpcId::Integer(5);
        assert!(delegations.route(
            &approvals,
            "antigravity",
            "Antigravity",
            "parent",
            &AcpRpcMessage::Request(second),
            &tx
        ));
        rx.try_recv().unwrap();
        rx.try_recv().unwrap();
        approvals.answered("4", "antigravity", &tx);
        assert!(
            matches!(rx.try_recv().unwrap(), AgentEvent::SubagentControlResolved{tool_use_id} if tool_use_id.ends_with("-4"))
        );
        assert!(rx.try_recv().is_err());
        approvals.answered("5", "antigravity", &tx);
        assert!(
            matches!(rx.try_recv().unwrap(), AgentEvent::SubagentControlResolved{tool_use_id} if tool_use_id.ends_with("-5"))
        );
        let AgentEvent::SubagentRun(run) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(run.status.as_deref(), Some("running"));
    }
}
