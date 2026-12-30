//! The desktop as a relay host (`relay/PROTOCOL.md` §8 to §11; #1119).
//!
//! When the relay is enabled and this device is enrolled, the app answers
//! connect offers from its own account's devices and serves their
//! sessions through the same command core as "Share this machine"
//! ([`crate::remote_host::TauriRpcHost`]), with the same role checks and
//! event redaction. The relay client is the one [`crate::relay_ui`]
//! owns: it starts the host once the device is enrolled (at launch, or
//! right after enrolment) and stops it when the relay is turned off. With
//! the relay off, or on a device that is not enrolled, nothing here runs.
//! On quit, live relayed sessions are ended (`ended_by_host`) and the
//! device stops being connectable.

use std::sync::Arc;

use tauri::{AppHandle, Manager};
use tokio::sync::Mutex;

use claudette::relay::RelayClient;
use claudette_server::relay::{RelayHost, start_relay_host_on};
use claudette_server::relay_direct::DirectListenerConfig;

use crate::remote_host::TauriRpcHost;

/// A running host and the event mirror it serves from.
pub struct RunningHost {
    pub relay: RelayHost,
    rpc: Arc<TauriRpcHost>,
}

/// The running relay host, if any. Managed by Tauri.
#[derive(Default)]
pub struct RelayHostState {
    pub host: Mutex<Option<RunningHost>>,
}

/// Serve relayed sessions over `client` (enrolled, socket open).
pub async fn start_on(app: &AppHandle, client: Arc<RelayClient>) -> Result<(), String> {
    let state = app.state::<RelayHostState>();
    let mut guard = state.host.lock().await;
    if let Some(old) = guard.take() {
        old.relay.stop().await;
        old.rpc.detach();
    }
    let rpc = TauriRpcHost::attach(app.clone());
    let server_name = gethostname::gethostname().to_string_lossy().to_string();
    let db_path = app.state::<crate::state::AppState>().db_path.clone();
    match start_relay_host_on(
        client,
        &db_path,
        rpc.clone(),
        server_name,
        env!("CARGO_PKG_VERSION"),
        DirectListenerConfig::default(),
        Some(crate::relay_people::approvals(app)),
    )
    .await
    {
        Ok(relay) => {
            *guard = Some(RunningHost { relay, rpc });
            Ok(())
        }
        Err(e) => {
            tracing::warn!(target: "claudette::relay", error = %e, "relay host did not start");
            rpc.detach();
            Err(e)
        }
    }
}

/// The running host's person grants and live sessions, if it runs.
pub async fn running(
    app: &AppHandle,
) -> Option<(
    claudette::relay::grants::PersonGrants,
    Arc<claudette::relay::session::SessionRegistry>,
)> {
    let state = app.try_state::<RelayHostState>()?;
    let guard = state.host.lock().await;
    guard
        .as_ref()
        .map(|h| (h.relay.grants().clone(), Arc::clone(h.relay.sessions())))
}

/// Stop serving: end relayed sessions, stop being connectable, close the
/// socket.
pub async fn stop(app: &AppHandle) {
    let Some(state) = app.try_state::<RelayHostState>() else {
        return;
    };
    let running = state.host.lock().await.take();
    if let Some(running) = running {
        running.relay.stop().await;
        running.rpc.detach();
    }
}

/// How long quitting waits for the relay host to say goodbye.
const STOP_ON_EXIT: std::time::Duration = std::time::Duration::from_millis(500);

/// On quit: end every relayed session (`ended_by_host`), stop being
/// connectable and stop the acceptor, waiting at most [`STOP_ON_EXIT`].
pub fn stop_on_exit(app: &AppHandle) {
    let Some(state) = app.try_state::<RelayHostState>() else {
        return;
    };
    let Some(running) = state.host.try_lock().ok().and_then(|mut h| h.take()) else {
        return;
    };
    // At once, so guests are told even if the rest times out.
    running
        .relay
        .sessions()
        .end_all(claudette::relay::session::end_reason::ENDED_BY_HOST);
    tauri::async_runtime::block_on(async move {
        let _ = tokio::time::timeout(STOP_ON_EXIT, running.relay.stop()).await;
    });
}
