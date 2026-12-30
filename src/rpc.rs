//! Wire types for Claudette's request/response protocols.
//!
//! Both the local-IPC channel (`src-tauri/src/ipc.rs`) and the existing
//! WebSocket server (`claudette-server`) speak a line-delimited
//! JSON-RPC-inspired envelope: a request `{"id", "method", "params"}` and
//! a response `{"id", "result"}` or `{"id", "error": {"code", "message"}}`.
//! The shapes match JSON-RPC 2.0 layout but intentionally omit the
//! `"jsonrpc": "2.0"` discriminator field — every Claudette client
//! already knows which surface it dialed, and skipping the field keeps
//! payloads compact for the local socket use case. Strict JSON-RPC 2.0
//! servers won't be drop-in compatible without that field; if you need
//! one, add it (with validation/defaulting) to both `RpcRequest` /
//! `RpcResponse` and the producer sites.
//!
//! This module defines the shared shapes so the CLI client and either
//! server-side speak the same wire format without duplicate definitions.
//!
//! Method names are kept as strings rather than enums — every server
//! decides what it accepts, and a closed enum would force every callsite
//! to be patched whenever a new RPC is added (the CLI's `rpc <method>`
//! escape hatch and `capabilities` discovery work without it).

use serde::{Deserialize, Serialize};

/// Inbound request envelope.
///
/// `id` is opaque to the server — it's echoed in the matching response so
/// pipelined clients can correlate. `method` is a free-form string;
/// `params` is whatever JSON value the method accepts (typically an
/// object, but the type allows arrays/nulls so methods that take no
/// parameters can pass `null`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcRequest {
    pub id: serde_json::Value,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

/// Outbound response envelope. Exactly one of `result` and `error` is set.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcResponse {
    pub id: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

/// JSON-RPC-style error payload. We don't use the full JSON-RPC code
/// table — `-1` is the universal "something went wrong" code and clients
/// rely on `message` for human-readable detail.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    /// Structured detail for methods that have it, such as the factory
    /// methods' `{code, message}` (a stable string `code`). Absent for
    /// every other error, and ignored by clients that predate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl RpcResponse {
    pub fn ok(id: serde_json::Value, result: serde_json::Value) -> Self {
        Self {
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: serde_json::Value, message: impl Into<String>) -> Self {
        Self {
            id,
            result: None,
            error: Some(RpcError {
                code: -1,
                message: message.into(),
                data: None,
            }),
        }
    }

    /// As [`Self::err`], with structured `data` alongside the message.
    pub fn err_with_data(
        id: serde_json::Value,
        message: impl Into<String>,
        data: serde_json::Value,
    ) -> Self {
        Self {
            id,
            result: None,
            error: Some(RpcError {
                code: -1,
                message: message.into(),
                data: Some(data),
            }),
        }
    }
}

/// Capabilities record the IPC server returns from the `capabilities`
/// method. Lets CLI users discover the server's surface without
/// out-of-band documentation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capabilities {
    /// Wire-protocol identifier — `"claudette-ipc"` (local socket) or
    /// `"claudette-ws"` (remote WebSocket). Lets a single client speak to
    /// both surfaces and short-circuit on mismatched expectations.
    pub protocol: String,
    /// Protocol version. Bumped on backwards-incompatible wire changes.
    pub version: u32,
    /// App version that owns this surface (e.g. `"0.21.0"`).
    pub app_version: String,
    /// Sorted list of method names this surface accepts. Useful for
    /// `claudette-cli capabilities` to print a discovery list, and for
    /// future tab-completion.
    pub methods: Vec<String>,
    /// Version of the remote (phone to host) contract
    /// ([`crate::model::capabilities::REMOTE_PROTOCOL`]). `0` when the
    /// reply predates the handshake. Added additively: the four fields
    /// above keep their meaning for the CLI.
    #[serde(default)]
    pub remote_protocol: u32,
    /// `"desktop"` or `"server"`, a plain string so a newer kind doesn't
    /// break an older client. `None` from a host that predates it.
    #[serde(default)]
    pub host_kind: Option<String>,
    /// Sorted feature strings ([`crate::model::capabilities::feature`]).
    /// `None` from a host that predates the handshake, which a client
    /// reads as the baseline features
    /// ([`crate::model::capabilities::features_from_reply`]).
    #[serde(default)]
    pub features: Option<Vec<String>>,
    /// The calling device's role on this connection (`"viewer"` …
    /// `"owner"`), a plain string so a newer role doesn't break an older
    /// client. Advisory only: every method is still checked on the host.
    /// Set by the remote transport from the authenticated caller
    /// ([`crate::model::capabilities::role::for_caller`]), never by a
    /// host's own record, so the CLI's reply and a host that predates it
    /// have none (and serialize no key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_error_has_no_data_on_the_wire_and_old_payloads_still_parse() {
        let wire = serde_json::to_value(RpcResponse::err(serde_json::json!(1), "boom")).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "id": 1, "error": { "code": -1, "message": "boom" } })
        );
        let old: RpcResponse = serde_json::from_value(wire).unwrap();
        assert!(old.error.unwrap().data.is_none());
    }

    #[test]
    fn error_data_round_trips() {
        let data = serde_json::json!({ "code": "not_found", "message": "m" });
        let wire = serde_json::to_string(&RpcResponse::err_with_data(
            serde_json::json!(2),
            "m",
            data.clone(),
        ))
        .unwrap();
        let back: RpcResponse = serde_json::from_str(&wire).unwrap();
        let err = back.error.unwrap();
        assert_eq!((err.code, err.message.as_str()), (-1, "m"));
        assert_eq!(err.data, Some(data));
    }
}
