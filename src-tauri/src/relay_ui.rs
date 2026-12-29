//! The relay as Settings and the sidebar drive it (#1121): one
//! [`RelayControl`] per app, built on first use from the database alone.
//! Its status reaches the webview as the [`RELAY_STATUS_EVENT`] event.
//!
//! At launch only [`spawn_if_enabled`] runs, and it starts the client
//! only when the relay is enabled and this device is enrolled (D52).

use std::sync::{Arc, OnceLock};

use tauri::{AppHandle, Emitter, Manager};

use claudette::relay::control::{RelayControl, RelayControlHooks, RelayStatus, RelayUiError};
use claudette::relay::share::DocumentReceived;
use claudette::relay::{RelayClient, RelayDeps};

use crate::state::AppState;

/// Emitted with a [`RelayStatus`] whenever it changes.
pub const RELAY_STATUS_EVENT: &str = "relay-status";

/// Emitted with a [`DocumentReceived`] when a shared document arrives
/// through the relay mailbox (#1282). The payload is a local id, a version
/// and whether the document is new here: no item id, share id, sender,
/// title or HTML.
pub const DOCUMENT_RECEIVED_EVENT: &str = "document-received";

/// Managed by Tauri.
#[derive(Default)]
pub struct RelayUiState {
    control: OnceLock<Arc<RelayControl>>,
}

struct TauriRelayHooks {
    app: AppHandle,
}

#[async_trait::async_trait]
impl RelayControlHooks for TauriRelayHooks {
    async fn start_host(&self, client: Arc<RelayClient>) -> Result<(), String> {
        #[cfg(feature = "server")]
        {
            crate::relay_host::start_on(&self.app, client).await
        }
        // Without the server feature this app only connects out.
        #[cfg(not(feature = "server"))]
        {
            let _ = client;
            Ok(())
        }
    }

    async fn stop_host(&self) {
        #[cfg(feature = "server")]
        crate::relay_host::stop(&self.app).await;
    }

    fn status_changed(&self, status: &RelayStatus) {
        let _ = self.app.emit(RELAY_STATUS_EVENT, status);
    }

    fn document_received(&self, notice: &DocumentReceived) {
        let _ = self.app.emit(DOCUMENT_RECEIVED_EVENT, notice);
    }
}

/// The app's relay control, built on first use (database reads only).
pub fn control(app: &AppHandle) -> Result<Arc<RelayControl>, RelayUiError> {
    let state = app.state::<RelayUiState>();
    if let Some(c) = state.control.get() {
        return Ok(Arc::clone(c));
    }
    let db_path = app.state::<AppState>().db_path.clone();
    let deps_path = db_path.clone();
    let device_name = gethostname::gethostname().to_string_lossy().to_string();
    let built = RelayControl::new(
        db_path,
        device_name,
        Arc::new(move || RelayDeps::native(deps_path.clone(), env!("CARGO_PKG_VERSION"))),
        Arc::new(TauriRelayHooks { app: app.clone() }),
    )?;
    // A racing first call may have won; use whichever was stored.
    Ok(Arc::clone(state.control.get_or_init(|| built)))
}

/// At launch: serve relayed sessions if the relay is enabled and this
/// device is enrolled. Otherwise this reads the database and stops.
pub fn spawn_if_enabled(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let started = match control(&app) {
            Ok(c) => c.start_if_enrolled().await,
            Err(e) => Err(e),
        };
        if let Err(e) = started {
            tracing::warn!(target: "claudette::relay", error = %e, "relay did not start");
        }
    });
}
