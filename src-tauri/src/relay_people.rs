//! The host's people (#1126): person grants, the people connected now,
//! and "ask me before anyone joins". The commands in
//! [`crate::commands::relay_people`] are thin wrappers over
//! [`claudette::relay::grants::PersonGrants`]; this module finds the grants
//! and the running host's sessions, and owns the pending join approvals.
//!
//! A join request reaches the webview as [`JOIN_REQUESTS_EVENT`] (the
//! pending list) and the host user as an OS notification naming the
//! person and their account fingerprint.

use std::sync::{Arc, OnceLock};

use tauri::{AppHandle, Emitter, Manager};

use claudette::db::Database;
use claudette::relay::encoding::RelayOrigin;
use claudette::relay::grants::PersonGrants;
use claudette::relay::session::{JoinApprovals, JoinRequest, SessionRegistry};

use crate::state::AppState;

/// Emitted with the pending [`JoinRequest`]s whenever they change.
pub const JOIN_REQUESTS_EVENT: &str = "relay-join-requests";

/// Managed by Tauri.
#[derive(Default)]
pub struct RelayPeopleState {
    approvals: OnceLock<Arc<JoinApprovals>>,
}

/// The app's pending join approvals, built on first use.
pub fn approvals(app: &AppHandle) -> Arc<JoinApprovals> {
    let state = app.state::<RelayPeopleState>();
    Arc::clone(state.approvals.get_or_init(|| {
        let app = app.clone();
        let seen = std::sync::Mutex::new(std::collections::HashSet::<String>::new());
        JoinApprovals::new(move |pending: &[JoinRequest]| {
            let _ = app.emit(JOIN_REQUESTS_EVENT, pending);
            // Notify once per new request; forget the answered ones.
            let Ok(mut seen) = seen.lock() else {
                return;
            };
            seen.retain(|id| pending.iter().any(|r| &r.id == id));
            for r in pending {
                if seen.insert(r.id.clone()) {
                    crate::tray::send_notification(
                        &app,
                        "",
                        "Someone wants to join",
                        &format!(
                            "{} ({}) asks to connect from {}. Account fingerprint {}",
                            r.display_name, r.role, r.device_name, r.account_fingerprint
                        ),
                        "None",
                        0.0,
                    );
                }
            }
        })
    }))
}

/// The grants of the configured relay, and the running host's sessions
/// when it runs (so changes reach them at once).
pub async fn grants(
    app: &AppHandle,
) -> Result<(PersonGrants, Option<Arc<SessionRegistry>>), String> {
    #[cfg(feature = "server")]
    if let Some((grants, sessions)) = crate::relay_host::running(app).await {
        return Ok((grants, Some(sessions)));
    }
    let db_path = app.state::<AppState>().db_path.clone();
    let url = Database::open(&db_path)
        .map_err(|e| e.to_string())?
        .get_app_setting(claudette::relay::SETTING_URL)
        .map_err(|e| e.to_string())?
        .ok_or("no relay is configured")?;
    let origin = RelayOrigin::parse(&url).map_err(|e| e.to_string())?;
    Ok((PersonGrants::new(db_path, origin), None))
}
