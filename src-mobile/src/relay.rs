//! The phone as a relay guest (#1122; `relay/PROTOCOL.md` §5, §6.4, §8).
//!
//! Everything relay-shaped is core code (`claudette::relay`): sign-in,
//! enrolment, the device-log pins, presence and the relayed session. This
//! module only supplies what the phone has and the desktop does not:
//!
//! - **Where secrets live.** iOS: the Keychain, through the Protected Data
//!   store of `apple-native-keyring-store`, injected into core per D35.
//!   Android: the Android Keystore, through `android-native-keyring-store`
//!   (`crate::android`), injected the same way. There is never a file
//!   fallback (B11).
//! - **Where pins and settings live.** A small `relay/relay.sqlite` in the
//!   app's data directory, opened through core's `Database` (the same
//!   tables as the desktop). Pins are public data; no secret is written
//!   there. The `relay/` directory is excluded from backups (iOS:
//!   [`exclude_from_backup`]; Android: the app turns backups off altogether
//!   in `android/AndroidManifest.overlay.xml`) so a restore onto another
//!   phone never brings back an enrolment without its device-only key.
//! - **When the enrolment is gone.** A key missing from the keychain, a
//!   device the own log no longer lists, or a socket the relay refuses
//!   puts the phone in a "removed" state ([`RelayStatus::removed`]) with a
//!   reason; [`RelayState::reset`] then rotates the install's key and
//!   clears the stale enrolment so the phone can be added again.
//! - **When anything runs.** Nothing at launch. [`RelayState::status`]
//!   reads the database only; the keychain and the network are touched
//!   when the user starts an enrolment, or opens the device list on an
//!   enrolled phone (D52).
//!
//! A relayed session ends up as an `Arc<dyn Transport>` in the same
//! [`crate::state::ConnectionManager`] a direct WSS pairing uses, so
//! `send_rpc` and the event forwarder work unchanged.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use claudette::db::Database;
use claudette::device_identity::{DeviceIdentity, IdentityError, SecretStore, install_account};
use claudette::relay::api::{OidcLogin, OidcPoll};
use claudette::relay::channels::ChannelsConfig;
use claudette::relay::channels::{ConnectionState, StopReason};
use claudette::relay::device_log::DeviceKind;
use claudette::relay::encoding::{RelayOrigin, b64_decode_fixed};
use claudette::relay::enrol::{EnrolQr, UserConfirmed};
use claudette::relay::error::ErrorCode;
use claudette::relay::http::ReqwestBackend;
use claudette::relay::identities;
use claudette::relay::session::{
    ConnectOptions, RelayTransport, SessionError, SessionTimings, Signaling,
};
use claudette::relay::tokens::token_account;
use claudette::relay::{
    ApprovedEnrolment, EnrolmentStatus, EnrolmentWaiter, OwnDevice, RelayClient, RelayDeps,
    RelayError, RelaySettings, SETTING_ENABLED, SETTING_URL, TicketInput,
};
use serde::Serialize;
use tokio::sync::Mutex;

use crate::relay_link::ended_message;

/// The relay's directory in the app's data directory (excluded from
/// backups), and the database in it.
pub const RELAY_DIR: &str = "relay";
pub const RELAY_DB_FILE: &str = "relay.sqlite";

/// `app_settings` key in the relay database: this install's id, which
/// names its keychain item ([`install_account`]).
pub const SETTING_INSTALL_ID: &str = "relay_install_id";

/// Where the desktop shows enrolment QR codes and codes (#1121).
pub const ADD_A_DEVICE: &str = "Settings → Relay → Add a device → Show a code";

/// How long a connect waits for the control socket to be joined.
const READY_TIMEOUT: Duration = Duration::from_secs(15);

/// iOS Keychain accessibility of the device identity and relay tokens:
/// readable after the first unlock since boot, never restored onto another
/// phone from a backup (a device key must stay on its device, as with the
/// Windows store's `Local` persistence).
#[cfg(any(target_os = "ios", target_os = "macos"))]
const IOS_KEYCHAIN_MODIFIERS: &[(&str, &str)] =
    &[("access-policy", "AfterFirstUnlockThisDeviceOnly")];

/// Why this build cannot use the relay, or `None` when it can. Static: it
/// never touches the keychain. Every platform this crate builds for has a
/// store now (Android was the last without one), so this is `None`; the
/// webview still reads it, and a future platform without a store would
/// name its reason here.
pub fn unsupported_reason() -> Option<&'static str> {
    None
}

/// This platform's secret store for the device identity and relay tokens.
pub fn platform_store() -> Result<Arc<dyn SecretStore>, IdentityError> {
    #[cfg(target_os = "ios")]
    {
        Ok(Arc::new(ios_keychain_store()?))
    }
    #[cfg(target_os = "android")]
    {
        Ok(Arc::new(crate::android::keystore_store()?))
    }
    // The desktop-fallback build (UI iteration on a Mac, Linux or Windows):
    // the OS keychain core already supports.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        Ok(Arc::new(claudette::device_identity::KeychainStore::native(
            claudette::device_identity::KEYCHAIN_SERVICE,
        )?))
    }
}

/// The iOS Keychain (Protected Data store, local to this device). Built on
/// macOS too so CI type-checks it, but only iOS calls it: on macOS the
/// Protected Data store needs a provisioning profile.
#[cfg(any(target_os = "ios", target_os = "macos"))]
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
fn ios_keychain_store() -> Result<claudette::device_identity::KeychainStore, IdentityError> {
    let store = apple_native_keyring_store::protected::Store::new()
        .map_err(|e| IdentityError::KeychainUnavailable(e.to_string()))?;
    Ok(
        claudette::device_identity::KeychainStore::with_credential_store(
            store as Arc<keyring_core::CredentialStore>,
            claudette::device_identity::KEYCHAIN_SERVICE,
            IOS_KEYCHAIN_MODIFIERS,
        ),
    )
}

/// This install's id from the relay database, created on first use.
pub fn install_id(db_path: &Path) -> Result<uuid::Uuid, RelayError> {
    let db = Database::open(db_path).map_err(|e| RelayError::Db(e.to_string()))?;
    let stored = db
        .get_app_setting(SETTING_INSTALL_ID)
        .map_err(|e| RelayError::Db(e.to_string()))?;
    if let Some(id) = stored
        .as_deref()
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
    {
        return Ok(id);
    }
    let id = uuid::Uuid::new_v4();
    db.set_app_setting(SETTING_INSTALL_ID, &id.to_string())
        .map_err(|e| RelayError::Db(e.to_string()))?;
    Ok(id)
}

/// The relay dependencies on the phone: the platform store, this
/// install's keychain account ([`install_account`]) and the app's relay
/// database.
pub fn native_deps(db_path: PathBuf) -> Result<RelayDeps, RelayError> {
    // Before any relay connection is made: on Android the certificate
    // verifier the relay's HTTPS client and control socket use has to be
    // given the JVM first. Here rather than at launch, so nothing
    // relay-related runs until the user asks for the relay.
    #[cfg(target_os = "android")]
    crate::android::init_platform_verifier().map_err(RelayError::Network)?;
    let identity_account = install_account(&install_id(&db_path)?);
    Ok(RelayDeps {
        http: Arc::new(ReqwestBackend::new().map_err(RelayError::Network)?),
        store: platform_store()?,
        identity_account,
        db_path,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        channels: ChannelsConfig::default(),
        clock: None,
    })
}

/// Builds [`RelayDeps`] for a database path. Called only once the user
/// asked for the relay (or the phone is enrolled); tests substitute one
/// that records the call.
pub type DepsFactory = Arc<dyn Fn(PathBuf) -> Result<RelayDeps, RelayError> + Send + Sync>;

/// What a scanned QR code or pasted string is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scanned {
    /// `claudette://host:port/token`: direct WSS pairing (unchanged).
    Pairing,
    /// `https://<relay>/enrol#v=1&...`: a relay enrolment link from a
    /// desktop's "Add a device".
    RelayEnrolment,
    Unknown,
}

/// Tell a pairing string from an enrolment link, so one scan button
/// serves old hosts (direct pairing) and the relay.
pub fn classify(input: &str) -> Scanned {
    let s = input.trim();
    if s.starts_with("claudette://") {
        Scanned::Pairing
    } else if EnrolQr::parse(s).is_ok() {
        Scanned::RelayEnrolment
    } else {
        Scanned::Unknown
    }
}

/// How the user names the account to join.
#[derive(Debug, Clone)]
pub enum EnrolInput {
    /// A scanned or pasted enrolment link: carries the relay and the
    /// approving device, so the account check is automatic.
    Link(EnrolQr),
    /// A relay URL and a typed code: the user compares the account
    /// fingerprint with the approving device's screen.
    Code { origin: RelayOrigin, code: String },
}

impl EnrolInput {
    /// A link, or a relay URL plus a code.
    pub fn parse(link_or_url: &str, code: Option<&str>) -> Result<Self, String> {
        let s = link_or_url.trim();
        match code.map(str::trim).filter(|c| !c.is_empty()) {
            None => EnrolQr::parse(s)
                .map(Self::Link)
                .map_err(|_| format!("That is not an enrolment link. On your desktop open {ADD_A_DEVICE}, then scan the QR code or enter the relay address and the code.")),
            Some(code) => Ok(Self::Code {
                origin: parse_relay_url(s)?,
                code: code.to_string(),
            }),
        }
    }

    fn origin(&self) -> &RelayOrigin {
        match self {
            Self::Link(qr) => &qr.origin,
            Self::Code { origin, .. } => origin,
        }
    }
}

/// A relay address as typed on a phone: `https://` is assumed when no
/// scheme is given.
pub fn parse_relay_url(input: &str) -> Result<RelayOrigin, String> {
    let s = input.trim();
    let url = if s.contains("://") {
        s.to_string()
    } else {
        format!("https://{s}")
    };
    RelayOrigin::parse(&url).map_err(|e| format!("Relay address: {e}"))
}

/// Mark `dir` as excluded from iCloud and device backups
/// (`NSURLIsExcludedFromBackupKey`). Excluding a directory excludes
/// everything in it, including SQLite's `-wal` and `-shm` files. Built on
/// macOS too, so the desktop-fallback CI job type-checks and tests it.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub fn exclude_from_backup(dir: &Path) -> Result<(), String> {
    use objc2_foundation::{NSNumber, NSURL, NSURLIsExcludedFromBackupKey};
    let url = NSURL::from_directory_path(dir)
        .ok_or_else(|| format!("not a usable path: {}", dir.display()))?;
    let yes = NSNumber::new_bool(true);
    // SAFETY: the key's documented value type is a boolean NSNumber.
    unsafe { url.setResourceValue_forKey_error(Some(&yes), NSURLIsExcludedFromBackupKey) }
        .map_err(|e| e.localizedDescription().to_string())
}

/// Whether `dir` is excluded from backups (for tests).
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub fn is_excluded_from_backup(dir: &Path) -> Result<bool, String> {
    use objc2_foundation::{NSNumber, NSURL, NSURLIsExcludedFromBackupKey};
    let url = NSURL::from_directory_path(dir)
        .ok_or_else(|| format!("not a usable path: {}", dir.display()))?;
    let mut value = None;
    // SAFETY: the key's value is an NSNumber (or absent).
    unsafe { url.getResourceValue_forKey_error(&mut value, NSURLIsExcludedFromBackupKey) }
        .map_err(|e| e.localizedDescription().to_string())?;
    Ok(value
        .and_then(|v| v.downcast::<NSNumber>().ok())
        .is_some_and(|n| n.boolValue()))
}

/// The relay database under the app's data directory `data_dir`. Creates
/// the relay directory (excluded from backups on iOS; on Android the app
/// has backups off for all of its data) but not the database.
pub fn relay_db_path(data_dir: &Path) -> Result<PathBuf, String> {
    let dir = data_dir.join(RELAY_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    #[cfg(target_os = "ios")]
    if let Err(e) = exclude_from_backup(&dir) {
        tracing::warn!(target: "claudette::mobile", error = %e, "could not exclude the relay directory from backups");
    }
    Ok(dir.join(RELAY_DB_FILE))
}

/// What the webview shows on the relay screen.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RelayStatus {
    pub supported: bool,
    pub unsupported_reason: Option<String>,
    /// The relay this phone is (or was) enrolled with.
    pub relay_url: Option<String>,
    /// Enrolled, turned on and not known to be removed.
    pub enrolled: bool,
    /// Enrolled but turned off on this phone ([`RelayState::turn_off`]);
    /// [`RelayState::turn_on`] resumes without enrolling again.
    pub turned_off: bool,
    /// The enrolment no longer works, and why: the key is gone from this
    /// phone, the account no longer lists it, or the relay refused it.
    /// [`RelayState::reset`] clears it so the phone can be added again.
    pub removed: Option<String>,
    /// Where this build keeps the relay key, for the UI's wording.
    pub store_name: Option<String>,
}

/// An enrolment waiting for approval on another device.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct EnrolStarted {
    pub relay_url: String,
    /// This phone's fingerprint: the approving device shows it too, and
    /// the user checks they match before approving.
    pub device_fingerprint: String,
    pub expires_in: u64,
}

/// One step of an enrolment, as the webview sees it. The webview never
/// interprets error text: `Retrying` keeps polling, `Failed` ends the flow.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EnrolProgress {
    Pending,
    Denied,
    /// Approved; the user must compare this account fingerprint with the
    /// approving device before the phone trusts the account.
    ConfirmAccount {
        account_fingerprint: String,
    },
    Enrolled,
    /// A transient failure (network, rate limit); the flow is kept.
    Retrying {
        message: String,
    },
    /// The flow ended; start again.
    Failed {
        message: String,
    },
}

/// A started single sign-on.
#[derive(Debug, Clone, Serialize)]
pub struct SignInStarted {
    pub browser_url: String,
    pub user_code: String,
    pub expires_in: u64,
    pub interval: u64,
}

/// One single sign-on poll.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SignInProgress {
    Pending,
    Denied,
    /// Signed in; an enrolment request went to the account's devices.
    Enrolling(EnrolStarted),
    Retrying {
        message: String,
    },
    Failed {
        message: String,
    },
}

/// Whether a failed relay call is worth retrying in the same flow:
/// network trouble, timeouts, rate limits and relay-side 5xx. Everything
/// else (verification failures, mismatches, refusals) ends the flow.
pub fn is_transient(e: &RelayError) -> bool {
    match e {
        RelayError::Network(_) | RelayError::Timeout | RelayError::NotConnected => true,
        RelayError::Remote(r) => {
            matches!(r.code, ErrorCode::RateLimited | ErrorCode::SlowDown)
                || r.status.is_some_and(|s| s >= 500)
        }
        _ => false,
    }
}

/// The flow in progress, if any.
#[derive(Clone)]
enum Flow {
    SignIn {
        login: OidcLogin,
    },
    /// Signed in with tokens installed; the account check and the
    /// enrolment request are still to do (retried until they succeed).
    SignedIn,
    Waiting {
        waiter: EnrolmentWaiter,
        /// The link named the approving device, so core checks the
        /// account itself and the user need not compare fingerprints.
        from_link: bool,
    },
    /// Approved. From a link it finishes on the next poll; otherwise it
    /// waits for the user to compare the account fingerprint.
    Approved {
        approved: Box<ApprovedEnrolment>,
        from_link: bool,
    },
}

impl Flow {
    /// Identifies one flow, so a result computed without the lock is
    /// applied only if the flow did not change meanwhile.
    fn key(&self) -> String {
        match self {
            Self::SignIn { login } => format!("signin:{}", login.login_id),
            Self::SignedIn => "signedin".into(),
            Self::Waiting { waiter, .. } => format!("waiting:{}", waiter.enrolment_id),
            Self::Approved { approved, .. } => {
                format!("approved:{}", approved.account_fingerprint())
            }
        }
    }
}

/// Relay state of the app. One relay at a time.
pub struct RelayState {
    deps: DepsFactory,
    client: Mutex<Option<Arc<RelayClient>>>,
    flow: Mutex<Option<Flow>>,
    /// Set when the enrolment is found not to work any more.
    removed: std::sync::Mutex<Option<String>>,
}

impl Default for RelayState {
    fn default() -> Self {
        Self::new(Arc::new(native_deps))
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn store_name() -> Option<String> {
    if cfg!(target_os = "ios") {
        Some("the iOS Keychain".into())
    } else if cfg!(target_os = "android") {
        Some("the Android Keystore".into())
    } else {
        Some("the system keychain".into())
    }
}

/// What the user sees when the phone's key is gone.
pub const KEY_MISSING: &str = "This phone's relay key is no longer on it (for example after moving to a new phone or restoring a backup). Remove the relay from this phone and add it again.";
/// What the user sees when the own log no longer lists this phone.
pub const NOT_IN_ACCOUNT: &str = "This phone was removed from your relay account. Remove the relay from this phone and add it again.";

impl RelayState {
    pub fn new(deps: DepsFactory) -> Self {
        Self {
            deps,
            client: Mutex::new(None),
            flow: Mutex::new(None),
            removed: std::sync::Mutex::new(None),
        }
    }

    fn removed(&self) -> Option<String> {
        self.removed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn set_removed(&self, reason: Option<String>) {
        *self.removed.lock().unwrap_or_else(|p| p.into_inner()) = reason;
    }

    /// Database only: no keychain, no network.
    pub fn status(&self, db_path: &Path) -> Result<RelayStatus, String> {
        let mut status = RelayStatus {
            supported: true,
            unsupported_reason: None,
            relay_url: None,
            enrolled: false,
            turned_off: false,
            removed: None,
            store_name: store_name(),
        };
        if let Some(reason) = unsupported_reason() {
            status.supported = false;
            status.unsupported_reason = Some(reason.to_string());
            return Ok(status);
        }
        // Never create the database just to say "not enrolled": this runs
        // on the first screen of every launch.
        if !db_path.exists() {
            return Ok(status);
        }
        let Some((settings, enabled)) = enrolled_relay(db_path).map_err(err)? else {
            return Ok(status);
        };
        status.relay_url = Some(settings.origin.as_str().to_string());
        status.removed = self.removed();
        status.enrolled = enabled && status.removed.is_none();
        status.turned_off = !enabled;
        Ok(status)
    }

    fn ensure_supported() -> Result<(), String> {
        match unsupported_reason() {
            Some(r) => Err(r.to_string()),
            None => Ok(()),
        }
    }

    /// Refuse to start another enrolment on an enrolled phone (§6.3 rule 7
    /// would refuse its key anyway); [`RelayState::reset`] is the explicit
    /// way to switch.
    fn ensure_not_enrolled(db_path: &Path) -> Result<(), String> {
        if db_path.exists()
            && let Some((settings, _)) = enrolled_relay(db_path).map_err(err)?
        {
            return Err(format!(
                "This phone is already in a relay account: {}. Remove the relay from this phone first to add it again.",
                settings.origin.as_str()
            ));
        }
        Ok(())
    }

    /// The running client for `origin`, starting one (and closing a client
    /// for another relay) if needed. With `existing_key`, the device
    /// identity must already be in the store: a missing key is reported as
    /// [`KEY_MISSING`] instead of being replaced by a new one.
    async fn client_for(
        &self,
        db_path: &Path,
        origin: &RelayOrigin,
        existing_key: bool,
    ) -> Result<Arc<RelayClient>, String> {
        let mut guard = self.client.lock().await;
        if let Some(c) = guard.as_ref() {
            if c.origin() == origin {
                return Ok(Arc::clone(c));
            }
            c.close().await;
        }
        *guard = None;
        let deps = (self.deps)(db_path.to_path_buf()).map_err(err)?;
        if existing_key {
            let store = Arc::clone(&deps.store);
            // This relay's key (#1176), not the install's base account.
            let account = identities::identity_account_at(db_path, &deps.identity_account, origin)
                .map_err(err)?;
            let found = tokio::task::spawn_blocking(move || {
                DeviceIdentity::load(store.as_ref(), &account).map(|i| i.is_some())
            })
            .await
            .map_err(err)?
            .map_err(err)?;
            if !found {
                self.set_removed(Some(KEY_MISSING.into()));
                return Err(KEY_MISSING.into());
            }
        }
        let client = RelayClient::start(
            RelaySettings {
                origin: origin.clone(),
            },
            deps,
        )
        .await
        .map_err(err)?;
        let client = Arc::new(client);
        *guard = Some(Arc::clone(&client));
        Ok(client)
    }

    /// The enrolled client with its control socket open, or `None` when
    /// the phone is not enrolled or the relay is turned off. Reads the
    /// database first and builds no dependency for an unenrolled phone. An
    /// enrolment that no longer works is an error with the reason, also
    /// kept for [`RelayState::status`].
    pub async fn enrolled_client(
        &self,
        db_path: &Path,
    ) -> Result<Option<Arc<RelayClient>>, String> {
        Self::ensure_supported()?;
        if !db_path.exists() {
            return Ok(None);
        }
        let Some(settings) = RelaySettings::enabled_and_enrolled(db_path).map_err(err)? else {
            return Ok(None);
        };
        if let Some(reason) = self.removed() {
            return Err(reason);
        }
        let client = self.client_for(db_path, &settings.origin, true).await?;
        if client.own_account().is_none() {
            // The own pin no longer lists this phone's key (revoked, or a
            // key that never was this account's).
            self.set_removed(Some(NOT_IN_ACCOUNT.into()));
            return Err(NOT_IN_ACCOUNT.into());
        }
        client.connect().await.map_err(err)?;
        Ok(Some(client))
    }

    /// Wait for the control socket. A socket the relay keeps refusing, or
    /// one that stops meanwhile, ends the wait at once. A relay that refuses
    /// this device for good (revoked, not enrolled, no way to renew tokens)
    /// marks the enrolment removed; a socket still retried slowly, a stop
    /// this state caused itself (turn off, remove, switching relay) or any
    /// other stop does not.
    pub(crate) async fn wait_ready(&self, client: &Arc<RelayClient>) -> Result<(), String> {
        let state = client.connection_state().await;
        let stopped = async move {
            let Some(mut rx) = state else {
                return std::future::pending().await;
            };
            // The watch guard is not `Send`: take the end out at once.
            let end = rx
                .wait_for(|s| wait_end(s).is_some())
                .await
                .ok()
                .and_then(|s| wait_end(&s));
            match end {
                Some(end) => end,
                // The socket task is gone without a state: wait for ready.
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            ready = client.wait_ready(READY_TIMEOUT) => ready.map_err(|e| {
                format!("Could not reach the relay ({e}). Check your connection and try again.")
            }),
            end = stopped => Err(match end {
                WaitEnd::Refused => RELAY_REFUSED.into(),
                WaitEnd::Stopped(reason) => self.on_stop(client, reason).await,
            }),
        }
    }

    /// What a stopped socket means for the user, marking the enrolment
    /// removed only when the relay refused this device.
    async fn on_stop(&self, client: &Arc<RelayClient>, reason: StopReason) -> String {
        let current = self
            .client
            .lock()
            .await
            .as_ref()
            .is_some_and(|c| Arc::ptr_eq(c, client));
        match stop_outcome(current, &reason) {
            StopOutcome::Removed(msg) => {
                self.set_removed(Some(msg.clone()));
                msg
            }
            StopOutcome::Error(msg) => msg,
        }
    }

    /// Redeem an enrolment link or code. The phone then waits for the
    /// approving device ([`RelayState::poll_enrol`]). Refused on an
    /// enrolled phone unless `replace`, which first runs
    /// [`RelayState::reset`].
    pub async fn begin_enrol(
        &self,
        db_path: &Path,
        input: EnrolInput,
        device_name: &str,
        replace: bool,
    ) -> Result<EnrolStarted, String> {
        Self::ensure_supported()?;
        if replace {
            self.reset(db_path).await?;
        }
        Self::ensure_not_enrolled(db_path)?;
        let client = self.client_for(db_path, input.origin(), false).await?;
        let from_link = matches!(input, EnrolInput::Link(_));
        let ticket = match input {
            EnrolInput::Link(qr) => TicketInput::Qr(qr),
            EnrolInput::Code { code, .. } => TicketInput::Code(code),
        };
        let waiter = client
            .redeem_ticket(&ticket, DeviceKind::Mobile, device_name)
            .await
            .map_err(err)?;
        let started = EnrolStarted {
            relay_url: client.origin().as_str().to_string(),
            device_fingerprint: client.device_fingerprint(),
            expires_in: waiter.expires_in,
        };
        *self.flow.lock().await = Some(Flow::Waiting { waiter, from_link });
        Ok(started)
    }

    /// Replace the flow only if it is still the one `key` names.
    async fn replace_flow(&self, key: &str, next: Option<Flow>) -> bool {
        let mut flow = self.flow.lock().await;
        if flow.as_ref().map(Flow::key).as_deref() != Some(key) {
            return false;
        }
        *flow = next;
        true
    }

    /// Poll the enrolment in progress. A QR enrolment finishes here; a
    /// code or sign-in enrolment stops at
    /// [`EnrolProgress::ConfirmAccount`]. The flow lock is never held
    /// across a network call.
    pub async fn poll_enrol(&self, db_path: &Path) -> EnrolProgress {
        let Ok(client) = self.current_client().await else {
            return failed("No enrolment is in progress");
        };
        let Some(flow) = self.flow.lock().await.clone() else {
            return failed("No enrolment is in progress");
        };
        let key = flow.key();
        match flow {
            Flow::Approved {
                approved,
                from_link: false,
            } => EnrolProgress::ConfirmAccount {
                account_fingerprint: approved.account_fingerprint(),
            },
            Flow::Approved {
                approved,
                from_link: true,
            } => {
                self.finish_flow(db_path, &client, &key, *approved, None)
                    .await
            }
            Flow::Waiting { waiter, from_link } => match client.poll_enrolment(&waiter).await {
                Ok(EnrolmentStatus::Pending) => EnrolProgress::Pending,
                Ok(EnrolmentStatus::Denied) => {
                    self.replace_flow(&key, None).await;
                    EnrolProgress::Denied
                }
                Ok(EnrolmentStatus::Approved(approved)) => {
                    let next = Flow::Approved {
                        approved: approved.clone(),
                        from_link,
                    };
                    let next_key = next.key();
                    if !self.replace_flow(&key, Some(next)).await {
                        return failed("The enrolment was cancelled");
                    }
                    if from_link {
                        self.finish_flow(db_path, &client, &next_key, *approved, None)
                            .await
                    } else {
                        EnrolProgress::ConfirmAccount {
                            account_fingerprint: approved.account_fingerprint(),
                        }
                    }
                }
                Err(e) if is_transient(&e) => EnrolProgress::Retrying {
                    message: e.to_string(),
                },
                Err(e) => {
                    self.replace_flow(&key, None).await;
                    failed(e)
                }
            },
            Flow::SignIn { .. } | Flow::SignedIn => failed("No enrolment is in progress"),
        }
    }

    /// Finish an approved enrolment. The flow is kept on a transient
    /// failure (the next poll or confirmation retries) and cleared
    /// otherwise.
    async fn finish_flow(
        &self,
        db_path: &Path,
        client: &RelayClient,
        key: &str,
        approved: ApprovedEnrolment,
        confirmed: Option<UserConfirmed>,
    ) -> EnrolProgress {
        match finish(db_path, client, approved, confirmed).await {
            Ok(()) => {
                self.replace_flow(key, None).await;
                self.set_removed(None);
                EnrolProgress::Enrolled
            }
            Err(e) if is_transient(&e) => EnrolProgress::Retrying {
                message: e.to_string(),
            },
            Err(e) => {
                self.replace_flow(key, None).await;
                match e {
                    RelayError::NotConfirmed => {
                        failed("Not enrolled: the fingerprints did not match. Nothing was trusted.")
                    }
                    other => failed(other),
                }
            }
        }
    }

    /// The user compared the account fingerprint. `matches == false`
    /// refuses: the relay tokens are revoked and nothing is trusted.
    pub async fn confirm_enrol(&self, db_path: &Path, matches: bool) -> EnrolProgress {
        let Ok(client) = self.current_client().await else {
            return failed("No enrolment is waiting for confirmation");
        };
        let Some(
            flow @ Flow::Approved {
                from_link: false, ..
            },
        ) = self.flow.lock().await.clone()
        else {
            return failed("No enrolment is waiting for confirmation");
        };
        let key = flow.key();
        let Flow::Approved { approved, .. } = flow else {
            unreachable!("matched above");
        };
        let confirmed = matches.then(UserConfirmed::fingerprints_match);
        self.finish_flow(db_path, &client, &key, *approved, confirmed)
            .await
    }

    /// Start single sign-on with `relay_url`. The user opens
    /// `browser_url` and checks `user_code` there. Refused on an enrolled
    /// phone unless `replace` ([`RelayState::reset`] first).
    pub async fn start_sign_in(
        &self,
        db_path: &Path,
        relay_url: &str,
        device_name: &str,
        replace: bool,
    ) -> Result<SignInStarted, String> {
        Self::ensure_supported()?;
        let origin = parse_relay_url(relay_url)?;
        if replace {
            self.reset(db_path).await?;
        }
        Self::ensure_not_enrolled(db_path)?;
        let client = self.client_for(db_path, &origin, false).await?;
        let login = client.start_oidc(device_name).await.map_err(err)?;
        let started = SignInStarted {
            browser_url: login.browser_url.clone(),
            user_code: login.user_code.clone(),
            expires_in: login.expires_in,
            interval: login.interval,
        };
        *self.flow.lock().await = Some(Flow::SignIn { login });
        Ok(started)
    }

    /// Poll single sign-on. Once signed in, ask the account's devices to
    /// approve this phone. An account with no devices yet is refused: a
    /// phone cannot run agents, so the first device is set up on a
    /// desktop or server. The flow lock is never held across a network
    /// call, and a transient failure after sign-in keeps the signed-in
    /// state so the next poll retries the enrolment request.
    pub async fn poll_sign_in(&self, device_name: &str) -> SignInProgress {
        let Ok(client) = self.current_client().await else {
            return sign_in_failed("No sign-in is in progress");
        };
        let Some(flow) = self.flow.lock().await.clone() else {
            return sign_in_failed("No sign-in is in progress");
        };
        let key = flow.key();
        match flow {
            Flow::SignIn { login } => match client.poll_oidc(&login).await {
                Ok(OidcPoll::Pending) => SignInProgress::Pending,
                Ok(OidcPoll::Denied) => {
                    self.replace_flow(&key, None).await;
                    SignInProgress::Denied
                }
                Ok(OidcPoll::Complete(_)) => {
                    if !self.replace_flow(&key, Some(Flow::SignedIn)).await {
                        return sign_in_failed("The sign-in was cancelled");
                    }
                    self.request_enrolment(&client, device_name).await
                }
                Err(e) if is_transient(&e) => SignInProgress::Retrying {
                    message: e.to_string(),
                },
                Err(e) => {
                    self.replace_flow(&key, None).await;
                    sign_in_failed(e)
                }
            },
            Flow::SignedIn => self.request_enrolment(&client, device_name).await,
            Flow::Waiting { .. } | Flow::Approved { .. } => {
                sign_in_failed("No sign-in is in progress")
            }
        }
    }

    /// After sign-in: check the account has devices, then ask them to
    /// approve this phone.
    async fn request_enrolment(&self, client: &RelayClient, device_name: &str) -> SignInProgress {
        let key = Flow::SignedIn.key();
        let info = match client.account().await {
            Ok(info) => info,
            Err(e) if is_transient(&e) => {
                return SignInProgress::Retrying {
                    message: e.to_string(),
                };
            }
            Err(e) => {
                self.replace_flow(&key, None).await;
                return sign_in_failed(e);
            }
        };
        if info.head.is_none() {
            self.replace_flow(&key, None).await;
            let _ = client.revoke_tokens().await;
            return sign_in_failed(NO_DEVICES);
        }
        match client
            .begin_sign_in_enrolment(DeviceKind::Mobile, device_name)
            .await
        {
            Ok(waiter) => {
                let started = EnrolStarted {
                    relay_url: client.origin().as_str().to_string(),
                    device_fingerprint: client.device_fingerprint(),
                    expires_in: waiter.expires_in,
                };
                let next = Flow::Waiting {
                    waiter,
                    from_link: false,
                };
                if !self.replace_flow(&key, Some(next)).await {
                    return sign_in_failed("The sign-in was cancelled");
                }
                SignInProgress::Enrolling(started)
            }
            Err(e) if is_transient(&e) => SignInProgress::Retrying {
                message: e.to_string(),
            },
            Err(e) => {
                self.replace_flow(&key, None).await;
                sign_in_failed(e)
            }
        }
    }

    /// Abandon the flow in progress.
    pub async fn cancel(&self) {
        *self.flow.lock().await = None;
    }

    async fn current_client(&self) -> Result<Arc<RelayClient>, String> {
        self.client
            .lock()
            .await
            .clone()
            .ok_or_else(|| "The relay is not started".to_string())
    }

    /// The account's other machines with presence. Empty when the phone is
    /// not enrolled or the relay is turned off.
    pub async fn devices(&self, db_path: &Path) -> Result<Vec<OwnDevice>, String> {
        let Some(client) = self.enrolled_client(db_path).await? else {
            return Ok(Vec::new());
        };
        // Presence is filled after the joins; before that the list would be
        // empty, which reads as "no machines".
        self.wait_ready(&client).await?;
        let devices = settled_presence(client.presence(), |devices| {
            devices.iter().any(|d| d.online.is_some())
        })
        .await;
        Ok(hosts(devices))
    }

    /// Open a relayed session to one of the account's machines.
    pub async fn open(
        &self,
        db_path: &Path,
        device_id: &str,
        client_name: &str,
    ) -> Result<(RelayTransport, OwnDevice), String> {
        let client = self
            .enrolled_client(db_path)
            .await?
            .ok_or_else(|| "This phone is not enrolled with a relay".to_string())?;
        self.wait_ready(&client).await?;
        let device = client
            .presence()
            .borrow()
            .iter()
            .find(|d| d.device_id == device_id)
            .cloned()
            .ok_or_else(|| "That machine is no longer in your account".to_string())?;
        let transport = open_session(
            client.as_ref(),
            device_id,
            client_name,
            SessionTimings::default(),
        )
        .await?;
        Ok((transport, device))
    }

    /// Turn the relay off on this phone: the control socket closes and
    /// nothing relay-related runs until [`RelayState::turn_on`]. The
    /// enrolment (device key, tokens, pins) stays, because the account can
    /// never add this key again (`relay/PROTOCOL.md` §6.3 rule 7); removing
    /// the phone from the account is a revoke from another device.
    pub async fn turn_off(&self, db_path: &Path) -> Result<(), String> {
        *self.flow.lock().await = None;
        self.set_removed(None);
        if let Some(c) = self.client.lock().await.take() {
            c.close().await;
        }
        let db = Database::open(db_path).map_err(err)?;
        db.set_app_setting(SETTING_ENABLED, "false").map_err(err)
    }

    /// Turn the relay back on for an enrolled phone. Database only.
    pub fn turn_on(&self, db_path: &Path) -> Result<(), String> {
        Self::ensure_supported()?;
        if !db_path.exists() || enrolled_relay(db_path).map_err(err)?.is_none() {
            return Err("This phone is not enrolled with a relay".into());
        }
        self.set_removed(None);
        let db = Database::open(db_path).map_err(err)?;
        db.set_app_setting(SETTING_ENABLED, "true").map_err(err)
    }

    /// Remove the relay from this phone so it can be added again: stop the
    /// client, delete this install's key and relay tokens from the
    /// keychain (best effort: a key that is already gone is the usual
    /// reason to be here), drop the own pin and the relay settings, and
    /// rotate the install id so the next enrolment uses a new keychain
    /// item and a new key (§6.3 rule 7 never re-adds the old one). The old
    /// device entry stays in the account until revoked from another device.
    pub async fn reset(&self, db_path: &Path) -> Result<(), String> {
        *self.flow.lock().await = None;
        // The relay a sign-in or enrolment was under way with, when no
        // relay URL is saved yet: its key (#1176) is this install's too.
        let mut running = None;
        if let Some(c) = self.client.lock().await.take() {
            running = Some(c.origin().clone());
            c.close().await;
        }
        self.set_removed(None);
        if !db_path.exists() {
            return Ok(());
        }
        let db = Database::open(db_path).map_err(err)?;
        let origin = db
            .get_app_setting(SETTING_URL)
            .map_err(err)?
            .and_then(|u| RelayOrigin::parse(&u).ok())
            .or(running);
        let had_install = db
            .get_app_setting(SETTING_INSTALL_ID)
            .map_err(err)?
            .is_some();
        drop(db);
        if had_install {
            match (self.deps)(db_path.to_path_buf()) {
                Ok(deps) => {
                    let store = Arc::clone(&deps.store);
                    let base = deps.identity_account.clone();
                    let tokens = origin.as_ref().map(|o| token_account(&base, o));
                    // The relay's own key (#1176), and the install's
                    // pre-#1176 key if the relay used that one.
                    let mut keys = vec![base];
                    if let Some(o) = &origin {
                        let key =
                            identities::identity_account_at(db_path, &keys[0], o).map_err(err)?;
                        if key != keys[0] {
                            keys.push(key);
                        }
                    }
                    let deleted = tokio::task::spawn_blocking(move || {
                        // Deleting an identity item is otherwise never done;
                        // here the install is being retired and its id
                        // rotated, so nothing will read these items again.
                        if let Some(t) = tokens {
                            store.delete(&t)?;
                        }
                        keys.iter().try_for_each(|k| store.delete(k))
                    })
                    .await
                    .map_err(err)?;
                    if let Err(e) = deleted {
                        tracing::warn!(target: "claudette::mobile", error = %e, "could not delete the old relay key; leaving it orphaned");
                    }
                }
                Err(e) => {
                    tracing::warn!(target: "claudette::mobile", error = %e, "keychain unavailable; leaving the old relay key orphaned");
                }
            }
        }
        let db = Database::open(db_path).map_err(err)?;
        if let Some(origin) = &origin {
            for account in db.relay_pin_accounts(origin.as_str()).map_err(err)? {
                let own = db
                    .relay_pin_load(origin.as_str(), &account)
                    .map_err(err)?
                    .is_some_and(|row| row.is_own);
                if own {
                    db.relay_pin_delete(origin.as_str(), &account)
                        .map_err(err)?;
                }
            }
        }
        // The install id rotates, so no recorded key is this install's any
        // more (#1176).
        db.relay_identity_forget_all().map_err(err)?;
        for key in [
            SETTING_URL,
            SETTING_ENABLED,
            SETTING_INSTALL_ID,
            // #1132: a new enrolment starts with wake-ups off and no
            // machine to reopen.
            crate::relay_push::SETTING_PUSH,
            crate::relay_push::SETTING_LAST_HOST,
        ] {
            db.delete_app_setting(key).map_err(err)?;
        }
        Ok(())
    }
}

/// A socket state that waiting any longer will not help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitEnd {
    /// The relay keeps refusing the socket; the next try is minutes away.
    Refused,
    Stopped(StopReason),
}

/// Whether `state` ends a wait for the control socket.
pub fn wait_end(state: &ConnectionState) -> Option<WaitEnd> {
    match state {
        ConnectionState::Refused { .. } => Some(WaitEnd::Refused),
        ConnectionState::Stopped(reason) => Some(WaitEnd::Stopped(reason.clone())),
        ConnectionState::Connecting
        | ConnectionState::Connected
        | ConnectionState::Reconnecting { .. } => None,
    }
}

/// What a stopped control socket means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopOutcome {
    /// The relay refused this device for good; offer removing the relay.
    Removed(String),
    /// Show this and leave the enrolment as it is.
    Error(String),
}

/// What text to show for the
/// [`StopReason`] of the client this state currently runs (`current`) or
/// of one it already closed.
pub fn stop_outcome(current: bool, reason: &StopReason) -> StopOutcome {
    if !current || *reason == StopReason::ShutDown {
        return StopOutcome::Error("The relay connection was closed.".into());
    }
    match reason {
        StopReason::DeviceRevoked | StopReason::NotEnrolled => {
            StopOutcome::Removed(NOT_IN_ACCOUNT.into())
        }
        StopReason::SignInRequired => StopOutcome::Removed(
            "The relay no longer accepts this phone's sign-in. Remove the relay from this phone and add it again.".into(),
        ),
        StopReason::Incompatible => StopOutcome::Error(UPDATE_APP.into()),
        StopReason::ShutDown => unreachable!("handled above"),
        StopReason::Other { message } => StopOutcome::Error(format!(
            "The relay refused this phone ({message}). Try again later."
        )),
    }
}

/// The relay keeps refusing the phone's socket (#1169). The enrolment
/// stays and the client retries slowly; turning the relay off closes the
/// client, and on starts a new one that tries at once.
pub const RELAY_REFUSED: &str = "The relay keeps refusing this phone's connection. The app tries again about every 15 minutes. To retry now, turn the relay off and on again.";

/// The relay speaks a newer protocol than this app.
pub const UPDATE_APP: &str =
    "This relay needs a newer version of Claudette. Update the app to use it.";

/// The presence list once `settled` holds, or as it is after
/// [`PRESENCE_WAIT`]. Ready can come just before the first presence state;
/// until it arrives no device (not even this one) is online, so a caller
/// that reads presence right after ready would see every machine offline.
pub(crate) async fn settled_presence(
    mut presence: tokio::sync::watch::Receiver<Vec<OwnDevice>>,
    settled: impl FnMut(&Vec<OwnDevice>) -> bool,
) -> Vec<OwnDevice> {
    let _ = tokio::time::timeout(PRESENCE_WAIT, presence.wait_for(settled)).await;
    presence.borrow().clone()
}

/// How long the machine list waits for the first presence state after
/// the socket is ready.
const PRESENCE_WAIT: Duration = Duration::from_secs(3);

/// Single sign-on into an account with no devices.
pub const NO_DEVICES: &str = "This account has no devices yet. Turn on the relay on your desktop first, then add this phone from there.";

fn failed(e: impl std::fmt::Display) -> EnrolProgress {
    EnrolProgress::Failed {
        message: e.to_string(),
    }
}

fn sign_in_failed(e: impl std::fmt::Display) -> SignInProgress {
    SignInProgress::Failed {
        message: e.to_string(),
    }
}

/// The relay this phone is enrolled with (turned on or not), and whether
/// it is turned on. Database only.
fn enrolled_relay(db_path: &Path) -> Result<Option<(RelaySettings, bool)>, RelayError> {
    let db = Database::open(db_path).map_err(|e| RelayError::Db(e.to_string()))?;
    let get = |k: &str| {
        db.get_app_setting(k)
            .map_err(|e| RelayError::Db(e.to_string()))
    };
    let Some(url) = get(SETTING_URL)? else {
        return Ok(None);
    };
    let settings = RelaySettings {
        origin: RelayOrigin::parse(&url)?,
    };
    if !settings.has_own_pin(&db)? {
        return Ok(None);
    }
    let enabled = RelaySettings::from_db(&db)?.is_some();
    Ok(Some((settings, enabled)))
}

/// Authenticate and pin the account, record the relay as this phone's,
/// and open the control socket.
async fn finish(
    db_path: &Path,
    client: &RelayClient,
    approved: ApprovedEnrolment,
    confirmed: Option<UserConfirmed>,
) -> Result<(), RelayError> {
    client.finish_enrolment(approved, confirmed).await?;
    save_settings(db_path, client.origin()).map_err(RelayError::Db)?;
    client.connect().await
}

/// Record `origin` as the relay this phone uses.
pub fn save_settings(db_path: &Path, origin: &RelayOrigin) -> Result<(), String> {
    let db = Database::open(db_path).map_err(err)?;
    db.set_app_setting(SETTING_URL, origin.as_str())
        .map_err(err)?;
    db.set_app_setting(SETTING_ENABLED, "true").map_err(err)
}

/// The machines a phone can open: other devices of the account, desktops
/// and servers (phones cannot host sessions).
pub fn hosts(devices: Vec<OwnDevice>) -> Vec<OwnDevice> {
    devices
        .into_iter()
        .filter(|d| !d.is_self && d.kind != DeviceKind::Mobile)
        .collect()
}

/// Ask `device_id` (base64url) for a session through `signaling` and
/// return the guest transport.
///
/// Direct connections (`relay/PROTOCOL.md` §11) are not offered from the
/// phone yet: it has no setting to turn them off, and probing LAN
/// addresses would raise the iOS Local Network prompt. Its sessions stay
/// on the relay until it has one.
pub async fn open_session(
    signaling: &dyn Signaling,
    device_id: &str,
    client_name: &str,
    timings: SessionTimings,
) -> Result<RelayTransport, String> {
    let host: [u8; 32] =
        b64_decode_fixed("device_id", device_id).map_err(|e| format!("Device id: {e}"))?;
    claudette::relay::session::connect_with(
        signaling,
        host,
        None,
        client_name,
        env!("CARGO_PKG_VERSION"),
        timings,
        ConnectOptions { direct_wss: false },
    )
    .await
    .map_err(|e| match e {
        // The host's own words are not repeated, only a reason we know.
        SessionError::Ended(reason) => ended_message(&reason).to_string(),
        e => format!("Could not open a session through the relay: {e}"),
    })
}

#[cfg(test)]
pub(crate) mod tests;
