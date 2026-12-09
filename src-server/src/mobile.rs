//! Mobile-facing RPC methods on the headless server.
//!
//! [`crate::handler::dispatch`] reaches this module through one guard arm
//! for every name in [`MOBILE_METHODS`], so a new mobile method is added
//! here (and to that list, and to the remote role and scope tables) without
//! editing `handler.rs`. Shared logic belongs in the `claudette` crate
//! (`src/ops/`), so the desktop host's twin (`src-tauri/src/mobile_rpc.rs`)
//! serves the same method the same way.
//!
//! The handshake contract, including how a client reads a host that
//! predates it, is documented in [`claudette::model::capabilities`].

use std::sync::Arc;

use claudette::model::capabilities::{self, HostKind, MOBILE_METHODS};
use claudette::rpc::Capabilities;

use crate::ws::ServerState;

/// Wire-protocol name in this server's `capabilities` reply.
pub const PROTOCOL_NAME: &str = "claudette-ws";
/// This server's wire-format version.
pub const PROTOCOL_VERSION: u32 = 1;

/// The methods [`crate::handler::dispatch`] serves itself, advertised in
/// `capabilities` alongside [`MOBILE_METHODS`]. A test
/// (`tests/remote_method_coverage.rs`) keeps it equal to the handler's
/// arms.
pub const HANDLER_METHODS: &[&str] = &[
    "load_initial_data",
    "load_chat_history",
    "load_completed_turns",
    "get_chat_snapshot",
    "send_chat_message",
    "steer_queued_chat_message",
    "submit_agent_answer",
    "submit_plan_approval",
    "submit_agent_approval",
    "stop_agent",
    "list_session_additional_dirs",
    "add_session_additional_dir",
    "remove_session_additional_dir",
    "clear_session_additional_dirs",
    "reset_agent_session",
    "list_repositories",
    "list_workspaces",
    "create_workspace",
    "archive_workspace",
    "clear_attention",
    "read_plan_file",
    "restore_workspace",
    "load_diff_files",
    "load_file_diff",
    "load_commit_file_diff",
    "spawn_pty",
    "write_pty",
    "resize_pty",
    "close_pty",
    "get_app_setting",
    "set_app_setting",
    "list_chat_sessions",
    "get_subagent_runs",
    "resolve_subagent_model",
    "stop_agent_background_task",
    "list_child_runs",
    "request_child_run_stop",
    "get_chat_session",
    "create_chat_session",
    "rename_chat_session",
    "archive_chat_session",
    "refresh_claude_flags",
];

/// Whether `method` is served here rather than by the handler's own arms.
pub fn handles(method: &str) -> bool {
    MOBILE_METHODS.contains(&method)
}

/// Serve one mobile method. Only called for names [`handles`] accepts.
pub async fn dispatch(
    _state: &Arc<ServerState>,
    method: &str,
    _params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    match method {
        "capabilities" => serde_json::to_value(capabilities_reply()).map_err(|e| e.to_string()),
        _ => Err(format!("Unknown method: {method}")),
    }
}

/// This server's `capabilities` reply.
pub fn capabilities_reply() -> Capabilities {
    let methods: Vec<&str> = HANDLER_METHODS
        .iter()
        .chain(MOBILE_METHODS)
        .copied()
        .collect();
    capabilities::reply(
        HostKind::Server,
        PROTOCOL_NAME,
        PROTOCOL_VERSION,
        env!("CARGO_PKG_VERSION"),
        &methods,
    )
}
