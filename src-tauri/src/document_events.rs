//! The `document-changed` Tauri event, emitted after every successful
//! document write so the UI can refresh cards, the pane and the library.
//!
//! One home for the name and payload: the agent tools (#1089) emit it today;
//! the CLI/IPC handler (#1092) and the UI (#1094) reuse it.

use claudette::agent_mcp::documents::{DocumentChange, DocumentChangeKind};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

pub const DOCUMENT_CHANGED: &str = "document-changed";

/// Payload of [`DOCUMENT_CHANGED`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DocumentChangedPayload {
    pub document_id: String,
    /// The current version after the write; unchanged for `meta`.
    pub version: u32,
    /// `created`, `edited`, `replaced`, `restored` or `meta`. Pin and archive
    /// changes are `meta`.
    pub kind: DocumentChangeKind,
    /// The chat session that wrote it, when an agent did.
    pub chat_session_id: Option<String>,
    pub workspace_id: Option<String>,
    /// The agent's tool call, when the writer knows it. No harness passes
    /// it to MCP servers today, so the agent tools leave it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_use_id: Option<String>,
}

impl DocumentChangedPayload {
    /// A change made from the GUI or another non-agent surface: no chat
    /// session, no tool call.
    pub fn from_user(change: DocumentChange) -> Self {
        Self {
            document_id: change.document_id,
            version: change.version,
            kind: change.kind,
            chat_session_id: None,
            workspace_id: None,
            tool_use_id: None,
        }
    }

    /// A change made by an agent tool in `chat_session_id`.
    pub fn from_agent(change: DocumentChange, workspace_id: &str, chat_session_id: &str) -> Self {
        Self {
            document_id: change.document_id,
            version: change.version,
            kind: change.kind,
            chat_session_id: Some(chat_session_id.to_string()),
            workspace_id: Some(workspace_id.to_string()),
            tool_use_id: None,
        }
    }

    /// A change made by `claudette doc publish`, in `workspace_id` when the
    /// CLI ran inside one. The CLI has no chat session.
    pub fn from_cli(change: DocumentChange, workspace_id: Option<String>) -> Self {
        Self {
            document_id: change.document_id,
            version: change.version,
            kind: change.kind,
            chat_session_id: None,
            workspace_id,
            tool_use_id: None,
        }
    }
}

pub fn emit_document_changed(app: &AppHandle, payload: &DocumentChangedPayload) {
    if let Err(e) = app.emit(DOCUMENT_CHANGED, payload) {
        tracing::warn!(
            target: "claudette::documents",
            document_id = %payload.document_id,
            error = %e,
            "could not emit document-changed"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_has_the_documented_shape() {
        let p = DocumentChangedPayload::from_agent(
            DocumentChange {
                document_id: "d1".into(),
                version: 3,
                kind: DocumentChangeKind::Edited,
            },
            "w1",
            "s1",
        );
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::json!({
                "document_id": "d1",
                "version": 3,
                "kind": "edited",
                "chat_session_id": "s1",
                "workspace_id": "w1",
            })
        );
        assert_eq!(DOCUMENT_CHANGED, "document-changed");
    }

    #[test]
    fn user_changes_carry_no_chat_session() {
        let p = DocumentChangedPayload::from_user(DocumentChange {
            document_id: "d1".into(),
            version: 4,
            kind: DocumentChangeKind::Restored,
        });
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::json!({
                "document_id": "d1",
                "version": 4,
                "kind": "restored",
                "chat_session_id": null,
                "workspace_id": null,
            })
        );
    }
}
