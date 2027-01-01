//! [`RelayControl`]: the relay as the desktop's settings and sidebar use
//! it (issue #1121). It owns the one [`RelayClient`] of this process,
//! drives the sign-in and enrolment flows, keeps their secrets out of the
//! UI, and publishes a [`RelayStatus`] snapshot after every change.
//!
//! Launch cost (D52): [`RelayControl::new`] reads three settings and
//! nothing else. The client (keychain, network) starts only from
//! [`RelayControl::start_if_enrolled`], which checks the database first,
//! or from a user action ([`RelayControl::start`] and the flows).
//!
//! Serving sessions is not here: once the device is enrolled and the
//! socket is open, [`RelayControlHooks::start_host`] hands the shared
//! client to whatever serves relayed sessions (the app's relay host).

mod contacts;
mod error;
mod joined;
mod leave;
mod origin;
mod pages;
mod refused_key;
mod requests;
mod share;
mod status;
mod teams;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use uuid::Uuid;

pub use contacts::LinkPreview;
pub use error::{RelayUiError, code};
#[cfg(test)]
pub(crate) use leave::revoked_in_pin;
pub use pages::CONFIRMATION_REQUIRED;
pub use share::{INVALID_TARGET, parse_target};
pub use status::{
    AccountView, ConnectionView, EnrolmentView, RelayPhase, RelayStatus, RemovalOffer, SignInView,
    StopView, TicketView,
};
pub use teams::{InviteView, parse_role};

use requests::Request;

use super::channels::ConnectionState;
use super::device_log::{DeviceKind, Pin, RevokeReason};
use super::encoding::{RelayOrigin, b64_decode_fixed};
use super::enrol::{EnrolQr, UserConfirmed};
use super::signaling::RelayEvent;
use super::{
    ApprovedEnrolment, EnrolmentStatus, EnrolmentWaiter, OwnDevice, RelayClient, RelayDeps,
    RelayError, RelaySettings, SETTING_DIRECT, SETTING_ENABLED, SETTING_URL, TicketInput,
    direct_connections_enabled,
};
use crate::db::Database;
use crate::relay::session::{ConnectOptions, RelayTransport, SessionTimings};

/// How often an enrolment is polled (the relay does not dictate it).
const ENROL_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Added to the OIDC poll interval on `slow_down` (§5.3).
const SLOW_DOWN_STEP: Duration = Duration::from_secs(5);

/// What the app does around the control.
// async_trait's expansion marks the boxed futures `#[must_use]`, which newer
// clippy flags as `double_must_use` on the generated trait methods.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait RelayControlHooks: Send + Sync + 'static {
    /// Serve relayed sessions over `client`, which is enrolled and whose
    /// control socket is open.
    async fn start_host(&self, client: Arc<RelayClient>) -> Result<(), String>;
    /// Stop serving relayed sessions (ends them, closes the socket).
    async fn stop_host(&self);
    /// The status changed.
    fn status_changed(&self, status: &RelayStatus);
    /// A shared document arrived (#1282). The notice carries a local id
    /// only.
    fn document_received(&self, _notice: &crate::relay::share::DocumentReceived) {}
}

/// Builds the client's dependencies (keychain, HTTP). Called only when
/// the client starts.
pub type DepsFactory = Arc<dyn Fn() -> Result<RelayDeps, RelayError> + Send + Sync>;

enum Flow {
    None,
    SignIn {
        view: SignInView,
        task: JoinHandle<()>,
    },
    Waiting {
        view: EnrolmentView,
        task: JoinHandle<()>,
    },
    Confirm {
        view: EnrolmentView,
        approved: Box<ApprovedEnrolment>,
    },
}

impl Flow {
    fn abort(&mut self) {
        match std::mem::replace(self, Flow::None) {
            Flow::SignIn { task, .. } | Flow::Waiting { task, .. } => task.abort(),
            Flow::None | Flow::Confirm { .. } => {}
        }
    }
}

struct State {
    enabled: bool,
    url: String,
    direct: bool,
    starting: bool,
    client: Option<Arc<RelayClient>>,
    /// Bumped when the client is torn down, so a task of the old client
    /// never writes into the new state.
    generation: u64,
    live: bool,
    forwarder: Option<JoinHandle<()>>,
    flow: Flow,
    connection: ConnectionView,
    stop_reason: Option<StopView>,
    ready: bool,
    devices: Vec<OwnDevice>,
    teams: crate::relay::teams::TeamsSnapshot,
    requests: Vec<Request>,
    ticket: Option<TicketView>,
    account_name: Option<String>,
    /// See [`RelayStatus::local_account`]. Re-read from the database on
    /// every publish.
    local_account: bool,
    /// The configured relay refused this device's key as `device_known`
    /// ([`refused_key`]). In memory only: another try after a restart is
    /// refused again.
    key_known: bool,
    /// What is left of a sign-out or a refused device ([`leave`]).
    leaving: leave::Leaving,
    error: Option<RelayUiError>,
    log_problem: Option<RelayUiError>,
}

/// The relay as the desktop UI drives it.
pub struct RelayControl {
    db_path: PathBuf,
    device_name: String,
    deps: DepsFactory,
    hooks: Arc<dyn RelayControlHooks>,
    state: Mutex<State>,
    /// Serializes start, stop and URL changes.
    lifecycle: tokio::sync::Mutex<()>,
    /// Serializes the page operations, so a list never reconciles rows
    /// against a relay answer that predates a publish (#1283). A `list`
    /// can therefore wait behind an upload: up to about 5 minutes for an
    /// 8 MiB page sent twice (30 s + 1 s per 64 KiB each), plus its
    /// clean-up. The UI (#1284) must show a loading state.
    pages_lock: tokio::sync::Mutex<()>,
}

fn is_true(v: Option<String>, default: bool) -> bool {
    match v {
        Some(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"),
        None => default,
    }
}

impl RelayControl {
    /// Read the relay settings. Database only.
    pub fn new(
        db_path: PathBuf,
        device_name: String,
        deps: DepsFactory,
        hooks: Arc<dyn RelayControlHooks>,
    ) -> Result<Arc<Self>, RelayUiError> {
        let db = open_db(&db_path)?;
        let get = |k: &str| db.get_app_setting(k).map_err(db_error);
        let enabled = is_true(get(SETTING_ENABLED)?, false);
        let url = get(SETTING_URL)?.unwrap_or_default();
        // Parsed exactly as the host and guest paths do (#1150).
        let direct = direct_connections_enabled(&db);
        let local_account = origin::has_local_account(&db, &url)?;
        Ok(Arc::new(Self {
            db_path,
            device_name,
            deps,
            hooks,
            state: Mutex::new(State {
                enabled,
                url,
                direct,
                starting: false,
                client: None,
                generation: 0,
                live: false,
                forwarder: None,
                flow: Flow::None,
                connection: ConnectionView::Offline,
                stop_reason: None,
                ready: false,
                devices: Vec::new(),
                teams: Default::default(),
                requests: Vec::new(),
                ticket: None,
                account_name: None,
                local_account,
                key_known: false,
                leaving: Default::default(),
                error: None,
                log_problem: None,
            }),
            lifecycle: tokio::sync::Mutex::new(()),
            pages_lock: tokio::sync::Mutex::new(()),
        }))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The current snapshot.
    pub fn status(&self) -> RelayStatus {
        let st = self.lock();
        build_status(&st)
    }

    fn publish(&self) {
        // Database only; a failed read keeps the last value.
        let url = self.lock().url.clone();
        if let Ok(local) = open_db(&self.db_path)
            .and_then(|db| origin::has_local_account(&db, &url).map_err(RelayUiError::from))
        {
            self.lock().local_account = local;
        }
        let status = self.status();
        self.hooks.status_changed(&status);
    }

    /// Record `e` as the last error and return it.
    fn fail(&self, e: impl Into<RelayUiError>) -> RelayUiError {
        let e = e.into();
        self.lock().error = Some(e.clone());
        self.publish();
        e
    }

    /// The running client, for tests.
    #[cfg(test)]
    pub(crate) fn client_for_test(&self) -> Option<Arc<RelayClient>> {
        self.lock().client.clone()
    }

    fn client(&self) -> Result<Arc<RelayClient>, RelayUiError> {
        let st = self.lock();
        if !st.enabled {
            return Err(RelayUiError::new(
                code::RELAY_DISABLED,
                "the relay is turned off",
            ));
        }
        st.client.clone().ok_or_else(|| {
            RelayUiError::new(code::NOT_CONNECTED, "the relay client is not running")
        })
    }

    // ---- Lifecycle ----

    /// At launch: start only when the relay is enabled and this device is
    /// enrolled, which the database alone tells (D52).
    pub async fn start_if_enrolled(self: &Arc<Self>) -> Result<(), RelayUiError> {
        let enrolled = enrolled_in_db(&self.db_path)?;
        if !enrolled {
            return Ok(());
        }
        self.start().await
    }

    /// Start the client if the relay is enabled and it is not running:
    /// discovery, device identity (created on first use), stored tokens.
    /// An enrolled device then opens its socket and starts serving.
    pub async fn start(self: &Arc<Self>) -> Result<(), RelayUiError> {
        let _guard = self.lifecycle.lock().await;
        let (url, generation) = {
            let mut st = self.lock();
            if !st.enabled || st.client.is_some() {
                return Ok(());
            }
            st.starting = true;
            st.error = None;
            (st.url.clone(), st.generation)
        };
        self.publish();
        let started = async {
            let origin = RelayOrigin::parse(&url).map_err(RelayError::from)?;
            let deps = (self.deps)()?;
            RelayClient::start(RelaySettings { origin }, deps).await
        }
        .await;
        let client = match started {
            Ok(c) => Arc::new(c),
            Err(e) => {
                self.lock().starting = false;
                return Err(self.fail(e));
            }
        };
        let stale = {
            let mut st = self.lock();
            st.starting = false;
            let stale = st.generation != generation || !st.enabled;
            if !stale {
                st.client = Some(Arc::clone(&client));
            }
            stale
        };
        if stale {
            client.close().await;
            return Ok(());
        }
        if client.own_account().is_some() {
            self.go_live(client).await;
        } else {
            self.note_revoked_here(&client);
            self.publish();
        }
        Ok(())
    }

    /// Open the socket, watch it, and start serving sessions.
    async fn go_live(self: &Arc<Self>, client: Arc<RelayClient>) {
        // Enrolled: nothing of an earlier sign-out is left to finish.
        self.lock().leaving = Default::default();
        let account_name = client
            .own_account()
            .and_then(|a| pin_display_name(&self.db_path, client.origin(), a));
        if let Err(e) = client.connect().await {
            self.fail(e);
            return;
        }
        let generation = {
            let mut st = self.lock();
            st.live = true;
            st.account_name = account_name.or(st.account_name.take());
            st.devices = devices_from_pin(&client);
            st.generation
        };
        let forwarder = tokio::spawn(forward(
            Arc::downgrade(self),
            Arc::clone(&client),
            generation,
        ));
        if let Some(old) = self.lock().forwarder.replace(forwarder) {
            old.abort();
        }
        self.publish();
        if let Err(e) = self.hooks.start_host(client).await {
            self.fail(RelayUiError::new(code::NOT_CONNECTED, e));
        }
    }

    /// Stop everything: flows, the host, the socket, the client.
    async fn teardown(&self) {
        let client = {
            let mut st = self.lock();
            st.generation += 1;
            st.leaving.client_gone();
            st.flow.abort();
            if let Some(f) = st.forwarder.take() {
                f.abort();
            }
            st.live = false;
            st.connection = ConnectionView::Offline;
            st.stop_reason = None;
            st.ready = false;
            st.devices.clear();
            st.teams = Default::default();
            st.requests.clear();
            st.ticket = None;
            st.account_name = None;
            st.log_problem = None;
            st.client.take()
        };
        self.hooks.stop_host().await;
        if let Some(c) = client {
            c.close().await;
        }
    }

    /// Stop serving and close the socket but keep the client (after the
    /// device left its account).
    async fn go_offline(&self) {
        let client = {
            let mut st = self.lock();
            st.generation += 1;
            if let Some(f) = st.forwarder.take() {
                f.abort();
            }
            st.live = false;
            st.connection = ConnectionView::Offline;
            st.stop_reason = None;
            st.ready = false;
            st.devices.clear();
            st.teams = Default::default();
            st.requests.clear();
            st.ticket = None;
            st.account_name = None;
            st.log_problem = None;
            st.client.clone()
        };
        self.hooks.stop_host().await;
        if let Some(c) = client {
            c.close().await;
        }
    }

    /// Stop on quit. Bounded by the caller.
    pub async fn shutdown(&self) {
        let _guard = self.lifecycle.lock().await;
        self.teardown().await;
    }

    // ---- Settings ----

    /// Turn the relay on (starts the client) or off (stops everything).
    pub async fn set_enabled(self: &Arc<Self>, enabled: bool) -> Result<(), RelayUiError> {
        self.write_setting(SETTING_ENABLED, if enabled { "true" } else { "false" })?;
        {
            let _guard = self.lifecycle.lock().await;
            {
                let mut st = self.lock();
                st.enabled = enabled;
                st.error = None;
            }
            if !enabled {
                self.teardown().await;
            }
        }
        self.publish();
        let has_url = !self.lock().url.is_empty();
        if enabled && has_url {
            self.start().await?;
        }
        Ok(())
    }

    /// Save the relay URL (any spelling of an origin; stored canonical).
    /// A different relay restarts the client.
    pub async fn set_url(self: &Arc<Self>, url: &str) -> Result<(), RelayUiError> {
        let canonical = if url.trim().is_empty() {
            String::new()
        } else {
            RelayOrigin::parse(url.trim())
                .map_err(|e| RelayUiError::from(RelayError::from(e)))?
                .as_str()
                .to_string()
        };
        let changed = {
            let _guard = self.lifecycle.lock().await;
            let old = self.lock().url.clone();
            if old == canonical {
                false
            } else {
                // Stop the old relay's client and host before its settings
                // are parked: the per-relay settings move with the URL
                // (#1176).
                self.teardown().await;
                let db = open_db(&self.db_path)?;
                origin::switch_url(&db, &old, &canonical)?;
                let mut st = self.lock();
                st.url = canonical.clone();
                st.key_known = false;
                st.leaving = Default::default();
                st.direct = direct_connections_enabled(&db);
                st.error = None;
                true
            }
        };
        self.publish();
        let enabled = self.lock().enabled;
        if changed && enabled && !canonical.is_empty() {
            self.start().await?;
        }
        Ok(())
    }

    /// Save Direct connections. The host reads the setting when it
    /// starts, so a live host restarts (ending relayed sessions) to open
    /// or close its direct listener now; guest connects read it each time.
    pub async fn set_direct_connections(self: &Arc<Self>, on: bool) -> Result<(), RelayUiError> {
        let restart = {
            let _guard = self.lifecycle.lock().await;
            if self.lock().direct == on {
                false
            } else {
                self.write_setting(SETTING_DIRECT, if on { "true" } else { "false" })?;
                let live = {
                    let mut st = self.lock();
                    st.direct = on;
                    st.live
                };
                if live {
                    self.teardown().await;
                }
                live
            }
        };
        self.publish();
        if restart && self.lock().enabled {
            self.start().await?;
        }
        Ok(())
    }

    fn write_setting(&self, key: &str, value: &str) -> Result<(), RelayUiError> {
        open_db(&self.db_path)?
            .set_app_setting(key, value)
            .map_err(db_error)
    }

    /// Forget the last error.
    pub fn clear_error(&self) {
        self.lock().error = None;
        self.publish();
    }

    // ---- Sign-in and enrolment of this device ----

    /// Redeem an operator invite code, then enrol as the account's first
    /// device (or ask its devices to approve this one).
    pub async fn sign_in_with_invite(
        self: &Arc<Self>,
        invite: &str,
        display_name: &str,
    ) -> Result<(), RelayUiError> {
        let client = self.client()?;
        self.clear_error();
        let account = client
            .sign_in_with_invite(invite.trim(), display_name.trim())
            .await
            .map_err(|e| self.fail(e))?;
        self.lock().account_name = Some(account.display_name);
        self.after_sign_in(client).await
    }

    /// Start an OIDC sign-in: the caller opens `browser_url`; the control
    /// polls and continues on its own.
    pub async fn start_oidc(self: &Arc<Self>) -> Result<SignInView, RelayUiError> {
        let client = self.client()?;
        self.clear_error();
        let login = client
            .start_oidc(&self.device_name)
            .await
            .map_err(|e| self.fail(e))?;
        let view = SignInView {
            browser_url: login.browser_url.clone(),
            user_code: login.user_code.clone(),
            expires_in: login.expires_in,
        };
        let me = Arc::downgrade(self);
        let generation = self.lock().generation;
        let task = tokio::spawn(async move {
            let mut interval = Duration::from_secs(login.interval.max(1));
            let deadline =
                tokio::time::Instant::now() + Duration::from_secs(login.expires_in.max(1));
            loop {
                tokio::time::sleep(interval).await;
                let Some(this) = me.upgrade() else { return };
                if this.lock().generation != generation {
                    return;
                }
                if tokio::time::Instant::now() > deadline {
                    this.end_flow(Some(RelayUiError::new(
                        "login_expired",
                        "the sign-in expired; start again",
                    )));
                    return;
                }
                match client.poll_oidc(&login).await {
                    Ok(super::api::OidcPoll::Pending) => {}
                    Ok(super::api::OidcPoll::Complete(done)) => {
                        {
                            let mut st = this.lock();
                            st.flow = Flow::None;
                            st.account_name = Some(done.account.display_name);
                        }
                        let _ = this.after_sign_in(Arc::clone(&client)).await;
                        return;
                    }
                    Ok(super::api::OidcPoll::Denied) => {
                        this.end_flow(Some(RelayUiError::new(
                            code::LOGIN_DENIED,
                            "the sign-in was cancelled in the browser",
                        )));
                        return;
                    }
                    Err(e) if e.remote_code() == Some(&super::error::ErrorCode::SlowDown) => {
                        interval += SLOW_DOWN_STEP;
                    }
                    Err(RelayError::Network(_)) => {}
                    Err(e) => {
                        this.end_flow(Some(e.into()));
                        return;
                    }
                }
            }
        });
        {
            let mut st = self.lock();
            st.flow.abort();
            st.flow = Flow::SignIn {
                view: view.clone(),
                task,
            };
        }
        self.publish();
        Ok(view)
    }

    /// Redeem an enrolment code or link shown by one of the account's
    /// devices.
    pub async fn redeem(self: &Arc<Self>, code_or_link: &str) -> Result<(), RelayUiError> {
        let client = self.client()?;
        self.clear_error();
        let input = code_or_link.trim();
        let ticket = if input.contains("://") {
            TicketInput::Qr(EnrolQr::parse(input).map_err(|e| self.fail(e))?)
        } else {
            TicketInput::Code(input.to_string())
        };
        let waiter = client
            .redeem_ticket(&ticket, DeviceKind::Desktop, &self.device_name)
            .await
            .map_err(|e| self.enrol_refused(&client, e))?;
        self.wait_for_approval(client, waiter);
        Ok(())
    }

    /// After invite or OIDC sign-in: become the root of an empty account,
    /// or ask the account's devices to approve this one.
    async fn after_sign_in(self: &Arc<Self>, client: Arc<RelayClient>) -> Result<(), RelayUiError> {
        let info = client.account().await.map_err(|e| self.fail(e))?;
        if info.head.is_none() {
            client
                .enrol_as_root(DeviceKind::Desktop, &self.device_name)
                .await
                .map_err(|e| self.root_refused(&client, e))?;
            self.go_live(client).await;
            return Ok(());
        }
        let waiter = client
            .begin_sign_in_enrolment(DeviceKind::Desktop, &self.device_name)
            .await
            .map_err(|e| self.enrol_refused(&client, e))?;
        self.wait_for_approval(client, waiter);
        Ok(())
    }

    fn wait_for_approval(self: &Arc<Self>, client: Arc<RelayClient>, waiter: EnrolmentWaiter) {
        let view = EnrolmentView {
            enrolment_id: waiter.enrolment_id.clone(),
            account_fingerprint: None,
            expires_in: waiter.expires_in,
        };
        let me = Arc::downgrade(self);
        let generation = self.lock().generation;
        let task_view = view.clone();
        let task = tokio::spawn(async move {
            let deadline =
                tokio::time::Instant::now() + Duration::from_secs(waiter.expires_in.max(1));
            loop {
                tokio::time::sleep(ENROL_POLL_INTERVAL).await;
                let Some(this) = me.upgrade() else { return };
                if this.lock().generation != generation {
                    return;
                }
                if tokio::time::Instant::now() > deadline {
                    this.end_flow(Some(RelayUiError::new(
                        "enrolment_expired",
                        "the enrolment expired; start again",
                    )));
                    return;
                }
                match client.poll_enrolment(&waiter).await {
                    Ok(EnrolmentStatus::Pending) | Err(RelayError::Network(_)) => {}
                    Ok(EnrolmentStatus::Denied) => {
                        this.end_flow(Some(RelayUiError::new(
                            code::ENROLMENT_DENIED,
                            "the other device declined this one",
                        )));
                        return;
                    }
                    Ok(EnrolmentStatus::Approved(approved)) => {
                        if waiter.needs_account_confirmation() {
                            let view = EnrolmentView {
                                account_fingerprint: Some(approved.account_fingerprint()),
                                ..task_view
                            };
                            this.lock().flow = Flow::Confirm { view, approved };
                            this.publish();
                        } else {
                            this.lock().flow = Flow::None;
                            match client.finish_enrolment(*approved, None).await {
                                Ok(_) => this.go_live(client).await,
                                Err(e) => {
                                    this.fail(e);
                                }
                            }
                        }
                        return;
                    }
                    Err(e) => {
                        this.end_flow(Some(e.into()));
                        return;
                    }
                }
            }
        });
        {
            let mut st = self.lock();
            st.flow.abort();
            st.flow = Flow::Waiting { view, task };
        }
        self.publish();
    }

    fn end_flow(&self, error: Option<RelayUiError>) {
        {
            let mut st = self.lock();
            st.flow = Flow::None;
            if error.is_some() {
                st.error = error;
            }
        }
        self.publish();
    }

    /// The user compared the account fingerprint on this device with the
    /// approving device's: `Some` when they match. `None` refuses: the
    /// tokens are revoked and nothing is pinned.
    pub async fn confirm_account(
        self: &Arc<Self>,
        confirmed: Option<UserConfirmed>,
    ) -> Result<(), RelayUiError> {
        let client = self.client()?;
        let approved = {
            let mut st = self.lock();
            match std::mem::replace(&mut st.flow, Flow::None) {
                Flow::Confirm { approved, .. } => approved,
                other => {
                    st.flow = other;
                    return Err(RelayUiError::new(
                        code::NO_PENDING_FLOW,
                        "no enrolment is waiting for confirmation",
                    ));
                }
            }
        };
        self.publish();
        client
            .finish_enrolment(*approved, confirmed)
            .await
            .map_err(|e| self.fail(e))?;
        self.go_live(client).await;
        Ok(())
    }

    /// Stop a running sign-in or enrolment. An approved enrolment that
    /// was not confirmed is refused, so its tokens are revoked.
    pub async fn cancel_flow(&self) {
        let (flow, client) = {
            let mut st = self.lock();
            (
                std::mem::replace(&mut st.flow, Flow::None),
                st.client.clone(),
            )
        };
        self.publish();
        match flow {
            Flow::Confirm { approved, .. } => {
                if let Some(client) = client {
                    let _ = client.finish_enrolment(*approved, None).await;
                }
            }
            mut other => other.abort(),
        }
    }

    // ---- Managing the account's devices ----

    /// Create an enrolment ticket for another device (`server` for a
    /// headless `claudette-server`). Replaces the one shown. It is
    /// forgotten here when it expires.
    pub async fn create_ticket(self: &Arc<Self>, server: bool) -> Result<TicketView, RelayUiError> {
        let client = self.joined_client().await?;
        let old = self.lock().ticket.take();
        if let Some(old) = old {
            let _ = client.revoke_enrol_ticket(old.ticket.ticket_id).await;
        }
        let ticket = client
            .create_enrol_ticket(server)
            .await
            .map_err(|e| self.fail(e))?;
        let view = TicketView {
            expires_at_ms: unix_ms().saturating_add(ticket.expires_in.saturating_mul(1000)),
            ticket,
        };
        self.lock().ticket = Some(view.clone());
        self.publish();
        let me = Arc::downgrade(self);
        let ticket_id = view.ticket.ticket_id;
        let ttl = Duration::from_secs(view.ticket.expires_in);
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            if let Some(this) = me.upgrade() {
                this.drop_ticket(&client, ticket_id);
            }
        });
        Ok(view)
    }

    /// Forget `ticket_id` here: hide it if shown, and drop its secret so a
    /// request still naming it is refused.
    fn drop_ticket(&self, client: &RelayClient, ticket_id: Uuid) {
        client.forget_enrol_ticket(ticket_id);
        let shown = {
            let mut st = self.lock();
            let shown = st
                .ticket
                .as_ref()
                .is_some_and(|t| t.ticket.ticket_id == ticket_id);
            if shown {
                st.ticket = None;
            }
            shown
        };
        if shown {
            self.publish();
        }
    }

    /// Withdraw the ticket shown.
    pub async fn revoke_ticket(&self) -> Result<(), RelayUiError> {
        let client = self.joined_client().await?;
        let old = self.lock().ticket.take();
        self.publish();
        if let Some(old) = old {
            client
                .revoke_enrol_ticket(old.ticket.ticket_id)
                .await
                .map_err(|e| self.fail(e))?;
        }
        Ok(())
    }

    /// The request the user answered: its id and the device id they were
    /// shown must both match (see [`requests`]).
    fn take_request(&self, enrolment_id: &str, device_id: &str) -> Result<Request, RelayUiError> {
        let taken = requests::take(&mut self.lock().requests, enrolment_id, device_id);
        taken.map_err(|e| self.fail(e))
    }

    /// Approve a device after the user compared its fingerprint.
    /// `device_id` is the device shown to them.
    pub async fn approve_request(
        &self,
        enrolment_id: &str,
        device_id: &str,
        confirmed: UserConfirmed,
    ) -> Result<(), RelayUiError> {
        let client = self.joined_client().await?;
        let request = self.take_request(enrolment_id, device_id)?;
        self.publish();
        let result = client.approve_enrolment(&request.pending, confirmed).await;
        // Answered either way: the ticket it used is spent.
        if let Some(t) = request.ticket_id {
            self.drop_ticket(&client, t);
        }
        result.map_err(|e| self.fail(e))?;
        self.refresh_devices(&client);
        Ok(())
    }

    /// Decline a device. `device_id` is the device shown to the user.
    pub async fn deny_request(
        &self,
        enrolment_id: &str,
        device_id: &str,
    ) -> Result<(), RelayUiError> {
        let client = self.joined_client().await?;
        let request = self.take_request(enrolment_id, device_id)?;
        self.publish();
        if let Some(t) = request.ticket_id {
            self.drop_ticket(&client, t);
        }
        client
            .deny_enrolment(request.pending.enrolment_id)
            .await
            .map_err(|e| self.fail(e))
    }

    /// Revoke one of the account's devices. Revoking this device leaves
    /// the account ([`Self::leave_account`]).
    pub async fn revoke_device(
        self: &Arc<Self>,
        device_id: &str,
        reason: RevokeReason,
    ) -> Result<(), RelayUiError> {
        let client = self.client()?;
        if device_id == client.device_id() {
            return self.leave_account(client, reason).await;
        }
        let id = b64_decode_fixed::<32>("device_id", device_id)
            .map_err(|e| self.fail(RelayError::from(e)))?;
        self.wait_joined(&client).await?;
        client
            .revoke_device(id, reason)
            .await
            .map_err(|e| self.fail(e))?;
        self.refresh_devices(&client);
        Ok(())
    }

    fn refresh_devices(&self, client: &RelayClient) {
        let mut devices = client.presence().borrow().clone();
        if devices.is_empty() {
            devices = devices_from_pin(client);
        }
        self.lock().devices = devices;
        self.publish();
    }

    // ---- Connecting to an own device ----

    /// Open a relayed session to one of this account's devices. Returns
    /// the transport and the device's name.
    pub async fn connect_to(
        &self,
        device_id: &str,
    ) -> Result<(RelayTransport, String), RelayUiError> {
        let client = self.client()?;
        if client.own_account().is_none() {
            return Err(RelayError::NotEnrolled.into());
        }
        if device_id == client.device_id() {
            return Err(RelayUiError::new(
                code::UNKNOWN_DEVICE,
                "this is the device you are using",
            ));
        }
        let id = b64_decode_fixed::<32>("device_id", device_id).map_err(RelayError::from)?;
        let name = client
            .own_pin()?
            .and_then(|p| p.log().state().active_device(&id).map(|d| d.name.clone()))
            .ok_or_else(|| {
                RelayUiError::new(code::UNKNOWN_DEVICE, "that device is not in your account")
            })?;
        // Read per connection, so the toggle applies to the next one.
        let direct_wss = direct_connections_enabled(&open_db(&self.db_path)?);
        self.wait_joined(&client).await?;
        let transport = crate::relay::session::connect_with(
            client.as_ref(),
            id,
            None,
            &self.device_name,
            &client_app_version(),
            SessionTimings::default(),
            ConnectOptions { direct_wss },
        )
        .await?;
        self.record_paths(&transport);
        Ok((transport, name))
    }

    /// Record a guest session's path counters on this machine (#1130),
    /// for own-device and teammate connects alike. Local only.
    pub(super) fn record_paths(&self, transport: &RelayTransport) {
        transport.record_paths(&crate::relay::path_stats::PathStatsRecorder::for_database(
            &self.db_path,
        ));
    }
}

/// Parse a revoke reason from the UI (`retired`, `lost`, `compromised`).
/// Anything else is refused rather than read as `retired`.
pub fn parse_revoke_reason(reason: &str) -> Result<RevokeReason, RelayUiError> {
    serde_json::from_value(serde_json::Value::String(reason.to_string())).map_err(|_| {
        RelayUiError::new(
            code::INVALID_REQUEST,
            format!("unknown revoke reason {reason:?}"),
        )
    })
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn client_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

fn open_db(path: &std::path::Path) -> Result<Database, RelayUiError> {
    Database::open(path).map_err(|e| RelayUiError::new(code::DATABASE, e.to_string()))
}

fn db_error(e: rusqlite::Error) -> RelayUiError {
    RelayUiError::new(code::DATABASE, e.to_string())
}

/// Whether the relay is enabled and this device holds an own pin for its
/// origin. Database only.
fn enrolled_in_db(db_path: &std::path::Path) -> Result<bool, RelayUiError> {
    let db = open_db(db_path)?;
    let Some(settings) = RelaySettings::from_db(&db)? else {
        return Ok(false);
    };
    let origin = settings.origin.as_str();
    let accounts = db.relay_pin_accounts(origin).map_err(db_error)?;
    for a in accounts {
        if db
            .relay_pin_load(origin, &a)
            .map_err(db_error)?
            .is_some_and(|row| row.is_own)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn pin_display_name(
    db_path: &std::path::Path,
    origin: &RelayOrigin,
    account: Uuid,
) -> Option<String> {
    Database::open(db_path)
        .ok()?
        .relay_pin_load(origin.as_str(), &account.to_string())
        .ok()
        .flatten()
        .and_then(|row| row.display_name)
}

/// Own devices from the pin, without presence (before the first presence
/// state arrives).
fn devices_from_pin(client: &RelayClient) -> Vec<OwnDevice> {
    let me = client.device_id();
    let Ok(Some(pin)) = client.own_pin() else {
        return Vec::new();
    };
    own_devices(&pin, &me)
}

fn own_devices(pin: &Pin, me: &str) -> Vec<OwnDevice> {
    pin.log()
        .state()
        .active()
        .map(|d| {
            let id = d.device_id_b64();
            OwnDevice {
                is_self: id == me,
                device_id: id,
                name: d.name.clone(),
                kind: d.kind,
                fingerprint: d.fingerprint(),
                online: None,
            }
        })
        .collect()
}

fn connection_view(s: &ConnectionState) -> ConnectionView {
    match s {
        ConnectionState::Connecting => ConnectionView::Connecting,
        ConnectionState::Connected => ConnectionView::Connected,
        ConnectionState::Reconnecting { .. } => ConnectionView::Reconnecting,
        ConnectionState::Refused { .. } => ConnectionView::Refused,
        ConnectionState::Stopped(_) => ConnectionView::Offline,
    }
}

fn stop_view(s: &ConnectionState) -> Option<StopView> {
    match s {
        ConnectionState::Stopped(reason) => {
            if StopView::from_reason(reason).is_some() {
                tracing::warn!(target: "claudette::relay", %reason, "relay socket stopped");
            }
            StopView::from_reason(reason)
        }
        _ => None,
    }
}

fn build_status(st: &State) -> RelayStatus {
    let client = st.client.as_ref();
    let own = client.and_then(|c| c.own_account());
    let phase = if !st.enabled {
        RelayPhase::Off
    } else if st.starting {
        RelayPhase::Starting
    } else if client.is_none() {
        RelayPhase::NotStarted
    } else if own.is_some() {
        RelayPhase::Enrolled
    } else {
        match st.flow {
            Flow::Confirm { .. } => RelayPhase::ConfirmAccount,
            Flow::Waiting { .. } => RelayPhase::AwaitingApproval,
            Flow::SignIn { .. } => RelayPhase::SigningIn,
            Flow::None => RelayPhase::SignedOut,
        }
    };
    let account = match (client, own) {
        (Some(c), Some(a)) => c.own_pin().ok().flatten().map(|pin| AccountView {
            account_id: a.to_string(),
            display_name: st.account_name.clone(),
            fingerprint: pin.log().account_fingerprint(),
        }),
        _ => None,
    };
    let (sign_in, enrolment) = match &st.flow {
        Flow::SignIn { view, .. } => (Some(view.clone()), None),
        Flow::Waiting { view, .. } | Flow::Confirm { view, .. } => (None, Some(view.clone())),
        Flow::None => (None, None),
    };
    RelayStatus {
        enabled: st.enabled,
        url: st.url.clone(),
        direct_connections: st.direct,
        local_account: refused_key::offers_removal(st),
        removal_offer: leave::removal_offer(st),
        phase,
        relay: client.and_then(|c| c.discovery()),
        device_id: client.map(|c| c.device_id()),
        device_fingerprint: client.map(|c| c.device_fingerprint()),
        account,
        connection: if st.live {
            st.connection
        } else {
            ConnectionView::Offline
        },
        stop_reason: if st.live { st.stop_reason } else { None },
        ready: st.live && st.ready,
        devices: st.devices.clone(),
        teams: if st.live {
            st.teams.clone()
        } else {
            Default::default()
        },
        sign_in,
        enrolment,
        requests: st.requests.iter().map(|r| r.pending.clone()).collect(),
        ticket: st.ticket.clone(),
        error: st.error.clone(),
        log_problem: st.log_problem.clone(),
    }
}

/// Watch the live client: presence, readiness, the socket, and the
/// events the UI acts on.
async fn forward(me: std::sync::Weak<RelayControl>, client: Arc<RelayClient>, generation: u64) {
    let mut presence = client.presence();
    let mut teams = client.teams();
    let mut ready = client.ready();
    let mut log_error = client.own_log_error();
    let mut events = client.events();
    let mut received = client.received_documents();
    let Some(mut conn) = client.connection_state().await else {
        return;
    };
    let current = |me: &std::sync::Weak<RelayControl>| {
        me.upgrade()
            .filter(|this| this.lock().generation == generation)
    };
    // When to show why the own log does not check out: a moment after the
    // reason changed or `ready` was lost, whichever is seen last, since a
    // check that is repeated may pass by then.
    let mut check_log_at: Option<tokio::time::Instant> = None;
    let soon = || Some(tokio::time::Instant::now() + Duration::from_millis(500));
    // Seed from the current values.
    if let Some(this) = current(&me) {
        {
            let mut st = this.lock();
            let state = conn.borrow_and_update().clone();
            st.connection = connection_view(&state);
            st.stop_reason = stop_view(&state);
            st.ready = *ready.borrow_and_update();
            if log_error.borrow_and_update().is_some() {
                check_log_at = soon();
            }
            let devices = presence.borrow_and_update().clone();
            if !devices.is_empty() {
                st.devices = devices;
            }
            st.teams = teams.borrow_and_update().clone();
        }
        this.publish();
    }
    loop {
        tokio::select! {
            changed = presence.changed() => {
                if changed.is_err() { return; }
                let devices = presence.borrow_and_update().clone();
                let Some(this) = current(&me) else { return };
                this.lock().devices = devices;
                this.publish();
            }
            changed = teams.changed() => {
                if changed.is_err() { return; }
                let snapshot = teams.borrow_and_update().clone();
                let Some(this) = current(&me) else { return };
                this.lock().teams = snapshot;
                this.publish();
            }
            changed = ready.changed() => {
                if changed.is_err() { return; }
                let is_ready = *ready.borrow_and_update();
                let Some(this) = current(&me) else { return };
                let connected = {
                    let mut st = this.lock();
                    st.ready = is_ready;
                    if is_ready {
                        st.log_problem = None;
                    }
                    st.connection == ConnectionView::Connected
                };
                this.publish();
                if !is_ready && connected {
                    check_log_at = soon();
                }
            }
            changed = conn.changed() => {
                if changed.is_err() { return; }
                let state = conn.borrow_and_update().clone();
                let Some(this) = current(&me) else { return };
                {
                    let mut st = this.lock();
                    st.connection = connection_view(&state);
                    st.stop_reason = stop_view(&state);
                }
                this.publish();
            }
            changed = log_error.changed() => {
                if changed.is_err() { return; }
                if log_error.borrow_and_update().is_some() {
                    check_log_at = soon();
                }
            }
            _ = tokio::time::sleep_until(check_log_at.unwrap_or_else(tokio::time::Instant::now)),
                if check_log_at.is_some() =>
            {
                check_log_at = None;
                let Some(this) = current(&me) else { return };
                show_log_problem(&this, &client);
            }
            notice = received.recv() => {
                let Some(this) = current(&me) else { return };
                match notice {
                    Ok(n) => this.hooks.document_received(&n),
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
            event = events.recv() => {
                let Some(this) = current(&me) else { return };
                match event {
                    Ok(RelayEvent::EnrolRequest(push)) => {
                        match client.review_enrol_request(&push).await {
                            Ok(pending) => {
                                let ticket_id = push.ticket_id.as_deref().and_then(|t| Uuid::parse_str(t).ok());
                                let mut st = this.lock();
                                if let Err(e) = requests::add(&mut st.requests, Request { pending, ticket_id }) {
                                    tracing::warn!(target: "claudette::relay", error = %e, "refused a changed enrolment request");
                                    st.error = Some(e);
                                }
                            }
                            Err(e) => {
                                tracing::warn!(target: "claudette::relay", error = %e, "refused an enrolment request");
                                this.lock().error = Some(e.into());
                            }
                        }
                        this.publish();
                    }
                    Ok(RelayEvent::EnrolClosed { enrolment_id, .. }) => {
                        this.lock().requests.retain(|r| r.pending.enrolment_id.to_string() != enrolment_id);
                        this.publish();
                    }
                    Ok(RelayEvent::DeviceRevoked { device_id }) if device_id == client.device_id() => {
                        let client = Arc::clone(&client);
                        // Not awaited here: going offline aborts this task.
                        tokio::spawn(async move {
                            this.on_revoked_push(&client).await;
                        });
                        return;
                    }
                    // Enrolment pushes in the gap are lost (D44).
                    Ok(RelayEvent::Lagged { .. }) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        this.lock().requests.clear();
                        this.publish();
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                    Ok(_) => {}
                }
            }
        }
    }
}

/// The socket is up but the own log is not trusted: show why.
fn show_log_problem(this: &RelayControl, client: &RelayClient) {
    if *client.ready().borrow() {
        return;
    }
    let error = client.own_log_error().borrow().clone();
    let problem = match error {
        None | Some(RelayError::NotConnected | RelayError::Timeout | RelayError::Closed) => None,
        Some(RelayError::Network(m)) => Some(RelayUiError::new(
            crate::relay::session::end_reason::DEVICE_LOG_UNAVAILABLE,
            m,
        )),
        Some(e) => Some(e.into()),
    };
    if problem.is_some() {
        this.lock().log_problem = problem;
        this.publish();
    }
}
