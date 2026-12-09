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

use std::sync::Arc;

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
    let call = remote_access::authorize(caller, method, params)?;
    if !matches!(method, "steer_queued_chat_message" | "send_chat_message") {
        return Ok(call);
    }
    // Both hosts accept either spelling.
    let session = call
        .params()
        .get("chat_session_id")
        .or_else(|| call.params().get("session_id"))
        .and_then(|v| v.as_str());
    let bypasses = match session {
        Some(id) => host.session_bypasses_approval(id).await,
        None => None,
    };
    if method == "steer_queued_chat_message" {
        remote_access::check_steer(caller, bypasses)?;
    } else {
        remote_access::check_prompt(caller, bypasses)?;
    }
    Ok(call)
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
}
