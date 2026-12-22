//! Push wake-ups on the phone (#1132; `relay/PROTOCOL.md` §13).
//!
//! When an agent on one of the account's machines needs the user, that
//! machine asks the relay to wake the account's phones. The push carries
//! nothing but a wake marker, so the phone does what it does on any
//! connect: it opens its relay socket and a session to the machine it used
//! last, and fetches.
//!
//! - **Turning it on is a user action.** The native layer asks iOS (or
//!   Android) for notification permission only when the user turns wake-ups
//!   on, then hands the platform token to [`RelayState::enable_push`].
//!   Nothing here runs at launch, and nothing asks for any permission.
//! - **Turning the relay off or removing it** unregisters the token first
//!   ([`RelayState::disable_push`]), so a phone with the relay off is not
//!   woken.
//! - **The native side is not built yet** (no APNs/FCM registration in
//!   `gen/`): these are the entry points it calls.

use std::path::Path;

use claudette::db::Database;
use claudette::relay::OwnDevice;
use claudette::relay::push::PushRegistration;

use crate::relay::{RelayState, hosts, settled_presence};

/// `app_settings` key in the relay database: `"true"` while this phone has
/// a push token registered with the relay.
pub const SETTING_PUSH: &str = "relay_push_enabled";

/// `app_settings` key in the relay database: the machine (device id) this
/// phone last opened a relayed session to, which a wake reopens.
pub const SETTING_LAST_HOST: &str = "relay_last_host";

/// How long turning off waits to unregister before giving up.
const UNREGISTER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn get(db_path: &Path, key: &str) -> Result<Option<String>, String> {
    if !db_path.exists() {
        return Ok(None);
    }
    Database::open(db_path)
        .map_err(err)?
        .get_app_setting(key)
        .map_err(err)
}

/// Whether wake-ups are on. Database only.
pub fn push_enabled(db_path: &Path) -> Result<bool, String> {
    Ok(get(db_path, SETTING_PUSH)?.as_deref() == Some("true"))
}

/// Remember the machine a relayed session was opened to.
pub fn remember_host(db_path: &Path, device_id: &str) -> Result<(), String> {
    Database::open(db_path)
        .map_err(err)?
        .set_app_setting(SETTING_LAST_HOST, device_id)
        .map_err(err)
}

/// The machine a wake reopens: the last one used, if it is still in the
/// account and online now.
pub fn wake_target(last_host: Option<&str>, devices: Vec<OwnDevice>) -> Option<OwnDevice> {
    let last = last_host?;
    hosts(devices)
        .into_iter()
        .find(|d| d.device_id == last && d.online.is_some())
}

impl RelayState {
    /// Register this phone's platform push token with the relay, after the
    /// user turned wake-ups on and the platform granted permission.
    pub async fn enable_push(
        &self,
        db_path: &Path,
        registration: &PushRegistration,
    ) -> Result<(), String> {
        let client = self
            .enrolled_client(db_path)
            .await?
            .ok_or_else(|| "This phone is not enrolled with a relay".to_string())?;
        self.wait_ready(&client).await?;
        if !client.push_enabled() {
            return Err("This relay does not offer wake-ups.".into());
        }
        client.register_push(registration).await.map_err(err)?;
        Database::open(db_path)
            .map_err(err)?
            .set_app_setting(SETTING_PUSH, "true")
            .map_err(err)
    }

    /// Stop waking this phone: unregister the token if the relay can be
    /// reached (bounded), and forget that wake-ups are on either way.
    /// Turning the relay off and removing it call this first.
    pub async fn disable_push(&self, db_path: &Path) -> Result<(), String> {
        if !push_enabled(db_path)? {
            return Ok(());
        }
        let unregister = async {
            let client = self
                .enrolled_client(db_path)
                .await?
                .ok_or_else(|| "not enrolled".to_string())?;
            self.wait_ready(&client).await?;
            client.unregister_push().await.map_err(err)
        };
        match tokio::time::timeout(UNREGISTER_TIMEOUT, unregister).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                tracing::info!(target: "claudette::mobile", error = %e, "push token not unregistered; the relay drops it when this phone is revoked");
            }
            Err(_) => {
                tracing::info!(target: "claudette::mobile", "push token not unregistered in time");
            }
        }
        Database::open(db_path)
            .map_err(err)?
            .delete_app_setting(SETTING_PUSH)
            .map_err(err)
    }

    /// A wake arrived: connect to the relay (which also stops further
    /// wakes, since the phone is online now) and return the machine to
    /// reopen, if the last one used is online. `None` when wake-ups are
    /// off, the phone is not enrolled or the relay is turned off; then
    /// nothing is started.
    pub async fn on_wake(&self, db_path: &Path) -> Result<Option<OwnDevice>, String> {
        if !push_enabled(db_path)? {
            return Ok(None);
        }
        let Some(client) = self.enrolled_client(db_path).await? else {
            return Ok(None);
        };
        self.wait_ready(&client).await?;
        let last = get(db_path, SETTING_LAST_HOST)?;
        Ok(settled_wake_target(client.presence(), last.as_deref()).await)
    }
}

/// The machine a wake reopens, once presence shows it. On a cold wake
/// presence usually arrives after ready, so this waits (bounded) for the
/// last machine to show up online before choosing.
pub(crate) async fn settled_wake_target(
    presence: tokio::sync::watch::Receiver<Vec<OwnDevice>>,
    last_host: Option<&str>,
) -> Option<OwnDevice> {
    let devices = settled_presence(presence, |devices| {
        wake_target(last_host, devices.clone()).is_some()
    })
    .await;
    wake_target(last_host, devices)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use claudette::relay::RelayError;
    use claudette::relay::device_log::DeviceKind;
    use claudette::relay::signaling::OnlineDevice;

    use super::*;
    use crate::relay::{DepsFactory, relay_db_path};

    fn db(dir: &Path) -> PathBuf {
        let path = relay_db_path(dir).unwrap();
        Database::open(&path).unwrap();
        path
    }

    fn state() -> (RelayState, Arc<AtomicBool>) {
        let called = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&called);
        let deps: DepsFactory = Arc::new(move |_| {
            flag.store(true, Ordering::SeqCst);
            Err(RelayError::Keychain("not in tests".into()))
        });
        (RelayState::new(deps), called)
    }

    fn device(id: &str, kind: DeviceKind, online: bool) -> OwnDevice {
        OwnDevice {
            device_id: id.into(),
            name: id.into(),
            kind,
            fingerprint: String::new(),
            is_self: false,
            online: online.then(|| OnlineDevice {
                device_id: id.into(),
                online_at: 0,
                connectable: true,
                app_version: None,
            }),
        }
    }

    #[tokio::test]
    async fn a_wake_on_a_phone_without_wake_ups_starts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = db(dir.path());
        let (state, called) = state();
        assert_eq!(state.on_wake(&path).await.unwrap(), None);
        assert!(!called.load(Ordering::SeqCst), "the keychain was touched");
    }

    #[tokio::test]
    async fn a_wake_on_a_fresh_install_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = relay_db_path(dir.path()).unwrap();
        let (state, called) = state();
        assert_eq!(state.on_wake(&path).await.unwrap(), None);
        assert!(!path.exists());
        assert!(!called.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn a_wake_with_the_relay_off_or_unenrolled_starts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = db(dir.path());
        // Left over from before the relay was turned off or removed.
        Database::open(&path)
            .unwrap()
            .set_app_setting(SETTING_PUSH, "true")
            .unwrap();
        let (state, called) = state();
        assert_eq!(state.on_wake(&path).await.unwrap(), None);
        assert!(!called.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn enabling_wake_ups_needs_an_enrolled_phone() {
        let dir = tempfile::tempdir().unwrap();
        let path = db(dir.path());
        let (state, called) = state();
        let reg = PushRegistration::parse("apns", &"ab".repeat(32), None).unwrap();
        assert!(state.enable_push(&path, &reg).await.is_err());
        assert!(!push_enabled(&path).unwrap());
        assert!(!called.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn disabling_forgets_wake_ups_even_when_the_relay_is_unreachable() {
        let dir = tempfile::tempdir().unwrap();
        let path = db(dir.path());
        Database::open(&path)
            .unwrap()
            .set_app_setting(SETTING_PUSH, "true")
            .unwrap();
        let (state, _) = state();
        state.disable_push(&path).await.unwrap();
        assert!(!push_enabled(&path).unwrap());
    }

    #[test]
    fn a_wake_reopens_the_last_machine_only_if_it_is_online() {
        let devices = || {
            vec![
                device("mac", DeviceKind::Desktop, true),
                device("server", DeviceKind::Server, false),
                device("ipad", DeviceKind::Mobile, true),
            ]
        };
        assert_eq!(
            wake_target(Some("mac"), devices()).map(|d| d.device_id),
            Some("mac".into())
        );
        assert_eq!(wake_target(Some("server"), devices()), None);
        // Phones never host a session.
        assert_eq!(wake_target(Some("ipad"), devices()), None);
        assert_eq!(wake_target(Some("gone"), devices()), None);
        assert_eq!(wake_target(None, devices()), None);
    }

    #[tokio::test]
    async fn a_wake_waits_for_presence_that_arrives_after_ready() {
        // Ready, then presence a moment later: the cold-wake order.
        let (tx, rx) = tokio::sync::watch::channel(Vec::<OwnDevice>::new());
        let later = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            tx.send(vec![device("mac", DeviceKind::Desktop, false)])
                .unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            tx.send(vec![device("mac", DeviceKind::Desktop, true)])
                .unwrap();
            tx
        });
        assert_eq!(
            settled_wake_target(rx, Some("mac"))
                .await
                .map(|d| d.device_id),
            Some("mac".into())
        );
        drop(later.await.unwrap());
    }

    #[tokio::test]
    async fn removing_the_relay_forgets_wake_ups_and_the_last_machine() {
        let dir = tempfile::tempdir().unwrap();
        let path = db(dir.path());
        Database::open(&path)
            .unwrap()
            .set_app_setting(SETTING_PUSH, "true")
            .unwrap();
        remember_host(&path, "mac").unwrap();
        let (state, _) = state();
        state.reset(&path).await.unwrap();
        assert!(!push_enabled(&path).unwrap());
        assert_eq!(get(&path, SETTING_LAST_HOST).unwrap(), None);
    }

    #[test]
    fn the_last_machine_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let path = db(dir.path());
        remember_host(&path, "mac").unwrap();
        assert_eq!(
            get(&path, SETTING_LAST_HOST).unwrap().as_deref(),
            Some("mac")
        );
    }
}
