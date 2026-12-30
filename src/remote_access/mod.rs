//! Who a remote caller is and what it may do on this machine.
//!
//! Every paired device (and, later, every relay session) reaches the host
//! through one RPC surface. This module is the single authority for that
//! surface, shared by the desktop's in-process host, the standalone
//! `claudette-server`, and any future acceptor:
//!
//! - [`Role`]: the ordered roles a caller can hold.
//! - [`CallerContext`]: the authenticated identity of one connection.
//! - [`methods::REMOTE_METHODS`]: the method → minimum-role table. A method
//!   not in it is refused for every remote caller (default deny).
//! - [`authorize`] and [`authorize_scoped`]: the only ways to obtain an
//!   [`AuthorizedCall`], which is what a host's dispatch takes. A host
//!   therefore cannot be reached with a call that skipped the check.
//! - [`scope::Scope`]: what part of the machine the caller may see. Only
//!   [`authorize_scoped`] admits a caller whose scope is narrower than the
//!   whole machine (a person grant, #1126).
//!
//! Local callers (the CLI over IPC, the GUI itself) never pass through here.

pub mod confine;
pub mod events;
pub mod factory_sessions;
pub mod methods;
pub mod scope;
mod scope_diff;

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent::{AcpAnswer, acp_answer};

/// What a remote caller may do. Ordered: each role includes everything the
/// roles before it may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Read chats, diffs, snapshots and events.
    Viewer,
    /// + send, steer and queue prompts; answer the agent's questions (see
    ///   [`check_answer`]).
    Collaborator,
    /// + approve plans and tools; stop the agent.
    Approver,
    /// + terminals; create, archive and restore workspaces.
    Operator,
    /// Everything, including settings. Devices paired before roles existed
    /// are Owners.
    Owner,
}

impl Role {
    /// Every role, lowest first.
    pub const ALL: [Role; 5] = [
        Role::Viewer,
        Role::Collaborator,
        Role::Approver,
        Role::Operator,
        Role::Owner,
    ];

    /// The role given to a paired session that has none recorded: every
    /// device paired before roles existed keeps full access.
    pub fn legacy_default() -> Self {
        Role::Owner
    }

    /// The wire / config spelling (`"viewer"`, …).
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Viewer => "viewer",
            Role::Collaborator => "collaborator",
            Role::Approver => "approver",
            Role::Operator => "operator",
            Role::Owner => "owner",
        }
    }
}

impl std::str::FromStr for Role {
    type Err = String;

    /// Parse the wire / config spelling, ignoring case (`"viewer"`, `"Owner"`).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Role::ALL
            .into_iter()
            .find(|role| role.as_str().eq_ignore_ascii_case(s.trim()))
            .ok_or_else(|| {
                let names: Vec<&str> = Role::ALL.iter().map(|r| r.as_str()).collect();
                format!("unknown role {s:?}; expected one of {}", names.join(", "))
            })
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Role::Viewer => "Viewer",
            Role::Collaborator => "Collaborator",
            Role::Approver => "Approver",
            Role::Operator => "Operator",
            Role::Owner => "Owner",
        };
        f.write_str(name)
    }
}

/// The authenticated identity behind one remote connection.
///
/// Built by the acceptor from what it authenticated (today: a paired
/// session in `server.toml`, or a relayed session). `#[non_exhaustive]`;
/// build one with [`CallerContext::paired_session`] or
/// [`CallerContext::relay_session`].
///
/// Paired devices and own-account devices see the whole machine. A person
/// from another account sees what their grant names (`scope`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CallerContext {
    /// Stable, non-secret id of the paired session. Never the session token.
    pub session_id: String,
    /// The name the client gave when it paired.
    pub client_name: String,
    pub role: Role,
    /// Relayed sessions: the guest's device id (base64url Ed25519 key).
    pub device_id: Option<String>,
    /// Relayed sessions: the guest's relay account id.
    pub account_id: Option<String>,
    /// What part of the machine the caller may see.
    pub scope: Arc<scope::Scope>,
    /// The host's own cleanup after this caller's access ended (stopping
    /// agents it prompted), not a request the caller sent. Such a call is
    /// never the factory owner's own, whatever the role ([`Self::is_owner_acting`]).
    pub host_cleanup: bool,
    /// Relayed sessions: the verified fingerprint of the guest's account
    /// (its pinned device log). What attribution records as the identity.
    pub account_fingerprint: Option<String>,
    /// Relayed sessions: the name the relay supplied for the guest's
    /// account. Unverified: shown next to the fingerprint, never trusted.
    pub display_name: Option<String>,
    /// Relayed sessions: the guest is a device of this host's own account.
    pub own_account: bool,
    /// Relayed sessions: the relay the session came through, which with
    /// `account_id` is what a person grant is keyed by. `None` when the
    /// acceptor has no person grants.
    pub relay_origin: Option<String>,
}

impl CallerContext {
    /// A caller authenticated by a paired-session token.
    pub fn paired_session(
        session_id: impl Into<String>,
        client_name: impl Into<String>,
        role: Role,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            client_name: client_name.into(),
            role,
            device_id: None,
            account_id: None,
            scope: Arc::new(scope::Scope::Machine),
            host_cleanup: false,
            account_fingerprint: None,
            display_name: None,
            own_account: false,
            relay_origin: None,
        }
    }

    /// A caller authenticated by a relayed session's Noise handshake
    /// (`relay/PROTOCOL.md` §10). `session_id` is the logical session id,
    /// `client_name` the device name from the verified device log. The
    /// role can change while the session is live, so hosts build a fresh
    /// context per request from the session's current role
    /// ([`crate::relay::session::LogicalSession::caller`]), and likewise
    /// the scope (own devices: the whole machine; another account's: what
    /// its grant names).
    pub fn relay_session(
        session_id: impl Into<String>,
        client_name: impl Into<String>,
        role: Role,
        scope: Arc<scope::Scope>,
        device_id: impl Into<String>,
        account_id: impl Into<String>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            client_name: client_name.into(),
            role,
            device_id: Some(device_id.into()),
            account_id: Some(account_id.into()),
            scope,
            host_cleanup: false,
            account_fingerprint: None,
            display_name: None,
            own_account: false,
            relay_origin: None,
        }
    }

    /// Add the relay a relayed caller's session came through.
    pub fn with_relay_origin(mut self, relay_origin: Option<String>) -> Self {
        self.relay_origin = relay_origin;
        self
    }

    /// Whether this call acts as the machine's owner for owner-only side
    /// effects (a factory lead's held wakes, D34): an Owner of the whole
    /// machine making its own request. Decided from the authorized role,
    /// never from a param.
    pub fn is_owner_acting(&self) -> bool {
        self.role == Role::Owner && self.scope.is_machine() && !self.host_cleanup
    }

    /// Add who a relayed caller's account is: its verified fingerprint,
    /// the relay-supplied (unverified) name, and whether it is this
    /// host's own account. Used to attribute what the caller does (#1127).
    pub fn with_account_identity(
        mut self,
        account_fingerprint: impl Into<String>,
        display_name: Option<String>,
        own_account: bool,
    ) -> Self {
        self.account_fingerprint = Some(account_fingerprint.into());
        self.display_name = display_name.filter(|n| !n.trim().is_empty());
        self.own_account = own_account;
        self
    }
}

/// A call that passed [`authorize`]. Hosts take this instead of a bare
/// method name, so nothing can reach a host's dispatch unchecked. The
/// params are the exact ones that were checked.
#[derive(Debug)]
pub struct AuthorizedCall {
    caller: CallerContext,
    method: String,
    params: Value,
}

impl AuthorizedCall {
    pub fn caller(&self) -> &CallerContext {
        &self.caller
    }

    pub fn method(&self) -> &str {
        &self.method
    }

    pub fn params(&self) -> &Value {
        &self.params
    }

    pub fn into_parts(self) -> (CallerContext, String, Value) {
        (self.caller, self.method, self.params)
    }
}

/// Stable machine-readable code carried in a refusal's `error.data.code`.
pub const FORBIDDEN_CODE: &str = "forbidden";

/// JSON-RPC `error.code` for a refusal, in the spec's implementation-
/// defined server-error range. Existing codes: -1 (handler failure), -2
/// (authentication), and -3, which the client transport uses for "the
/// connection closed"; clients display `error.message`.
pub const FORBIDDEN_RPC_CODE: i64 = -32003;

/// Setting-key prefixes a remote caller may never write, whatever its role:
/// relay configuration and role grants.
pub const PROTECTED_SETTING_PREFIXES: &[&str] = &["relay_", "remote_access_"];

/// The most permissive `permission_level` a caller below
/// [`Role::Approver`] may prompt with: it still asks before shell commands
/// and other gated tools. `full` (and an absent level, which both hosts
/// treat as `full`) bypasses approval entirely, which would let a
/// Collaborator approve tools by proxy, so it is clamped to this.
pub const COLLABORATOR_MAX_PERMISSION_LEVEL: &str = "standard";

/// The levels a caller below [`Role::Approver`] may keep as sent.
const LEVELS_AT_OR_BELOW_CLAMP: &[&str] = &["readonly", COLLABORATOR_MAX_PERMISSION_LEVEL];

/// Why a remote call was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessDenied {
    /// Not in [`methods::REMOTE_METHODS`].
    UnknownMethod { method: String },
    /// The caller's role is below the method's minimum.
    RoleTooLow {
        method: String,
        required: Role,
        actual: Role,
    },
    /// A write to a [`PROTECTED_SETTING_PREFIXES`] key.
    ProtectedSetting { key: String },
    /// Prompting or steering an agent that runs without tool approval
    /// (`full`), from a caller who can't approve tools. For steering, a
    /// session whose level the host can't tell counts too.
    RunningWithoutApproval { actual: Role },
    /// An answer to an agent's question that selects an option which can cover
    /// later requests too, from a caller who can't approve tools (see
    /// [`check_answer`]).
    LastingAnswer { actual: Role },
    /// A path or revision outside what this machine shares (see
    /// [`confine`]).
    OutsideSharedWorkspace { detail: String },
    /// Outside what the caller's person grant covers (see [`scope`]).
    NotGranted { detail: String },
    /// Prompting, steering or answering a factory's lead, worker or
    /// reviewer from a caller that is not the owner acting (see
    /// [`factory_sessions`]).
    FactorySession { actual: Role },
    /// The same, for a chat no factory names: its workspace was created
    /// while a factory was setting one up in the repository, so it may be
    /// the factory's (see [`crate::factory::workspace_hold`]).
    FactorySetup { actual: Role },
    /// The same, for the chat of a bot (see [`factory_sessions`]).
    BotSession { actual: Role },
    /// The host could not read whether the chat is a factory's, so a
    /// caller that is not the owner acting is refused (fail closed).
    FactoryUnchecked { actual: Role },
}

impl fmt::Display for AccessDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Same text as a host's own unknown-method error, so clients
            // and tests that match on it are unaffected.
            AccessDenied::UnknownMethod { method } => write!(f, "Unknown method: {method}"),
            AccessDenied::RoleTooLow {
                method,
                required,
                actual,
            } => write!(
                f,
                "Forbidden: {method} needs the {required} role; this device is a {actual}"
            ),
            AccessDenied::ProtectedSetting { key } => write!(
                f,
                "Forbidden: the setting {key} can't be changed from another device"
            ),
            AccessDenied::RunningWithoutApproval { actual } => write!(
                f,
                "Forbidden: this chat's agent is running without tool approval; \
                 prompting it needs the Approver role, and this device is a {actual}"
            ),
            AccessDenied::LastingAnswer { actual } => write!(
                f,
                "Forbidden: this choice can cover the agent's later requests too, so it needs \
                 the Approver role, and this device is a {actual}"
            ),
            AccessDenied::FactorySession { actual } => write!(
                f,
                "Forbidden: this chat belongs to a factory, and only the Owner of this \
                 machine can prompt a factory's agents; this device is a {actual}"
            ),
            AccessDenied::FactorySetup { actual } => write!(
                f,
                "Forbidden: a factory is being set up in this repository, and until it \
                 finishes only the Owner of this machine can prompt a chat in a workspace \
                 created there; this device is a {actual}. Try again when setup ends"
            ),
            AccessDenied::BotSession { actual } => write!(
                f,
                "Forbidden: a bot works in this chat, or is about to, and only the Owner of \
                 this machine can prompt it; this device is a {actual}"
            ),
            AccessDenied::FactoryUnchecked { actual } => write!(
                f,
                "Forbidden: this machine could not check whether this chat can be prompted \
                 from another device right now; this device is a {actual}. Try again"
            ),
            AccessDenied::OutsideSharedWorkspace { detail }
            | AccessDenied::NotGranted { detail } => {
                write!(f, "Forbidden: {detail}")
            }
        }
    }
}

impl std::error::Error for AccessDenied {}

impl AccessDenied {
    /// The JSON-RPC `error` object for this refusal: numeric code, the
    /// human message clients display, and the stable code in `data`.
    pub fn rpc_error(&self) -> Value {
        let mut data = json!({ "code": FORBIDDEN_CODE });
        match self {
            AccessDenied::UnknownMethod { .. } => {
                data["reason"] = json!("unknown_method");
            }
            AccessDenied::RoleTooLow {
                required, actual, ..
            } => {
                data["reason"] = json!("role");
                data["required_role"] = json!(required);
                data["role"] = json!(actual);
            }
            AccessDenied::ProtectedSetting { .. } => {
                data["reason"] = json!("protected_setting");
            }
            AccessDenied::OutsideSharedWorkspace { .. } => {
                data["reason"] = json!("outside_shared_workspace");
            }
            AccessDenied::NotGranted { .. } => {
                data["reason"] = json!("not_granted");
            }
            AccessDenied::RunningWithoutApproval { actual } => {
                data["reason"] = json!("running_without_approval");
                data["required_role"] = json!(Role::Approver);
                data["role"] = json!(actual);
            }
            AccessDenied::LastingAnswer { actual } => {
                data["reason"] = json!("lasting_answer");
                data["required_role"] = json!(Role::Approver);
                data["role"] = json!(actual);
            }
            AccessDenied::FactorySession { actual } => {
                data["reason"] = json!("factory_session");
                data["required_role"] = json!(Role::Owner);
                data["role"] = json!(actual);
            }
            AccessDenied::FactorySetup { actual } => {
                data["reason"] = json!("factory_setup");
                data["role"] = json!(actual);
            }
            AccessDenied::BotSession { actual } => {
                data["reason"] = json!("bot_session");
                data["required_role"] = json!(Role::Owner);
                data["role"] = json!(actual);
            }
            AccessDenied::FactoryUnchecked { actual } => {
                data["reason"] = json!("factory_unchecked");
                data["role"] = json!(actual);
            }
        }
        json!({
            "code": FORBIDDEN_RPC_CODE,
            "message": self.to_string(),
            "data": data,
        })
    }
}

/// Whether a remote caller may write the setting `key`. Called by
/// [`authorize`] and again by every host's `set_app_setting` handler.
pub fn check_remote_setting_write(key: &str) -> Result<(), AccessDenied> {
    let lower = key.to_ascii_lowercase();
    if PROTECTED_SETTING_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return Err(AccessDenied::ProtectedSetting {
            key: key.to_string(),
        });
    }
    Ok(())
}

/// Whether a caller may steer or queue a message into a session that is
/// running now. A queued or steered message runs at the level the session
/// was started with, so below [`Role::Approver`] that level must not
/// bypass approval. `session_bypasses_approval` is `None` when the host
/// can't tell, which is refused below Approver.
pub fn check_steer(
    caller: &CallerContext,
    session_bypasses_approval: Option<bool>,
) -> Result<(), AccessDenied> {
    if may_bypass_approval(caller) || session_bypasses_approval == Some(false) {
        return Ok(());
    }
    Err(AccessDenied::RunningWithoutApproval {
        actual: caller.role,
    })
}

/// Whether a caller may send a new prompt to a session. Its level is
/// clamped by [`authorize`], but a host may hand the prompt to an agent
/// that is already running at `full` and restart it only later, so below
/// [`Role::Approver`] a live bypassing agent is refused. No live agent
/// (`None`) is fine: the next turn spawns at the clamped level.
pub fn check_prompt(
    caller: &CallerContext,
    session_bypasses_approval: Option<bool>,
) -> Result<(), AccessDenied> {
    if may_bypass_approval(caller) || session_bypasses_approval != Some(true) {
        return Ok(());
    }
    Err(AccessDenied::RunningWithoutApproval {
        actual: caller.role,
    })
}

/// What an answer to the pending request `input` selects, or why the host
/// refuses it. Both hosts call this before they take the prompt down, so a
/// refused answer leaves it for someone who may give it.
///
/// Some agents ask a permission as a question. Answering is a Collaborator's,
/// also with an option that allows the request once, but one that can cover
/// later requests is an approval that lasts, and needs an Approver. `role` is
/// the remote caller's, or `None` for this machine's own user.
pub fn check_answer<'a>(
    role: Option<Role>,
    input: &'a Value,
    answers: &std::collections::HashMap<String, String>,
    option_id: Option<&str>,
) -> Result<AcpAnswer<'a>, String> {
    let answer = acp_answer(input, answers, option_id)?;
    match role {
        Some(actual) if actual < Role::Approver && matches!(answer, AcpAnswer::MayLast(_)) => {
            Err(AccessDenied::LastingAnswer { actual }.to_string())
        }
        _ => Ok(answer),
    }
}

/// Whether `caller` may run or steer an agent without tool approval: an
/// Approver or above over the whole machine. An agent that skips approval
/// can act anywhere on the disk, so a scoped caller never may (D67).
fn may_bypass_approval(caller: &CallerContext) -> bool {
    caller.role >= Role::Approver && caller.scope.is_machine()
}

/// Check one remote call against the caller's role, for a caller that may
/// see the whole machine. A caller with a narrower scope is refused here
/// (fail closed): it needs [`authorize_scoped`]. May rewrite params (see
/// [`clamp_permission_level`]); the call carries the rewritten ones.
pub fn authorize(
    caller: &CallerContext,
    method: &str,
    params: Value,
) -> Result<AuthorizedCall, AccessDenied> {
    if !caller.scope.is_machine() {
        return Err(AccessDenied::NotGranted {
            detail: format!("{method} could not be checked against what is shared with you"),
        });
    }
    authorize_role(caller, method, params)
}

/// [`authorize`] for any caller: the role check, then the caller's scope
/// ([`scope::check_call`]) against `env`. The only way a caller with a
/// narrower scope than the whole machine reaches a host.
pub fn authorize_scoped(
    caller: &CallerContext,
    method: &str,
    params: Value,
    env: &scope::ScopeEnv<'_>,
) -> Result<AuthorizedCall, AccessDenied> {
    let mut call = authorize_role(caller, method, params)?;
    scope::check_call(&caller.scope, env, method, &mut call.params)?;
    Ok(call)
}

/// The checks of [`authorize_scoped`] that need git: a scoped caller's
/// diff request gets the revision worked out on the host, or refused
/// ([`scope_diff`]). Run after [`authorize_scoped`], before dispatching;
/// a whole-machine caller's call passes unchanged.
pub async fn confine_scoped_call(
    mut call: AuthorizedCall,
    db_path: &std::path::Path,
) -> Result<AuthorizedCall, AccessDenied> {
    let scope = std::sync::Arc::clone(&call.caller.scope);
    scope_diff::confine(&scope, db_path, &call.method, &mut call.params).await?;
    Ok(call)
}

/// Check the files a call carries ([`crate::ops::attachments::check_remote`]):
/// a client's word for what a file is, and its name for it, are not taken.
/// Run on every remote call right before it is dispatched, so a refused one
/// leaves nothing behind. Only a method that takes files costs the work. The
/// error is for the caller to read.
pub fn check_attachments(mut call: AuthorizedCall) -> Result<AuthorizedCall, String> {
    if ATTACHMENT_METHODS.contains(&call.method.as_str()) {
        crate::ops::attachments::check_remote(&mut call.params)?;
    }
    Ok(call)
}

fn authorize_role(
    caller: &CallerContext,
    method: &str,
    mut params: Value,
) -> Result<AuthorizedCall, AccessDenied> {
    let Some(required) = methods::required_role(method) else {
        return Err(AccessDenied::UnknownMethod {
            method: method.to_string(),
        });
    };
    if caller.role < required {
        return Err(AccessDenied::RoleTooLow {
            method: method.to_string(),
            required,
            actual: caller.role,
        });
    }
    check_params(caller, method, &mut params)?;
    Ok(AuthorizedCall {
        caller: caller.clone(),
        method: method.to_string(),
        params,
    })
}

/// Methods whose handler reads `attachments`. A test finds them in the hosts'
/// handlers, so one that is missing here fails it. `send_chat_photos` refuses
/// `attachments` and checks its photos itself.
pub const ATTACHMENT_METHODS: &[&str] = &["send_chat_message", "steer_queued_chat_message"];

/// Methods that send a prompt to an agent: each gets the permission
/// clamp below and the running-without-approval check
/// ([`check_prompt`]) at every acceptor. A new prompting method must be
/// listed here, or it skips both.
pub const PROMPT_METHODS: &[&str] = &["send_chat_message", "send_chat_photos"];

/// Whether `method` sends a prompt ([`PROMPT_METHODS`]).
pub fn is_prompt_method(method: &str) -> bool {
    PROMPT_METHODS.contains(&method)
}

/// Rules that depend on params, not just the method name.
fn check_params(
    caller: &CallerContext,
    method: &str,
    params: &mut Value,
) -> Result<(), AccessDenied> {
    match method {
        "set_app_setting" => {
            // Read `key` exactly as the handlers do: a non-string is "".
            let key = params.get("key").and_then(Value::as_str).unwrap_or("");
            check_remote_setting_write(key)
        }
        // A scoped caller is clamped whatever its role (D67, defence in
        // depth: a scoped grant is Viewer, which cannot prompt at all).
        m if is_prompt_method(m) && !may_bypass_approval(caller) => {
            clamp_permission_level(params);
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Rewrite a prompt's `permission_level` so it never bypasses approval:
/// `full`, absent, or not a string becomes
/// [`COLLABORATOR_MAX_PERMISSION_LEVEL`]; `readonly` and `standard` are
/// kept; any other string becomes `readonly` (what every backend already
/// reads an unknown level as). Older clients that send no level keep
/// working, at the clamped level.
fn clamp_permission_level(params: &mut Value) {
    if !params.is_object() {
        // Both hosts read a missing level as `full`; make it explicit.
        *params = json!({});
    }
    let clamped = match params.get("permission_level") {
        Some(Value::String(level)) if LEVELS_AT_OR_BELOW_CLAMP.contains(&level.as_str()) => return,
        Some(Value::String(level)) if level != "full" => "readonly",
        _ => COLLABORATOR_MAX_PERMISSION_LEVEL,
    };
    params["permission_level"] = json!(clamped);
}

#[cfg(test)]
mod tests;
