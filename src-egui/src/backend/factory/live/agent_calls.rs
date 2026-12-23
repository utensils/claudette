//! The D34 caller hint for sends and stops that reach the agent through the
//! UI thread.
//!
//! On the desktop app, an IPC `send_chat_message` / `stop_agent` carrying
//! `caller_session_id` (set by the CLI inside an agent's shell) runs inside
//! [`super::orchestrator::not_the_owner`], so it neither releases nor starts
//! a hold on the lead's wakes. Here those calls hop through the UI thread
//! before the backend runs them, which drops the task-local scope, so the
//! IPC handler reads the hint once ([`from_an_agent`]) and the call carries
//! it explicitly: `UiCall::SendMessage` / `StopAgent { from_agent }`, a
//! queued prompt's `from_agent`, then `Command::SendMessage` / `StopTurn`.

/// Whether an IPC call's params carry the agent-shell caller hint.
pub(crate) fn from_an_agent(params: &serde_json::Value) -> bool {
    params
        .get(super::ipc::CALLER_PARAM)
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caller_hint_is_a_non_empty_caller_session_id() {
        use serde_json::json;
        assert!(from_an_agent(&json!({ "caller_session_id": "s" })));
        assert!(!from_an_agent(&json!({ "caller_session_id": "  " })));
        assert!(!from_an_agent(&json!({})));
    }
}
