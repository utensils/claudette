//! Inbox (A1) on the headless server: arms for the methods this area declares
//! (`claudette::model::capabilities::inbox`) with the server among their
//! hosts. Only this area's work edits this file.
//!
//! The feed itself is built by [`claudette::ops::inbox`]; this file copies
//! the server's agent map into its host-neutral shape and runs the change
//! watcher. The watcher starts with the first `get_inbox` call (a client
//! always fetches the feed before it listens for changes) and stops when
//! the server's state is dropped.

use std::sync::{Arc, Mutex, Weak};

use claudette::ops::inbox::{
    self, ChangeDetector, INBOX_CHANGED_EVENT, InboxTracker, LivePending, LiveSession,
};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::ws::ServerState;

/// Serve `method` if this area owns it on this host; `None` otherwise.
pub(super) async fn dispatch(
    state: &Arc<ServerState>,
    method: &str,
    params: &Value,
) -> Option<Result<Value, String>> {
    match method {
        "get_inbox" => Some(get_inbox(state, params).await),
        _ => None,
    }
}

async fn get_inbox(state: &Arc<ServerState>, params: &Value) -> Result<Value, String> {
    let tracker = tracker_for(state);
    let live = live_sessions(state, true).await;
    let db_path = state.db_path.clone();
    let params = params.clone();
    tokio::task::spawn_blocking(move || inbox::get_inbox(&db_path, &live, &tracker, &params))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// The server's agent map in the feed's host-neutral shape. Copied under
/// the read lock, which is released before anything else happens.
/// `with_input: false` leaves tool inputs out (change detection needs ids).
///
/// A prompt is listed only while an agent process can still receive its
/// answer: the session has its persistent CLI, or a turn is running.
/// (Every path that drops the CLI here also clears `active_pid`, so in
/// practice this is "has its CLI"; the pid lets tests stand in for a
/// process they cannot start.) Without either, answering fails with
/// `Agent session is not active`, so the item would be a ghost.
async fn live_sessions(state: &ServerState, with_input: bool) -> Vec<LiveSession> {
    let agents = state.agents.read().await;
    agents
        .iter()
        .map(|(chat_session_id, agent)| LiveSession {
            chat_session_id: chat_session_id.clone(),
            workspace_id: agent.workspace_id.clone(),
            running: agent.active_pid.is_some(),
            pending: agent
                .pending_permissions
                .iter()
                .filter(|_| agent.persistent_session.is_some() || agent.active_pid.is_some())
                .map(|(tool_use_id, p)| LivePending {
                    tool_use_id: tool_use_id.clone(),
                    tool_name: p.tool_name.clone(),
                    input: if with_input {
                        p.original_input.clone()
                    } else {
                        Value::Null
                    },
                })
                .collect(),
        })
        .collect()
}

/// One tracker and watcher per server state. A process normally has one;
/// tests make many, so entries for dropped states are pruned.
static TRACKERS: Mutex<Vec<(Weak<ServerState>, Arc<InboxTracker>)>> = Mutex::new(Vec::new());

/// The tracker for `state`, starting its watcher on first use.
fn tracker_for(state: &Arc<ServerState>) -> Arc<InboxTracker> {
    let mut trackers = TRACKERS.lock().unwrap_or_else(|e| e.into_inner());
    trackers.retain(|(weak, _)| weak.strong_count() > 0);
    if let Some((_, tracker)) = trackers
        .iter()
        .find(|(weak, _)| weak.as_ptr() == Arc::as_ptr(state))
    {
        return Arc::clone(tracker);
    }
    let tracker = Arc::new(InboxTracker::new());
    trackers.push((Arc::downgrade(state), Arc::clone(&tracker)));
    tokio::spawn(watch(Arc::downgrade(state), Arc::clone(&tracker)));
    tracker
}

/// Sample the agent map every [`inbox::POLL_INTERVAL`] and emit
/// [`INBOX_CHANGED_EVENT`] for each workspace whose feed changed; read
/// `agent-stream` events for running agents' latest tools.
async fn watch(state: Weak<ServerState>, tracker: Arc<InboxTracker>) {
    let Some(mut events) = state.upgrade().map(|s| s.events.subscribe()) else {
        return;
    };
    let mut ticks = tokio::time::interval(inbox::POLL_INTERVAL);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut detector = ChangeDetector::new();
    loop {
        tokio::select! {
            _ = ticks.tick() => {
                let Some(state) = state.upgrade() else { return };
                let live = live_sessions(&state, false).await;
                tracker.observe(&live, inbox::now_ms());
                for workspace_id in detector.sample(&live) {
                    state.emit(json!({
                        "event": INBOX_CHANGED_EVENT,
                        "payload": inbox::changed_payload(&workspace_id),
                    }));
                }
            }
            event = events.recv() => match event {
                Ok(envelope) => {
                    if envelope.get("event").and_then(Value::as_str) == Some("agent-stream")
                        && let Some(payload) = envelope.get("payload")
                    {
                        tracker.observe_stream_payload(payload);
                    }
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
        }
    }
}
