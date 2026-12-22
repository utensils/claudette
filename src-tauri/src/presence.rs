//! The app's workspace presence (#1127): one [`PresenceHub`] per app,
//! built on first use. Changes are emitted as [`PRESENCE_EVENT`], which
//! the local window shows and "Share this machine" and relayed sessions
//! forward to guests (`remote_host::FORWARDED_EVENTS`), filtered by role
//! and scope like every forwarded event.

use std::sync::{Arc, OnceLock};

use claudette::presence::{PRESENCE_EVENT, PresenceHub};
use tauri::{AppHandle, Emitter, Manager};

/// Managed by Tauri.
#[derive(Default)]
pub struct PresenceState {
    hub: OnceLock<Arc<PresenceHub>>,
}

/// The app's presence hub.
pub fn hub(app: &AppHandle) -> Arc<PresenceHub> {
    let state = app.state::<PresenceState>();
    Arc::clone(state.hub.get_or_init(|| {
        let app = app.clone();
        PresenceHub::new(move |presence| {
            let _ = app.emit(PRESENCE_EVENT, presence);
        })
    }))
}
