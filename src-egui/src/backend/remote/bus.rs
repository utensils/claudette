//! The outbound event bus for "Share this machine".
//!
//! While sharing is on, local activity is re-broadcast to paired clients as
//! `{"event", "payload"}` envelopes. The event names and payload shapes are
//! the wire contract that desktop and mobile clients read. While
//! sharing is off every `publish` is one uncontended lock and a `None`.

use std::sync::RwLock;

use serde_json::{Value, json};
use tokio::sync::broadcast;

/// Capacity of the outbound bus. Matches the standalone server.
pub const CAPACITY: usize = 4096;

/// `claudette::child_run`'s wire event name (`CHILD_RUN_UPDATED_EVENT`).
pub const CHILD_RUN_UPDATED_EVENT: &str = "child-run-updated";

static BUS: RwLock<Option<broadcast::Sender<Value>>> = RwLock::new(None);

/// Start forwarding; returns the sender paired connections subscribe to.
pub fn open() -> broadcast::Sender<Value> {
    let tx = broadcast::channel(CAPACITY).0;
    if let Ok(mut bus) = BUS.write() {
        *bus = Some(tx.clone());
    }
    tx
}

/// Stop forwarding (sharing stopped).
pub fn close() {
    if let Ok(mut bus) = BUS.write() {
        *bus = None;
    }
}

/// Whether anything is listening (sharing is on).
pub fn is_open() -> bool {
    BUS.read().map(|b| b.is_some()).unwrap_or(false)
}

/// Publish one local event; dropped when sharing is off, when the payload
/// came from another machine, or when nobody is connected.
pub fn publish(name: &str, payload: Value) {
    let Ok(bus) = BUS.read() else { return };
    let Some(tx) = bus.as_ref() else { return };
    if tx.receiver_count() == 0 {
        return;
    }
    if let Some(envelope) = outbound_envelope(name, payload) {
        let _ = tx.send(envelope);
    }
}

// Remote Control is a local composer action. Never mirror the CLI's
// connection credentials or bridge diagnostics to a paired machine.
fn private_control(event: &claudette::agent::AgentEvent) -> bool {
    use claudette::agent::{AgentEvent, StreamEvent};
    match event {
        AgentEvent::Stream(StreamEvent::ControlResponse { response }) => {
            response.request_id.starts_with("claudette-remote-control-")
        }
        AgentEvent::Stream(StreamEvent::System { subtype, .. }) => subtype == "bridge_state",
        _ => false,
    }
}

/// `agent-stream` for one core agent event (`AgentStreamPayload`).
pub fn agent_stream(
    workspace_id: &str,
    chat_session_id: &str,
    event: &claudette::agent::AgentEvent,
) {
    if !is_open() || private_control(event) {
        return;
    }
    let Ok(event) = serde_json::to_value(event) else {
        return;
    };
    publish(
        "agent-stream",
        json!({
            "workspace_id": workspace_id,
            "chat_session_id": chat_session_id,
            "event": event,
        }),
    );
}

/// The envelope for a local event, or `None` when it shouldn't leave this
/// machine.
///
/// Events that arrived *from* another machine carry `remote_connection_id`
/// and are dropped, so two machines paired with each other never loop.
pub fn outbound_envelope(name: &str, mut payload: Value) -> Option<Value> {
    if payload.get("remote_connection_id").is_some() {
        return None;
    }
    // The mobile client reads `session_id` on agent-stream; the desktop
    // reads `chat_session_id`.
    if name == "agent-stream"
        && let Some(obj) = payload.as_object_mut()
        && let Some(id) = obj.get("chat_session_id").cloned()
    {
        obj.entry("session_id").or_insert(id);
    }
    if name == claudette::process_watch::EVENT_NAME {
        claudette::process_watch::redact_for_remote(&mut payload);
    }
    if name == CHILD_RUN_UPDATED_EVENT {
        claudette::child_run::remote::redact_for_remote(&mut payload);
    }
    Some(json!({ "event": name, "payload": payload }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::agent::{AgentEvent, parse_stream_line};

    #[test]
    fn remote_control_links_stay_local_even_during_a_shared_turn() {
        let private =
            |line: &str| private_control(&AgentEvent::Stream(parse_stream_line(line).unwrap()));
        assert!(private(
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"claudette-remote-control-abc","response":{"connect_url":"https://example.test/?bridge=secret"}}}"#
        ));
        assert!(private(
            r#"{"type":"system","subtype":"bridge_state","state":"connected"}"#
        ));
        assert!(!private(
            r#"{"type":"system","subtype":"init","session_id":"s"}"#
        ));
        assert!(!private(r#"{"type":"result","subtype":"success"}"#));
    }
}
