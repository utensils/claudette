//! MCP results for the `doc_*` tools, built in the child from the bridge's
//! answer.
//!
//! - **Success:** the first text block is compact JSON. Raw text fields
//!   (`html`, `guide_markdown`, `theme_css`) move to their own text blocks,
//!   byte for byte, so the agent copies `old_string` from unescaped HTML.
//! - **Failure:** `isError: true` and one text block holding the error body
//!   `{ "error": <code>, "message", ...details }`, the shape
//!   [`DocumentError::body`] gives, whatever failed (arguments, the bridge,
//!   or the store).

use std::io;

use serde_json::{Value, json};

use crate::agent_mcp::protocol::{BridgeRequest, BridgeResponse, JsonRpcResponse};
use crate::agent_mcp::server::send_to_bridge;
use crate::documents::error::DocumentError;

/// Fields returned as their own text block instead of inside the JSON.
pub const RAW_FIELDS: [&str; 3] = ["html", "guide_markdown", "theme_css"];

/// Run one document tool call: validate, send to the parent, format.
pub async fn call(
    id: Value,
    name: &str,
    args: Value,
    socket_addr: &str,
    token: &str,
) -> JsonRpcResponse {
    let payload = match super::parse(name, args) {
        Ok(p) => p,
        Err(e) => return error_result(id, &error_body(&e)),
    };
    let request = BridgeRequest {
        token: token.to_string(),
        payload,
    };
    from_bridge(id, send_to_bridge(socket_addr, &request).await)
}

/// A call to a doc tool this child did not list: the same
/// `documents_disabled` error the parent returns, without a round trip.
/// The child knows only the platform part of why (D18); a webview-hardening
/// failure in the app reads here as switched off.
pub fn disabled(id: Value) -> JsonRpcResponse {
    let e = DocumentError::Disabled {
        reason: crate::documents::settings::unavailable_reason(),
    };
    error_result(id, &error_body(&e))
}

/// The JSON body of a store or validation error.
pub fn error_body(e: &DocumentError) -> Value {
    serde_json::to_value(e.body())
        .unwrap_or_else(|_| json!({ "error": e.code(), "message": e.to_string() }))
}

pub fn from_bridge(id: Value, resp: io::Result<BridgeResponse>) -> JsonRpcResponse {
    match resp {
        Ok(BridgeResponse {
            ok: true,
            data: Some(data),
            ..
        }) => success_result(id, data),
        Ok(BridgeResponse {
            ok: false,
            data: Some(body),
            ..
        }) => error_result(id, &body),
        Ok(BridgeResponse { error, .. }) => error_result(
            id,
            &json!({
                "error": "internal",
                "message": format!(
                    "Claudette refused the call: {}.",
                    error.as_deref().unwrap_or("malformed response")
                ),
            }),
        ),
        Err(e) => error_result(
            id,
            &json!({
                "error": "internal",
                "message": format!(
                    "Could not reach Claudette ({e}). Check with doc_get or doc_versions \
                     whether the change was saved before retrying."
                ),
            }),
        ),
    }
}

fn success_result(id: Value, mut data: Value) -> JsonRpcResponse {
    let mut raw = Vec::new();
    if let Some(obj) = data.as_object_mut() {
        for field in RAW_FIELDS {
            if let Some(Value::String(text)) = obj.remove(field) {
                // Block 1 is the JSON, so the first raw block is block 2.
                let block = raw.len() + 2;
                obj.insert(
                    field.to_string(),
                    json!(format!("(in content block {block}, verbatim)")),
                );
                raw.push(text);
            }
        }
    }
    let mut content = vec![json!({ "type": "text", "text": data.to_string() })];
    content.extend(
        raw.into_iter()
            .map(|t| json!({ "type": "text", "text": t })),
    );
    JsonRpcResponse::success(id, json!({ "content": content, "isError": false }))
}

fn error_result(id: Value, body: &Value) -> JsonRpcResponse {
    JsonRpcResponse::success(
        id,
        json!({
            "content": [{ "type": "text", "text": body.to_string() }],
            "isError": true,
        }),
    )
}
