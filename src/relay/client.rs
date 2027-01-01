//! [`RelayClient`]: one configured relay, from discovery to a joined
//! control socket. It ties together discovery, tokens, enrolment, pins and
//! the Channels client, and exposes the typed presence and signalling API
//! the session layer (#1119) and the UI (#1121) consume.
//!
//! Lifecycle: [`RelayClient::start_if_enabled`] reads only the
//! `relay_enabled` / `relay_url` settings. When the relay is off it
//! returns `None` without building any dependency, so no keychain, network
//! or relay code runs (B13). [`RelayClient::shutdown`] closes the socket
//! and stops the event task.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, watch};
use uuid::Uuid;

use super::api::{
    AccountInfo, AccountSummary, EnrolPoll, OidcLogin, OidcPoll, RelayApi, TicketRef, WireTokens,
};
use super::channels::{
    AuthFailure, ChannelEvent, ChannelsClient, ChannelsConfig, PHOENIX_VSN, SocketAuth,
    SocketTarget,
};
use super::device_log::{
    DeviceKind, LogEntry, LogError, Pin, RevokeReason, TrustError, VerifiedLog, WireEntry,
    WireHead, decode_wire,
};
use super::discovery::Discovery;
use super::encoding::{RelayOrigin, b64, b64_decode_fixed, now_ms, parse_uuid};
use super::enrol::{
    AccountCheck, ApprovedLog, EnrolQr, EnrolRequestPush, EnrolTarget, IssuedTicket,
    PendingEnrolment, UserConfirmed, build_enrol_request, normalise_code, revoke_entry, root_entry,
    verify_enrol_request,
};
use super::error::{ErrorCode, RelayError};
use super::http::{HttpBackend, ReqwestBackend, Secret};
use super::layouts::{ConnectDecision, socket_auth};
use super::own_log::OwnLog;
use super::pins::{FirstContact, IdentityChange, PinCheck, PinStore};
use super::refusals;
use super::root_check::explain_refusal;
use super::signaling::{
    ConnectAnswer, ConnectOffer, ConnectOutcome, OnlineDevice, PendingConnect, PresenceTracker,
    RelayEvent, ReplayCache, VerifiedOffer, build_connect_request, build_connect_response,
    preverify_offer, verify_connect_answer,
};
use super::teams::TeamsState;
use super::tokens::{Clock, TokenManager, TokenVault, token_account};
use crate::db::Database;
use crate::device_identity::{
    DeviceIdentity, KEYCHAIN_SERVICE, KeychainStore, SecretStore, instance_account,
};

/// `app_settings` key: `"true"` turns the relay client on.
pub const SETTING_ENABLED: &str = "relay_enabled";
/// `app_settings` key: the relay URL (any spelling of its origin).
pub const SETTING_URL: &str = "relay_url";

/// `app_settings` key: `"false"` keeps relayed sessions on the relay
/// pipe. Anything else, or no value, allows the direct upgrade to the
/// host's WSS listener (`relay/PROTOCOL.md` §11). A remote caller cannot
/// write it (the `relay_` prefix is protected).
pub const SETTING_DIRECT: &str = "relay_direct_connections";

/// Whether direct connections are allowed (the default). Reads one
/// setting; an unreadable database counts as the default.
pub fn direct_connections_enabled(db: &Database) -> bool {
    !db.get_app_setting(SETTING_DIRECT)
        .ok()
        .flatten()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0"))
}

/// The relay settings, read from `app_settings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelaySettings {
    pub origin: RelayOrigin,
}

impl RelaySettings {
    /// `None` when the relay is disabled. Reads two settings and nothing
    /// else: safe on the startup path.
    pub fn from_db(db: &Database) -> Result<Option<Self>, RelayError> {
        let get = |k: &str| {
            db.get_app_setting(k)
                .map_err(|e| RelayError::Db(e.to_string()))
        };
        let enabled = get(SETTING_ENABLED)?
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"));
        if !enabled {
            return Ok(None);
        }
        let url = get(SETTING_URL)?.unwrap_or_default();
        Ok(Some(Self {
            origin: RelayOrigin::parse(&url)?,
        }))
    }
}

impl RelaySettings {
    /// The settings when the relay is enabled in `db_path` *and* this
    /// device holds an own account pin for that relay; `None` otherwise.
    /// Reads the database only: no keychain, no network. A device without
    /// an own pin cannot be enrolled, so callers that must not touch the
    /// keychain for an enabled-but-unenrolled relay (D52) check this first.
    pub fn enabled_and_enrolled(db_path: &Path) -> Result<Option<Self>, RelayError> {
        let db = Database::open(db_path).map_err(|e| RelayError::Db(e.to_string()))?;
        let Some(settings) = Self::from_db(&db)? else {
            return Ok(None);
        };
        Ok(settings.has_own_pin(&db)?.then_some(settings))
    }

    /// Whether `db` holds an own account pin for this relay, i.e. this
    /// device is enrolled with it. Database only.
    pub fn has_own_pin(&self, db: &Database) -> Result<bool, RelayError> {
        let origin = self.origin.as_str();
        // Own account first (see `relay_pin_accounts`).
        let accounts = db
            .relay_pin_accounts(origin)
            .map_err(|e| RelayError::Db(e.to_string()))?;
        let Some(first) = accounts.first() else {
            return Ok(false);
        };
        Ok(db
            .relay_pin_load(origin, first)
            .map_err(|e| RelayError::Db(e.to_string()))?
            .is_some_and(|row| row.is_own))
    }
}

/// What the client needs from the outside world. Built only once the relay
/// is known to be enabled.
pub struct RelayDeps {
    pub http: Arc<dyn HttpBackend>,
    pub store: Arc<dyn SecretStore>,
    /// The instance's base keychain account (see
    /// [`crate::device_identity::keychain_account`]). The relay tokens are
    /// filed under an account derived from it ([`token_account`]), and so
    /// is the device key of each relay origin
    /// ([`super::identities::identity_account`]): one key per relay.
    pub identity_account: String,
    pub db_path: PathBuf,
    pub app_version: String,
    pub channels: ChannelsConfig,
    pub clock: Option<Clock>,
}

impl RelayDeps {
    /// The real keychain, HTTP client and data directory. Opening the
    /// keychain touches D-Bus on Linux, so call this only for an enabled
    /// relay.
    pub fn native(db_path: PathBuf, app_version: &str) -> Result<Self, RelayError> {
        Ok(Self {
            http: Arc::new(ReqwestBackend::new().map_err(RelayError::Network)?),
            store: Arc::new(KeychainStore::native(KEYCHAIN_SERVICE)?),
            identity_account: instance_account(&crate::path::data_dir())?,
            db_path,
            app_version: app_version.to_string(),
            channels: ChannelsConfig::default(),
            clock: None,
        })
    }
}

/// An own device as the UI shows it: verified name and kind from the own
/// log, presence from the relay.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OwnDevice {
    pub device_id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub fingerprint: String,
    pub is_self: bool,
    pub online: Option<OnlineDevice>,
}

/// Another account's standing on this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountStatus {
    Pinned(Pin),
    /// Not pinned yet: ask the user, then
    /// [`RelayClient::trust_on_first_use`].
    FirstContact(FirstContact),
}

/// A started enrolment on the new device.
#[derive(Debug, Clone)]
pub struct EnrolmentWaiter {
    pub enrolment_id: String,
    poll_secret: Secret,
    check: AccountCheck,
    pub expires_in: u64,
}

impl EnrolmentWaiter {
    /// Whether the user must compare the account fingerprint after
    /// approval (code and sign-in flows). A scanned QR carries the
    /// approver's id, which authenticates the account without it.
    pub fn needs_account_confirmation(&self) -> bool {
        matches!(self.check, AccountCheck::UserConfirmsFingerprint)
    }
}

/// An approved enrolment waiting for the account to be authenticated.
#[derive(Debug, Clone)]
pub struct ApprovedEnrolment {
    approved: ApprovedLog,
    tokens: WireTokens,
}

impl ApprovedEnrolment {
    /// The account fingerprint the user must compare with the approving
    /// device's screen (code, sign-in and headless flows).
    pub fn account_fingerprint(&self) -> String {
        self.approved.account_fingerprint()
    }
}

/// One enrolment poll on the new device.
#[derive(Debug, Clone)]
pub enum EnrolmentStatus {
    Pending,
    Denied,
    Approved(Box<ApprovedEnrolment>),
}

/// How a new device names a ticket.
#[derive(Debug, Clone)]
pub enum TicketInput {
    Code(String),
    Qr(EnrolQr),
}

/// A ticket this device created for another device to redeem.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CreatedTicket {
    #[serde(serialize_with = "super::encoding::serialize_uuid")]
    pub ticket_id: Uuid,
    /// Shown grouped, for typing.
    pub code: String,
    /// The QR content (`<relay>/enrol#v=1&s=..&d=..`).
    pub qr_url: String,
    pub expires_in: u64,
}

// Fields the teams module (`super::teams`) reads are `pub(super)`.
pub(super) struct Inner {
    pub(super) origin: RelayOrigin,
    pub(super) http: Arc<dyn HttpBackend>,
    /// `None` while the relay has been unreachable since start (degraded
    /// mode); filled by the retry task or the first call that needs it.
    pub(super) discovery: RwLock<Option<Discovery>>,
    pub(super) api: RelayApi,
    pub(super) identity: Arc<DeviceIdentity>,
    tokens: TokenManager,
    pub(super) pins: PinStore,
    pub(super) own_account: RwLock<Option<Uuid>>,
    events: broadcast::Sender<RelayEvent>,
    presence: watch::Sender<Vec<OwnDevice>>,
    /// True while both `device:` and `user:` topics are joined and the last
    /// own-log resync succeeded.
    pub(super) ready: watch::Sender<bool>,
    /// Why the last own-log check failed; `None` once one passed and while
    /// the socket is down.
    pub(super) own_log_error: watch::Sender<Option<RelayError>>,
    tracker: std::sync::Mutex<PresenceTracker>,
    connectable: std::sync::Mutex<bool>,
    replay: ReplayCache,
    tickets: std::sync::Mutex<HashMap<Uuid, IssuedTicket>>,
    pub(super) app_version: String,
    pub(super) channels_config: ChannelsConfig,
    pub(super) clock: Clock,
    /// Teams, team presence and teammates (`super::teams`, §12).
    pub(super) teams: Arc<TeamsState>,
    /// Receiving shared documents (`super::share`, §21).
    pub(super) mailbox: Arc<super::share::MailboxState>,
}

/// A client for one relay.
pub struct RelayClient {
    pub(super) inner: Arc<Inner>,
    channels: Mutex<Option<Arc<ChannelsClient>>>,
    pump: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl std::fmt::Debug for RelayClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayClient")
            .field("origin", &self.inner.origin)
            .finish_non_exhaustive()
    }
}

impl RelayClient {
    /// Start the client if the relay is enabled in `db_path`'s settings.
    /// `deps` is called only when it is, so a disabled relay builds no
    /// keychain store and no HTTP client.
    pub async fn start_if_enabled(
        db_path: &Path,
        deps: impl FnOnce() -> Result<RelayDeps, RelayError>,
    ) -> Result<Option<Self>, RelayError> {
        let settings = {
            let db = Database::open(db_path).map_err(|e| RelayError::Db(e.to_string()))?;
            RelaySettings::from_db(&db)?
        };
        let Some(settings) = settings else {
            return Ok(None);
        };
        Self::start(settings, deps()?).await.map(Some)
    }

    /// Discovery, then this relay's device identity (created on first use;
    /// one per relay origin, see [`super::identities`]), stored tokens and
    /// the own pin. Does not open the control socket; see
    /// [`RelayClient::connect`].
    ///
    /// An unreachable relay does not fail the start: the client starts
    /// degraded ([`RelayClient::discovery`] is `None`) with the local
    /// state loaded, and retries discovery in the background with backoff.
    /// An incompatible or malformed relay still fails.
    pub async fn start(settings: RelaySettings, deps: RelayDeps) -> Result<Self, RelayError> {
        let origin = settings.origin;
        let discovery = match RelayApi::discover(&origin, deps.http.as_ref()).await {
            Ok(d) => Some(d),
            Err(RelayError::Network(why)) => {
                tracing::info!(target: "claudette::relay", %why, "relay unreachable; starting offline");
                None
            }
            Err(e) => return Err(e),
        };
        // v1 is the only version this client speaks, so the API path does
        // not depend on discovery having succeeded.
        let version = discovery.as_ref().map_or(
            *super::discovery::SUPPORTED_VERSIONS.last().unwrap_or(&1),
            |d| d.version,
        );
        let store = Arc::clone(&deps.store);
        // This relay's own key (#1176): database only, then the keychain.
        let account =
            super::identities::identity_account_at(&deps.db_path, &deps.identity_account, &origin)?;
        let identity = tokio::task::spawn_blocking(move || {
            DeviceIdentity::load_or_create_in(store.as_ref(), &account)
        })
        .await
        .map_err(|e| RelayError::Keychain(e.to_string()))??;
        let identity = Arc::new(identity);
        let api = RelayApi::new(origin.clone(), Arc::clone(&deps.http), version);
        let vault = TokenVault::new(
            Arc::clone(&deps.store),
            token_account(&deps.identity_account, &origin),
        );
        let clock = deps.clock.clone().unwrap_or_else(|| Arc::new(now_ms));
        let tokens = TokenManager::load(
            api.clone(),
            vault,
            Arc::clone(&identity),
            Some(Arc::clone(&clock)),
        )
        .await?;
        let pins = PinStore::new(deps.db_path.clone(), origin.clone());
        let (events, _) = broadcast::channel(super::channels::EVENT_BUFFER);
        let (presence, _) = watch::channel(Vec::new());
        let (ready, _) = watch::channel(false);
        let inner = Arc::new(Inner {
            origin,
            http: deps.http,
            discovery: RwLock::new(discovery),
            api,
            identity,
            tokens,
            pins,
            own_account: RwLock::new(None),
            events,
            presence,
            ready,
            own_log_error: watch::channel(None).0,
            tracker: std::sync::Mutex::new(PresenceTracker::default()),
            connectable: std::sync::Mutex::new(false),
            replay: ReplayCache::new(),
            tickets: std::sync::Mutex::new(HashMap::new()),
            app_version: deps.app_version,
            channels_config: deps.channels,
            clock,
            teams: Arc::new(TeamsState::new()),
            mailbox: Arc::new(super::share::MailboxState::new()),
        });
        inner.restore_own_account().await?;
        if inner.discovery.read().expect("lock").is_none() {
            tokio::spawn(retry_discovery(Arc::downgrade(&inner)));
        }
        Ok(Self {
            inner,
            channels: Mutex::new(None),
            pump: Mutex::new(None),
        })
    }

    pub fn origin(&self) -> &RelayOrigin {
        &self.inner.origin
    }

    /// The relay's discovery document; `None` while degraded (the relay
    /// has been unreachable since start).
    pub fn discovery(&self) -> Option<Discovery> {
        self.inner.discovery.read().expect("discovery lock").clone()
    }

    /// This device's id (base64url Ed25519 public key).
    pub fn device_id(&self) -> String {
        self.inner.identity.public_identity().device_id()
    }

    /// This device's identity: its X25519 secret is the Noise static of
    /// relayed sessions (`session`, §10.1). Crate-only, like the keys.
    pub(crate) fn identity(&self) -> Arc<DeviceIdentity> {
        Arc::clone(&self.inner.identity)
    }

    /// This device's fingerprint, for the user to compare during
    /// enrolment.
    pub fn device_fingerprint(&self) -> String {
        self.inner.identity.public_identity().fingerprint.clone()
    }

    /// The account this device is enrolled in, if any.
    pub fn own_account(&self) -> Option<Uuid> {
        *self.inner.own_account.read().expect("own account lock")
    }

    /// The pin for `account_id` (own or another account), if pinned.
    pub fn pin(&self, account_id: Uuid) -> Result<Option<Pin>, RelayError> {
        self.inner.pins.load(account_id)
    }

    /// The own account's pin (verified log).
    pub fn own_pin(&self) -> Result<Option<Pin>, RelayError> {
        match self.own_account() {
            Some(a) => self.inner.pins.load(a),
            None => Ok(None),
        }
    }

    pub(super) async fn require_feature(
        &self,
        enabled: impl Fn(&Discovery) -> bool,
        name: &'static str,
    ) -> Result<(), RelayError> {
        if enabled(&self.inner.ensure_discovery().await?) {
            Ok(())
        } else {
            Err(RelayError::FeatureDisabled(name))
        }
    }

    // ---- Sign-in (§5.2, §5.3) ----

    /// Redeem an operator invite code: a new account and pre-enrolment
    /// tokens. Follow with [`RelayClient::enrol_as_root`].
    pub async fn sign_in_with_invite(
        &self,
        code: &str,
        display_name: &str,
    ) -> Result<AccountSummary, RelayError> {
        self.require_feature(|d| d.features.invite_codes, "invite codes")
            .await?;
        let r = self.inner.api.login_invite(code, display_name).await?;
        self.inner.tokens.install(r.tokens).await?;
        Ok(r.account)
    }

    /// Start an OIDC login. The caller opens `browser_url` in the system
    /// browser and shows `user_code`, then polls.
    pub async fn start_oidc(&self, device_name: &str) -> Result<OidcLogin, RelayError> {
        self.require_feature(|d| d.features.oidc, "single sign-on")
            .await?;
        self.inner.api.login_oidc_start(device_name).await
    }

    /// Poll an OIDC login; on `Complete` the pre-enrolment tokens are
    /// stored. Then call [`RelayClient::account`] to choose between
    /// [`RelayClient::enrol_as_root`] and
    /// [`RelayClient::begin_sign_in_enrolment`].
    pub async fn poll_oidc(&self, login: &OidcLogin) -> Result<OidcPoll, RelayError> {
        let r = self.inner.api.login_oidc_poll(login).await?;
        if let OidcPoll::Complete(done) = &r {
            self.inner.tokens.install(done.tokens.clone()).await?;
        }
        Ok(r)
    }

    /// `GET /account` with the current tokens.
    pub async fn account(&self) -> Result<AccountInfo, RelayError> {
        let api = self.inner.api.clone();
        self.inner
            .with_token(move |t| {
                let api = api.clone();
                async move { api.account(&t).await }
            })
            .await
    }

    // ---- Enrolment (§6.4) ----

    /// Make this device the root of an empty account log.
    pub async fn enrol_as_root(&self, kind: DeviceKind, name: &str) -> Result<Pin, RelayError> {
        let info = self.account().await?;
        if info.head.is_some() {
            return Err(RelayError::Remote(super::error::RemoteError {
                status: None,
                code: ErrorCode::LogNotEmpty,
                message: "this account already has devices; enrol from one of them".into(),
                retry_after: None,
            }));
        }
        let account_id = parse_uuid("account_id", &info.account_id)?;
        let entry = root_entry(
            &self.inner.identity,
            account_id,
            kind,
            name,
            (self.inner.clock)(),
        )?;
        // Before it is sent: a relay that then calls it invalid means the
        // key, not the entry.
        let log = VerifiedLog::verify(account_id, std::slice::from_ref(&entry))?;
        let wire = entry.to_wire();
        let api = self.inner.api.clone();
        let result = self
            .inner
            .with_token(move |t| {
                let api = api.clone();
                let wire = wire.clone();
                async move { api.post_root(&t, &wire).await }
            })
            .await?;
        check_head(&log, &result.head)?;
        self.inner.tokens.install(result.tokens).await?;
        let pin = self
            .inner
            .pins
            .pin_first(&log, true, Some(&info.display_name))?;
        self.inner.set_own_account(account_id).await;
        Ok(pin)
    }

    /// After OIDC sign-in into an account that has devices: ask them to
    /// approve this one.
    pub async fn begin_sign_in_enrolment(
        &self,
        kind: DeviceKind,
        name: &str,
    ) -> Result<EnrolmentWaiter, RelayError> {
        let info = self.account().await?;
        let account_id = parse_uuid("account_id", &info.account_id)?;
        let req = build_enrol_request(
            &self.inner.identity,
            &self.inner.origin,
            &EnrolTarget::Account(account_id),
            kind,
            name,
            (self.inner.clock)(),
        )?;
        let api = self.inner.api.clone();
        let started = self
            .inner
            .with_token(move |t| {
                let api = api.clone();
                let req = req.clone();
                async move { api.enrol_sign_in(&t, &req).await }
            })
            .await?;
        Ok(EnrolmentWaiter {
            enrolment_id: started.enrolment_id,
            poll_secret: started.poll_secret,
            check: AccountCheck::UserConfirmsFingerprint,
            expires_in: started.expires_in,
        })
    }

    /// Redeem a ticket from another device (typed code or scanned QR).
    pub async fn redeem_ticket(
        &self,
        ticket: &TicketInput,
        kind: DeviceKind,
        name: &str,
    ) -> Result<EnrolmentWaiter, RelayError> {
        let (target, ticket_ref, check) = match ticket {
            TicketInput::Code(code) => {
                let code = normalise_code(code);
                (
                    EnrolTarget::Code(code.clone()),
                    TicketRef::Code(code),
                    AccountCheck::UserConfirmsFingerprint,
                )
            }
            TicketInput::Qr(qr) => {
                if qr.origin != self.inner.origin {
                    return Err(RelayError::Mismatch("enrolment link is for another relay"));
                }
                (
                    EnrolTarget::Secret(qr.secret),
                    TicketRef::Secret(qr.secret),
                    AccountCheck::QrApprover(qr.approver),
                )
            }
        };
        let req = build_enrol_request(
            &self.inner.identity,
            &self.inner.origin,
            &target,
            kind,
            name,
            (self.inner.clock)(),
        )?;
        let started = self.inner.api.enrol_redeem(&ticket_ref, &req).await?;
        Ok(EnrolmentWaiter {
            enrolment_id: started.enrolment_id,
            poll_secret: started.poll_secret,
            check,
            expires_in: started.expires_in,
        })
    }

    /// Poll an enrolment. `Approved` carries a verified log that ends with
    /// this device, not yet trusted: call
    /// [`RelayClient::finish_enrolment`].
    pub async fn poll_enrolment(
        &self,
        waiter: &EnrolmentWaiter,
    ) -> Result<EnrolmentStatus, RelayError> {
        match self
            .inner
            .api
            .enrol_poll(&waiter.enrolment_id, &waiter.poll_secret)
            .await?
        {
            EnrolPoll::Pending => Ok(EnrolmentStatus::Pending),
            EnrolPoll::Denied => Ok(EnrolmentStatus::Denied),
            EnrolPoll::Approved { tokens, log } => {
                let account_id = parse_uuid("account_id", &tokens.account_id)?;
                let approved =
                    ApprovedLog::verify(&self.inner.identity, account_id, &log, waiter.check)?;
                Ok(EnrolmentStatus::Approved(Box::new(ApprovedEnrolment {
                    approved,
                    tokens,
                })))
            }
        }
    }

    /// Authenticate the account and pin it. Without a QR, `user_confirmed`
    /// must be `Some(UserConfirmed::fingerprints_match())`: the user saw
    /// the same account fingerprint on the approving device. On refusal the tokens are revoked at the relay and
    /// discarded, and nothing is pinned.
    pub async fn finish_enrolment(
        &self,
        approved: ApprovedEnrolment,
        user_confirmed: Option<UserConfirmed>,
    ) -> Result<Pin, RelayError> {
        let tokens = approved.tokens;
        let account_id = parse_uuid("account_id", &tokens.account_id)?;
        let log = match approved.approved.authenticate(user_confirmed) {
            Ok(log) => log,
            Err(e) => {
                // The access token alone may revoke this device's tokens.
                let _ = self
                    .inner
                    .api
                    .revoke_this_device(&tokens.access_token)
                    .await;
                let _ = self.inner.tokens.discard().await;
                return Err(e);
            }
        };
        self.inner.tokens.install(tokens).await?;
        let pin = self.inner.pins.pin_first(&log, true, None)?;
        self.inner.set_own_account(account_id).await;
        Ok(pin)
    }

    // ---- Control socket (§7) ----

    /// Open the control socket, join `device:<self>` and
    /// `user:<account>`, and start the event task. Needs an enrolled
    /// device. Reconnects on its own until [`RelayClient::shutdown`].
    ///
    /// Returns without waiting for the socket, so it never blocks offline.
    /// Pushes (`set_connectable`, `send_connect_request`, ...) need the
    /// joins: watch [`RelayClient::ready`] or await
    /// [`RelayClient::wait_ready`] first, or they fail with
    /// [`RelayError::NotConnected`].
    pub async fn connect(&self) -> Result<(), RelayError> {
        let account_id = self.own_account().ok_or(RelayError::NotEnrolled)?;
        let mut guard = self.channels.lock().await;
        if guard.is_some() {
            return Ok(());
        }
        let auth = Arc::new(ClientSocketAuth {
            inner: Arc::clone(&self.inner),
        });
        let channels = Arc::new(ChannelsClient::start(
            self.inner.channels_config.clone(),
            auth,
        ));
        let rx = channels.subscribe();
        self.inner
            .teams
            .start_worker(Arc::clone(&self.inner), &channels);
        self.inner
            .mailbox
            .start_worker(Arc::clone(&self.inner), &channels);
        let pump = tokio::spawn(pump_events(
            Arc::clone(&self.inner),
            Arc::downgrade(&channels),
            rx,
            account_id,
        ));
        let device_topic = self.inner.device_topic();
        // Joins are registered even if the socket is not up yet; the
        // event task reacts to `Joined` whenever they complete.
        let _ = channels.join(&device_topic, json!({})).await;
        let _ = channels
            .join(
                &format!("user:{account_id}"),
                json!({"app_version": self.inner.app_version}),
            )
            .await;
        *guard = Some(channels);
        *self.pump.lock().await = Some(pump);
        Ok(())
    }

    /// True while both topics are joined and the last own-log resync
    /// succeeded; false while connecting or reconnecting, and while the
    /// relay serves an own log that fails the pin checks (rollback, fork,
    /// invalid). A later `device_log_updated` that checks out sets it
    /// again, and a check that only failed for a moment is repeated.
    pub fn ready(&self) -> watch::Receiver<bool> {
        self.inner.ready.subscribe()
    }

    /// Why the own log did not check out the last time, while the socket is
    /// up and [`RelayClient::ready`] is false.
    pub fn own_log_error(&self) -> watch::Receiver<Option<RelayError>> {
        self.inner.own_log_error.subscribe()
    }

    /// Wait until [`RelayClient::ready`] is true, or fail with
    /// [`RelayError::Timeout`].
    pub async fn wait_ready(&self, timeout: std::time::Duration) -> Result<(), RelayError> {
        let mut rx = self.ready();
        tokio::time::timeout(timeout, rx.wait_for(|r| *r))
            .await
            .map_err(|_| RelayError::Timeout)?
            .map_err(|_| RelayError::Closed)?;
        Ok(())
    }

    /// The control socket's state, once [`RelayClient::connect`] ran.
    pub async fn connection_state(
        &self,
    ) -> Option<watch::Receiver<super::channels::ConnectionState>> {
        self.channels.lock().await.as_ref().map(|c| c.state())
    }

    /// Typed relay events (offers, answers, pipe tickets, enrolment
    /// requests, revocations). A subscriber that falls behind gets
    /// `RecvError::Lagged` from the channel; the client's own lag is
    /// reported as [`RelayEvent::Lagged`]. Either way, resync (re-list
    /// pending requests) rather than assume nothing was missed.
    pub fn events(&self) -> broadcast::Receiver<RelayEvent> {
        self.inner.events.subscribe()
    }

    /// Own devices with presence.
    pub fn presence(&self) -> watch::Receiver<Vec<OwnDevice>> {
        self.inner.presence.subscribe()
    }

    pub(super) async fn channels(&self) -> Result<Arc<ChannelsClient>, RelayError> {
        self.channels
            .lock()
            .await
            .clone()
            .ok_or(RelayError::NotConnected)
    }

    pub(super) async fn push(&self, event: &str, payload: Value) -> Result<Value, RelayError> {
        let ch = self.channels().await?;
        ch.push(&self.inner.device_topic(), event, payload).await
    }

    /// Say whether this device accepts connect requests (§7.5). Re-sent
    /// after every reconnect.
    pub async fn set_connectable(&self, connectable: bool) -> Result<(), RelayError> {
        *self.inner.connectable.lock().expect("lock") = connectable;
        self.push("presence_update", json!({"connectable": connectable}))
            .await
            .map(|_| ())
    }

    /// `device_log_get` (§6.6).
    pub async fn fetch_log(
        &self,
        account_id: Uuid,
        since_seq: u64,
    ) -> Result<Vec<LogEntry>, RelayError> {
        let ch = self.channels().await?;
        fetch_log_with(&self.inner, &ch, account_id, since_seq).await
    }

    /// Re-fetch the own log from the pinned head and advance the pin.
    pub async fn refresh_own_log(&self) -> Result<Pin, RelayError> {
        let ch = self.channels().await?;
        refresh_own_log_with(&self.inner, &ch).await
    }

    /// Fetch and check another account's log against its pin.
    /// `FirstContact` means the account is not pinned: show its
    /// fingerprint and call [`RelayClient::trust_on_first_use`] with that
    /// same value only if the user accepts.
    pub async fn check_account(&self, account_id: Uuid) -> Result<AccountStatus, RelayError> {
        self.check_account_named(account_id, None).await
    }

    pub(super) async fn check_account_named(
        &self,
        account_id: Uuid,
        display_name: Option<String>,
    ) -> Result<AccountStatus, RelayError> {
        let since = match self.inner.pins.load(account_id)? {
            Some(pin) => pin.head().0,
            None => 0,
        };
        let ch = self.channels().await?;
        let entries = fetch_log_with(&self.inner, &ch, account_id, since).await?;
        match self.inner.pins.check(account_id, &entries) {
            Ok(PinCheck::Pinned(pin)) => Ok(AccountStatus::Pinned(pin)),
            Ok(PinCheck::Unpinned(log)) => Ok(AccountStatus::FirstContact(FirstContact::new(
                log,
                display_name,
            ))),
            Err(e) => Err(explain_refusal(&self.inner, &ch, account_id, e).await),
        }
    }

    /// Pin another account after the user accepted the fingerprint of
    /// `contact`. Pins exactly the log that fingerprint came from; a log
    /// the relay serves later must extend it (§6.6).
    pub fn trust_on_first_use(&self, contact: &FirstContact) -> Result<Pin, RelayError> {
        if Some(contact.account_id) == self.own_account() {
            return Err(RelayError::Mismatch("first contact with the own account"));
        }
        // What a refused invite or a link's fingerprint decided about this
        // account (§12.3, D71) holds here too.
        super::teams::may_pin_first(&self.inner, contact.account_id, contact.log())?;
        let pin =
            self.inner
                .pins
                .pin_first(contact.log(), false, contact.display_name.as_deref())?;
        self.inner
            .pins
            .set_verified_by(contact.account_id, super::pins::VerifiedBy::Compared)?;
        Ok(pin)
    }

    /// After a pinned account reported `identity_changed`: fetch its full
    /// log and describe the change for out-of-band re-verification.
    /// `None` if the root did not change after all.
    pub async fn identity_change(
        &self,
        account_id: Uuid,
    ) -> Result<Option<IdentityChange>, RelayError> {
        let entries = self.fetch_log(account_id, 0).await?;
        self.inner.pins.identity_change(account_id, &entries)
    }

    /// Replace a pin after the user re-verified `change` out of band
    /// (§6.7). For the own account, this device must be active in the new
    /// log; otherwise it was not re-enrolled and the own pin can only be
    /// forgotten ([`RelayClient::forget_account`]).
    pub async fn replace_pin_after_reverification(
        &self,
        change: &IdentityChange,
        display_name: Option<&str>,
    ) -> Result<Pin, RelayError> {
        if !change.is_own {
            return self
                .inner
                .pins
                .replace_other_after_reverification(change, display_name);
        }
        let me = self.inner.identity.public_identity().ed25519_public;
        if change.log().state().active_device(&me).is_none() {
            return Err(RelayError::NotEnrolled);
        }
        let pin = self.inner.pins.replace_own_after_reverification(change)?;
        self.inner.set_own_account(change.account_id).await;
        Ok(pin)
    }

    /// Forget an account's pin. For the own account this also drops the
    /// enrolment and this device's tokens, so it must enrol again.
    pub async fn forget_account(&self, account_id: Uuid) -> Result<(), RelayError> {
        self.inner.pins.forget(account_id)?;
        if self.own_account() == Some(account_id) {
            *self.inner.own_account.write().expect("own account lock") = None;
            self.inner.publish_presence(None);
            self.inner.tokens.discard().await?;
        }
        Ok(())
    }

    // ---- Device management (§6.4, §6.5) ----

    /// Create an enrolment ticket (`kind`: device or headless server).
    ///
    /// The ticket's code and QR secret are kept in memory only, never in
    /// the database or keychain. After this app restarts, a request made
    /// with a ticket from before the restart cannot be checked against it
    /// and is refused (`enrolment ticket unknown`): create a new ticket.
    pub async fn create_enrol_ticket(&self, server: bool) -> Result<CreatedTicket, RelayError> {
        let r = self
            .push(
                "enrol_ticket_create",
                json!({"kind": if server { "server" } else { "device" }}),
            )
            .await?;
        let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or_default();
        let ticket_id = parse_uuid("ticket_id", s("ticket_id"))?;
        let secret = b64_decode_fixed::<32>("secret", s("secret"))?;
        let code = s("code").to_string();
        self.inner.tickets.lock().expect("lock").insert(
            ticket_id,
            IssuedTicket {
                ticket_id,
                code: normalise_code(&code),
                secret,
            },
        );
        Ok(CreatedTicket {
            ticket_id,
            qr_url: format!(
                "{}/enrol#v=1&s={}&d={}",
                self.inner.origin.as_str(),
                b64(&secret),
                self.device_id()
            ),
            code,
            expires_in: r.get("expires_in").and_then(Value::as_u64).unwrap_or(0),
        })
    }

    /// Forget a ticket's code and secret here without telling the relay
    /// (it expired, or a request made with it was answered). A request
    /// that still names it is then refused.
    pub fn forget_enrol_ticket(&self, ticket_id: Uuid) {
        self.inner.tickets.lock().expect("lock").remove(&ticket_id);
    }

    /// Revoke a ticket this device created.
    pub async fn revoke_enrol_ticket(&self, ticket_id: Uuid) -> Result<(), RelayError> {
        self.inner.tickets.lock().expect("lock").remove(&ticket_id);
        self.push(
            "enrol_ticket_revoke",
            json!({"ticket_id": ticket_id.to_string()}),
        )
        .await
        .map(|_| ())
    }

    /// Check an incoming `enrol_request` and return what the user must
    /// compare before approving.
    pub async fn review_enrol_request(
        &self,
        push: &EnrolRequestPush,
    ) -> Result<PendingEnrolment, RelayError> {
        let pin = self.refresh_own_log().await?;
        let ticket = push
            .ticket_id
            .as_deref()
            .and_then(|t| parse_uuid("ticket_id", t).ok())
            .and_then(|id| self.inner.tickets.lock().expect("lock").get(&id).cloned());
        verify_enrol_request(push, &self.inner.origin, pin.log(), ticket.as_ref())
    }

    /// Approve after the user compared the new device's fingerprint.
    pub async fn approve_enrolment(
        &self,
        pending: &PendingEnrolment,
        confirmed: UserConfirmed,
    ) -> Result<Pin, RelayError> {
        for attempt in 0..2 {
            let pin = self.refresh_own_log().await?;
            let entry = pending.approve(
                confirmed,
                &self.inner.identity,
                pin.log(),
                (self.inner.clock)(),
            )?;
            match self
                .push(
                    "enrol_approve",
                    json!({"enrolment_id": pending.enrolment_id.to_string(), "entry": entry.to_wire()}),
                )
                .await
            {
                Ok(_) => return self.refresh_own_log().await,
                Err(e) if attempt == 0 && e.remote_code() == Some(&ErrorCode::SeqConflict) => {}
                Err(e) => return Err(e),
            }
        }
        Err(RelayError::Remote(super::error::RemoteError {
            status: None,
            code: ErrorCode::SeqConflict,
            message: "the device log kept changing".into(),
            retry_after: None,
        }))
    }

    pub async fn deny_enrolment(&self, enrolment_id: Uuid) -> Result<(), RelayError> {
        self.push(
            "enrol_deny",
            json!({"enrolment_id": enrolment_id.to_string()}),
        )
        .await
        .map(|_| ())
    }

    /// Revoke one of the account's devices (possibly this one).
    pub async fn revoke_device(
        &self,
        device_id: [u8; 32],
        reason: RevokeReason,
    ) -> Result<Pin, RelayError> {
        let pin = self.refresh_own_log().await?;
        let entry = revoke_entry(
            &self.inner.identity,
            pin.log().state(),
            device_id,
            reason,
            (self.inner.clock)(),
        )?;
        let reply = self
            .push("device_log_append", json!({"entry": entry.to_wire()}))
            .await?;
        if device_id == self.inner.identity.public_identity().ed25519_public {
            return self.pin_own_revoke(&pin, entry, &reply);
        }
        self.refresh_own_log().await
    }

    /// After this device revoked itself: advance the own pin from the
    /// relay's reply instead of a fetch. The relay revokes this device's
    /// tokens and closes its socket with the append (§6.5), so the log
    /// that shows the revocation can no longer be fetched. The reply must
    /// name exactly the entry this device signed, and that entry must
    /// extend `pin` under §6.3 like a served one. Anything else leaves the
    /// pin as it was. The reply is the relay's claim that it appended the
    /// entry, not proof: a relay that lies leaves this device signed out
    /// while the account still lists it (§6.5, accepted).
    fn pin_own_revoke(&self, pin: &Pin, entry: LogEntry, reply: &Value) -> Result<Pin, RelayError> {
        let head: WireHead = serde_json::from_value(reply.get("head").cloned().unwrap_or_default())
            .map_err(|e| RelayError::Protocol(format!("device_log_append head: {e}")))?;
        if head.seq != entry.seq || head.hash != b64(&entry.hash()) {
            return Err(RelayError::Mismatch("device_log_append head"));
        }
        // From the pinned head, as a fetch serves it (§6.6).
        let mut served: Vec<LogEntry> = pin.log().entries().last().cloned().into_iter().collect();
        served.push(entry);
        match self.inner.pins.check(pin.account_id(), &served)? {
            PinCheck::Pinned(pin) => Ok(pin),
            PinCheck::Unpinned(_) => Err(RelayError::NotEnrolled),
        }
    }

    // ---- Connect signalling (§8) ----

    /// As a guest, ask `host_device_id` (an active device of the own
    /// account) for a session. Returns what the answer is checked against.
    pub async fn send_connect_request(
        &self,
        host_device_id: [u8; 32],
        resume_session_id: Option<Uuid>,
    ) -> Result<PendingConnect, RelayError> {
        let account_id = self.own_account().ok_or(RelayError::NotEnrolled)?;
        let pin = self.refresh_own_log().await?;
        pin.require_active(&host_device_id)?;
        let (payload, pending) = build_connect_request(
            &self.inner.identity,
            &self.inner.origin,
            account_id,
            host_device_id,
            resume_session_id,
            (self.inner.clock)(),
        );
        self.push("connect_request", payload).await?;
        Ok(pending)
    }

    pub async fn cancel_connect(&self, pending: &PendingConnect) -> Result<(), RelayError> {
        self.push(
            "connect_cancel",
            json!({"request_id": pending.request.request_id.to_string()}),
        )
        .await
        .map(|_| ())
    }

    /// As a guest, verify the host's signed answer.
    pub fn verify_connect_answer(
        &self,
        answer: &ConnectAnswer,
        pending: &PendingConnect,
    ) -> Result<ConnectOutcome, RelayError> {
        let pin = self.own_pin()?.ok_or(RelayError::NotEnrolled)?;
        let host = pin.require_active(&pending.request.host_device_id)?;
        verify_connect_answer(
            answer,
            pending,
            host,
            &self.inner.origin,
            (self.inner.clock)(),
        )
    }

    /// As a host, verify an offer: signature, fields, clock, replay, and
    /// the guest's log against its pin (§8.2 steps 1 to 3). An account
    /// that is not pinned yet is refused with [`RelayError::FirstContact`];
    /// the caller may show its fingerprint, pin it with
    /// [`RelayClient::trust_on_first_use`] if the user accepts, and ask the
    /// guest to retry (the request id is spent).
    pub async fn verify_offer(&self, offer: &ConnectOffer) -> Result<VerifiedOffer, RelayError> {
        let pre = preverify_offer(
            offer,
            &self.inner.identity.public_identity().ed25519_public,
            &self.inner.origin,
            &self.inner.replay,
            (self.inner.clock)(),
        )?;
        let account = pre.request.guest_account_id;
        match self
            .check_account_named(account, Some(pre.display_name.clone()))
            .await?
        {
            AccountStatus::Pinned(pin) => pre.with_guest_log(&pin),
            AccountStatus::FirstContact(contact) => {
                Err(RelayError::FirstContact(Box::new(contact)))
            }
        }
    }

    /// As a host, answer a verified offer.
    pub async fn respond_to_offer(
        &self,
        offer: &VerifiedOffer,
        decision: ConnectDecision,
    ) -> Result<(), RelayError> {
        let payload = build_connect_response(
            &self.inner.identity,
            &self.inner.origin,
            &offer.request,
            decision,
            (self.inner.clock)(),
        );
        self.push("connect_response", payload).await.map(|_| ())
    }

    // ---- Tokens ----

    /// Sign out of this device's tokens (relay-side and local). The device
    /// stays enrolled and can recover tokens with its key.
    pub async fn revoke_tokens(&self) -> Result<(), RelayError> {
        self.inner.tokens.revoke_this_device().await
    }

    /// Revoke every device's tokens (device-signed, §5.1).
    pub async fn revoke_all_tokens(&self) -> Result<u64, RelayError> {
        self.inner.tokens.revoke_all_devices().await
    }

    /// Close the control socket and stop the event task.
    pub async fn shutdown(self) {
        self.close().await;
    }

    /// [`Self::shutdown`] through a shared handle: close the control
    /// socket and stop the event task. Later calls reconnect only through
    /// [`Self::connect`].
    pub async fn close(&self) {
        self.inner.teams.stop_worker();
        self.inner.mailbox.stop_worker();
        if let Some(ch) = self.channels.lock().await.take() {
            match Arc::try_unwrap(ch) {
                Ok(ch) => ch.shutdown().await,
                Err(ch) => drop(ch),
            }
        }
        if let Some(pump) = self.pump.lock().await.take() {
            pump.abort();
            let _ = pump.await;
        }
    }
}

fn check_head(log: &VerifiedLog, head: &WireHead) -> Result<(), RelayError> {
    let (seq, hash) = log.head();
    if head.seq != seq || head.hash != b64(&hash) {
        return Err(RelayError::Mismatch("relay-reported log head"));
    }
    Ok(())
}

impl Inner {
    /// The discovery document, fetching it if the client started offline.
    pub(super) async fn ensure_discovery(&self) -> Result<Discovery, RelayError> {
        if let Some(d) = self.discovery.read().expect("lock").clone() {
            return Ok(d);
        }
        let d = RelayApi::discover(&self.origin, self.http.as_ref()).await?;
        *self.discovery.write().expect("lock") = Some(d.clone());
        Ok(d)
    }

    pub(super) fn device_topic(&self) -> String {
        format!("device:{}", self.identity.public_identity().device_id())
    }

    async fn set_own_account(&self, account_id: Uuid) {
        *self.own_account.write().expect("own account lock") = Some(account_id);
        self.tokens.set_enrolled_account(account_id).await;
    }

    /// Find the own pin: the account of the stored tokens, else any pin
    /// marked own, provided this device is active in it.
    async fn restore_own_account(&self) -> Result<(), RelayError> {
        let me = self.identity.public_identity().ed25519_public;
        let mut candidates = Vec::new();
        if let Some((account, _)) = self.tokens.binding().await {
            candidates.push(account);
        }
        let db = Database::open(&self.pins_db_path()).map_err(|e| RelayError::Db(e.to_string()))?;
        for a in db
            .relay_pin_accounts(self.origin.as_str())
            .map_err(|e| RelayError::Db(e.to_string()))?
        {
            if let Ok(id) = Uuid::try_parse(&a) {
                candidates.push(id);
            }
        }
        drop(db);
        for account in candidates {
            if let Some(pin) = self.pins.load(account)?
                && pin.is_own
                && pin.log().state().active_device(&me).is_some()
            {
                self.set_own_account(account).await;
                break;
            }
        }
        Ok(())
    }

    fn pins_db_path(&self) -> PathBuf {
        self.pins.db_path().to_path_buf()
    }

    /// Run `f` with an access token; on a token error, rotate once and
    /// retry.
    pub(super) async fn with_token<T, F, Fut>(&self, f: F) -> Result<T, RelayError>
    where
        F: Fn(Secret) -> Fut,
        Fut: std::future::Future<Output = Result<T, RelayError>>,
    {
        let token = self.tokens.access_token().await?;
        match f(token.clone()).await {
            Err(e) if e.remote_code().is_some_and(ErrorCode::is_token_failure) => {
                let next = self.tokens.after_unauthorized(&token).await?;
                f(next).await
            }
            other => other,
        }
    }

    /// Publish presence against the stored own pin. Only a real "no pin"
    /// clears the list; a failed read keeps the current value.
    fn publish_presence_from_store(&self, account_id: Uuid) {
        match self.pins.load(account_id) {
            Ok(pin) => self.publish_presence(pin.as_ref()),
            Err(e) => {
                tracing::warn!(target: "claudette::relay", error = %e, "could not read the own pin; keeping presence");
            }
        }
    }

    fn publish_presence(&self, pin: Option<&Pin>) {
        let online = self.tracker.lock().expect("lock").online();
        let me = self.identity.public_identity().device_id();
        let Some(pin) = pin else {
            // No own pin (never enrolled, or forgotten): no devices, rather
            // than the last account's list.
            self.presence.send_replace(Vec::new());
            return;
        };
        let devices = pin
            .log()
            .state()
            .active()
            .map(|d| {
                let id = d.device_id_b64();
                OwnDevice {
                    online: online.iter().find(|o| o.device_id == id).cloned(),
                    is_self: id == me,
                    device_id: id,
                    name: d.name.clone(),
                    kind: d.kind,
                    fingerprint: d.fingerprint(),
                }
            })
            .collect();
        // `send_replace`, not `send`: `send` drops the value when nobody
        // is subscribed, so a screen that subscribed later saw an empty list.
        self.presence.send_replace(devices);
    }
}

/// Fetch `account_id`'s log from `since_seq` on. The whole fetch, however
/// many pages, takes at most [`LOG_FETCH_REPLIES`] reply timeouts (30 s by
/// default), so a relay that trickles pages cannot hold up what waits for
/// the answer; then it is [`RelayError::Timeout`].
pub(super) async fn fetch_log_with(
    inner: &Inner,
    ch: &ChannelsClient,
    account_id: Uuid,
    since_seq: u64,
) -> Result<Vec<LogEntry>, RelayError> {
    let limit = inner.channels_config.reply_timeout * LOG_FETCH_REPLIES;
    tokio::time::timeout(limit, fetch_log_pages(inner, ch, account_id, since_seq))
        .await
        .map_err(|_| RelayError::Timeout)?
}

async fn fetch_log_pages(
    inner: &Inner,
    ch: &ChannelsClient,
    account_id: Uuid,
    since_seq: u64,
) -> Result<Vec<LogEntry>, RelayError> {
    // The relay pages long logs (§6.6): keep asking from the next seq
    // until the last entry reaches the head it reports.
    let mut out: Vec<LogEntry> = Vec::new();
    let mut since = since_seq;
    for _ in 0..MAX_LOG_PAGES {
        let r = ch
            .push(
                &inner.device_topic(),
                "device_log_get",
                json!({"account_id": account_id.to_string(), "since_seq": since}),
            )
            .await?;
        if r.get("account_id").and_then(Value::as_str) != Some(account_id.to_string().as_str()) {
            return Err(TrustError::WrongAccount.into());
        }
        let wire: Vec<WireEntry> =
            serde_json::from_value(r.get("entries").cloned().unwrap_or_default())
                .map_err(|e| RelayError::Protocol(format!("device_log_get: {e}")))?;
        let head: Option<WireHead> = match r.get("head") {
            None | Some(Value::Null) => None,
            Some(h) => Some(
                serde_json::from_value(h.clone())
                    .map_err(|e| RelayError::Protocol(format!("device_log_get head: {e}")))?,
            ),
        };
        let page = decode_wire(&wire)?;
        let last = page.last().map(|e| e.seq);
        if let (Some(first), Some(last)) = (page.first(), last)
            && first.seq != since
        {
            return Err(misplaced_page(out.is_empty(), since, first.seq, last).into());
        }
        out.extend(page);
        match (head, last) {
            (None, _) => return Ok(out),
            (Some(h), Some(l)) if l >= h.seq => return Ok(out),
            (Some(_), Some(l)) => {
                since = l
                    .checked_add(1)
                    .ok_or(RelayError::Protocol("device_log_get seq overflow".into()))?;
            }
            // Below the head and nothing new: the pin checks decide
            // (rollback, or nothing to add).
            (Some(_), None) => return Ok(out),
        }
    }
    Err(RelayError::Protocol(
        "device_log_get did not reach the reported head".into(),
    ))
}

/// Why a page that does not start at the `since` asked for is refused. It
/// is not the answer to the question, so nothing more is read from it, in
/// particular no other root (§6.6): a first page that ends before `since`
/// (the pinned head) is a rollback, any other is an invalid log.
fn misplaced_page(first_page: bool, since: u64, first: u64, last: u64) -> TrustError {
    if first_page && last < since {
        return TrustError::Rollback {
            pinned_seq: since,
            served_seq: Some(last),
        };
    }
    TrustError::Invalid(LogError::WrongSeq {
        expected: since,
        found: first,
    })
}

/// How many reply timeouts one whole log fetch may take.
const LOG_FETCH_REPLIES: u32 = 3;

/// Upper bound on `device_log_get` pages for one fetch.
const MAX_LOG_PAGES: usize = 1024;

pub(super) async fn refresh_own_log_with(
    inner: &Inner,
    ch: &ChannelsClient,
) -> Result<Pin, RelayError> {
    let account = (*inner.own_account.read().expect("lock")).ok_or(RelayError::NotEnrolled)?;
    let since = match inner.pins.load(account)? {
        Some(p) => p.head().0,
        None => 0,
    };
    let entries = fetch_log_with(inner, ch, account, since).await?;
    let checked = match inner.pins.check(account, &entries) {
        Ok(checked) => checked,
        Err(e) => return Err(explain_refusal(inner, ch, account, e).await),
    };
    match checked {
        PinCheck::Pinned(pin) => {
            let me = inner.identity.public_identity().ed25519_public;
            if pin.log().state().active_device(&me).is_none() {
                return Err(RelayError::DeviceRevoked);
            }
            inner.publish_presence(Some(&pin));
            Ok(pin)
        }
        PinCheck::Unpinned(_) => Err(RelayError::NotEnrolled),
    }
}

/// Degraded start: retry discovery with backoff until it succeeds or the
/// client is dropped.
async fn retry_discovery(inner: std::sync::Weak<Inner>) {
    let mut attempt = 0u32;
    loop {
        let delay = {
            let Some(i) = inner.upgrade() else { return };
            super::channels::backoff_delay(&i.channels_config, attempt)
        };
        tokio::time::sleep(delay).await;
        let Some(i) = inner.upgrade() else { return };
        if i.discovery.read().expect("lock").is_some() {
            return;
        }
        match i.ensure_discovery().await {
            Ok(_) => {
                tracing::info!(target: "claudette::relay", "relay reachable again");
                return;
            }
            Err(RelayError::Network(_)) => attempt = attempt.saturating_add(1),
            Err(e) => {
                tracing::warn!(target: "claudette::relay", error = %e, "relay discovery failed");
                return;
            }
        }
    }
}

/// The event task: presence, own-log updates, typed events.
async fn pump_events(
    inner: Arc<Inner>,
    channels: std::sync::Weak<ChannelsClient>,
    mut rx: broadcast::Receiver<ChannelEvent>,
    account_id: Uuid,
) {
    let user_topic = format!("user:{account_id}");
    let device_topic = inner.device_topic();
    // Ready = both topics joined and the last own-log resync succeeded.
    // `device_log_get` goes over the device topic, so the resync runs once
    // both joins are in, whichever comes second.
    let (mut device_joined, mut user_joined) = (false, false);
    let mut own_log = OwnLog::new(Arc::clone(&inner), channels.clone());
    let set_ready = |next: bool| {
        inner
            .ready
            .send_if_modified(|r| std::mem::replace(r, next) != next);
    };
    loop {
        let received = tokio::select! {
            received = rx.recv() => received,
            () = own_log.retried() => {
                set_ready(device_joined && user_joined && own_log.ok());
                continue;
            }
        };
        let ev = match received {
            Ok(ev) => ev,
            Err(broadcast::error::RecvError::Lagged(n)) => {
                tracing::warn!(target: "claudette::relay", n, "relay events lagged; resyncing");
                if let Some(ch) = channels.upgrade()
                    && device_joined
                    && user_joined
                {
                    own_log.check(&ch).await;
                    set_ready(own_log.ok());
                }
                let _ = inner.events.send(RelayEvent::Lagged { missed: n });
                inner.teams.request_sync();
                continue;
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let Some(ch) = channels.upgrade() else { return };
        // Team topics and `team_*` pushes (§12); the rest falls through.
        if inner.teams.observe(&ev, &device_topic, account_id) {
            continue;
        }
        // `mailbox_item` pushes (§21.7); a device join asks for a listing.
        if inner.mailbox.observe(&ev, &device_topic) {
            continue;
        }
        match ev {
            ChannelEvent::Connected | ChannelEvent::Disconnected => {
                (device_joined, user_joined) = (false, false);
                own_log.reset();
                set_ready(false);
                inner.tracker.lock().expect("lock").reset();
                inner.publish_presence_from_store(account_id);
            }
            ChannelEvent::Joined { topic, .. } if topic == device_topic => {
                let connectable = *inner.connectable.lock().expect("lock");
                let _ = ch
                    .push(
                        &device_topic,
                        "presence_update",
                        json!({"connectable": connectable}),
                    )
                    .await;
                device_joined = true;
                if user_joined {
                    let _ = inner.events.send(RelayEvent::Joined);
                    own_log.check(&ch).await;
                    set_ready(own_log.ok());
                }
            }
            ChannelEvent::Joined { topic, .. } if topic == user_topic => {
                // Resync the own log after every (re)join. Ready only if the
                // relay's log checks out against the pin.
                user_joined = true;
                if device_joined {
                    let _ = inner.events.send(RelayEvent::Joined);
                    own_log.check(&ch).await;
                    set_ready(own_log.ok());
                }
            }
            ChannelEvent::Message {
                topic,
                event,
                payload,
            } => {
                if topic == user_topic && (event == "presence_state" || event == "presence_diff") {
                    {
                        let mut t = inner.tracker.lock().expect("lock");
                        if event == "presence_state" {
                            t.apply_state(&payload);
                        } else {
                            t.apply_diff(&payload);
                        }
                    }
                    inner.publish_presence_from_store(account_id);
                    continue;
                }
                match RelayEvent::parse(&topic, &event, &payload) {
                    Ok(RelayEvent::DeviceLogUpdated {
                        account_id: updated,
                        head,
                    }) if updated == account_id.to_string() => {
                        // Before both joins it is their check that counts.
                        if device_joined && user_joined {
                            own_log.check(&ch).await;
                            set_ready(own_log.ok());
                        }
                        let _ = inner.events.send(RelayEvent::DeviceLogUpdated {
                            account_id: updated,
                            head,
                        });
                    }
                    Ok(ev) => {
                        let _ = inner.events.send(ev);
                    }
                    Err(e) => {
                        tracing::warn!(target: "claudette::relay", %event, error = %e, "ignoring malformed relay event");
                    }
                }
            }
            _ => {}
        }
    }
}

/// Socket authentication for [`ChannelsClient`] (§7.2).
struct ClientSocketAuth {
    inner: Arc<Inner>,
}

impl ClientSocketAuth {
    fn fatal_or_retry(e: RelayError) -> AuthFailure {
        match e {
            RelayError::SignInRequired
            | RelayError::DeviceRevoked
            | RelayError::NotEnrolled
            | RelayError::Incompatible { .. } => AuthFailure::Fatal(e),
            other => AuthFailure::Retry(other.to_string()),
        }
    }

    /// The same when getting a token failed, which can need this device's
    /// proof (§5.4).
    fn no_token(e: RelayError) -> AuthFailure {
        match e {
            RelayError::Remote(r) if refusals::counts(&r.code) => AuthFailure::Refused {
                status: r.status.unwrap_or(0),
                code: r.code,
            },
            other => Self::fatal_or_retry(other),
        }
    }
}

#[async_trait::async_trait]
impl SocketAuth for ClientSocketAuth {
    async fn prepare(&self, attempt: u32) -> Result<SocketTarget, AuthFailure> {
        let inner = &self.inner;
        let missing = inner.discovery.read().expect("lock").is_none();
        if attempt > 0 || missing {
            // §3.3: re-fetch discovery on every reconnect after a failure.
            let d = RelayApi::discover(&inner.origin, inner.http.as_ref())
                .await
                .map_err(Self::fatal_or_retry)?;
            *inner.discovery.write().expect("lock") = Some(d);
        }
        let account = (*inner.own_account.read().expect("lock"))
            .ok_or(AuthFailure::Fatal(RelayError::NotEnrolled))?;
        // The socket authenticates with the very token the nonce was
        // fetched with: the relay binds the nonce to that token's device.
        let mut token = inner.tokens.access_token().await.map_err(Self::no_token)?;
        let nonce = match inner.api.socket_nonce(&token).await {
            Err(e) if e.remote_code().is_some_and(ErrorCode::is_token_failure) => {
                token = inner
                    .tokens
                    .after_unauthorized(&token)
                    .await
                    .map_err(Self::no_token)?;
                inner.api.socket_nonce(&token).await
            }
            other => other,
        }
        .map_err(Self::fatal_or_retry)?;
        let me = inner.identity.public_identity();
        let sig = inner.identity.sign(&socket_auth(
            &inner.origin,
            &nonce,
            &account,
            &me.ed25519_public,
        ));
        let version = inner
            .discovery
            .read()
            .expect("lock")
            .as_ref()
            .map_or(1, |d| d.version);
        Ok(SocketTarget {
            url: format!(
                "{}/socket/v{version}/websocket?vsn={PHOENIX_VSN}&device_id={}&nonce={}&sig={}",
                inner.origin.ws_origin(),
                me.device_id(),
                b64(&nonce),
                b64(&sig),
            ),
            token,
        })
    }

    async fn rejected(&self, status: u16, code: Option<ErrorCode>, token: &Secret) -> AuthFailure {
        match code {
            Some(ErrorCode::DeviceRevoked) => AuthFailure::Fatal(RelayError::DeviceRevoked),
            Some(c) if c.is_token_failure() => {
                match self.inner.tokens.after_unauthorized(token).await {
                    Ok(_) => AuthFailure::Retry(format!("token refreshed after {c:?}")),
                    Err(e) => Self::no_token(e),
                }
            }
            other => AuthFailure::Retry(format!("HTTP {status} {other:?}")),
        }
    }
}

// Keep the unused-import lint honest for items only some callers use.
#[allow(dead_code)]
fn _assert_send_sync() {
    fn is<T: Send + Sync>() {}
    is::<RelayClient>();
}
