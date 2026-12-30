pub mod attachments;
pub(crate) mod background_stop;
pub mod checkpoint;
pub mod child_processes;
pub(crate) mod child_runs;
pub mod conclusions;
pub mod interaction;
pub mod lifecycle;
mod model_switch;
mod naming;
pub mod remote_control;
pub(crate) mod review_posts;
pub mod send;
pub mod session;
pub(crate) mod session_end;
pub(crate) mod subagents;
pub(crate) mod turn_settings;

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use claudette::db::Database;
use claudette::env::WorkspaceEnv;
use claudette::git;

use crate::agent_mcp_sink::ChatBridgeSink;
use claudette::agent::AgentEvent;
use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::agent_mcp::bridge::{BridgeHandle, McpBridgeSession};
use claudette::agent_mcp::launch::{self, ServerFeatures};

/// Frontend-facing input for a file attachment (base64-encoded).
#[derive(Clone, Deserialize)]
pub struct AttachmentInput {
    pub filename: String,
    pub media_type: String,
    pub data_base64: String,
    pub text_content: Option<String>,
}

/// Frontend-facing response for a stored attachment (base64-encoded data).
#[derive(Clone, Serialize)]
pub struct AttachmentResponse {
    pub id: String,
    pub message_id: String,
    pub filename: String,
    pub media_type: String,
    pub data_base64: String,
    pub text_content: Option<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub size_bytes: i64,
    /// `"user"` for composer-supplied attachments, `"agent"` for ones the
    /// agent delivered via `mcp__claudette__send_to_user`. The frontend
    /// uses this to re-route agent attachments under the assistant message
    /// instead of the user message they were FK-anchored to. Without this
    /// on reload, persisted agent attachments display as "from you".
    pub origin: claudette::model::AttachmentOrigin,
    pub tool_use_id: Option<String>,
}

/// Paginated response returned by [`super::send::load_chat_history_page`].
/// Bundles the message page with its attachments so the frontend needs only
/// one IPC round-trip per page instead of two.
#[derive(Serialize)]
pub struct ChatHistoryPage {
    pub messages: Vec<claudette::model::ChatMessage>,
    pub attachments: Vec<AttachmentResponse>,
    pub has_more: bool,
    pub total_count: i64,
}

#[derive(Clone, Serialize)]
pub(crate) struct AgentStreamPayload {
    pub workspace_id: String,
    pub chat_session_id: String,
    pub event: AgentEvent,
}

/// How long to wait between emitting `agent-permission-prompt` and firing the
/// attention system notification. This is the window in which the webview
/// picks up the event, runs the Zustand setter, and paints the question/plan
/// card. 300ms is a compromise: long enough to cover typical React render
/// plus a macOS window-show animation (when the user had the window hidden),
/// short enough that the notification still feels tied to the trigger.
pub(crate) const ATTENTION_NOTIFY_DELAY_MS: u64 = 300;

/// Build a fresh bridge for a workspace and return an `mcp_config` JSON with
/// the synthetic `claudette` MCP server entry merged in. The Claude CLI will
/// spawn `claudette-tauri --agent-mcp` as a stdio child of itself and pass it
/// the per-session socket address + token via env vars; the grandchild then
/// connects back to the parent over the local socket.
pub(crate) async fn start_bridge_and_inject_mcp(
    app: &AppHandle,
    db_path: &std::path::Path,
    workspace_id: &str,
    chat_session_id: &str,
    harness: AgentBackendRuntimeHarness,
    base_mcp_config: Option<String>,
    interaction_enabled: bool,
) -> Result<(Arc<McpBridgeSession>, Option<String>, i64), String> {
    let (bridge, generation) =
        start_chat_bridge(app, db_path, workspace_id, chat_session_id, harness).await?;
    let merged = bridge_mcp_config(
        db_path,
        base_mcp_config,
        bridge.handle(),
        interaction_enabled,
    )?;
    Ok((bridge, merged, generation))
}

/// The `--mcp-config` for a new bridge, with the feature gates read from the
/// settings now.
fn bridge_mcp_config(
    db_path: &std::path::Path,
    base_mcp_config: Option<String>,
    handle: &BridgeHandle,
    interaction_enabled: bool,
) -> Result<Option<String>, String> {
    let db = Database::open(db_path).ok();
    // The doc tools are listed only when documents are enabled now (D18
    // availability included); the sink re-checks on every call.
    let documents = db
        .as_ref()
        .is_some_and(claudette::documents::settings::documents_enabled);
    let features = ServerFeatures {
        interaction: interaction_enabled,
        documents,
    };
    // The `claudette://rich-blocks` resource follows the same setting as the
    // rich blocks nudge, including its default (on) when the setting can't
    // be read.
    let rich_blocks = db
        .as_ref()
        .is_none_or(claudette::agent_mcp::rich_blocks_enabled);
    inject_claudette_mcp_entry(base_mcp_config, handle, features, rich_blocks)
}

pub(crate) async fn start_chat_bridge(
    app: &AppHandle,
    db_path: &std::path::Path,
    workspace_id: &str,
    chat_session_id: &str,
    harness: AgentBackendRuntimeHarness,
) -> Result<(Arc<McpBridgeSession>, i64), String> {
    let generation = Database::open(db_path)
        .and_then(|db| db.begin_subagent_generation(chat_session_id))
        .map_err(|e| e.to_string())?;
    let _ = app.emit(
        "subagent-runs-invalidated",
        serde_json::json!({"session_id":chat_session_id}),
    );
    let sink = Arc::new(ChatBridgeSink {
        generation,
        app: app.clone(),
        db_path: db_path.to_path_buf(),
        workspace_id: workspace_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
        harness,
    });
    Ok((Arc::new(McpBridgeSession::start(sink).await?), generation))
}

pub(crate) fn build_agent_hook_bridge(
    bridge: &McpBridgeSession,
) -> Result<claudette::agent::AgentHookBridge, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("current_exe: {e}"))?
        .to_string_lossy()
        .to_string();
    let command = format!("{} --agent-hook", shell_quote(&exe));
    Ok(claudette::agent::AgentHookBridge::new(
        command,
        bridge.handle(),
    ))
}

fn shell_quote(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_' | '-' | ':'))
    {
        value.to_string()
    } else if cfg!(windows) {
        windows_command_arg_quote(value)
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

fn windows_command_arg_quote(value: &str) -> String {
    let mut quoted = String::from("\"");
    let mut backslashes = 0;

    for ch in value.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                quoted.push(ch);
            }
        }
    }

    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

/// Merge the `claudette` stdio entry (socket, token and the feature gates
/// the grandchild reads from its env, since it has no DB access) into the
/// `--mcp-config` JSON. The entry shape lives in `claudette::agent_mcp::launch`
/// so the per-harness tests launch exactly what the app hands over.
fn inject_claudette_mcp_entry(
    base: Option<String>,
    handle: &BridgeHandle,
    features: ServerFeatures,
    rich_blocks: bool,
) -> Result<Option<String>, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("current_exe: {e}"))?
        .to_string_lossy()
        .to_string();
    let mut entry = launch::server_entry(&exe, handle, features);
    launch::set_rich_blocks(&mut entry, rich_blocks);
    launch::merge_into_mcp_config(base.as_deref(), entry).map(Some)
}

pub(crate) async fn fire_completion_notification(
    db_path: &std::path::Path,
    cesp_playback: &std::sync::Mutex<claudette::cesp::SoundPlaybackState>,
    event: crate::tray::NotificationEvent,
    ws_id: &str,
) {
    let Ok(db) = Database::open(db_path) else {
        return;
    };
    let resolved = crate::tray::resolve_notification(&db, cesp_playback, event);
    if resolved.sound != "None" {
        crate::commands::settings::play_notification_sound(resolved.sound, Some(resolved.volume));
    }
    if let Ok(Some(cmd)) = db.get_app_setting("notification_command")
        && !cmd.is_empty()
        && let Some(fresh_ws) = db
            .list_workspaces()
            .ok()
            .and_then(|wss| wss.into_iter().find(|w| w.id == ws_id))
    {
        let repo = db.get_repository(&fresh_ws.repository_id).ok().flatten();
        let repo_path = repo.as_ref().map(|r| r.path.as_str()).unwrap_or_default();
        let default_branch = match repo.as_ref().and_then(|r| r.base_branch.as_deref()) {
            Some(b) => b.to_string(),
            None => git::default_branch(
                repo_path,
                repo.as_ref().and_then(|r| r.default_remote.as_deref()),
            )
            .await
            .unwrap_or_else(|_| "main".into()),
        };
        let fresh_env = WorkspaceEnv::from_workspace(&fresh_ws, repo_path, default_branch);
        if let Some(mut command) =
            crate::commands::settings::build_notification_command(&cmd, &fresh_env)
            && let Ok(child) = command.spawn()
        {
            crate::commands::settings::spawn_and_reap(child);
        }
    }
}

pub(crate) fn now_iso() -> String {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}", dur.as_secs())
}

#[cfg(test)]
mod mcp_inject_tests {
    use super::{
        build_agent_hook_bridge, inject_claudette_mcp_entry, shell_quote, windows_command_arg_quote,
    };
    use claudette::agent_mcp::bridge::{BridgeHandle, McpBridgeSession, Sink};
    use claudette::agent_mcp::protocol::{BridgePayload, BridgeResponse};

    /// Interaction on or off; documents on.
    fn features(interaction: bool) -> claudette::agent_mcp::launch::ServerFeatures {
        claudette::agent_mcp::launch::ServerFeatures {
            interaction,
            documents: true,
        }
    }

    fn handle() -> BridgeHandle {
        BridgeHandle {
            socket_addr: "/tmp/cmcp/abc.sock".into(),
            token: "secret".into(),
            hook_token: "hook-only".into(),
        }
    }

    struct NoopSink;

    impl Sink for NoopSink {
        fn handle(
            &self,
            _payload: BridgePayload,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = BridgeResponse> + Send + '_>>
        {
            Box::pin(async { BridgeResponse::message("ok") })
        }
    }

    /// The MCP server gets the full token through `--mcp-config`; the agent
    /// env gets only the hook credential; Claudette still recognises its own
    /// entry and pre-approves the reporting tool.
    #[tokio::test]
    async fn live_bridge_splits_credentials_between_mcp_config_and_hooks() {
        let session = McpBridgeSession::start(std::sync::Arc::new(NoopSink))
            .await
            .unwrap();
        let handle = session.handle();
        assert_ne!(handle.token, handle.hook_token);

        let config = inject_claudette_mcp_entry(None, handle, features(true), true)
            .unwrap()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&config).unwrap();
        let env = &v["mcpServers"]["claudette"]["env"];
        assert_eq!(env["CLAUDETTE_MCP_TOKEN"], handle.token.as_str());
        assert!(!config.contains(&handle.hook_token));

        let hook = build_agent_hook_bridge(&session).unwrap();
        assert_eq!(hook.hook_token, handle.hook_token);
        assert_eq!(hook.mcp_server_token, handle.token);

        let settings = claudette::agent::AgentSettings {
            mcp_config: Some(config),
            hook_bridge: Some(hook),
            ..Default::default()
        };
        let args =
            claudette::agent::build_claude_args("s", "hi", false, &[], None, &settings, false);
        let at = args.iter().position(|a| a == "--settings").unwrap();
        let json: serde_json::Value = serde_json::from_str(&args[at + 1]).unwrap();
        // Both report tools are pre-approved (D33 for report_submit), and
        // documents are on in this config, so the doc tools are granted too.
        assert_eq!(
            json["permissions"]["allow"],
            serde_json::json!([
                "mcp__claudette__report_agent_progress",
                "mcp__claudette__report_submit",
                "mcp__claudette__doc_search",
                "mcp__claudette__doc_guide",
                "mcp__claudette__doc_create",
                "mcp__claudette__doc_edit",
                "mcp__claudette__doc_replace",
                "mcp__claudette__doc_get",
                "mcp__claudette__doc_versions",
                "mcp__claudette__doc_update_meta",
            ])
        );
        assert!(!args.iter().any(|a| a.contains(&handle.hook_token)));
    }

    #[test]
    fn inject_into_empty_config_creates_wrapper() {
        let merged = inject_claudette_mcp_entry(None, &handle(), features(true), true)
            .unwrap()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert!(v["mcpServers"]["claudette"]["command"].is_string());
        let args = v["mcpServers"]["claudette"]["args"].as_array().unwrap();
        assert_eq!(args[0], "--agent-mcp");
        let env = &v["mcpServers"]["claudette"]["env"];
        assert_eq!(env["CLAUDETTE_MCP_SOCKET"], "/tmp/cmcp/abc.sock");
        assert_eq!(env["CLAUDETTE_MCP_TOKEN"], "secret");
        assert!(!merged.contains("hook-only"));
        assert_eq!(env["CLAUDETTE_MCP_INTERACTION"], "true");
        assert_eq!(env["CLAUDETTE_MCP_DOCUMENTS"], "true");
    }

    #[test]
    fn inject_marks_documents_disabled_when_off() {
        // The grandchild hides the doc tools unless this reads "true".
        let off = claudette::agent_mcp::launch::ServerFeatures {
            interaction: true,
            documents: false,
        };
        let merged = inject_claudette_mcp_entry(None, &handle(), off, true)
            .unwrap()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(
            v["mcpServers"]["claudette"]["env"]["CLAUDETTE_MCP_DOCUMENTS"],
            "false"
        );
    }

    /// The rich blocks setting itself reaches the child's env; a database
    /// that won't open reads as the setting's default, on.
    #[test]
    fn bridge_config_carries_the_rich_blocks_setting() {
        let rich = |db_path: &std::path::Path| {
            let merged = super::bridge_mcp_config(db_path, None, &handle(), false)
                .unwrap()
                .unwrap();
            let v: serde_json::Value = serde_json::from_str(&merged).unwrap();
            v["mcpServers"]["claudette"]["env"]["CLAUDETTE_MCP_RICH_BLOCKS"].clone()
        };
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let db = claudette::db::Database::open(&db_path).unwrap();
        assert_eq!(rich(&db_path), "true");
        db.set_app_setting(claudette::agent_mcp::RICH_BLOCKS_SETTING, "false")
            .unwrap();
        assert_eq!(rich(&db_path), "false");
        db.set_app_setting(claudette::agent_mcp::RICH_BLOCKS_SETTING, "true")
            .unwrap();
        assert_eq!(rich(&db_path), "true");

        // A parent that is a file: the database can't open.
        let blocker = dir.path().join("not-a-dir");
        std::fs::write(&blocker, b"").unwrap();
        let unopenable = blocker.join("claudette.db");
        assert!(claudette::db::Database::open(&unopenable).is_err());
        assert_eq!(rich(&unopenable), "true");
    }

    #[test]
    fn inject_marks_rich_blocks_on_and_off() {
        // The grandchild serves `claudette://rich-blocks` only on "true".
        let env = |on: bool| {
            let merged = inject_claudette_mcp_entry(None, &handle(), features(true), on)
                .unwrap()
                .unwrap();
            let v: serde_json::Value = serde_json::from_str(&merged).unwrap();
            v["mcpServers"]["claudette"]["env"]["CLAUDETTE_MCP_RICH_BLOCKS"].clone()
        };
        assert_eq!(env(true), "true");
        assert_eq!(env(false), "false");
    }

    #[test]
    fn inject_marks_interaction_disabled_when_off() {
        // The experimental flag flows to the grandchild via env. Off => "false",
        // which the server reads to hide the interaction tools.
        let merged = inject_claudette_mcp_entry(None, &handle(), features(false), true)
            .unwrap()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(
            v["mcpServers"]["claudette"]["env"]["CLAUDETTE_MCP_INTERACTION"],
            "false"
        );
    }

    #[test]
    fn inject_preserves_existing_servers() {
        let base = serde_json::json!({
            "mcpServers": {
                "playwright": {"type": "stdio", "command": "npx", "args": ["pw"]}
            }
        })
        .to_string();
        let merged = inject_claudette_mcp_entry(Some(base), &handle(), features(true), true)
            .unwrap()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert!(v["mcpServers"]["playwright"]["command"].is_string());
        assert_eq!(
            v["mcpServers"]["claudette"]["env"]["CLAUDETTE_MCP_TOKEN"],
            "secret"
        );
    }

    #[test]
    fn inject_overwrites_collision_with_claudette_name() {
        // If a user happened to define an MCP server called `claudette`, our
        // injected entry takes precedence — it's not user-configurable and
        // we control the wire-up.
        let base = serde_json::json!({
            "mcpServers": {
                "claudette": {"type": "stdio", "command": "rogue"}
            }
        })
        .to_string();
        let merged = inject_claudette_mcp_entry(Some(base), &handle(), features(true), true)
            .unwrap()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(v["mcpServers"]["claudette"]["args"][0], "--agent-mcp");
        assert_ne!(v["mcpServers"]["claudette"]["command"], "rogue");
    }

    #[test]
    fn inject_rejects_malformed_base_json() {
        let res =
            inject_claudette_mcp_entry(Some("not-json".into()), &handle(), features(true), true);
        assert!(res.is_err());
    }

    #[test]
    fn shell_quote_leaves_safe_paths_unquoted() {
        assert_eq!(
            shell_quote("/Applications/Claudette.app"),
            "/Applications/Claudette.app"
        );
        assert_eq!(
            shell_quote(r"C:\Tools\claudette.exe"),
            r"C:\Tools\claudette.exe"
        );
    }

    #[test]
    fn windows_command_arg_quote_escapes_spaces_quotes_and_trailing_slashes() {
        assert_eq!(
            windows_command_arg_quote(r#"C:\Program Files\Claudette "Dev"\"#),
            r#""C:\Program Files\Claudette \"Dev\"\\""#,
        );
    }
}
