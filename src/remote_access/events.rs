//! Which server-pushed events each role receives.
//!
//! Every event a host forwards to paired devices goes through
//! [`may_receive`] before it is sent. Events not listed here reach Owners
//! only, so a new event is never shown to a lower role by accident.

use super::Role;

/// Every forwarded event below Owner and the lowest role that receives it.
pub const REMOTE_EVENTS: &[(&str, Role)] = &[
    // Viewer: chat, agent, and workspace activity.
    ("agent-stream", Role::Viewer),
    ("agent-permission-prompt", Role::Viewer),
    ("agent-background-task", Role::Viewer),
    ("agent-task-output", Role::Viewer),
    ("agent-attachment-created", Role::Viewer),
    ("agent-conclusion-created", Role::Viewer),
    ("subagent-run-updated", Role::Viewer),
    ("subagent-control-resolved", Role::Viewer),
    ("subagent-runs-invalidated", Role::Viewer),
    // argv stripped before forwarding.
    (crate::process_watch::EVENT_NAME, Role::Viewer),
    // Reduced to the program name, log path dropped, before forwarding.
    ("child-run-updated", Role::Viewer),
    ("checkpoint-created", Role::Viewer),
    ("chat-turn-started", Role::Viewer),
    ("chat-turn-settings", Role::Viewer),
    ("chat-system-message", Role::Viewer),
    ("chat-session-created", Role::Viewer),
    ("chat-session-archived", Role::Viewer),
    ("session-renamed", Role::Viewer),
    ("workspace-renamed", Role::Viewer),
    ("workspaces-changed", Role::Viewer),
    // A workspace's pull request link, which `load_initial_data` returns too.
    ("workspace-scm-link-updated", Role::Viewer),
    // Plugin name and timing only, never the resolved environment.
    ("workspace_env_progress", Role::Viewer),
    ("workflow-activity-status", Role::Viewer),
    (crate::transport::EVENTS_DROPPED_EVENT, Role::Viewer),
    // `{"workspace_id"}` only: "refetch `get_inbox`".
    (crate::ops::inbox::INBOX_CHANGED_EVENT, Role::Viewer),
    // The factory board's refresh signal (`{factory_id}`); the same role as
    // the factory reads it prompts.
    ("factory-updated", Role::Viewer),
    // Who is viewing, typing or in a terminal, per workspace (#1127).
    // Names and flags only, never terminal content.
    (crate::presence::PRESENCE_EVENT, Role::Viewer),
    // Operator: terminal output, from any terminal on the machine
    // (including the local user's own).
    ("pty-output", Role::Operator),
    ("pty-exit", Role::Operator),
];

/// The lowest role that receives `event`. Unlisted events are Owner-only.
pub fn required_role(event: &str) -> Role {
    REMOTE_EVENTS
        .iter()
        .find(|(name, _)| *name == event)
        .map_or(Role::Owner, |(_, role)| *role)
}

/// Whether a caller holding `role` may receive the `{"event", "payload"}`
/// envelope `envelope`. An envelope without an event name is Owner-only.
pub fn may_receive(role: Role, envelope: &serde_json::Value) -> bool {
    let event = envelope.get("event").and_then(|e| e.as_str()).unwrap_or("");
    role >= required_role(event)
}

/// Events a transport may drop when a guest falls behind without telling
/// it to resync: each one is superseded by the next (presence is reported
/// again within seconds), so losing one costs nothing.
pub fn is_droppable(envelope: &serde_json::Value) -> bool {
    envelope.get("event").and_then(|e| e.as_str()) == Some(crate::presence::PRESENCE_EVENT)
}
