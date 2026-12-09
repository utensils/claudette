//! The `claudette` entry every harness is handed in its MCP config: how to
//! launch the stdio server (`<app> --agent-mcp`) and the env it needs.
//!
//! The app builds it here and merges it into the Claude Code
//! `--mcp-config` JSON; Codex and ACP translate that JSON in turn
//! (`codex_app_server`, `acp::protocol`). The stdio child reads the env back
//! with [`super::server::ServerConfig::from_lookup`].

use serde_json::{Value, json};

use super::bridge::BridgeHandle;
use super::server::{
    ENV_DOCUMENTS_ENABLED, ENV_INTERACTION_ENABLED, ENV_SOCKET_ADDR, ENV_TOKEN, SERVER_NAME,
};

/// Which optional tool groups the child lists. The child has no database,
/// so these travel in its env; the parent checks again on every call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServerFeatures {
    /// The experimental interaction tools (`ask_user`, ...).
    pub interaction: bool,
    /// The `doc_*` tools: `documents::settings::documents_enabled` at launch.
    pub documents: bool,
}

fn flag(on: bool) -> &'static str {
    // Strings, not booleans: the ACP translation drops non-string env values.
    if on { "true" } else { "false" }
}

/// The stdio server entry for `exe`.
pub fn server_entry(exe: &str, handle: &BridgeHandle, features: ServerFeatures) -> Value {
    json!({
        "type": "stdio",
        "command": exe,
        "args": ["--agent-mcp"],
        "env": {
            ENV_SOCKET_ADDR: handle.socket_addr,
            ENV_TOKEN: handle.token,
            ENV_INTERACTION_ENABLED: flag(features.interaction),
            ENV_DOCUMENTS_ENABLED: flag(features.documents),
        }
    })
}

/// Merge `entry` into a Claude Code `--mcp-config` JSON (or a new one) under
/// [`SERVER_NAME`], replacing any user server of that name.
pub fn merge_into_mcp_config(base: Option<&str>, entry: Value) -> Result<String, String> {
    let mut wrapper: Value = match base {
        Some(s) => serde_json::from_str(s).map_err(|e| format!("parse mcp_config: {e}"))?,
        None => json!({ "mcpServers": {} }),
    };
    let servers = wrapper
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "mcp_config missing `mcpServers` object".to_string())?;
    servers.insert(SERVER_NAME.to_string(), entry);
    Ok(wrapper.to_string())
}
