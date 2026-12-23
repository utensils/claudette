pub mod ws;

use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};

/// A server-pushed event received over the transport.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerEvent {
    pub event: String,
    pub payload: serde_json::Value,
}

/// Event a server sends in place of events a client fell too far behind to
/// receive. Clients resync (initial data, pending approvals) on it.
pub const EVENTS_DROPPED_EVENT: &str = "server-events-dropped";

/// Error code of the answer a transport gives itself for a request that was
/// still waiting when the link closed. It carries no `id`, unlike anything a
/// server sends, and the request may have been carried out.
pub const CONNECTION_CLOSED_CODE: i64 = -3;

/// Transport-agnostic connection to a remote claudette-server.
// async_trait's expansion marks the boxed futures `#[must_use]`, which newer
// clippy flags as `double_must_use` on the generated trait methods.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait Transport: Send + Sync + 'static {
    /// Send a JSON-RPC request and return the response.
    async fn send(&self, request: serde_json::Value) -> Result<serde_json::Value, String>;

    /// Subscribe to unsolicited events from the remote.
    fn event_stream(&self) -> broadcast::Receiver<ServerEvent>;

    /// Cleanly shut down the transport.
    async fn close(&self) -> Result<(), String>;

    /// Check whether the transport is still alive.
    fn is_connected(&self) -> bool;

    /// Watch channel that flips to `true` when the underlying connection
    /// drops (server restart, network loss, explicit close).
    fn closed(&self) -> watch::Receiver<bool>;
}
