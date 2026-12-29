//! Mobile-facing RPC methods on the desktop host ("Share this machine").
//!
//! [`crate::remote_host`] reaches this module through one guard arm for
//! every mobile method ([`capabilities::is_mobile_method`]), before its
//! fall-through to the CLI's IPC dispatch. The handshake is served here;
//! every other method is served by its feature area's file ([`inbox`],
//! [`changes`], [`usage`], [`factories`]), so work in one area edits only
//! its own file, never `remote_host.rs`, `ipc.rs` or another area. Shared
//! logic belongs in the `claudette` crate (`src/ops/`), so the headless
//! server's twin (`src-server/src/mobile/`) serves the same method the
//! same way.
//!
//! `capabilities` is also answered for the CLI by `ipc.rs`, from
//! [`capabilities_reply`], so both callers get one record. Methods, roles,
//! scopes and features are declared per area in
//! [`claudette::model::capabilities`], which also documents the handshake
//! contract and the checklist for adding a method.

use claudette::model::capabilities::{self, HostKind};
use claudette::rpc::Capabilities;
use serde_json::Value;
use tauri::AppHandle;

mod changes;
mod factories;
pub(crate) mod inbox;
mod usage;

/// Whether `method` is served here rather than by the host's own arms or
/// the IPC fall-through.
#[cfg_attr(not(feature = "server"), allow(dead_code))]
pub(crate) fn handles(method: &str) -> bool {
    capabilities::is_mobile_method(method)
}

/// Serve one mobile method for a paired device. Only called for names
/// [`handles`] accepts, after the role check.
#[cfg_attr(not(feature = "server"), allow(dead_code))]
pub(crate) async fn dispatch(
    app: &AppHandle,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    if let Some(reply) = handshake(method) {
        return reply;
    }
    areas(app, method, params)
        .await
        .unwrap_or_else(|| Err(format!("Unknown method: {method}")))
}

/// The methods served without the app: the handshake. Split out of
/// [`dispatch`] so a test reaches the arm a paired device does.
fn handshake(method: &str) -> Option<Result<Value, String>> {
    match method {
        "capabilities" => Some(remote_capabilities()),
        _ => None,
    }
}

/// Ask each area in turn; `None` when no area on this host serves `method`.
#[cfg_attr(not(feature = "server"), allow(dead_code))]
async fn areas(app: &AppHandle, method: &str, params: &Value) -> Option<Result<Value, String>> {
    if let Some(result) = inbox::dispatch(app, method, params).await {
        return Some(result);
    }
    if let Some(result) = changes::dispatch(app, method, params).await {
        return Some(result);
    }
    if let Some(result) = usage::dispatch(app, method, params).await {
        return Some(result);
    }
    factories::dispatch(app, method, params).await
}

/// The `capabilities` reply a paired device gets: the record without the
/// methods only the local CLI may call (`doc.*`, D14, and `relay.stats`).
fn remote_capabilities() -> Result<Value, String> {
    let mut reply = serde_json::to_value(capabilities_reply()).map_err(|e| e.to_string())?;
    crate::ipc_documents::hide_from_remote(&mut reply);
    crate::ipc_local_cli::hide_from_remote(&mut reply);
    Ok(reply)
}

/// The desktop's `capabilities` record, for paired devices and the CLI.
/// The first four fields are exactly what this host returned before the
/// handshake existed (the CLI prints them); the rest are additive.
pub(crate) fn capabilities_reply() -> Capabilities {
    let methods = crate::ipc::capability_methods();
    let methods: Vec<&str> = methods.iter().map(String::as_str).collect();
    capabilities::reply(
        HostKind::Desktop,
        crate::ipc::PROTOCOL_NAME,
        crate::ipc::PROTOCOL_VERSION,
        env!("CARGO_PKG_VERSION"),
        &methods,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The record a desktop returned before this change, pinned: every
    /// field and value is unchanged, and the new ones are added.
    #[test]
    fn the_reply_extends_the_legacy_record_without_changing_it() {
        let legacy = json!({
            "protocol": "claudette-ipc",
            "version": 1,
            "app_version": env!("CARGO_PKG_VERSION"),
        });
        let reply = serde_json::to_value(capabilities_reply()).unwrap();
        for (key, value) in legacy.as_object().unwrap() {
            assert_eq!(&reply[key], value, "legacy field {key} changed");
        }
        // `methods` is still the sorted list the CLI prints, with names
        // pinned here rather than read from the function the reply uses.
        let methods: Vec<&str> = reply["methods"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.as_str().unwrap())
            .collect();
        let mut sorted = methods.clone();
        sorted.sort_unstable();
        assert_eq!(methods, sorted);
        for m in [
            "capabilities",
            "create_workspace",
            "factory_get_overview",
            "doc.publish",
        ] {
            assert!(methods.contains(&m), "{m} missing from {methods:?}");
        }
        // ...and is exactly the IPC router's list.
        assert_eq!(methods, crate::ipc::capability_methods());
        assert_eq!(reply["host_kind"], "desktop");
        assert_eq!(reply["remote_protocol"], capabilities::REMOTE_PROTOCOL);
        assert_eq!(
            reply["features"],
            json!(capabilities::host_features(HostKind::Desktop))
        );
        // The caller's role is added by the remote transport (#1203); the
        // desktop's own record (and so the CLI's reply) never claims one.
        assert!(reply.get("role").is_none(), "{reply}");
    }

    /// A paired device is never offered `doc.*` (D14) or `relay.stats`,
    /// while the CLI's record still lists them.
    #[test]
    fn a_paired_devices_reply_hides_the_local_cli_only_methods() {
        use claudette::remote_access::methods::LOCAL_CLI_ONLY_METHODS;
        let methods = |v: &Value| -> Vec<String> {
            v["methods"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m.as_str().unwrap().to_string())
                .collect()
        };
        let cli = methods(&serde_json::to_value(capabilities_reply()).unwrap());
        assert!(cli.iter().any(|m| m == "doc.publish"), "{cli:?}");
        // The reply the dispatch's `capabilities` arm gives a paired device.
        let remote = methods(&handshake("capabilities").unwrap().unwrap());
        assert!(!remote.iter().any(|m| m.starts_with("doc.")), "{remote:?}");
        assert!(remote.iter().any(|m| m == "capabilities"), "{remote:?}");
        for m in LOCAL_CLI_ONLY_METHODS {
            assert!(cli.iter().any(|c| c == m), "{m} missing from the CLI's");
            assert!(!remote.iter().any(|r| r == m), "{m} offered remotely");
        }
        // Nothing else is taken out.
        assert_eq!(remote.len(), cli.len() - LOCAL_CLI_ONLY_METHODS.len());
    }

    /// Only mobile methods are taken from the IPC fall-through.
    #[test]
    fn only_mobile_methods_are_routed_here() {
        assert!(handles("capabilities"));
        assert!(!handles("load_initial_data"));
        assert!(!handles("send_chat_message"));
    }
}
