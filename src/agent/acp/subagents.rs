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
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

use super::protocol::{AcpRpcMessage, acp_server_request_to_control_event_with_label};
use crate::agent::{AgentEvent, SubagentRunUpdate, provider_subagents::ChildApprovals};

#[derive(Clone, Default)]
pub(super) struct Delegations {
    state: Arc<Mutex<DelegationsState>>,
}

#[derive(Default)]
struct DelegationsState {
    /// `(sessionId, toolCallId)` pairs for `invoke_subagent` calls still in flight.
    pending_tool_calls: HashSet<(String, String)>,
    /// Child session IDs announced via standard ACP `subagent_update`.
    announced_children: HashSet<String>,
    idle_children: HashSet<String>,
    loading_history: Option<super::protocol::AcpRpcId>,
    /// Ordered fallback run IDs (from `invoke_subagent` tool calls or unannounced
    /// child permission requests) that never receive a standard ACP
    /// `subagent_update` completion event and must be closed when the turn ends.
    active_fallback_runs: Vec<String>,
}

impl DelegationsState {
    fn track_fallback(&mut self, run_id: &str) {
        if !self.active_fallback_runs.iter().any(|id| id == run_id) {
            self.active_fallback_runs.push(run_id.to_owned());
        }
    }

    fn untrack_fallback(&mut self, run_id: &str) {
        self.active_fallback_runs.retain(|id| id != run_id);
    }
}

impl Delegations {
    pub(super) fn begin_load(&self, id: super::protocol::AcpRpcId) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .loading_history = Some(id);
    }

    /// Inspect the wire envelope before its `sessionId` is discarded by turn decoding.
    /// Returns `true` when the message was fully handled and must not enter the
    /// parent turn stream.
    pub(super) fn route(
        &self,
        approvals: &ChildApprovals,
        harness: &str,
        agent_label: &str,
        root: &str,
        message: &AcpRpcMessage,
        tx: &broadcast::Sender<AgentEvent>,
    ) -> bool {
        match message {
            AcpRpcMessage::Response(response) => {
                // End replay in wire order, before the next live notification.
                // Waiting for the request future to wake would race that frame.
                let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
                if response.id == state.loading_history {
                    state.loading_history = None;
                }
                false
            }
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
                    let assignment = update["title"]
                        .as_str()
                        .or_else(|| update["description"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let mut status = update["state"]
                        .as_str()
                        .or_else(|| update["status"].as_str())
                        .and_then(map_subagent_state);
                    {
                        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
                        state.announced_children.insert(child_id.to_owned());
                        state.untrack_fallback(child_id);
                        if state.loading_history.is_some() {
                            // session/load replays historical updates. Remember
                            // identity only until the provider sends live state.
                            state.idle_children.insert(child_id.to_owned());
                            return true;
                        }
                        // A session may go idle between assignments. Only a new
                        // active edge can reopen it, never an arbitrary patch.
                        match status {
                            Some("completed") => {
                                state.idle_children.insert(child_id.to_owned());
                            }
                            Some("running") if state.idle_children.remove(child_id) => {
                                status = Some("resumed")
                            }
                            Some("failed" | "stopped") => {
                                state.idle_children.remove(child_id);
                            }
                            _ => {}
                        }
                    }
                    let summary = update["summary"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    approvals.emit_run(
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
                    let id = if sid == root {
                        call.to_owned()
                    } else {
                        format!("{sid}/{call}")
                    };
                    let raw_status = update["status"].as_str();
                    {
                        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
                        if state.loading_history.is_some() {
                            return sid != root;
                        }
                        if update["name"] == "invoke_subagent" {
                            state.pending_tool_calls.insert(key.clone());
                        } else if !state.pending_tool_calls.contains(&key) {
                            return sid != root;
                        }
                        if matches!(raw_status, Some("completed" | "failed")) {
                            state.pending_tool_calls.remove(&key);
                        }
                        if raw_status == Some("failed") {
                            state.untrack_fallback(&id);
                        } else {
                            state.track_fallback(&id);
                        }
                    }
                    let args = update.get("rawInput").or_else(|| update.get("args"));
                    let assignment = args
                        .and_then(|a| a["Prompt"].as_str().or_else(|| a["Role"].as_str()))
                        .map(str::to_owned);
                    let status = match raw_status {
                        Some("failed") => Some("failed"),
                        Some("pending" | "in_progress") => Some("delegated"),
                        Some("completed") => Some("delegated"),
                        _ => None,
                    };
                    approvals.emit_run(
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
                    let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
                    if !state.announced_children.contains(sid) {
                        state.track_fallback(sid);
                    }
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    /// Close fallback delegations once the parent `session/prompt` turn ends.
    ///
    /// Servers like `agy 1.5.x` keep `session/prompt` open until their
    /// `invoke_subagent` workers reply, and emit no `subagent_update` completion
    /// events. Standard ACP `subagent_update` children are tracked separately
    /// and are never closed here.
    pub(super) fn finish_turn(
        &self,
        status: Option<&str>,
        approvals: &ChildApprovals,
        harness: &str,
        tx: &broadcast::Sender<AgentEvent>,
    ) {
        let to_close = {
            let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
            state.pending_tool_calls.clear();
            let Some(status) = status else {
                state.active_fallback_runs.clear();
                return;
            };
            let mut close = Vec::new();
            let mut keep = Vec::new();
            for run_id in state.active_fallback_runs.drain(..) {
                if status == "completed" && approvals.has_pending_for(&run_id) {
                    keep.push(run_id);
                } else {
                    close.push(run_id);
                }
            }
            state.active_fallback_runs = keep;
            close
        };
        let Some(status) = status else {
            return;
        };
        for run_id in to_close {
            approvals.emit_run(
                tx,
                SubagentRunUpdate {
                    run_id,
                    harness: harness.to_owned(),
                    status: Some(status.to_owned()),
                    ..Default::default()
                },
            );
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
    fn session_load_does_not_replay_historical_workers_as_live() {
        let (tx, mut rx) = broadcast::channel(8);
        let approvals = ChildApprovals::default();
        let delegations = Delegations::default();
        let activate = notification(
            "parent",
            json!({"sessionUpdate":"subagent_update","sessionId":"a","state":"active"}),
        );
        delegations.begin_load(AcpRpcId::Integer(42));
        delegations.route(&approvals, "acp", "ACP", "parent", &activate, &tx);
        assert!(rx.try_recv().is_err());
        assert!(approvals.replay("acp").reconcile(true).is_empty());
        let response = AcpRpcMessage::Response(super::super::protocol::AcpRpcResponse {
            id: Some(AcpRpcId::Integer(42)),
            result: json!({}),
        });
        assert!(!delegations.route(&approvals, "acp", "ACP", "parent", &response, &tx));
        delegations.route(&approvals, "acp", "ACP", "parent", &activate, &tx);
        assert!(
            matches!(rx.try_recv(),Ok(AgentEvent::SubagentRun(u)) if u.status.as_deref()==Some("resumed"))
        );
    }

    #[test]
    fn only_a_fresh_activation_after_idle_resumes_the_child() {
        let (tx, mut rx) = broadcast::channel(8);
        let approvals = ChildApprovals::default();
        let delegations = Delegations::default();
        for (child, state, expected) in [
            ("a", "active", "running"),
            ("a", "idle", "completed"),
            ("b", "active", "running"),
            ("a", "active", "resumed"),
            ("a", "active", "running"),
        ] {
            delegations.route(
                &approvals,
                "acp",
                "ACP",
                "parent",
                &notification(
                    "parent",
                    json!({"sessionUpdate":"subagent_update","sessionId":child,"state":state}),
                ),
                &tx,
            );
            let AgentEvent::SubagentRun(run) = rx.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!(run.status.as_deref(), Some(expected));
        }
    }

    #[test]
    fn standard_acp_v1_subagent_update_tracks_child_lifecycle() {
        let (tx, mut rx) = broadcast::channel(8);
        let approvals = ChildApprovals::default();
        let delegations = Delegations::default();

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
        let delegations = Delegations::default();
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
        let delegations = Delegations::default();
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
        let delegations = Delegations::default();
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

    #[test]
    fn finish_turn_completes_fallback_delegations_without_touching_failed_or_announced_children() {
        let (tx, mut rx) = broadcast::channel(16);
        let approvals = ChildApprovals::default();
        let delegations = Delegations::default();

        // Standard ACP v1 announced child
        assert!(delegations.route(
            &approvals,
            "antigravity",
            "Antigravity",
            "parent",
            &notification(
                "parent",
                json!({
                    "sessionUpdate": "subagent_update",
                    "sessionId": "child_announced",
                    "title": "Background watcher",
                    "state": "running"
                })
            ),
            &tx,
        ));
        // Successful invoke_subagent launch (leaves status "delegated" while turn is open)
        for (kind, status) in [
            ("tool_call", "in_progress"),
            ("tool_call_update", "completed"),
        ] {
            assert!(!delegations.route(
                &approvals,
                "antigravity",
                "Antigravity",
                "parent",
                &notification(
                    "parent",
                    json!({
                        "sessionUpdate": kind,
                        "toolCallId": "call_ok",
                        "name": "invoke_subagent",
                        "rawInput": { "Role": "Helper", "Prompt": "Do work" },
                        "status": status
                    })
                ),
                &tx,
            ));
        }
        // Failed invoke_subagent launch
        for (kind, status) in [("tool_call", "in_progress"), ("tool_call_update", "failed")] {
            assert!(!delegations.route(
                &approvals,
                "antigravity",
                "Antigravity",
                "parent",
                &notification(
                    "parent",
                    json!({
                        "sessionUpdate": kind,
                        "toolCallId": "call_fail",
                        "name": "invoke_subagent",
                        "status": status
                    })
                ),
                &tx,
            ));
        }
        while rx.try_recv().is_ok() {}

        delegations.finish_turn(Some("completed"), &approvals, "antigravity", &tx);

        let AgentEvent::SubagentRun(done) = rx.try_recv().unwrap() else {
            panic!("expected completion for fallback delegation")
        };
        assert_eq!(done.run_id, "call_ok");
        assert_eq!(done.harness, "antigravity");
        assert_eq!(done.status.as_deref(), Some("completed"));
        assert!(rx.try_recv().is_err());

        // Subsequent turn finishes without re-emitting already-closed runs.
        delegations.finish_turn(Some("completed"), &approvals, "antigravity", &tx);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn finish_turn_stops_cancelled_delegations_and_unannounced_approval_children() {
        let (tx, mut rx) = broadcast::channel(16);
        let approvals = ChildApprovals::default();
        let delegations = Delegations::default();

        assert!(!delegations.route(
            &approvals,
            "antigravity",
            "Antigravity",
            "parent",
            &notification(
                "parent",
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "call_1",
                    "name": "invoke_subagent",
                    "status": "in_progress"
                })
            ),
            &tx,
        ));
        let request = AcpRpcMessage::Request(AcpRpcRequest {
            id: AcpRpcId::Integer(9),
            method: "session/request_permission".into(),
            params: Some(json!({
                "sessionId": "child_unannounced",
                "toolCall": { "toolCallId": "t", "kind": "execute" },
                "options": []
            })),
        });
        assert!(delegations.route(
            &approvals,
            "antigravity",
            "Antigravity",
            "parent",
            &request,
            &tx,
        ));
        approvals.answered("9", "antigravity", &tx);
        while rx.try_recv().is_ok() {}

        delegations.finish_turn(Some("stopped"), &approvals, "antigravity", &tx);

        let mut closed = Vec::new();
        while let Ok(AgentEvent::SubagentRun(run)) = rx.try_recv() {
            closed.push((run.run_id, run.status));
        }
        assert_eq!(
            closed,
            vec![
                ("call_1".to_string(), Some("stopped".to_string())),
                ("child_unannounced".to_string(), Some("stopped".to_string())),
            ]
        );
    }

    #[test]
    fn finish_turn_skips_emitting_when_channel_closed_or_approval_still_pending() {
        let (tx, mut rx) = broadcast::channel(16);
        let approvals = ChildApprovals::default();
        let delegations = Delegations::default();

        let request = AcpRpcMessage::Request(AcpRpcRequest {
            id: AcpRpcId::Integer(11),
            method: "session/request_permission".into(),
            params: Some(json!({
                "sessionId": "child_waiting",
                "toolCall": { "toolCallId": "t", "kind": "execute" },
                "options": []
            })),
        });
        assert!(delegations.route(
            &approvals,
            "antigravity",
            "Antigravity",
            "parent",
            &request,
            &tx,
        ));
        while rx.try_recv().is_ok() {}

        // A child still awaiting permission is not marked completed on end_turn.
        delegations.finish_turn(Some("completed"), &approvals, "antigravity", &tx);
        assert!(rx.try_recv().is_err());

        // Channel closure clears tracking without falsely marking it completed.
        delegations.finish_turn(None, &approvals, "antigravity", &tx);
        assert!(rx.try_recv().is_err());

        approvals.answered("11", "antigravity", &tx);
        while rx.try_recv().is_ok() {}
        delegations.finish_turn(Some("completed"), &approvals, "antigravity", &tx);
        assert!(rx.try_recv().is_err());
    }
}
