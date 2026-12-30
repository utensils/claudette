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
    ENV_APP_CHAT_MODE, ENV_DOCUMENTS_ENABLED, ENV_INTERACTION_ENABLED, ENV_RICH_BLOCKS_ENABLED,
    ENV_SOCKET_ADDR, ENV_TOKEN, SERVER_NAME,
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

/// Mark whether the child serves the `claudette://rich-blocks` resource
/// ([`crate::agent_mcp::rich_blocks_enabled`] at launch). An entry without the
/// mark reads as off. Kept apart from [`ServerFeatures`] so the struct's
/// existing literal call sites stay as they are.
pub fn set_rich_blocks(entry: &mut Value, enabled: bool) {
    if let Some(env) = entry.get_mut("env").and_then(Value::as_object_mut) {
        env.insert(ENV_RICH_BLOCKS_ENABLED.to_string(), json!(flag(enabled)));
    }
}

/// Mark whether the child runs in Claudette Chat (app-chat) mode, exposing
/// app-level `claudette_*` configuration and orchestration tools via the
/// bridge instead of workspace tools. An entry without the mark reads as off.
pub fn set_app_chat(entry: &mut Value, enabled: bool) {
    if let Some(env) = entry.get_mut("env").and_then(Value::as_object_mut) {
        env.insert(ENV_APP_CHAT_MODE.to_string(), json!(flag(enabled)));
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_mcp::server::ServerConfig;

    fn entry(rich_blocks: Option<bool>) -> Value {
        let handle = BridgeHandle {
            socket_addr: "/tmp/s.sock".into(),
            token: "t".into(),
            hook_token: "h".into(),
        };
        let mut entry = server_entry("/app", &handle, ServerFeatures::default());
        if let Some(on) = rich_blocks {
            set_rich_blocks(&mut entry, on);
        }
        entry
    }

    fn child_sees(entry: &Value) -> bool {
        ServerConfig::from_lookup(|k| entry["env"][k].as_str().map(String::from))
            .unwrap()
            .rich_blocks_enabled
    }

    #[test]
    fn rich_blocks_mark_reaches_the_child_config() {
        assert!(child_sees(&entry(Some(true))));
        assert!(!child_sees(&entry(Some(false))));
        assert!(!child_sees(&entry(None)));
    }

    /// Codex and ACP translate the Claude `--mcp-config`; both must carry the
    /// mark through to the child's env.
    #[test]
    fn rich_blocks_mark_survives_codex_and_acp_translation() {
        let config = merge_into_mcp_config(None, entry(Some(true))).unwrap();

        let acp = crate::agent::acp::protocol::acp_mcp_servers_from_claude_config(Some(&config));
        let claudette = acp.iter().find(|s| s["name"] == SERVER_NAME).unwrap();
        assert!(
            claudette["env"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["name"] == ENV_RICH_BLOCKS_ENABLED && e["value"] == "true")
        );

        let codex = crate::agent::codex_app_server::build_thread_start_request(
            1,
            crate::agent::codex_app_server::CodexThreadRequestParams {
                model: None,
                cwd: std::path::Path::new("/tmp/work"),
                permission_level: crate::agent::codex_app_server::CodexPermissionLevel::Readonly,
                fast_mode: false,
                reasoning_effort: None,
                custom_instructions: None,
                mcp_config: Some(&config),
                agent_identity: None,
            },
        );
        let value = serde_json::to_value(&codex).unwrap();
        assert_eq!(
            value["params"]["config"]["mcp_servers"][SERVER_NAME]["env"][ENV_RICH_BLOCKS_ENABLED],
            "true"
        );
    }

    fn app_chat_entry(enabled: Option<bool>) -> Value {
        let handle = BridgeHandle {
            socket_addr: "/tmp/s.sock".into(),
            token: "t".into(),
            hook_token: "h".into(),
        };
        let mut entry = server_entry("/app", &handle, ServerFeatures::default());
        if let Some(on) = enabled {
            set_app_chat(&mut entry, on);
        }
        entry
    }

    #[test]
    fn app_chat_mark_reaches_the_child_config() {
        let sees = |entry: &Value| {
            ServerConfig::from_lookup(|k| entry["env"][k].as_str().map(String::from))
                .unwrap()
                .app_chat_mode
        };
        assert!(sees(&app_chat_entry(Some(true))));
        assert!(!sees(&app_chat_entry(Some(false))));
        assert!(!sees(&app_chat_entry(None)));
    }

    /// Codex and ACP translate the Claude `--mcp-config`; both must carry the
    /// app-chat mode env flag through to the child.
    #[test]
    fn app_chat_mark_survives_codex_and_acp_translation() {
        let config = merge_into_mcp_config(None, app_chat_entry(Some(true))).unwrap();

        let acp = crate::agent::acp::protocol::acp_mcp_servers_from_claude_config(Some(&config));
        let claudette = acp.iter().find(|s| s["name"] == SERVER_NAME).unwrap();
        assert!(
            claudette["env"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["name"] == ENV_APP_CHAT_MODE && e["value"] == "true")
        );

        let codex = crate::agent::codex_app_server::build_thread_start_request(
            1,
            crate::agent::codex_app_server::CodexThreadRequestParams {
                model: None,
                cwd: std::path::Path::new("/tmp/work"),
                permission_level: crate::agent::codex_app_server::CodexPermissionLevel::Readonly,
                fast_mode: false,
                reasoning_effort: None,
                custom_instructions: None,
                mcp_config: Some(&config),
                agent_identity: None,
            },
        );
        let value = serde_json::to_value(&codex).unwrap();
        assert_eq!(
            value["params"]["config"]["mcp_servers"][SERVER_NAME]["env"][ENV_APP_CHAT_MODE],
            "true"
        );
    }
}
