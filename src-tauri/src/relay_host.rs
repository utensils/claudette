//! The desktop as a relay host (`relay/PROTOCOL.md` §8 to §11; #1119).
//!
//! When the relay is enabled and this device is enrolled, the app answers
//! connect offers from its own account's devices and serves their
//! sessions through the same command core as "Share this machine"
//! ([`crate::remote_host::TauriRpcHost`]), with the same role checks and
//! event redaction. With the relay off, or on a device that is not
//! enrolled, launch reads the database and nothing else runs: no keychain,
//! no network, no event listeners. On quit, live relayed sessions are
//! ended (`ended_by_host`) and the device stops being connectable.

use tauri::{AppHandle, Manager};
use tokio::sync::Mutex;

use claudette_server::relay::{RelayHost, relay_enabled_and_enrolled, start_relay_host_if_enabled};

use crate::remote_host::TauriRpcHost;
use crate::state::AppState;

/// The running relay host, if any. Managed by Tauri.
#[derive(Default)]
pub struct RelayHostState {
    pub host: Mutex<Option<RelayHost>>,
}

/// Start the relay host in the background if the relay is enabled.
pub fn spawn_if_enabled(app: AppHandle) {
    let db_path = app.state::<AppState>().db_path.clone();
    // Database only: the keychain is touched only when this is true.
    let enabled = relay_enabled_and_enrolled(&db_path)
        .ok()
        .flatten()
        .is_some();
    if !enabled {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let host = TauriRpcHost::attach(app.clone());
        let server_name = gethostname::gethostname().to_string_lossy().to_string();
        match start_relay_host_if_enabled(
            &db_path,
            host.clone(),
            server_name,
            env!("CARGO_PKG_VERSION"),
        )
        .await
        {
            Ok(Some(relay)) => {
                *app.state::<RelayHostState>().host.lock().await = Some(relay);
            }
            Ok(None) => host.detach(),
            Err(e) => {
                tracing::warn!(target: "claudette::relay", error = %e, "relay host did not start");
                host.detach();
            }
        }
    });
}

/// How long quitting waits for the relay host to say goodbye.
const STOP_ON_EXIT: std::time::Duration = std::time::Duration::from_millis(500);

/// On quit: end every relayed session (`ended_by_host`), stop being
/// connectable and stop the acceptor, waiting at most [`STOP_ON_EXIT`].
pub fn stop_on_exit(app: &AppHandle) {
    let Some(state) = app.try_state::<RelayHostState>() else {
        return;
    };
    let Some(relay) = state.host.try_lock().ok().and_then(|mut h| h.take()) else {
        return;
    };
    // At once, so guests are told even if the rest times out.
    relay
        .sessions()
        .end_all(claudette::relay::session::end_reason::ENDED_BY_HOST);
    tauri::async_runtime::block_on(async move {
        let _ = tokio::time::timeout(STOP_ON_EXIT, relay.stop()).await;
    });
}
