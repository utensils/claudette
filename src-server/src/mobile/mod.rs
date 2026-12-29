//! Mobile-facing RPC methods on the headless server.
//!
//! [`crate::handler::dispatch`] reaches this module through one guard arm
//! for every mobile method ([`capabilities::is_mobile_method`]). The
//! handshake is served here; every other method is served by its feature
//! area's file ([`inbox`], [`changes`], [`usage`], [`factories`]), so work
//! in one area edits only its own file, never `handler.rs` or another
//! area. Shared logic belongs in the `claudette` crate (`src/ops/`), so the
//! desktop host's twin (`src-tauri/src/mobile_rpc/`) serves the same method
//! the same way.
//!
//! Methods, roles, scopes and features are declared per area in
//! [`claudette::model::capabilities`], which also documents the handshake
//! contract and the checklist for adding a method.

use std::sync::Arc;

use claudette::model::capabilities::{self, HostKind};
use claudette::rpc::Capabilities;
use serde_json::Value;

use crate::ws::ServerState;

mod changes;
mod factories;
mod inbox;
mod usage;

/// Wire-protocol name in this server's `capabilities` reply.
pub const PROTOCOL_NAME: &str = "claudette-ws";
/// This server's wire-format version.
pub const PROTOCOL_VERSION: u32 = 1;

/// The methods [`crate::handler::dispatch`] serves itself, advertised in
/// `capabilities` alongside this host's mobile methods. A test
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
    "workspace_code_head",
    "allow_workspace_code",
];

/// Whether `method` is served here rather than by the handler's own arms.
pub fn handles(method: &str) -> bool {
    capabilities::is_mobile_method(method)
}

/// Serve one mobile method. Only called for names [`handles`] accepts.
pub async fn dispatch(
    state: &Arc<ServerState>,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    match method {
        "capabilities" => serde_json::to_value(capabilities_reply()).map_err(|e| e.to_string()),
        _ => areas(state, method, &params)
            .await
            .unwrap_or_else(|| Err(format!("Unknown method: {method}"))),
    }
}

/// Ask each area in turn; `None` when no area on this host serves `method`.
async fn areas(
    state: &Arc<ServerState>,
    method: &str,
    params: &Value,
) -> Option<Result<Value, String>> {
    if let Some(result) = inbox::dispatch(state, method, params).await {
        return Some(result);
    }
    if let Some(result) = changes::dispatch(state, method, params).await {
        return Some(result);
    }
    if let Some(result) = usage::dispatch(state, method, params).await {
        return Some(result);
    }
    factories::dispatch(state, method, params).await
}

/// This server's `capabilities` reply.
pub fn capabilities_reply() -> Capabilities {
    let mobile = capabilities::mobile_methods(HostKind::Server);
    let methods: Vec<&str> = HANDLER_METHODS.iter().copied().chain(mobile).collect();
    capabilities::reply(
        HostKind::Server,
        PROTOCOL_NAME,
        PROTOCOL_VERSION,
        env!("CARGO_PKG_VERSION"),
        &methods,
    )
}
