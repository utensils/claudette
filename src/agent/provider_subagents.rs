//! Preserve worker identity and reply routing on the parent's JSON-RPC connection.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

use super::{AgentEvent, ControlRequestInner, StreamEvent, SubagentRunUpdate};

#[derive(Clone, Default)]
pub(super) struct ChildApprovals {
    // Server request IDs are unique across this connection, including children.
    pending: Arc<Mutex<HashMap<String, PendingChildRequest>>>,
    // Codex and ACP can report active children before the process observer
    // subscribes or while its broadcast receiver is lagging.
    live: Arc<Mutex<HashMap<String, SubagentRunUpdate>>>,
}

struct PendingChildRequest {
    /// Confirmed `subagent_runs.run_id` for `needs_approval` / `running`
    /// status updates. `None` for unattributed idle requests or when only
    /// `parent_tool_use_id` is known.
    child: Option<String>,
    /// Whether this request waits for interactive user attention (and should
    /// flip `subagent_runs.status` between `needs_approval` and `running`).
    needs_approval_status: bool,
    host_id: String,
    envelope: StreamEvent,
}

/// Remove the synthetic `subagent_run_id` metadata injected for UI card
/// labeling before echoing a tool's `updatedInput` back to Claude Code.
pub fn strip_subagent_run_id(input: &serde_json::Value) -> serde_json::Value {
    let mut cleaned = input.clone();
    strip_subagent_run_id_in_place(&mut cleaned);
    cleaned
}

/// In-place variant of [`strip_subagent_run_id`].
pub fn strip_subagent_run_id_in_place(input: &mut serde_json::Value) {
    if let Some(obj) = input.as_object_mut() {
        obj.remove("subagent_run_id");
    }
}

/// One desktop observer's view of pending requests. Retain the provider's
/// original envelopes independently of the lossy stream of text/tool deltas.
pub struct ChildControlReplay {
    approvals: ChildApprovals,
    shown: HashSet<String>,
    harness: &'static str,
}

impl ChildControlReplay {
    /// Diff current provider-owned requests against those already dispatched.
    /// A surviving broadcast signal after lag may describe an older state.
    pub fn reconcile(&mut self, after_lag: bool) -> Vec<AgentEvent> {
        let pending = self
            .approvals
            .pending
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let mut events = Vec::new();
        let active: HashSet<_> = pending.values().map(|request| &request.host_id).collect();
        self.shown.retain(|host_id| {
            if active.contains(host_id) {
                return true;
            }
            events.push(AgentEvent::SubagentControlResolved {
                tool_use_id: host_id.clone(),
            });
            false
        });
        if after_lag {
            let live = self
                .approvals
                .live
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            events.extend(live.values().cloned().map(AgentEvent::SubagentRun));
        }
        let mut waiting = HashSet::new();
        for request in pending.values() {
            if after_lag
                && request.needs_approval_status
                && let Some(child) = request.child.as_deref()
                && waiting.insert(child)
            {
                // Restore the attention state after the host marks lossy run
                // observations disconnected. Each pending envelope is proof.
                events.push(AgentEvent::SubagentRun(SubagentRunUpdate {
                    harness: self.harness.into(),
                    run_id: child.to_owned(),
                    status: Some("needs_approval".into()),
                    ..Default::default()
                }));
            }
            if self.shown.insert(request.host_id.clone()) {
                events.push(AgentEvent::SubagentControl(request.envelope.clone()));
            }
        }
        events
    }

    pub fn finish(&mut self) -> Vec<AgentEvent> {
        self.shown
            .drain()
            .map(|tool_use_id| AgentEvent::SubagentControlResolved { tool_use_id })
            .collect()
    }
}

impl ChildApprovals {
    /// Remember only live provider observations. Completed history is owned
    /// by the database and must never be replayed as a new assignment.
    pub(super) fn emit_run(&self, tx: &broadcast::Sender<AgentEvent>, update: SubagentRunUpdate) {
        let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        match update.status.as_deref() {
            Some("completed" | "failed" | "stopped" | "disconnected") => {
                live.remove(&update.run_id);
            }
            _ => {
                if let Some(run) = live.get_mut(&update.run_id) {
                    // Keep proof of a new attempt through ordinary progress
                    // so a late subscriber can reopen the previous terminal row.
                    if update.status.is_some()
                        && !(run.status.as_deref() == Some("resumed")
                            && matches!(update.status.as_deref(), Some("running" | "delegated")))
                    {
                        run.status.clone_from(&update.status);
                    }
                    if update.assignment.is_some() {
                        run.assignment.clone_from(&update.assignment);
                    }
                    if update.tool_use_id.is_some() {
                        run.tool_use_id.clone_from(&update.tool_use_id);
                    }
                    if update.model.is_some() {
                        run.model.clone_from(&update.model);
                    }
                    if update.summary.is_some() {
                        run.summary.clone_from(&update.summary);
                    }
                    if update.parent_run_id.is_some() {
                        run.parent_run_id.clone_from(&update.parent_run_id);
                    }
                } else if update.status.is_some() {
                    live.insert(update.run_id.clone(), update.clone());
                }
            }
        }
        let _ = tx.send(AgentEvent::SubagentRun(update));
    }

    pub(super) fn replay(&self, harness: &'static str) -> ChildControlReplay {
        ChildControlReplay {
            approvals: self.clone(),
            shown: HashSet::new(),
            harness,
        }
    }

    pub(super) fn has_pending_for(&self, child: &str) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .values()
            .any(|request| request.child.as_deref() == Some(child))
    }

    pub(super) fn forward(
        &self,
        event: AgentEvent,
        harness: &str,
        child: &str,
        tx: &broadcast::Sender<AgentEvent>,
    ) -> bool {
        self.forward_with_options(event, harness, Some(child), Some(child), true, tx)
    }

    pub(super) fn forward_with_options(
        &self,
        event: AgentEvent,
        harness: &str,
        label_child: Option<&str>,
        status_child: Option<&str>,
        needs_approval_status: bool,
        tx: &broadcast::Sender<AgentEvent>,
    ) -> bool {
        let AgentEvent::Stream(StreamEvent::ControlRequest {
            request_id,
            request:
                ControlRequestInner::CanUseTool {
                    tool_name,
                    mut input,
                    agent_id,
                    ..
                },
        }) = event
        else {
            return false;
        };
        if let Some(label) = label_child
            && let Some(input) = input.as_object_mut()
        {
            input.insert("subagent_run_id".into(), label.into());
        }
        let mut pending = self.pending.lock().unwrap_or_else(|err| err.into_inner());
        if pending.contains_key(&request_id) {
            return true;
        }
        // A provider may reuse a completed JSON-RPC ID even on the same
        // connection. Every distinct host card has a fresh identity.
        let host_id = format!("subagent-approval-{}-{request_id}", uuid::Uuid::new_v4());
        let envelope = StreamEvent::ControlRequest {
            request: ControlRequestInner::CanUseTool {
                tool_name,
                tool_use_id: host_id.clone(),
                input,
                agent_id,
            },
            request_id: request_id.clone(),
        };
        pending.insert(
            request_id,
            PendingChildRequest {
                child: status_child.map(str::to_owned),
                needs_approval_status,
                host_id,
                envelope: envelope.clone(),
            },
        );
        if needs_approval_status && let Some(child) = status_child {
            Self::status(tx, harness, child, "needs_approval");
        }
        let _ = tx.send(AgentEvent::SubagentControl(envelope));
        true
    }

    /// The host put `request` to the user, which its tool name alone didn't
    /// tell when it was forwarded: its run waits until it is answered.
    pub(super) fn put_to_user(
        &self,
        request: &str,
        harness: &str,
        tx: &broadcast::Sender<AgentEvent>,
    ) {
        let mut pending = self.pending.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(request) = pending.get_mut(request)
            && !std::mem::replace(&mut request.needs_approval_status, true)
            && let Some(child) = request.child.as_deref()
        {
            Self::status(tx, harness, child, "needs_approval");
        }
    }

    pub(super) fn answered(
        &self,
        request: &str,
        harness: &str,
        tx: &broadcast::Sender<AgentEvent>,
    ) {
        let mut pending = self.pending.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(removed) = pending.remove(request) {
            let _ = tx.send(AgentEvent::SubagentControlResolved {
                tool_use_id: removed.host_id,
            });
            if removed.needs_approval_status
                && let Some(child) = removed.child
                && !pending.values().any(|other| {
                    other.needs_approval_status && other.child.as_deref() == Some(child.as_str())
                })
            {
                Self::status(tx, harness, &child, "running");
            }
        }
    }

    /// A dead provider cannot accept answers. Remove every one of its cards,
    /// including requests made after the launching parent turn ended.
    pub(super) fn closed(&self, tx: &broadcast::Sender<AgentEvent>) {
        let mut pending = self.pending.lock().unwrap_or_else(|err| err.into_inner());
        self.live.lock().unwrap_or_else(|e| e.into_inner()).clear();
        for (_, request) in pending.drain() {
            let _ = tx.send(AgentEvent::SubagentControlResolved {
                tool_use_id: request.host_id,
            });
        }
    }

    fn status(tx: &broadcast::Sender<AgentEvent>, harness: &str, child: &str, status: &str) {
        let _ = tx.send(AgentEvent::SubagentRun(SubagentRunUpdate {
            run_id: child.into(),
            harness: harness.into(),
            status: Some(status.into()),
            ..Default::default()
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn host_id(event: &AgentEvent) -> &str {
        let AgentEvent::SubagentControl(StreamEvent::ControlRequest {
            request: ControlRequestInner::CanUseTool { tool_use_id, .. },
            ..
        }) = event
        else {
            panic!("expected child control")
        };
        tool_use_id
    }

    #[test]
    fn restores_only_live_workers_with_their_latest_details_after_startup_or_lag() {
        let approvals = ChildApprovals::default();
        let (tx, _) = broadcast::channel(1);
        let mut run = SubagentRunUpdate {
            harness: "codex".into(),
            run_id: "a".into(),
            assignment: Some("Review".into()),
            status: Some("delegated".into()),
            ..Default::default()
        };
        approvals.emit_run(&tx, run.clone());
        let mut replay = approvals.replay("codex");
        assert!(matches!(&replay.reconcile(true)[..],[AgentEvent::SubagentRun(u)] if u == &run));
        run.assignment = None;
        run.status = Some("resumed".into());
        approvals.emit_run(&tx, run.clone());
        run.status = Some("running".into());
        approvals.emit_run(&tx, run.clone());
        assert!(replay.reconcile(false).is_empty());
        assert!(
            matches!(&replay.reconcile(true)[..],[AgentEvent::SubagentRun(u)] if u.status.as_deref()==Some("resumed") && u.assignment.as_deref()==Some("Review"))
        );
        run.status = Some("completed".into());
        approvals.emit_run(&tx, run);
        assert!(replay.reconcile(true).is_empty());
    }

    #[test]
    fn lagged_observer_recovers_requests_and_replies_exactly_once() {
        let approvals = ChildApprovals::default();
        let mut replay = approvals.replay("codex");
        let (tx, mut rx) = broadcast::channel(1);
        let request = AgentEvent::Stream(StreamEvent::ControlRequest {
            request_id: "7".into(),
            request: ControlRequestInner::CanUseTool {
                tool_name: "CodexCommandApproval".into(),
                tool_use_id: "provider-item".into(),
                input: json!({"command":"echo ok"}),
                agent_id: None,
            },
        });
        let force_lag = |rx: &mut broadcast::Receiver<AgentEvent>| {
            tx.send(AgentEvent::Stderr("noise".into())).unwrap();
            assert!(matches!(
                rx.try_recv(),
                Err(broadcast::error::TryRecvError::Lagged(_))
            ));
        };
        approvals.forward(request.clone(), "codex", "worker", &tx);
        force_lag(&mut rx);
        let recovered = replay.reconcile(true);
        assert!(
            matches!(&recovered[..], [AgentEvent::SubagentRun(run), AgentEvent::SubagentControl(StreamEvent::ControlRequest {
            request_id,request: ControlRequestInner::CanUseTool {input,..}
        })] if run.status.as_deref()==Some("needs_approval") && request_id=="7" && input["command"]=="echo ok" && input["subagent_run_id"]=="worker")
        );
        let first_card = host_id(&recovered[1]).to_owned();
        assert!(replay.reconcile(false).is_empty());
        approvals.answered("7", "codex", &tx);
        // Reuse of the provider's RPC ID between snapshots must retire the
        // old card and present the new prompt despite losing both signals.
        approvals.forward(request, "codex", "worker", &tx);
        force_lag(&mut rx);
        let next = replay.reconcile(true);
        assert!(
            matches!(&next[0], AgentEvent::SubagentControlResolved {tool_use_id} if tool_use_id==&first_card)
        );
        let second_card = host_id(&next[2]).to_owned();
        assert_ne!(first_card, second_card);
        approvals.closed(&tx);
        force_lag(&mut rx);
        assert!(
            matches!(&replay.reconcile(true)[..], [AgentEvent::SubagentControlResolved {tool_use_id}] if tool_use_id==&second_card)
        );
        assert!(replay.finish().is_empty());
    }

    #[test]
    fn a_request_put_to_the_user_marks_its_run_until_it_is_answered() {
        let approvals = ChildApprovals::default();
        let (tx, mut rx) = broadcast::channel(8);
        let request = AgentEvent::Stream(StreamEvent::ControlRequest {
            request_id: "7".into(),
            request: ControlRequestInner::CanUseTool {
                tool_name: "Bash".into(),
                tool_use_id: "t".into(),
                input: json!({}),
                agent_id: None,
            },
        });
        approvals.forward_with_options(request, "claude", Some("w"), Some("w"), false, &tx);
        // Twice, and once for a request that isn't there: said once.
        for id in ["7", "7", "8"] {
            approvals.put_to_user(id, "claude", &tx);
        }
        approvals.answered("7", "claude", &tx);
        let statuses: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|event| match event {
                AgentEvent::SubagentRun(run) => run.status,
                _ => None,
            })
            .collect();
        assert_eq!(statuses, ["needs_approval", "running"]);
    }

    #[test]
    fn respawned_provider_reusing_rpc_id_cannot_resolve_a_new_prompt_from_a_stale_card() {
        let first = ChildApprovals::default();
        let replacement = ChildApprovals::default();
        let (tx, mut rx) = broadcast::channel(4);
        let envelope = AgentEvent::Stream(StreamEvent::ControlRequest {
            request_id: "4".into(),
            request: ControlRequestInner::CanUseTool {
                tool_use_id: "t".into(),
                tool_name: "CodexCommandApproval".into(),
                input: json!({}),
                agent_id: None,
            },
        });
        first.forward(envelope.clone(), "codex", "child", &tx);
        let mut first_replay = first.replay("codex");
        let first_id = host_id(&first_replay.reconcile(false)[0]).to_owned();
        replacement.forward(envelope, "codex", "child", &tx);
        let mut replacement_replay = replacement.replay("codex");
        assert_ne!(first_id, host_id(&replacement_replay.reconcile(false)[0]));
        while rx.try_recv().is_ok() {}
        first.closed(&tx);
        let AgentEvent::SubagentControlResolved { tool_use_id } = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(tool_use_id, first_id);
        first.answered("4", "codex", &tx);
        assert!(rx.try_recv().is_err());
    }
}
