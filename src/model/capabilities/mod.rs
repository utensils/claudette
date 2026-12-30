//! The capability handshake a remote client (the phone) makes with a host,
//! and the declarations of every mobile-facing RPC method and feature.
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
//!   "features": ["agent_questions", "chat", ...], // sorted
//!   "role": "viewer"                  // remote callers only; see below
//! }
//! ```
//!
//! The first four fields are the desktop's reply from before this
//! handshake existed; the CLI prints it, so they never change meaning. The
//! rest are additive.
//!
//! # The caller's role
//!
//! `role` is the calling device's effective role on this connection, one
//! of `viewer`, `collaborator`, `approver`, `operator`, `owner`, written
//! by the remote transport from the authenticated caller ([`role`]), on
//! both hosts and on relayed sessions. It is the role every call is
//! checked against, so a person grant applied as Viewer reads `viewer`. It
//! is only the role: a grant's workspaces and repositories are not listed.
//! The CLI's reply (local, no caller) has no `role` key.
//!
//! It is **advisory**: it lets a phone hide what its role can't do, and
//! every method is still checked on the host. A client:
//!
//! - **no `role` key** (a host that predates it, or `null`): role unknown;
//!   fall back to what refusals reveal, as before.
//! - **a role it knows:** gate on it.
//! - **anything else** (a role a newer host added, a non-string): treat as
//!   the lowest role it knows (Viewer), never as unknown or Owner.
//! - A relayed session's role can change while it is live; the host then
//!   sends `relay-role-changed`, and the client asks `capabilities` again.
//!
//! # Legacy hosts (v0.29 and later)
//!
//! A host from v0.29 up to the release before this handshake answers in one
//! of two ways, and a client treats **both** as "[`BASELINE_FEATURES`]
//! only":
//!
//! - **Headless server:** the error message `Unknown method: capabilities`
//!   ([`LEGACY_UNKNOWN_METHOD`]), as for any method it does not serve.
//!   Match the message, not the error code: the handler's error and the
//!   role check's refusal carry different codes.
//! - **Desktop host:** a reply with the four legacy fields and no
//!   `features` key (it has answered `capabilities` for the CLI since
//!   before pairing existed, and paired devices reach the same arm).
//!
//! v0.28 and earlier are not supported: the desktop could not share the
//! machine, and the server lacked `load_commit_file_diff`, so the baseline
//! does not describe them.
//!
//! Any other error (a dropped socket, a refused call) is not a legacy
//! answer: the client does not know what the host supports and should
//! retry rather than assume. [`features_from_reply`] implements the rule.
//!
//! # Forward compatibility
//!
//! - Feature strings and `host_kind` are plain strings on the wire. A
//!   client ignores strings and fields it does not know, so a newer host
//!   never breaks an older phone.
//! - A `remote_protocol` higher than the client knows: treat it as the
//!   highest version the client knows and rely on `features`. A bump marks
//!   a change an older client cannot ignore, and such a change also comes
//!   with a feature string the older client won't use. A missing value
//!   (`0`) is a legacy host.
//! - `features` describes the **host**, not the caller. A feature listed
//!   there can still be refused for the caller's role (a Viewer can't
//!   approve a plan): a client combines `features` with its own role
//!   (`role`, below).
//!
//! # Feature areas
//!
//! Each feature area owns one file here ([`inbox`], [`changes`],
//! [`usage`], [`factories`]) and one on each host
//! (`src-server/src/mobile/<area>.rs`, `src-tauri/src/mobile_rpc/<area>.rs`).
//! An area declares its methods (name, role, scope, hosts) and features
//! (name, hosts) in its [`Area`]; the role table, the scope table, each
//! host's routing and `capabilities` collect them from [`AREAS`]. Work in
//! one area therefore never edits another area's file, the shared tables,
//! or the hosts' dispatchers (`handler.rs`, `remote_host.rs`, `ipc.rs`).
//!
//! [`BASELINE_FEATURES`] is frozen: it is what a client assumes of a legacy
//! host, so adding to it would make a newer phone offer the feature to a
//! v0.30 host that answers `Unknown method`. A new feature both hosts
//! serve is declared in its area with [`Hosts::Both`].
//!
//! ## Adding a method
//!
//! 1. A [`MobileMethod`] in the area's `METHODS`: its role (the lowest that
//!    may call it) and its [`MethodScope`] (how a caller with a narrower
//!    grant than the whole machine is checked). The name must not collide
//!    with a method a host already serves (a test checks `handler.rs`).
//! 2. A `Listing` method also needs an arm in
//!    [`crate::remote_access::scope::filter_result`], or a scoped caller
//!    gets `null` instead of its filtered result.
//! 3. An arm in the area's file on every host its `hosts` names; tests in
//!    `src-server/tests/remote_method_coverage.rs` fail while one is
//!    missing or an arm has no declaration.
//! 4. Shared logic in `src/ops/`, `(db, hooks, params) -> Result<_, OpsError>`.
//!
//! ## Adding an event
//!
//! Events have no area home yet; a new one needs a row in
//! [`crate::remote_access::events::REMOTE_EVENTS`] (or only Owners receive
//! it), in [`crate::remote_access::scope::EVENT_SCOPES`] (or scoped
//! callers never receive it), and, for the desktop, in `FORWARDED_EVENTS`
//! in `src-tauri/src/remote_host.rs`. Event names may contain only
//! alphanumerics, `-`, `/`, `:` and `_` (no `.`): Tauri refuses to emit any
//! other name, on the desktop and in the phone's webview.

pub mod changes;
pub mod factories;
pub mod inbox;
pub mod role;
pub mod usage;

use crate::remote_access::Role;
use crate::remote_access::scope::MethodScope;
use crate::rpc::Capabilities;

/// Version of the remote (phone to host) RPC contract. Bump only for a
/// change an older client cannot ignore; additive changes are features.
/// A reply without the field (a legacy host) reads as `0`.
pub const REMOTE_PROTOCOL: u32 = 1;

/// The error message a legacy headless server returns for `capabilities`.
pub const LEGACY_UNKNOWN_METHOD: &str = "Unknown method: capabilities";

/// The handshake itself. Its role and scope rows predate the areas and
/// stay in the shared tables.
pub const CAPABILITIES: &str = "capabilities";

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

/// Which hosts serve a method or feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hosts {
    Both,
    DesktopOnly,
    ServerOnly,
}

impl Hosts {
    pub fn serves(self, kind: HostKind) -> bool {
        matches!(
            (self, kind),
            (Hosts::Both, _)
                | (Hosts::DesktopOnly, HostKind::Desktop)
                | (Hosts::ServerOnly, HostKind::Server)
        )
    }
}

/// A mobile-facing RPC method, declared in its area's file.
#[derive(Debug, Clone, Copy)]
pub struct MobileMethod {
    pub name: &'static str,
    /// The lowest role that may call it.
    pub role: Role,
    /// How a caller with a narrower grant than the whole machine is checked.
    pub scope: MethodScope,
    pub hosts: Hosts,
}

/// A feature string, declared in its area's file.
#[derive(Debug, Clone, Copy)]
pub struct AreaFeature {
    pub name: &'static str,
    pub hosts: Hosts,
}

/// One feature area's declarations.
#[derive(Debug, Clone, Copy)]
pub struct Area {
    pub name: &'static str,
    pub methods: &'static [MobileMethod],
    pub features: &'static [AreaFeature],
}

/// Every feature area. Pre-seeded so area work never edits this list.
pub const AREAS: &[Area] = &[inbox::AREA, changes::AREA, usage::AREA, factories::AREA];

/// The baseline feature strings.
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
}

/// What every v0.29-or-later host supports: the features a client assumes
/// when the host answers the legacy way (see the module docs).
///
/// **Frozen at exactly these seven.** Never add to it (a newer phone would
/// offer the new feature to a legacy host that lacks it) and never remove
/// from it (every host must keep serving these). A new feature goes in its
/// area, with [`Hosts::Both`] if both hosts serve it.
pub const BASELINE_FEATURES: &[&str] = &[
    feature::CHAT,
    feature::PLAN_APPROVAL,
    feature::AGENT_QUESTIONS,
    feature::PERMISSION_PROMPTS,
    feature::DIFF,
    feature::CHAT_SNAPSHOT,
    feature::RESTORE_WORKSPACE,
];

/// The features a host of this kind advertises, sorted: the baseline,
/// plus each area feature the host serves (the both-hosts features and
/// those only this kind serves).
pub fn host_features(kind: HostKind) -> Vec<&'static str> {
    let mut features = BASELINE_FEATURES.to_vec();
    features.extend(
        AREAS
            .iter()
            .flat_map(|area| area.features)
            .filter(|f| f.hosts.serves(kind))
            .map(|f| f.name),
    );
    features.sort_unstable();
    features
}

/// The area declaration of `name`, if it is an area method.
pub fn area_method(name: &str) -> Option<&'static MobileMethod> {
    AREAS
        .iter()
        .flat_map(|area| area.methods)
        .find(|m| m.name == name)
}

/// Whether `name` is served by the hosts' mobile modules (the handshake or
/// an area method) rather than their main dispatchers.
pub fn is_mobile_method(name: &str) -> bool {
    name == CAPABILITIES || area_method(name).is_some()
}

/// The mobile methods a host of this kind serves, the handshake included.
pub fn mobile_methods(kind: HostKind) -> Vec<&'static str> {
    std::iter::once(CAPABILITIES)
        .chain(
            AREAS
                .iter()
                .flat_map(|area| area.methods)
                .filter(|m| m.hosts.serves(kind))
                .map(|m| m.name),
        )
        .collect()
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
        // The caller's, added by the transport (`role::for_caller`).
        role: None,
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
mod tests;
