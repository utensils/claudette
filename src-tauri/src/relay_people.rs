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
use claudette::relay::control::{RelayUiError, code};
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

/// The notification text for a join request. The account fingerprint
/// leads, since it is what identifies the person; the name is supplied by
/// the relay and unverified, so it comes last and is labelled so.
pub fn join_notification_body(r: &JoinRequest) -> String {
    format!(
        "Account fingerprint {}. Asks to connect as {} from {}. Name given by the relay \
         (unverified): {}",
        r.account_fingerprint, r.role, r.device_name, r.display_name
    )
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
                        &join_notification_body(r),
                        "None",
                        0.0,
                    );
                }
            }
        })
    }))
}

/// The grants of the configured relay, and the running host's sessions
/// when it runs (so changes reach them at once). A change that pauses
/// factories (#1210) refreshes them in the UI and on paired clients.
pub async fn grants(
    app: &AppHandle,
) -> Result<(PersonGrants, Option<Arc<SessionRegistry>>), RelayUiError> {
    let (grants, sessions) = stored_grants(app).await?;
    let app = app.clone();
    let grants = grants.on_factories_paused(move |factories| {
        for id in factories {
            crate::commands::factory::manage::emit_updated(&app, id);
        }
    });
    Ok((grants, sessions))
}

async fn stored_grants(
    app: &AppHandle,
) -> Result<(PersonGrants, Option<Arc<SessionRegistry>>), RelayUiError> {
    #[cfg(feature = "server")]
    if let Some((grants, sessions)) = crate::relay_host::running(app).await {
        return Ok((grants, Some(sessions)));
    }
    let db_path = app.state::<AppState>().db_path.clone();
    let db_err = |e: String| RelayUiError::new(code::DATABASE, e);
    let url = Database::open(&db_path)
        .map_err(|e| db_err(e.to_string()))?
        .get_app_setting(claudette::relay::SETTING_URL)
        .map_err(|e| db_err(e.to_string()))?
        .ok_or_else(|| RelayUiError::new(code::RELAY_DISABLED, "no relay is configured"))?;
    let origin = RelayOrigin::parse(&url)
        .map_err(|e| RelayUiError::new(code::INVALID_URL, e.to_string()))?;
    Ok((PersonGrants::new(db_path, origin), None))
}

#[cfg(test)]
mod tests {
    use claudette::relay::session::JoinRequest;
    use claudette::remote_access::Role;

    #[test]
    fn a_join_notification_leads_with_the_fingerprint_and_labels_the_name() {
        let body = super::join_notification_body(&JoinRequest {
            id: "r1".into(),
            account_id: "a".into(),
            display_name: "Totally Your Boss".into(),
            account_fingerprint: "12345 67890 12345 67890 12345 67890".into(),
            device_name: "Kim's laptop".into(),
            device_fingerprint: "d".into(),
            role: Role::Viewer,
            requested_at_ms: 0,
        });
        assert!(
            body.starts_with("Account fingerprint 12345 67890 12345 67890 12345 67890."),
            "{body}"
        );
        assert!(body.contains("(unverified): Totally Your Boss"), "{body}");
    }
}
