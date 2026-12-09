//! The seam between the WSS transport and whatever actually serves requests.
//!
//! The standalone `claudette-server` binary serves requests from its own
//! [`ServerState`] via [`crate::handler`]. The desktop app's "Share this
//! machine" runs the same transport in-process but implements [`RpcHost`]
//! on top of its own command core, so remote clients drive exactly the same
//! agent sessions the local window shows.
//!
//! Every call reaches a host as a [`AuthorizedCall`], which only
//! [`claudette::remote_access::authorize`] can produce: the caller's role
//! is checked against the shared method table before any host sees the
//! call, whichever host and whichever acceptor.

use std::path::PathBuf;
use std::sync::Arc;

use claudette::db::Database;
use claudette::remote_access::scope::{self, ScopeEnv};
use claudette::remote_access::{self, AccessDenied, AuthorizedCall, CallerContext};

use tokio::sync::broadcast;

use crate::ws::ServerState;

/// Serves JSON-RPC requests and publishes server-pushed events for the WSS
/// transport.
// `async_trait` adds `#[must_use]` to the boxed futures it generates, which
// newer clippy flags as `double_must_use`; nothing to fix in our code.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait RpcHost: Send + Sync + 'static {
    /// Handle one request that passed the role check. `Err` becomes a
    /// JSON-RPC error response.
    async fn dispatch(&self, call: AuthorizedCall) -> Result<serde_json::Value, String>;

    /// Subscribe to `{"event", "payload"}` envelopes to push to a client.
    fn subscribe(&self) -> broadcast::Receiver<serde_json::Value>;

    /// Whether the running agent session for `chat_session_id` executes
    /// tools without asking (`full`). `None` when there is no running
    /// session or its level is unknown. Used by [`authorize_call`] to gate
    /// prompting and steering below the Approver role.
    async fn session_bypasses_approval(&self, chat_session_id: &str) -> Option<bool>;

    /// The database scoping looks workspaces and chats up in, for callers
    /// whose scope is narrower than the whole machine (#1126). `None`: such
    /// callers are refused everything.
    fn db_path(&self) -> Option<PathBuf> {
        None
    }
}

/// The role check every acceptor runs before dispatching to a host: the
/// shared method table and param rules ([`remote_access::authorize`]), plus
/// the checks that need the host's live state (steering).
pub async fn authorize_call(
    host: &dyn RpcHost,
    caller: &CallerContext,
    method: &str,
    params: serde_json::Value,
) -> Result<AuthorizedCall, AccessDenied> {
    authorize_session_call(host, caller, method, params, &|_| false).await
}

/// [`authorize_call`] for a caller that may have a narrower scope than the
/// whole machine (a person grant, #1126): the scope is checked against the
/// host's database ([`RpcHost::db_path`]). `owns_pty` says which terminals
/// the calling session opened.
pub async fn authorize_session_call(
    host: &dyn RpcHost,
    caller: &CallerContext,
    method: &str,
    params: serde_json::Value,
    owns_pty: &(dyn Fn(u64) -> bool + Sync),
) -> Result<AuthorizedCall, AccessDenied> {
    let call = if caller.scope.is_machine() {
        remote_access::authorize(caller, method, params)?
    } else {
        let db = host
            .db_path()
            .and_then(|p| Database::open(&p).ok())
            .ok_or_else(|| AccessDenied::NotGranted {
                detail: "this host cannot check what is shared with you".into(),
            })?;
        remote_access::authorize_scoped(caller, method, params, &ScopeEnv { db: &db, owns_pty })?
    };
    if !matches!(method, "steer_queued_chat_message" | "send_chat_message") {
        return Ok(call);
    }
    // Hosts disagree on which spelling wins, so every one present is
    // checked and the strictest answer applies: any bypassing session
    // counts as bypassing, and only all-known-safe counts as safe.
    let mut answers = Vec::new();
    for key in ["chat_session_id", "session_id"] {
        if let Some(id) = call.params().get(key).and_then(|v| v.as_str()) {
            answers.push(host.session_bypasses_approval(id).await);
        }
    }
    let bypasses = if answers.contains(&Some(true)) {
        Some(true)
    } else if !answers.is_empty() && answers.iter().all(|a| *a == Some(false)) {
        Some(false)
    } else {
        None
    };
    if method == "steer_queued_chat_message" {
        remote_access::check_steer(caller, bypasses)?;
    } else {
        remote_access::check_prompt(caller, bypasses)?;
    }
    Ok(call)
}

/// The result a caller receives: listings narrowed to its scope
/// ([`scope::filter_result`]). Unchanged for the whole machine. A scoped
/// caller on a host whose database cannot be read gets nothing.
pub fn scoped_result(
    host: &dyn RpcHost,
    caller: &CallerContext,
    method: &str,
    result: serde_json::Value,
) -> serde_json::Value {
    if caller.scope.is_machine() {
        return result;
    }
    match host.db_path().and_then(|p| Database::open(&p).ok()) {
        Some(db) => scope::filter_result(&caller.scope, &db, method, result),
        None => serde_json::Value::Null,
    }
}

/// [`RpcHost`] backed by the server's own state and handlers.
pub struct StandaloneHost {
    pub state: Arc<ServerState>,
}

#[async_trait::async_trait]
impl RpcHost for StandaloneHost {
    async fn dispatch(&self, call: AuthorizedCall) -> Result<serde_json::Value, String> {
        let (_caller, method, params) = call.into_parts();
        crate::handler::dispatch(&self.state, &method, params).await
    }

    fn subscribe(&self) -> broadcast::Receiver<serde_json::Value> {
        self.state.events.subscribe()
    }

    async fn session_bypasses_approval(&self, chat_session_id: &str) -> Option<bool> {
        crate::handler::session_bypasses_approval(&self.state, chat_session_id).await
    }

    fn db_path(&self) -> Option<PathBuf> {
        Some(self.state.db_path.clone())
    }
}
