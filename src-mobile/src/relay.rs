//! The phone as a relay guest (#1122; `relay/PROTOCOL.md` §5, §6.4, §8).
//!
//! Everything relay-shaped is core code (`claudette::relay`): sign-in,
//! enrolment, the device-log pins, presence and the relayed session. This
//! module only supplies what the phone has and the desktop does not:
//!
//! - **Where secrets live.** iOS: the Keychain, through the Protected Data
//!   store of `apple-native-keyring-store`, injected into core per D35.
//!   Android: none yet (no vetted Keystore-backed store that builds and is
//!   tested here), so relay support reports
//!   [`IdentityError::KeychainUnavailable`] and the UI hides it. There is
//!   never a file fallback (B11).
//! - **Where pins and settings live.** A small `relay.sqlite` in the app's
//!   data directory, opened through core's `Database` (the same tables as
//!   the desktop). Pins are public data; no secret is written there.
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
use claudette::device_identity::{IdentityError, SecretStore, install_account};
use claudette::relay::api::{OidcLogin, OidcPoll};
use claudette::relay::channels::ChannelsConfig;
use claudette::relay::device_log::DeviceKind;
use claudette::relay::encoding::{RelayOrigin, b64_decode_fixed};
use claudette::relay::enrol::{EnrolQr, UserConfirmed};
use claudette::relay::http::ReqwestBackend;
use claudette::relay::session::{RelayTransport, SessionTimings, Signaling};
use claudette::relay::{
    ApprovedEnrolment, EnrolmentStatus, EnrolmentWaiter, OwnDevice, RelayClient, RelayDeps,
    RelayError, RelaySettings, SETTING_ENABLED, SETTING_URL, TicketInput,
};
use serde::Serialize;
use tokio::sync::Mutex;

/// The relay database in the app's data directory.
pub const RELAY_DB_FILE: &str = "relay.sqlite";

/// `app_settings` key in the relay database: this install's id, which
/// names its keychain item ([`install_account`]).
pub const SETTING_INSTALL_ID: &str = "relay_install_id";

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
/// never touches the keychain.
pub fn unsupported_reason() -> Option<&'static str> {
    if cfg!(target_os = "android") {
        Some(
            "Relay sign-in is not available on Android yet: there is no supported \
             Android Keystore storage for this phone's device key. Pair with a QR code \
             from Share this machine instead.",
        )
    } else {
        None
    }
}

/// This platform's secret store for the device identity and relay tokens.
pub fn platform_store() -> Result<Arc<dyn SecretStore>, IdentityError> {
    #[cfg(target_os = "ios")]
    {
        Ok(Arc::new(ios_keychain_store()?))
    }
    #[cfg(target_os = "android")]
    {
        Err(IdentityError::KeychainUnavailable(
            unsupported_reason().unwrap_or_default().to_string(),
        ))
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
                .map_err(|_| "That is not an enrolment link. Scan the QR code on your desktop's Add a device screen, or enter the relay address and the code.".to_string()),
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

/// What the webview shows on the relay screen.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RelayStatus {
    pub supported: bool,
    pub unsupported_reason: Option<String>,
    /// The relay this phone is enrolled with.
    pub relay_url: Option<String>,
    /// Enrolled and turned on.
    pub enrolled: bool,
    /// Enrolled but turned off on this phone ([`RelayState::turn_off`]);
    /// [`RelayState::turn_on`] resumes without enrolling again.
    pub turned_off: bool,
}

/// An enrolment waiting for approval on another device.
#[derive(Debug, Clone, Serialize)]
pub struct EnrolStarted {
    pub relay_url: String,
    /// This phone's fingerprint: the approving device shows it too, and
    /// the user checks they match before approving.
    pub device_fingerprint: String,
    pub expires_in: u64,
}

/// One step of an enrolment, as the webview sees it.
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
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SignInProgress {
    Pending,
    Denied,
    /// Signed in; an enrolment request went to the account's devices.
    Enrolling(EnrolStarted),
}

/// The flow in progress, if any.
enum Flow {
    SignIn {
        login: OidcLogin,
    },
    Waiting {
        waiter: EnrolmentWaiter,
        /// The link named the approving device, so core checks the
        /// account itself and the user need not compare fingerprints.
        from_link: bool,
    },
    Confirm {
        approved: Box<ApprovedEnrolment>,
    },
}

/// Relay state of the app. One relay at a time.
pub struct RelayState {
    deps: DepsFactory,
    client: Mutex<Option<Arc<RelayClient>>>,
    flow: Mutex<Option<Flow>>,
}

impl Default for RelayState {
    fn default() -> Self {
        Self::new(Arc::new(native_deps))
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl RelayState {
    pub fn new(deps: DepsFactory) -> Self {
        Self {
            deps,
            client: Mutex::new(None),
            flow: Mutex::new(None),
        }
    }

    /// Database only: no keychain, no network.
    pub fn status(&self, db_path: &Path) -> Result<RelayStatus, String> {
        let mut status = RelayStatus {
            supported: true,
            unsupported_reason: None,
            relay_url: None,
            enrolled: false,
            turned_off: false,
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
        status.enrolled = enabled;
        status.turned_off = !enabled;
        Ok(status)
    }

    fn ensure_supported() -> Result<(), String> {
        match unsupported_reason() {
            Some(r) => Err(r.to_string()),
            None => Ok(()),
        }
    }

    /// The running client for `origin`, starting one (and closing a client
    /// for another relay) if needed.
    async fn client_for(
        &self,
        db_path: &Path,
        origin: &RelayOrigin,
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
    /// the phone is not enrolled. Reads the database first and builds no
    /// dependency for an unenrolled phone.
    pub async fn enrolled_client(
        &self,
        db_path: &Path,
    ) -> Result<Option<Arc<RelayClient>>, String> {
        Self::ensure_supported()?;
        let Some(settings) = RelaySettings::enabled_and_enrolled(db_path).map_err(err)? else {
            return Ok(None);
        };
        let client = self.client_for(db_path, &settings.origin).await?;
        if client.own_account().is_none() {
            return Ok(None);
        }
        client.connect().await.map_err(err)?;
        Ok(Some(client))
    }

    /// Redeem an enrolment link or code. The phone then waits for the
    /// approving device ([`RelayState::poll_enrol`]).
    pub async fn begin_enrol(
        &self,
        db_path: &Path,
        input: EnrolInput,
        device_name: &str,
    ) -> Result<EnrolStarted, String> {
        Self::ensure_supported()?;
        let client = self.client_for(db_path, input.origin()).await?;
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

    /// Poll the enrolment in progress. A QR enrolment finishes here; a
    /// code or sign-in enrolment stops at
    /// [`EnrolProgress::ConfirmAccount`].
    pub async fn poll_enrol(&self, db_path: &Path) -> Result<EnrolProgress, String> {
        let client = self.current_client().await?;
        let mut flow = self.flow.lock().await;
        let (waiter, from_link) = match flow.as_ref() {
            Some(Flow::Waiting { waiter, from_link }) => (waiter.clone(), *from_link),
            Some(Flow::Confirm { approved }) => {
                return Ok(EnrolProgress::ConfirmAccount {
                    account_fingerprint: approved.account_fingerprint(),
                });
            }
            _ => return Err("No enrolment is in progress".into()),
        };
        match client.poll_enrolment(&waiter).await.map_err(err)? {
            EnrolmentStatus::Pending => Ok(EnrolProgress::Pending),
            EnrolmentStatus::Denied => {
                *flow = None;
                Ok(EnrolProgress::Denied)
            }
            EnrolmentStatus::Approved(approved) => {
                if from_link {
                    *flow = None;
                    drop(flow);
                    finish(db_path, &client, *approved, None).await?;
                    Ok(EnrolProgress::Enrolled)
                } else {
                    let account_fingerprint = approved.account_fingerprint();
                    *flow = Some(Flow::Confirm { approved });
                    Ok(EnrolProgress::ConfirmAccount {
                        account_fingerprint,
                    })
                }
            }
        }
    }

    /// The user compared the account fingerprint. `matches == false`
    /// refuses: the relay tokens are revoked and nothing is trusted.
    pub async fn confirm_enrol(
        &self,
        db_path: &Path,
        matches: bool,
    ) -> Result<EnrolProgress, String> {
        let client = self.current_client().await?;
        let approved = {
            let mut flow = self.flow.lock().await;
            match flow.take() {
                Some(Flow::Confirm { approved }) => approved,
                other => {
                    *flow = other;
                    return Err("No enrolment is waiting for confirmation".into());
                }
            }
        };
        let confirmed = matches.then(UserConfirmed::fingerprints_match);
        finish(db_path, &client, *approved, confirmed).await?;
        Ok(EnrolProgress::Enrolled)
    }

    /// Start single sign-on with `relay_url`. The user opens
    /// `browser_url` and checks `user_code` there.
    pub async fn start_sign_in(
        &self,
        db_path: &Path,
        relay_url: &str,
        device_name: &str,
    ) -> Result<SignInStarted, String> {
        Self::ensure_supported()?;
        let origin = parse_relay_url(relay_url)?;
        let client = self.client_for(db_path, &origin).await?;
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
    /// desktop or server.
    pub async fn poll_sign_in(&self, device_name: &str) -> Result<SignInProgress, String> {
        let client = self.current_client().await?;
        let mut flow = self.flow.lock().await;
        let Some(Flow::SignIn { login }) = flow.as_ref() else {
            return Err("No sign-in is in progress".into());
        };
        match client.poll_oidc(login).await.map_err(err)? {
            OidcPoll::Pending => Ok(SignInProgress::Pending),
            OidcPoll::Denied => {
                *flow = None;
                Ok(SignInProgress::Denied)
            }
            OidcPoll::Complete(_) => {
                *flow = None;
                let info = client.account().await.map_err(err)?;
                if info.head.is_none() {
                    let _ = client.revoke_tokens().await;
                    return Err("This account has no devices yet. Turn on the relay on your desktop first, then add this phone from there.".into());
                }
                let waiter = client
                    .begin_sign_in_enrolment(DeviceKind::Mobile, device_name)
                    .await
                    .map_err(err)?;
                let started = EnrolStarted {
                    relay_url: client.origin().as_str().to_string(),
                    device_fingerprint: client.device_fingerprint(),
                    expires_in: waiter.expires_in,
                };
                *flow = Some(Flow::Waiting {
                    waiter,
                    from_link: false,
                });
                Ok(SignInProgress::Enrolling(started))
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
    /// not enrolled.
    pub async fn devices(&self, db_path: &Path) -> Result<Vec<OwnDevice>, String> {
        let Some(client) = self.enrolled_client(db_path).await? else {
            return Ok(Vec::new());
        };
        // Presence is filled after the joins; before that the list would be
        // empty, which reads as "no machines". Say the relay is unreachable
        // instead.
        client.wait_ready(READY_TIMEOUT).await.map_err(|e| {
            format!("Could not reach the relay ({e}). Check your connection and try again.")
        })?;
        Ok(hosts(client.presence().borrow().clone()))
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
        client.wait_ready(READY_TIMEOUT).await.map_err(|e| {
            format!("Could not reach the relay ({e}). Check your connection and try again.")
        })?;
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
        let db = Database::open(db_path).map_err(err)?;
        db.set_app_setting(SETTING_ENABLED, "true").map_err(err)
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
) -> Result<(), String> {
    client
        .finish_enrolment(approved, confirmed)
        .await
        .map_err(err)?;
    save_settings(db_path, client.origin())?;
    client.connect().await.map_err(err)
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
pub async fn open_session(
    signaling: &dyn Signaling,
    device_id: &str,
    client_name: &str,
    timings: SessionTimings,
) -> Result<RelayTransport, String> {
    let host: [u8; 32] =
        b64_decode_fixed("device_id", device_id).map_err(|e| format!("Device id: {e}"))?;
    claudette::relay::session::connect(
        signaling,
        host,
        None,
        client_name,
        env!("CARGO_PKG_VERSION"),
        timings,
    )
    .await
    .map_err(|e| format!("Could not open a session through the relay: {e}"))
}

#[cfg(test)]
mod tests;
