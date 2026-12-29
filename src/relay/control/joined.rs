//! Waiting for the control socket's joins before an action that needs
//! them (#1361). [`RelayClient::connect`] returns before the socket has
//! joined its topics, and a push before that fails with `not_connected`.

use std::sync::Arc;
use std::time::Duration;

use super::RelayControl;
use super::error::RelayUiError;
use crate::relay::RelayClient;
use crate::relay::channels::ConnectionState;

/// How long an action waits for the joins. It covers a click just after
/// connecting; offline, the action then fails as it did without a wait.
const JOIN_WAIT: Duration = Duration::from_secs(5);

impl RelayControl {
    /// The running client, once its socket has joined (or the wait ended).
    pub(super) async fn joined_client(&self) -> Result<Arc<RelayClient>, RelayUiError> {
        let client = self.client()?;
        self.wait_joined(&client).await;
        Ok(client)
    }

    /// Wait until `client` is ready, for at most [`JOIN_WAIT`]. Never an
    /// error: the action that follows reports its own, which says more
    /// (an untrusted own log, a removed device) and which the UI acts on.
    ///
    /// Returns at once when waiting cannot help: no socket was opened, the
    /// socket stopped for good, or the own log is known not to check out.
    /// Call it before taking any state the action uses up, and with no
    /// lock held.
    pub(super) async fn wait_joined(&self, client: &RelayClient) {
        if *client.ready().borrow() || self.lock().log_problem.is_some() {
            return;
        }
        let Some(mut state) = client.connection_state().await else {
            return;
        };
        let stopped = async {
            // An error means the socket task is gone, so it is stopped too.
            let _ = state
                .wait_for(|s| matches!(s, ConnectionState::Stopped(_)))
                .await;
        };
        tokio::select! {
            _ = client.wait_ready(JOIN_WAIT) => {}
            () = stopped => {}
        }
    }
}
