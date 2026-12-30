//! Tauri commands for the relay (#1122). Thin: each resolves the app's
//! relay database and calls [`crate::relay::RelayState`]; what they do to
//! the connection registry is in plain functions below so it is tested
//! without a Tauri runtime.

use std::path::PathBuf;

use claudette::relay::OwnDevice;
use claudette::relay::push::PushRegistration;
use serde::Serialize;
use tauri::{Emitter, Manager};

use crate::commands::link_env;
use crate::link::{LinkEnv, LinkSpec, PROBE_TIMEOUT, close_within, probe};
use crate::relay::{
    EnrolInput, EnrolProgress, EnrolStarted, RelayState, RelayStatus, Scanned, SignInProgress,
    SignInStarted, classify, relay_db_path,
};
use crate::relay_link::{RelayedSession, watch};
use crate::relay_push;
use crate::state::{ConnectionManager, OpenTicket, Route};

pub(crate) fn db_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| format!("app_local_data_dir: {e}"))?;
    relay_db_path(&dir)
}

fn device_name() -> String {
    gethostname::gethostname().to_string_lossy().to_string()
}

/// `"pairing"`, `"relay_enrolment"` or `"unknown"`: which flow a scanned
/// QR code belongs to.
#[tauri::command]
pub fn classify_scan(content: String) -> &'static str {
    match classify(&content) {
        Scanned::Pairing => "pairing",
        Scanned::RelayEnrolment => "relay_enrolment",
        Scanned::Unknown => "unknown",
    }
}

/// Database only; safe on every screen mount.
#[tauri::command]
pub fn relay_status(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<RelayStatus, String> {
    relay.status(&db_path(&app)?)
}

/// Redeem an enrolment link (`code` absent) or a relay URL plus code.
/// Refused on an enrolled phone unless `replace` (remove the relay from
/// this phone first).
#[tauri::command]
pub async fn relay_begin_enrol(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
    link_or_url: String,
    code: Option<String>,
    replace: Option<bool>,
) -> Result<EnrolStarted, String> {
    let input = EnrolInput::parse(&link_or_url, code.as_deref())?;
    let path = db_path(&app)?;
    let replace = replace.unwrap_or(false);
    if replace {
        // As in `relay_reset`: no session outlives the enrolment.
        close_relayed(&manager).await;
    }
    let started = relay
        .begin_enrol(&path, input, &device_name(), replace)
        .await;
    if replace {
        // One opened before the old enrolment was gone.
        close_relayed(&manager).await;
    }
    started
}

#[tauri::command]
pub async fn relay_poll_enrol(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<EnrolProgress, String> {
    Ok(relay.poll_enrol(&db_path(&app)?).await)
}

#[tauri::command]
pub async fn relay_confirm_enrol(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    matches: bool,
) -> Result<EnrolProgress, String> {
    Ok(relay.confirm_enrol(&db_path(&app)?, matches).await)
}

#[tauri::command]
pub async fn relay_start_sign_in(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
    relay_url: String,
    replace: Option<bool>,
) -> Result<SignInStarted, String> {
    let path = db_path(&app)?;
    let replace = replace.unwrap_or(false);
    if replace {
        close_relayed(&manager).await;
    }
    let started = relay
        .start_sign_in(&path, &relay_url, &device_name(), replace)
        .await;
    if replace {
        close_relayed(&manager).await;
    }
    started
}

#[tauri::command]
pub async fn relay_poll_sign_in(
    relay: tauri::State<'_, RelayState>,
) -> Result<SignInProgress, String> {
    Ok(relay.poll_sign_in(&device_name()).await)
}

#[tauri::command]
pub async fn relay_cancel(relay: tauri::State<'_, RelayState>) -> Result<(), String> {
    relay.cancel().await;
    Ok(())
}

/// The account's desktops and servers, with presence.
#[tauri::command]
pub async fn relay_devices(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<Vec<OwnDevice>, String> {
    relay.devices(&db_path(&app)?).await
}

/// What the webview navigates with after a relayed connect: the same
/// `{id, name}` the screens read from a saved direct connection.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ActiveConnection {
    pub id: String,
    pub name: String,
}

/// What the connection id of every relayed session starts with.
const RELAY_ID_PREFIX: &str = "relay:";

/// Connection id of a relayed session to `device_id`.
pub fn relay_connection_id(device_id: &str) -> String {
    format!("{RELAY_ID_PREFIX}{device_id}")
}

/// Register a relayed session to `device_id` under
/// [`relay_connection_id`], closing a previous session to the same
/// device, and report its state from now on ([`crate::relay_link`]).
/// `None` if the user left the machine since `ticket` was taken; the session
/// is closed then.
pub async fn register_relayed(
    manager: &ConnectionManager,
    ticket: OpenTicket,
    device_id: &str,
    origin: String,
    name: String,
    session: RelayedSession,
    env: LinkEnv,
) -> Option<ActiveConnection> {
    let id = relay_connection_id(device_id);
    let spec = LinkSpec {
        id: id.clone(),
        route: Route::Relay {
            origin,
            device_id: device_id.to_string(),
        },
        server_name: name.clone(),
    };
    watch(manager, ticket, spec, session, env).await?;
    Some(ActiveConnection { id, name })
}

/// Close and drop every relayed connection, one that already ended
/// included, and refuse one that is still opening; direct ones are untouched.
pub async fn close_relayed(manager: &ConnectionManager) {
    for conn in manager.leave_all(RELAY_ID_PREFIX).await {
        close_within(conn.transport.as_ref()).await;
    }
}

/// Whether a session to `id` is registered and still answers. After iOS
/// suspended the app, one can look open with nobody at the other end.
async fn is_live(manager: &ConnectionManager, id: &str) -> bool {
    match manager.get(id).await {
        Some(conn) => probe(conn.transport.as_ref(), PROBE_TIMEOUT).await,
        None => false,
    }
}

/// Close and drop one live connection without forgetting anything saved. A
/// relayed one that is still opening is refused when it finishes.
pub async fn disconnect_connection(manager: &ConnectionManager, id: &str) -> Result<(), String> {
    if let Some(conn) = manager.leave(id).await {
        conn.transport.close().await?;
    }
    Ok(())
}

/// Open a relayed session to `device_id` and register it like a direct
/// connection, so `send_rpc` and events work unchanged.
#[tauri::command]
pub async fn relay_connect(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
    device_id: String,
) -> Result<ActiveConnection, String> {
    let path = db_path(&app)?;
    open_relayed(&app, &relay, &manager, &path, &device_id).await
}

async fn open_relayed(
    app: &tauri::AppHandle,
    relay: &RelayState,
    manager: &ConnectionManager,
    path: &std::path::Path,
    device_id: &str,
) -> Result<ActiveConnection, String> {
    let ticket = manager.open_ticket(&relay_connection_id(device_id));
    let (transport, device) = relay.open(path, device_id, &device_name()).await?;
    // The machine a push wake reopens (#1132).
    if let Err(e) = relay_push::remember_host(path, device_id) {
        tracing::warn!(target: "claudette::mobile", error = %e, "could not remember the relayed machine");
    }
    let origin = relay.status(path)?.relay_url.unwrap_or_default();
    register_relayed(
        manager,
        ticket,
        device_id,
        origin,
        device.name,
        transport.into(),
        link_env(app),
    )
    .await
    .ok_or_else(|| "The machine was closed while it was opening.".to_string())
}

/// Turn push wake-ups on, after the user asked and the platform granted
/// notification permission: register the platform token (from the native
/// layer) with the relay. `platform` is `apns` or `fcm`; `environment`
/// (`production` or `sandbox`) applies to APNs only.
#[tauri::command]
pub async fn relay_push_enable(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    platform: String,
    token: String,
    environment: Option<String>,
) -> Result<(), String> {
    let registration = PushRegistration::parse(&platform, &token, environment.as_deref())?;
    relay.enable_push(&db_path(&app)?, &registration).await
}

/// Turn push wake-ups off.
#[tauri::command]
pub async fn relay_push_disable(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<(), String> {
    relay.disable_push(&db_path(&app)?).await
}

/// The event the webview gets after a wake reopened a machine:
/// `ActiveConnection`, so it can show that machine and fetch.
pub const RELAY_WOKEN_EVENT: &str = "relay-woken";

/// A push wake arrived (called by the native layer). Connects to the relay
/// and reopens the machine used last if it is online; the webview then
/// fetches as on any connect. Nothing happens when wake-ups are off or the
/// relay is off.
#[tauri::command]
pub async fn relay_push_wake(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
) -> Result<Option<ActiveConnection>, String> {
    let path = db_path(&app)?;
    let Some(host) = relay.on_wake(&path).await? else {
        return Ok(None);
    };
    let id = relay_connection_id(&host.device_id);
    let active = if is_live(&manager, &id).await {
        ActiveConnection {
            id,
            name: host.name,
        }
    } else {
        open_relayed(&app, &relay, &manager, &path, &host.device_id).await?
    };
    let _ = app.emit(RELAY_WOKEN_EVENT, &active);
    Ok(Some(active))
}

/// End a live connection without forgetting anything.
#[tauri::command]
pub async fn disconnect(
    manager: tauri::State<'_, ConnectionManager>,
    id: String,
) -> Result<(), String> {
    disconnect_connection(&manager, &id).await
}

/// Turn the relay off on this phone; live relayed sessions end. The
/// enrolment stays ([`RelayState::turn_off`]).
#[tauri::command]
pub async fn relay_turn_off(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
) -> Result<(), String> {
    let path = db_path(&app)?;
    // Unregister first, while the relay is still reachable (#1132).
    relay.disable_push(&path).await?;
    close_relayed(&manager).await;
    let done = relay.turn_off(&path).await;
    // One opened while the relay was still on.
    close_relayed(&manager).await;
    done
}

/// Turn the relay back on for an enrolled phone.
#[tauri::command]
pub fn relay_turn_on(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
) -> Result<(), String> {
    relay.turn_on(&db_path(&app)?)
}

/// Remove the relay from this phone so it can be added again
/// ([`RelayState::reset`]); live relayed sessions end.
#[tauri::command]
pub async fn relay_reset(
    app: tauri::AppHandle,
    relay: tauri::State<'_, RelayState>,
    manager: tauri::State<'_, ConnectionManager>,
) -> Result<(), String> {
    let path = db_path(&app)?;
    // Unregister first, while this phone's key still exists (#1132).
    relay.disable_push(&path).await?;
    close_relayed(&manager).await;
    let done = relay.reset(&path).await;
    close_relayed(&manager).await;
    done
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::link::LinkState;
    use crate::state::Connection;
    use crate::test_support::{FakeTransport, Recorder, Reply, env, settle};

    fn session(t: &Arc<FakeTransport>) -> RelayedSession {
        RelayedSession {
            transport: t.clone(),
            ended_reason: Box::new(|| None),
        }
    }

    async fn open(manager: &ConnectionManager, t: &Arc<FakeTransport>) -> ActiveConnection {
        let sink = Arc::new(Recorder::default());
        let origin = "https://relay.example.com".into();
        let ticket = manager.open_ticket("relay:DEV");
        let name = "Mac".into();
        register_relayed(manager, ticket, "DEV", origin, name, session(t), env(sink))
            .await
            .unwrap()
    }

    async fn direct(manager: &ConnectionManager, id: &str) -> Arc<FakeTransport> {
        let t = FakeTransport::new();
        manager
            .insert(Connection {
                id: id.into(),
                route: Route::Direct {
                    host: "mac.local".into(),
                    port: 7683,
                    fingerprint: "fp".into(),
                },
                server_name: "Mac".into(),
                transport: t.clone(),
                event_forwarder: None,
            })
            .await;
        t
    }

    fn closes(t: &FakeTransport) -> usize {
        t.closes.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn a_relayed_session_registers_under_its_device_id() {
        let manager = ConnectionManager::default();
        let first = FakeTransport::new();
        let sink = Arc::new(Recorder::default());
        let active = register_relayed(
            &manager,
            manager.open_ticket("relay:DEV"),
            "DEV",
            "https://relay.example.com".into(),
            "Mac".into(),
            session(&first),
            env(sink.clone()),
        )
        .await
        .unwrap();
        assert_eq!(
            active,
            ActiveConnection {
                id: "relay:DEV".into(),
                name: "Mac".into()
            }
        );
        first.emit("agent-stream");
        settle().await;
        assert_eq!(
            sink.events.lock().unwrap()[..],
            [("relay:DEV".to_string(), "agent-stream".to_string())]
        );
        let conn = manager.get("relay:DEV").await.unwrap();
        assert_eq!(
            conn.route,
            Route::Relay {
                origin: "https://relay.example.com".into(),
                device_id: "DEV".into()
            }
        );

        // Connecting again replaces and closes the previous session.
        open(&manager, &FakeTransport::new()).await;
        assert_eq!(closes(&first), 1);
        assert_eq!(manager.list().await.len(), 1);
    }

    #[tokio::test]
    async fn turning_the_relay_off_closes_only_relayed_sessions() {
        let manager = ConnectionManager::default();
        let paired = direct(&manager, "saved-1").await;
        let relayed = FakeTransport::new();
        open(&manager, &relayed).await;

        close_relayed(&manager).await;

        assert_eq!(closes(&relayed), 1);
        assert_eq!(closes(&paired), 0);
        assert!(manager.get("relay:DEV").await.is_none());
        assert!(manager.get("saved-1").await.is_some());
        assert_eq!(manager.statuses(), []);
    }

    #[tokio::test]
    async fn turning_the_relay_off_drops_a_session_that_already_ended() {
        let manager = ConnectionManager::default();
        let relayed = FakeTransport::new();
        open(&manager, &relayed).await;
        relayed.drop_link();
        settle().await;
        assert!(matches!(
            manager.link_state("relay:DEV"),
            Some(LinkState::Ended { .. })
        ));

        close_relayed(&manager).await;
        assert_eq!(manager.statuses(), []);
    }

    /// Leaving the machine, or turning the relay off, while a session to it
    /// is still opening: nothing stays open behind the user's back.
    #[tokio::test]
    async fn a_session_that_opens_after_the_user_left_is_closed_not_registered() {
        for turn_off in [false, true] {
            let manager = ConnectionManager::default();
            let sink = Arc::new(Recorder::default());
            let t = FakeTransport::new();
            let ticket = manager.open_ticket("relay:DEV");
            if turn_off {
                close_relayed(&manager).await;
            } else {
                disconnect_connection(&manager, "relay:DEV").await.unwrap();
            }
            let origin = String::new();
            let name = "Mac".into();
            let env = env(sink.clone());
            let opened =
                register_relayed(&manager, ticket, "DEV", origin, name, session(&t), env).await;
            settle().await;
            assert_eq!(opened, None);
            assert_eq!(closes(&t), 1);
            assert!(manager.get("relay:DEV").await.is_none());
            assert_eq!(manager.statuses(), []);
            assert_eq!(sink.last_state(), None);

            // Opening it afresh works, and leaving another machine is no matter.
            let ticket = manager.open_ticket("relay:DEV");
            disconnect_connection(&manager, "relay:OTHER")
                .await
                .unwrap();
            assert_eq!(manager.open_ticket("relay:DEV"), ticket);
            open(&manager, &FakeTransport::new()).await;
            assert!(manager.get("relay:DEV").await.is_some());
        }
    }

    async fn finish_open(
        manager: &ConnectionManager,
        ticket: OpenTicket,
        t: &Arc<FakeTransport>,
        sink: &Arc<Recorder>,
    ) -> Option<ActiveConnection> {
        let env = env(sink.clone());
        let name = "Mac".into();
        register_relayed(manager, ticket, "DEV", String::new(), name, session(t), env).await
    }

    /// `t` is the registered session: it answers requests, and its end is
    /// still reported.
    async fn assert_live(manager: &ConnectionManager, t: &FakeTransport, sink: &Recorder) {
        let clock = crate::test_support::TestClock::new();
        let id = "relay:DEV";
        assert_eq!(manager.link_state(id), Some(LinkState::Connected));
        let reply = crate::commands::rpc(manager, &clock, id, "m".into(), ().into()).await;
        assert_eq!(reply, Ok("ok".into()));
        assert_eq!(t.sends.load(Ordering::SeqCst), 1);
        assert_eq!(closes(t), 0);
        t.drop_link();
        settle().await;
        assert!(matches!(
            sink.last_state().unwrap().state,
            LinkState::Ended { .. }
        ));
    }

    /// Open A is slow; the user leaves and opens the machine again (B).
    #[tokio::test]
    async fn an_open_from_before_leaving_never_touches_the_session_opened_after() {
        for a_finishes_first in [false, true] {
            let manager = ConnectionManager::default();
            let sink = Arc::new(Recorder::default());
            let (a, b) = (FakeTransport::new(), FakeTransport::new());
            let ticket_a = manager.open_ticket("relay:DEV");
            disconnect_connection(&manager, "relay:DEV").await.unwrap();
            let ticket_b = manager.open_ticket("relay:DEV");
            if a_finishes_first {
                assert_eq!(finish_open(&manager, ticket_a, &a, &sink).await, None);
            }
            assert!(finish_open(&manager, ticket_b, &b, &sink).await.is_some());
            if !a_finishes_first {
                assert_eq!(finish_open(&manager, ticket_a, &a, &sink).await, None);
            }
            settle().await;
            assert_eq!(closes(&a), 1, "the refused session is closed");
            assert_live(&manager, &b, &sink).await;
        }
    }

    /// The session left is still being taken down when the next one
    /// registers: only the old one goes.
    #[tokio::test]
    async fn leaving_or_turning_off_never_takes_half_of_a_later_session() {
        for turn_off in [false, true] {
            let manager = ConnectionManager::default();
            let sink = Arc::new(Recorder::default());
            let (old, new) = (FakeTransport::new(), FakeTransport::new());
            let ticket = manager.open_ticket("relay:DEV");
            finish_open(&manager, ticket, &old, &sink).await.unwrap();
            settle().await;
            let leave = async {
                if turn_off {
                    close_relayed(&manager).await;
                } else {
                    disconnect_connection(&manager, "relay:DEV").await.unwrap();
                }
            };
            let reopen = async {
                let ticket = manager.open_ticket("relay:DEV");
                finish_open(&manager, ticket, &new, &sink).await
            };
            let ((), opened) = tokio::join!(leave, reopen);
            assert!(opened.is_some());
            settle().await;
            assert_eq!(closes(&old), 1);
            assert_live(&manager, &new, &sink).await;
        }
    }

    /// A push wake reopens a session that only looks open.
    #[tokio::test(start_paused = true)]
    async fn a_wake_reuses_only_a_session_that_answers() {
        let manager = ConnectionManager::default();
        assert!(!is_live(&manager, "relay:DEV").await, "none open");
        let relayed = FakeTransport::new();
        open(&manager, &relayed).await;
        assert!(is_live(&manager, "relay:DEV").await);
        relayed.set_reply(Reply::Hang);
        assert!(!is_live(&manager, "relay:DEV").await);
        relayed.drop_link();
        settle().await;
        assert!(!is_live(&manager, "relay:DEV").await, "ended");
    }

    #[tokio::test]
    async fn disconnect_closes_one_connection_and_tolerates_unknown_ids() {
        let manager = ConnectionManager::default();
        let a = direct(&manager, "a").await;
        let b = direct(&manager, "b").await;
        disconnect_connection(&manager, "a").await.unwrap();
        disconnect_connection(&manager, "missing").await.unwrap();
        assert_eq!(closes(&a), 1);
        assert_eq!(closes(&b), 0);
        assert!(manager.get("a").await.is_none());
        assert!(manager.get("b").await.is_some());
    }
}
