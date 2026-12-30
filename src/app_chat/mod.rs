//! Claudette Chat (app-level configuration & orchestration assistant) core
//! types, settings registry, MCP tool definitions, and system-prompt builder.
//!
//! Pure library code with no UI or Tauri dependencies.

pub mod prompt;
pub mod settings_registry;
pub mod tools;

use serde::{Deserialize, Serialize};

use crate::model::factory_proposal::ProposedTask;

/// Snapshot of the user's current UI selection passed into Claudette Chat so
/// it knows which repository and workspace are active.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppChatContext {
    pub active_repository_id: Option<String>,
    pub active_workspace_id: Option<String>,
    pub active_repository_name: Option<String>,
    pub active_workspace_name: Option<String>,
}

/// One tool invocation recorded on an [`AppChatMessage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppChatToolCall {
    pub tool_use_id: String,
    pub name: String,
    #[serde(default)]
    pub input: serde_json::Value,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub is_error: bool,
    /// Lifecycle state: `"running"`, `"done"`, or `"error"`.
    pub status: String,
}

/// One message in an ephemeral Claudette Chat conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppChatMessage {
    pub id: String,
    /// Speaker role: `"user"`, `"assistant"`, or `"system"`.
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<AppChatToolCall>,
    pub created_at: String,
}

/// Inline factory proposal emitted by `claudette_propose_factory`. Nothing
/// starts until the user explicitly accepts the proposal card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppChatFactoryProposal {
    pub id: String,
    pub repository_id: String,
    pub repository_name: String,
    #[serde(default)]
    pub name: Option<String>,
    pub goal: String,
    pub reason: String,
    #[serde(default)]
    pub max_workers: Option<i64>,
    #[serde(default)]
    pub tasks: Vec<ProposedTask>,
    #[serde(default)]
    pub recipe_template: Option<String>,
    #[serde(default)]
    pub workflow_lua: Option<String>,
    /// Lifecycle state: `"open"`, `"accepted"`, or `"dismissed"`.
    pub status: String,
    #[serde(default)]
    pub factory_id: Option<String>,
    pub created_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn app_chat_context_defaults_and_round_trips() {
        let empty: AppChatContext = serde_json::from_value(json!({})).unwrap();
        assert_eq!(empty, AppChatContext::default());

        let ctx = AppChatContext {
            active_repository_id: Some("repo-1".into()),
            active_workspace_id: Some("ws-1".into()),
            active_repository_name: Some("claudette".into()),
            active_workspace_name: Some("feat-chat".into()),
        };
        let encoded = serde_json::to_string(&ctx).unwrap();
        let decoded: AppChatContext = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, ctx);
    }

    #[test]
    fn app_chat_message_round_trips_with_tool_calls() {
        let msg = AppChatMessage {
            id: "m-1".into(),
            role: "assistant".into(),
            content: "Updated theme mode.".into(),
            thinking: Some("Checking registry".into()),
            tool_calls: vec![AppChatToolCall {
                tool_use_id: "tu-1".into(),
                name: tools::UPDATE_SETTING.into(),
                input: json!({ "key": "theme_mode", "value": "dark" }),
                output: Some("ok".into()),
                is_error: false,
                status: "done".into(),
            }],
            created_at: "2026-01-01T00:00:00Z".into(),
        };
        let encoded = serde_json::to_string(&msg).unwrap();
        let decoded: AppChatMessage = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, msg);
    }

    #[test]
    fn app_chat_factory_proposal_round_trips() {
        let proposal = AppChatFactoryProposal {
            id: "prop-1".into(),
            repository_id: "repo-1".into(),
            repository_name: "claudette".into(),
            name: Some("Refactor".into()),
            goal: "Split module".into(),
            reason: "Three independent files".into(),
            max_workers: Some(3),
            tasks: vec![ProposedTask {
                title: "Task 1".into(),
                spec: "Do task 1".into(),
                acceptance: vec!["Tests pass".into()],
                risk: None,
                depends_on: vec![],
                hot_files: vec!["src/lib.rs".into()],
            }],
            recipe_template: Some("default".into()),
            workflow_lua: Some("return {}".into()),
            status: "open".into(),
            factory_id: None,
            created_at: "2026-01-01T00:00:00Z".into(),
        };
        let encoded = serde_json::to_string(&proposal).unwrap();
        let decoded: AppChatFactoryProposal = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, proposal);
    }
}
