//! Wire types for two protocols:
//!   1. **MCP JSON-RPC over stdio** — what the Claude CLI ↔ MCP grandchild speak.
//!   2. **IPC framing over the local socket** — what the grandchild ↔ Tauri parent speak.
//!
//! Both are line-delimited JSON to keep the implementation small and the
//! traffic easy to inspect.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// MCP JSON-RPC envelope (stdio)
// ---------------------------------------------------------------------------

pub const JSONRPC_VERSION: &str = "2.0";
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Reserved JSON-RPC error codes we use. The MCP spec is 2.0-compliant.
pub mod error_codes {
    pub const PARSE_ERROR: i32 = -32700;
    pub const INVALID_REQUEST: i32 = -32600;
    pub const METHOD_NOT_FOUND: i32 = -32601;
    pub const INVALID_PARAMS: i32 = -32602;
    pub const INTERNAL_ERROR: i32 = -32603;
    /// MCP 2024-11-05, "Server Features > Resources > Error Handling".
    pub const RESOURCE_NOT_FOUND: i32 = -32002;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    /// Notifications carry no `id`; requests do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<serde_json::Value>,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl JsonRpcResponse {
    pub fn success(id: serde_json::Value, result: serde_json::Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.into(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn error(id: serde_json::Value, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.into(),
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }

    /// [`Self::error`] with a `data` member.
    pub fn error_with_data(
        id: serde_json::Value,
        code: i32,
        message: impl Into<String>,
        data: serde_json::Value,
    ) -> Self {
        let mut resp = Self::error(id, code, message);
        if let Some(err) = resp.error.as_mut() {
            err.data = Some(data);
        }
        resp
    }
}

// ---------------------------------------------------------------------------
// IPC framing (parent ↔ grandchild over interprocess socket)
// ---------------------------------------------------------------------------

/// Envelope sent from the MCP grandchild to the Tauri parent over the local
/// socket. Every request carries a bearer credential issued at spawn time:
/// the full token (env var `CLAUDETTE_MCP_TOKEN`, MCP grandchild only) or the
/// hook credential (env var `CLAUDETTE_HOOK_TOKEN`, accepted only for
/// [`BridgePayload::HookEvent`]). Neither is a security boundary against a
/// local attacker running as the same user; they keep stray connections and
/// the agent's own tool processes from driving non-hook payloads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeRequest {
    pub token: String,
    pub payload: BridgePayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BridgePayload {
    /// Deliver a file from disk as an inline chat attachment.
    SendAttachment {
        /// Absolute path to the file the agent wants to send.
        file_path: String,
        /// MIME type the agent declared. Validated against [`super::tools::send_to_user::policy`].
        media_type: String,
        /// Optional caption the agent attached.
        caption: Option<String>,
    },
    /// Schedule a one-shot native Claudette wakeup for the current chat
    /// session. The parent persists it and re-enters the chat pipeline when
    /// due, including after app restart.
    ScheduleWakeup {
        delay_seconds: Option<i64>,
        fire_at: Option<String>,
        prompt: String,
        reason: Option<String>,
    },
    /// Create a recurring or one-shot cron-style native routine.
    CronCreate {
        name: Option<String>,
        cron_expr: String,
        prompt: String,
        recurring: bool,
    },
    /// List native wakeups and routines visible to this session.
    CronList,
    /// Delete a native routine by id or name.
    CronDelete {
        id: String,
    },
    /// Subscribe the current chat session to output from a background task.
    Monitor {
        task_id: String,
        until: Option<String>,
    },
    /// Attach an annotation to a known child in the authenticated session.
    ReportAgentProgress {
        report: super::tools::progress::ProgressReport,
    },
    /// Ask the user one or more questions and block until they answer. The
    /// parent surfaces these through the same interactive card the native
    /// `AskUserQuestion` uses, so any backend (not just the Claude CLI) can
    /// prompt the user. `questions` is the validated question array, shaped
    /// to match the `AskUserQuestion` tool input the frontend already renders.
    /// The bridge response carries the user's answers (keyed by question text).
    AskUser {
        questions: serde_json::Value,
    },
    /// Ask the user to review a plan or decision and block until they return a
    /// verdict (approve / deny / suggest) with an optional note. Rendered
    /// through the existing plan-approval card. `options` is reserved for a
    /// future custom-verdict set; `None` means the default three verdicts.
    RequestReview {
        summary: String,
        detail: Option<String>,
        options: Option<serde_json::Value>,
    },
    /// Present a finished-work conclusion to the user. Persisted to the
    /// transcript (so it survives reload/export) and surfaced as a conclusion
    /// card. Non-blocking — returns as soon as the row is written.
    PresentConclusion {
        title: Option<String>,
        summary: String,
        artifacts: Option<Vec<String>>,
    },
    /// The `doc_*` tools (#1089). Each carries only the validated tool
    /// arguments; the parent adds the harness, workspace, session and chat
    /// message from its own context (D13) and handles them in
    /// [`super::documents`].
    DocSearch(super::tools::documents::DocSearchArgs),
    DocGuide,
    DocCreate(super::tools::documents::DocCreateArgs),
    DocEdit(super::tools::documents::DocEditArgs),
    DocReplace(super::tools::documents::DocReplaceArgs),
    DocGet(super::tools::documents::DocGetArgs),
    DocVersions(super::tools::documents::DocVersionsArgs),
    DocUpdateMeta(super::tools::documents::DocUpdateMetaArgs),
    /// Forward a Claude Code hook payload to the parent UI. Tool hooks fired
    /// inside subagents include `agent_id`, which lets the frontend attach the
    /// nested tool call to the parent Agent activity.
    HookEvent {
        input: serde_json::Value,
    },
    /// The factory tools this session may call, for `tools/list`. The parent
    /// decides from the session the bridge belongs to; the data is an array
    /// of tool entries (empty for an ordinary session).
    FactoryToolList,
    /// Call a factory tool. The caller is the bridge's session, never an
    /// argument. On success `data` is the result; on failure `error` is the
    /// JSON text `{"code", "message"}`.
    FactoryTool {
        name: String,
        arguments: serde_json::Value,
    },
    /// `propose_factory`: store a factory proposal from this bridge's
    /// session and draw its card. The caller is the bridge's session. On
    /// success `data` is `{message, proposal_id}`; on failure `error` is the
    /// JSON text `{"code", "message"}`. Never creates or starts a factory.
    ProposeFactory {
        arguments: serde_json::Value,
    },
    /// The Claudette Chat (`claudette_*`) tools for an app-chat session's
    /// `tools/list`. The parent returns an array of MCP tool definitions in
    /// `data`.
    AppChatToolList,
    /// Call a Claudette Chat (`claudette_*`) tool on the parent.
    AppChatTool {
        name: String,
        arguments: serde_json::Value,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeResponse {
    pub ok: bool,
    /// Set on success — the row id assigned to the attachment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_id: Option<String>,
    /// Generic tool result text for non-attachment tools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Optional structured payload for list/create responses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    /// Set on failure — human-readable message that gets surfaced back to
    /// the agent in the MCP tool result so the model can adjust.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl BridgeResponse {
    pub fn ok(attachment_id: impl Into<String>) -> Self {
        Self {
            ok: true,
            attachment_id: Some(attachment_id.into()),
            message: None,
            data: None,
            error: None,
        }
    }

    pub fn message(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            attachment_id: None,
            message: Some(message.into()),
            data: None,
            error: None,
        }
    }

    pub fn data(message: impl Into<String>, data: serde_json::Value) -> Self {
        Self {
            ok: true,
            attachment_id: None,
            message: Some(message.into()),
            data: Some(data),
            error: None,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            attachment_id: None,
            message: None,
            data: None,
            error: Some(message.into()),
        }
    }

    /// A failure with a structured body (`{ error, message, ... }`) the child
    /// returns to the agent as is.
    pub fn err_data(message: impl Into<String>, data: serde_json::Value) -> Self {
        Self {
            ok: false,
            attachment_id: None,
            message: None,
            data: Some(data),
            error: Some(message.into()),
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn jsonrpc_request_round_trips() {
        let req = JsonRpcRequest {
            jsonrpc: JSONRPC_VERSION.into(),
            id: Some(json!(1)),
            method: "tools/call".into(),
            params: Some(json!({"name": "claudette__send_to_user"})),
        };
        let s = serde_json::to_string(&req).unwrap();
        let back: JsonRpcRequest = serde_json::from_str(&s).unwrap();
        assert_eq!(back.method, "tools/call");
        assert_eq!(back.id, Some(json!(1)));
    }

    #[test]
    fn jsonrpc_notification_omits_id() {
        // Notifications (no id) are common in MCP — `notifications/initialized`
        // is sent right after the handshake.
        let req = JsonRpcRequest {
            jsonrpc: JSONRPC_VERSION.into(),
            id: None,
            method: "notifications/initialized".into(),
            params: None,
        };
        let s = serde_json::to_string(&req).unwrap();
        assert!(
            !s.contains("\"id\""),
            "notification must not serialize id: {s}"
        );
    }

    #[test]
    fn jsonrpc_error_response_shape() {
        let resp = JsonRpcResponse::error(json!(7), error_codes::METHOD_NOT_FOUND, "no such tool");
        let v = serde_json::to_value(&resp).unwrap();
        assert_eq!(v["error"]["code"], -32601);
        assert_eq!(v["error"]["message"], "no such tool");
        assert!(v.get("result").is_none() || v["result"].is_null());
    }

    #[test]
    fn bridge_send_attachment_round_trips() {
        let req = BridgeRequest {
            token: "abc".into(),
            payload: BridgePayload::SendAttachment {
                file_path: "/tmp/x.png".into(),
                media_type: "image/png".into(),
                caption: Some("look".into()),
            },
        };
        let s = serde_json::to_string(&req).unwrap();
        let back: BridgeRequest = serde_json::from_str(&s).unwrap();
        match back.payload {
            BridgePayload::SendAttachment {
                file_path,
                media_type,
                caption,
            } => {
                assert_eq!(file_path, "/tmp/x.png");
                assert_eq!(media_type, "image/png");
                assert_eq!(caption.as_deref(), Some("look"));
            }
            _ => panic!("expected attachment payload"),
        }
    }

    #[test]
    fn bridge_ask_user_round_trips() {
        let req = BridgeRequest {
            token: "abc".into(),
            payload: BridgePayload::AskUser {
                questions: json!([{
                    "question": "Ship it?",
                    "header": "Deploy",
                    "options": [{"label": "Yes", "description": "go"}],
                    "multiSelect": false
                }]),
            },
        };
        let s = serde_json::to_string(&req).unwrap();
        assert!(
            s.contains("\"kind\":\"ask_user\""),
            "tag should be snake_case: {s}"
        );
        let back: BridgeRequest = serde_json::from_str(&s).unwrap();
        match back.payload {
            BridgePayload::AskUser { questions } => {
                assert_eq!(questions[0]["question"], "Ship it?");
            }
            _ => panic!("expected ask_user payload"),
        }
    }

    #[test]
    fn bridge_request_review_round_trips() {
        let req = BridgeRequest {
            token: "abc".into(),
            payload: BridgePayload::RequestReview {
                summary: "Refactor the auth module".into(),
                detail: Some("Splits the god-file into three".into()),
                options: None,
            },
        };
        let s = serde_json::to_string(&req).unwrap();
        assert!(s.contains("\"kind\":\"request_review\""), "{s}");
        let back: BridgeRequest = serde_json::from_str(&s).unwrap();
        match back.payload {
            BridgePayload::RequestReview {
                summary,
                detail,
                options,
            } => {
                assert_eq!(summary, "Refactor the auth module");
                assert_eq!(detail.as_deref(), Some("Splits the god-file into three"));
                assert!(options.is_none());
            }
            _ => panic!("expected request_review payload"),
        }
    }

    #[test]
    fn bridge_present_conclusion_round_trips() {
        let req = BridgeRequest {
            token: "abc".into(),
            payload: BridgePayload::PresentConclusion {
                title: Some("Done".into()),
                summary: "Migrated 12 call sites and added tests.".into(),
                artifacts: Some(vec!["/tmp/report.md".into()]),
            },
        };
        let s = serde_json::to_string(&req).unwrap();
        assert!(s.contains("\"kind\":\"present_conclusion\""), "{s}");
        let back: BridgeRequest = serde_json::from_str(&s).unwrap();
        match back.payload {
            BridgePayload::PresentConclusion {
                title,
                summary,
                artifacts,
            } => {
                assert_eq!(title.as_deref(), Some("Done"));
                assert!(summary.contains("Migrated"));
                assert_eq!(artifacts.unwrap().len(), 1);
            }
            _ => panic!("expected present_conclusion payload"),
        }
    }

    #[test]
    fn bridge_factory_payloads_round_trip() {
        let req = BridgeRequest {
            token: "abc".into(),
            payload: BridgePayload::FactoryTool {
                name: "run_stop".into(),
                arguments: json!({ "run_id": "r1" }),
            },
        };
        let s = serde_json::to_string(&req).unwrap();
        assert!(s.contains("\"kind\":\"factory_tool\""), "{s}");
        match serde_json::from_str::<BridgeRequest>(&s).unwrap().payload {
            BridgePayload::FactoryTool { name, arguments } => {
                assert_eq!(name, "run_stop");
                assert_eq!(arguments["run_id"], "r1");
            }
            _ => panic!("expected factory_tool payload"),
        }
        let list = serde_json::to_string(&BridgePayload::FactoryToolList).unwrap();
        assert_eq!(list, r#"{"kind":"factory_tool_list"}"#);
    }

    #[test]
    fn bridge_propose_factory_round_trips() {
        let req = BridgeRequest {
            token: "abc".into(),
            payload: BridgePayload::ProposeFactory {
                arguments: json!({ "goal": "g" }),
            },
        };
        let s = serde_json::to_string(&req).unwrap();
        assert!(s.contains("\"kind\":\"propose_factory\""), "{s}");
        match serde_json::from_str::<BridgeRequest>(&s).unwrap().payload {
            BridgePayload::ProposeFactory { arguments } => assert_eq!(arguments["goal"], "g"),
            _ => panic!("expected propose_factory payload"),
        }
    }

    #[test]
    fn bridge_app_chat_payloads_round_trip() {
        let list = serde_json::to_string(&BridgePayload::AppChatToolList).unwrap();
        assert_eq!(list, r#"{"kind":"app_chat_tool_list"}"#);
        assert!(matches!(
            serde_json::from_str::<BridgePayload>(&list).unwrap(),
            BridgePayload::AppChatToolList
        ));

        let req = BridgeRequest {
            token: "abc".into(),
            payload: BridgePayload::AppChatTool {
                name: "claudette_update_setting".into(),
                arguments: json!({ "key": "theme_mode", "value": "dark" }),
            },
        };
        let s = serde_json::to_string(&req).unwrap();
        assert!(s.contains("\"kind\":\"app_chat_tool\""), "{s}");
        match serde_json::from_str::<BridgeRequest>(&s).unwrap().payload {
            BridgePayload::AppChatTool { name, arguments } => {
                assert_eq!(name, "claudette_update_setting");
                assert_eq!(arguments["key"], "theme_mode");
            }
            _ => panic!("expected app_chat_tool payload"),
        }
    }

    #[test]
    fn bridge_response_helpers() {
        let ok = BridgeResponse::ok("att-1");
        assert!(ok.ok);
        assert_eq!(ok.attachment_id.as_deref(), Some("att-1"));
        assert!(ok.error.is_none());

        let err = BridgeResponse::err("nope");
        assert!(!err.ok);
        assert!(err.attachment_id.is_none());
        assert_eq!(err.error.as_deref(), Some("nope"));
    }
}
