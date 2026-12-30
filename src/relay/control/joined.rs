//! Waiting for the control socket's joins before an action that needs
//! them (#1361). [`RelayClient::connect`] returns before the socket has
//! joined its topics, and a push before that fails with `not_connected`.

use std::sync::Arc;
use std::time::Duration;

use super::RelayControl;
use super::error::{RelayUiError, code};
use crate::relay::RelayClient;
use crate::relay::channels::ConnectionState;

/// How long the wait for the joins may take. It covers a click just after
/// connecting. The action itself then has its own timeouts, so a failing
/// action can take longer than this in all.
const JOIN_WAIT: Duration = Duration::from_secs(5);

impl RelayControl {
    /// The running client, after [`Self::wait_joined`].
    pub(super) async fn joined_client(&self) -> Result<Arc<RelayClient>, RelayUiError> {
        let client = self.client()?;
        self.wait_joined(&client).await?;
        Ok(client)
    }

    /// Wait until `client` is ready, for at most [`JOIN_WAIT`]. Running out
    /// of time is no error: the action that follows reports its own, which
    /// says more (an untrusted own log, a removed device) and which the UI
    /// acts on.
    ///
    /// The one error is that the relay was turned off, removed or switched
    /// meanwhile. The action must not run then, and the error goes to its
    /// caller only: the status belongs to what replaced `client`.
    ///
    /// Call it after checking the action's input, before taking any state
    /// the action uses up, and with no lock held.
    pub(super) async fn wait_joined(&self, client: &Arc<RelayClient>) -> Result<(), RelayUiError> {
        // A known bad own log keeps `ready` false: waiting cannot help.
        if self.lock().log_problem.is_none() {
            let _ = tokio::time::timeout(JOIN_WAIT, joined_or_stopped(client)).await;
        }
        if Arc::ptr_eq(&self.client()?, client) {
            Ok(())
        } else {
            Err(RelayUiError::new(
                code::NOT_CONNECTED,
                "the relay connection was replaced; try again",
            ))
        }
    }
}

/// Until `client` is ready, or cannot become so: no socket was opened, or
/// it stopped for good.
async fn joined_or_stopped(client: &RelayClient) {
    let mut ready = client.ready();
    if *ready.borrow() {
        return;
    }
    let Some(mut state) = client.connection_state().await else {
        return;
    };
    // An error from either means the sender is gone, so nothing will change.
    tokio::select! {
        _ = ready.wait_for(|r| *r) => {}
        _ = state.wait_for(|s| matches!(s, ConnectionState::Stopped(_))) => {}
    }
}
