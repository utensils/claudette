//! The capability handshake a remote client (the phone) makes with a host.
//!
//! A client calls `capabilities` once after authenticating and gates each
//! feature on the strings in the reply's `features` list, so a newer phone
//! hides what an older host lacks. Both hosts answer with the same shape,
//! [`crate::rpc::Capabilities`]:
//!
//! ```json
//! {
//!   "protocol": "claudette-ipc",      // "claudette-ws" on the headless server
//!   "version": 1,                     // that surface's wire-format version
//!   "app_version": "0.30.0",          // the host's version
//!   "methods": ["capabilities", ...], // sorted; informational, not for gating
//!   "remote_protocol": 1,             // REMOTE_PROTOCOL
//!   "host_kind": "desktop",           // or "server" (the headless server)
//!   "features": ["agent_questions", "chat", ...] // sorted
//! }
//! ```
//!
//! The first four fields are the desktop's reply from before this
//! handshake existed; the CLI prints it, so they never change meaning. The
//! last three are additive.
//!
//! # Legacy hosts
//!
//! A host a release or more older answers in one of two ways, and a client
//! treats **both** as "[`BASELINE_FEATURES`] only":
//!
//! - **Headless server:** the error message `Unknown method: capabilities`
//!   ([`LEGACY_UNKNOWN_METHOD`]), as for any method it does not serve.
//! - **Desktop host:** a reply with the four legacy fields and no
//!   `features` key (it has answered `capabilities` for the CLI since
//!   before pairing existed, and paired devices reach the same arm).
//!
//! Any other error (a dropped socket, a refused call) is not a legacy
//! answer: the client does not know what the host supports and should
//! retry rather than assume. [`features_from_reply`] implements the rule.
//!
//! # Forward compatibility
//!
//! Feature strings and `host_kind` are plain strings on the wire. A client
//! ignores strings it does not know and fields it does not know, so a
//! newer host never breaks an older phone. Adding a feature means adding a
//! constant to [`feature`] and returning it from [`host_features`] for the
//! hosts that serve it; `remote_protocol` is bumped only for a change an
//! older client cannot ignore.
//!
//! # Mobile RPC methods
//!
//! [`MOBILE_METHODS`] lists the methods each host serves from its mobile
//! module (`src-server/src/mobile.rs`, `src-tauri/src/mobile_rpc.rs`),
//! which the hosts' dispatchers reach through one guard arm. A new mobile
//! method is added to this list, to both modules, and to the remote role
//! table (`remote_access::methods`) and scope table
//! (`remote_access::scope`); a test fails while a row is missing.

use crate::rpc::Capabilities;

/// Version of the remote (phone to host) RPC contract. Bump only for a
/// change an older client cannot ignore; additive changes are features.
/// A reply without the field (a legacy host) reads as `0`.
pub const REMOTE_PROTOCOL: u32 = 1;

/// The error message a legacy headless server returns for `capabilities`.
pub const LEGACY_UNKNOWN_METHOD: &str = "Unknown method: capabilities";

/// Methods served by each host's mobile module rather than its main
/// dispatcher. Every entry needs a row in the remote role and scope tables.
pub const MOBILE_METHODS: &[&str] = &["capabilities"];

/// Which kind of host answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    /// The desktop app sharing this machine (`claudette-app`).
    Desktop,
    /// The headless `claudette-server`.
    Server,
}

impl HostKind {
    /// The `host_kind` string on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            HostKind::Desktop => "desktop",
            HostKind::Server => "server",
        }
    }
}

/// The feature strings a host may advertise.
pub mod feature {
    /// Read chats and send prompts (`load_chat_history`, `send_chat_message`).
    pub const CHAT: &str = "chat";
    /// Approve or reject a plan (`submit_plan_approval`).
    pub const PLAN_APPROVAL: &str = "plan_approval";
    /// Answer an agent's question (`submit_agent_answer`).
    pub const AGENT_QUESTIONS: &str = "agent_questions";
    /// Answer tool permission prompts (`agent-permission-prompt`,
    /// `submit_agent_approval`).
    pub const PERMISSION_PROMPTS: &str = "permission_prompts";
    /// Workspace and commit diffs (`load_diff_files`, `load_file_diff`,
    /// `load_commit_file_diff`).
    pub const DIFF: &str = "diff";
    /// Paged chat snapshots (`get_chat_snapshot`).
    pub const CHAT_SNAPSHOT: &str = "chat_snapshot";
    /// Restore an archived workspace (`restore_workspace`).
    pub const RESTORE_WORKSPACE: &str = "restore_workspace";
    /// Software factories over the desktop's `factory_*` methods. Reserved:
    /// no host advertises it until those methods are reachable remotely.
    pub const FACTORIES: &str = "factories";
}

/// What every host a release or more older supports: the features a
/// client assumes when the host answers the legacy way (see the module
/// docs). Never shrinks.
pub const BASELINE_FEATURES: &[&str] = &[
    feature::CHAT,
    feature::PLAN_APPROVAL,
    feature::AGENT_QUESTIONS,
    feature::PERMISSION_PROMPTS,
    feature::DIFF,
    feature::CHAT_SNAPSHOT,
    feature::RESTORE_WORKSPACE,
];

/// The features a host of this kind advertises, sorted.
pub fn host_features(kind: HostKind) -> Vec<&'static str> {
    // Features only one kind serves (factories on the desktop, once A4
    // makes them reachable) go here.
    let only_this_kind: &[&str] = match kind {
        HostKind::Desktop => &[],
        HostKind::Server => &[],
    };
    let mut features = BASELINE_FEATURES.to_vec();
    features.extend_from_slice(only_this_kind);
    features.sort_unstable();
    features
}

/// The `capabilities` reply for a host. `protocol`, `version` and
/// `methods` describe the surface answering (see [`Capabilities`]);
/// `methods` is sorted here.
pub fn reply(
    kind: HostKind,
    protocol: &str,
    version: u32,
    app_version: &str,
    methods: &[&str],
) -> Capabilities {
    let mut methods: Vec<String> = methods.iter().map(|m| m.to_string()).collect();
    methods.sort();
    methods.dedup();
    Capabilities {
        protocol: protocol.to_string(),
        version,
        app_version: app_version.to_string(),
        methods,
        remote_protocol: REMOTE_PROTOCOL,
        host_kind: Some(kind.as_str().to_string()),
        features: Some(host_features(kind).into_iter().map(String::from).collect()),
    }
}

/// The features a client may use, given the outcome of its `capabilities`
/// call: the reply's `result`, or its error message.
///
/// - A reply with a `features` list: those strings, unknown ones included
///   (a client ignores what it does not recognise).
/// - A reply without one (legacy desktop) or the error
///   [`LEGACY_UNKNOWN_METHOD`] (legacy headless server):
///   [`BASELINE_FEATURES`].
/// - Any other error: returned as is; the host's features are unknown.
pub fn features_from_reply(reply: Result<&serde_json::Value, &str>) -> Result<Vec<String>, String> {
    let baseline = || BASELINE_FEATURES.iter().map(|f| f.to_string()).collect();
    match reply {
        Ok(result) => Ok(match result.get("features").and_then(|f| f.as_array()) {
            Some(list) => list
                .iter()
                .filter_map(|f| f.as_str().map(String::from))
                .collect(),
            None => baseline(),
        }),
        Err(LEGACY_UNKNOWN_METHOD) => Ok(baseline()),
        Err(other) => Err(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn baseline() -> Vec<String> {
        BASELINE_FEATURES.iter().map(|f| f.to_string()).collect()
    }

    /// A legacy headless server's reply is the bare unknown-method error.
    #[test]
    fn a_legacy_server_means_baseline_features() {
        assert_eq!(
            features_from_reply(Err("Unknown method: capabilities")),
            Ok(baseline())
        );
    }

    /// A legacy desktop answers with the CLI's record and no `features`.
    #[test]
    fn a_legacy_desktop_reply_means_baseline_features() {
        let legacy = json!({
            "protocol": "claudette-ipc",
            "version": 1,
            "app_version": "0.30.0",
            "methods": ["capabilities", "version"],
        });
        assert_eq!(features_from_reply(Ok(&legacy)), Ok(baseline()));
        // The extended type still reads it (a newer client, older host).
        let parsed: Capabilities = serde_json::from_value(legacy).unwrap();
        assert_eq!(parsed.remote_protocol, 0);
        assert_eq!(parsed.host_kind, None);
        assert_eq!(parsed.features, None);
    }

    /// A refusal or transport failure is not a legacy answer.
    #[test]
    fn other_errors_are_not_read_as_baseline() {
        assert_eq!(
            features_from_reply(Err("Must authenticate first")),
            Err("Must authenticate first".to_string())
        );
    }

    /// A newer host's unknown features and fields don't break the parse.
    #[test]
    fn unknown_features_and_fields_from_a_newer_host_are_kept_and_ignored() {
        let newer = json!({
            "protocol": "claudette-ws",
            "version": 1,
            "app_version": "9.9.9",
            "methods": [],
            "remote_protocol": 7,
            "host_kind": "toaster",
            "features": ["chat", "teleport"],
            "something_new": {"x": 1},
        });
        assert_eq!(
            features_from_reply(Ok(&newer)),
            Ok(vec!["chat".to_string(), "teleport".to_string()])
        );
        let parsed: Capabilities = serde_json::from_value(newer).unwrap();
        assert_eq!(parsed.host_kind.as_deref(), Some("toaster"));
        assert_eq!(parsed.remote_protocol, 7);
    }

    #[test]
    fn the_reply_carries_the_documented_shape() {
        let value = serde_json::to_value(reply(
            HostKind::Server,
            "claudette-ws",
            1,
            "1.2.3",
            &["b", "a"],
        ))
        .unwrap();
        assert_eq!(
            value,
            json!({
                "protocol": "claudette-ws",
                "version": 1,
                "app_version": "1.2.3",
                "methods": ["a", "b"],
                "remote_protocol": REMOTE_PROTOCOL,
                "host_kind": "server",
                "features": host_features(HostKind::Server),
            })
        );
    }

    /// Every host advertises at least the baseline: a host that drops a
    /// baseline feature would look, to an older phone, like it has it.
    #[test]
    fn every_host_advertises_the_baseline() {
        for kind in [HostKind::Desktop, HostKind::Server] {
            let features = host_features(kind);
            for f in BASELINE_FEATURES {
                assert!(features.contains(f), "{kind:?} lacks baseline {f}");
            }
        }
    }

    /// Factories aren't reachable remotely yet, so nothing advertises them.
    #[test]
    fn no_host_advertises_factories_yet() {
        for kind in [HostKind::Desktop, HostKind::Server] {
            assert!(!host_features(kind).contains(&feature::FACTORIES));
        }
    }

    /// The role check is default deny: a mobile method without a row is
    /// refused for everyone. `capabilities` must stay reachable by every
    /// role, or a Viewer phone could not gate anything.
    #[test]
    fn every_mobile_method_has_a_role_and_a_scope() {
        use crate::remote_access::{Role, methods::required_role, scope::method_scope};
        for m in MOBILE_METHODS {
            assert!(required_role(m).is_some(), "{m} has no remote role");
            assert!(method_scope(m).is_some(), "{m} has no scope rule");
        }
        assert_eq!(required_role("capabilities"), Some(Role::Viewer));
    }
}
