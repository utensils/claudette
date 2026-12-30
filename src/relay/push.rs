//! Content-free push wakes (`relay/PROTOCOL.md` §13; #1132).
//!
//! Two sides:
//! - **A phone** registers its platform push token for itself
//!   ([`RelayClient::register_push`]) after the user turns wake-ups on, and
//!   removes it ([`RelayClient::unregister_push`]) when they are turned off.
//! - **A host** asks the relay to wake its own account's other devices when
//!   an agent needs the user: a question, a plan to approve, or a tool to
//!   approve ([`run_wake_watcher`] over the host's event bus, calling
//!   [`RelayClient::request_wake`]).
//!
//! The push itself is a fixed marker built by the relay: it carries no
//! workspace, chat, device or account information, and the relay delivers
//! it only to devices of the host's own account (§13.2), so it reveals
//! nothing to anyone outside the account, a grantee included. A woken phone
//! learns what is waiting by opening its session and fetching, like any
//! other time it connects.
//!
//! Nothing here runs unless the relay runs: the watcher is started by the
//! relay host, which exists only when the relay is enabled and this device
//! is enrolled.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::RelayClient;
use super::error::{ErrorCode, RelayError};

/// The host event that means an agent is waiting for the user
/// (`AskUserQuestion`, `ExitPlanMode`, or a tool approval). Both hosts emit
/// it on the bus their remote clients and relayed sessions read.
pub const PERMISSION_PROMPT_EVENT: &str = "agent-permission-prompt";

/// The relay wakes a device at most once a minute (§15); asking more often
/// only spends the account's wake budget.
pub const WAKE_MIN_INTERVAL: Duration = Duration::from_secs(60);

/// The longest token the relay accepts (§13.1).
const MAX_TOKEN_LEN: usize = 4096;
const MIN_TOKEN_LEN: usize = 16;

/// Which APNs environment a token belongs to (§13.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApnsEnvironment {
    Production,
    Sandbox,
}

impl ApnsEnvironment {
    fn as_str(self) -> &'static str {
        match self {
            Self::Production => "production",
            Self::Sandbox => "sandbox",
        }
    }
}

/// The platform a push token is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushPlatform {
    Apns(ApnsEnvironment),
    Fcm,
}

/// A platform push token for this device. `Debug` does not print the token.
#[derive(Clone, PartialEq, Eq)]
pub struct PushRegistration {
    platform: PushPlatform,
    token: String,
}

impl std::fmt::Debug for PushRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushRegistration")
            .field("platform", &self.platform)
            .finish_non_exhaustive()
    }
}

impl PushRegistration {
    /// Checks the token the way the relay does: 16 to 4096 characters of
    /// `A-Z a-z 0-9 _ - : .` (APNs tokens are hex, FCM tokens base64url
    /// with `:`).
    pub fn new(platform: PushPlatform, token: &str) -> Result<Self, RelayError> {
        let ok = (MIN_TOKEN_LEN..=MAX_TOKEN_LEN).contains(&token.len())
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'));
        if !ok {
            return Err(RelayError::Protocol("malformed push token".into()));
        }
        Ok(Self {
            platform,
            token: token.to_string(),
        })
    }

    /// From the names a native layer reports: `apns` or `fcm`, and for
    /// APNs `production` or `sandbox`.
    pub fn parse(platform: &str, token: &str, environment: Option<&str>) -> Result<Self, String> {
        let platform = match (platform, environment) {
            ("apns", None | Some("production")) => PushPlatform::Apns(ApnsEnvironment::Production),
            ("apns", Some("sandbox")) => PushPlatform::Apns(ApnsEnvironment::Sandbox),
            ("fcm", _) => PushPlatform::Fcm,
            _ => return Err(format!("unknown push platform {platform}")),
        };
        Self::new(platform, token).map_err(|e| e.to_string())
    }

    pub fn platform(&self) -> PushPlatform {
        self.platform
    }

    /// The `push_register` payload (§13.1).
    pub fn payload(&self) -> Value {
        match self.platform {
            PushPlatform::Apns(env) => {
                json!({"platform": "apns", "token": self.token, "environment": env.as_str()})
            }
            PushPlatform::Fcm => json!({"platform": "fcm", "token": self.token}),
        }
    }
}

/// Why a host asks for a wake. Only for logs and tests: the wake request
/// and the push carry none of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeReason {
    /// `AskUserQuestion`.
    Question,
    /// `ExitPlanMode`: a plan to approve.
    Plan,
    /// Any other tool waiting for the user's approval.
    Approval,
}

/// Whether a host bus event means an agent is waiting for the user, and
/// why. Bus events are `{"event": name, "payload": {...}}`.
pub fn wake_reason(event: &Value) -> Option<WakeReason> {
    if event.get("event").and_then(Value::as_str) != Some(PERMISSION_PROMPT_EVENT) {
        return None;
    }
    let tool = event
        .get("payload")
        .and_then(|p| p.get("tool_name"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    Some(match tool {
        "AskUserQuestion" => WakeReason::Question,
        "ExitPlanMode" => WakeReason::Plan,
        _ => WakeReason::Approval,
    })
}

impl RelayClient {
    /// Whether the relay offers push (§3.2). `false` while discovery has
    /// not succeeded.
    pub fn push_enabled(&self) -> bool {
        self.discovery().is_some_and(|d| d.features.push)
    }

    fn require_push(&self) -> Result<(), RelayError> {
        if self.push_enabled() {
            Ok(())
        } else {
            Err(RelayError::FeatureDisabled("push"))
        }
    }

    /// `push_register` (§13.1): store this device's push token on the
    /// relay, replacing any earlier one. Only for this device: the relay
    /// takes the device from the socket.
    pub async fn register_push(&self, registration: &PushRegistration) -> Result<(), RelayError> {
        self.require_push()?;
        self.push("push_register", registration.payload())
            .await
            .map(|_| ())
    }

    /// `push_register` with `"platform": null` (§13.1): stop waking this
    /// device.
    pub async fn unregister_push(&self) -> Result<(), RelayError> {
        self.require_push()?;
        self.push("push_register", json!({"platform": null}))
            .await
            .map(|_| ())
    }

    /// `push_wake` (§13.2): ask the relay to wake this account's other
    /// offline devices that registered for push. Carries nothing.
    pub async fn request_wake(&self) -> Result<(), RelayError> {
        self.require_push()?;
        self.push("push_wake", json!({})).await.map(|_| ())
    }
}

/// What the wake watcher calls. [`RelayClient`] in the app; a recorder in
/// tests.
// async_trait's expansion marks the boxed futures `#[must_use]`, which
// clippy flags as `double_must_use` (same as `crate::relay::http`).
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait WakeSink: Send + Sync + 'static {
    /// Whether wakes can be asked for at all (the relay offers push).
    fn push_enabled(&self) -> bool;
    async fn request_wake(&self) -> Result<(), RelayError>;
}

#[async_trait::async_trait]
impl WakeSink for RelayClient {
    fn push_enabled(&self) -> bool {
        RelayClient::push_enabled(self)
    }

    async fn request_wake(&self) -> Result<(), RelayError> {
        RelayClient::request_wake(self).await
    }
}

/// At most one wake request per `interval`.
#[derive(Debug)]
pub struct WakeThrottle {
    interval: Duration,
    last: Option<Instant>,
}

impl WakeThrottle {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            last: None,
        }
    }

    /// Whether a request may go out at `now`. It does not count until
    /// [`WakeThrottle::record`].
    pub fn ready(&self, now: Instant) -> bool {
        !matches!(self.last, Some(last) if now.saturating_duration_since(last) < self.interval)
    }

    /// Count a request made at `now`.
    pub fn record(&mut self, now: Instant) {
        self.last = Some(now);
    }

    /// [`WakeThrottle::ready`], and if so [`WakeThrottle::record`].
    pub fn allow(&mut self, now: Instant) -> bool {
        let ready = self.ready(now);
        if ready {
            self.record(now);
        }
        ready
    }
}

/// The running watcher; stops when dropped.
#[derive(Debug)]
pub struct WakeWatcher {
    task: JoinHandle<()>,
}

impl WakeWatcher {
    pub fn stop(&self) {
        self.task.abort();
    }
}

impl Drop for WakeWatcher {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Watch a host's event bus and ask for a wake whenever an agent starts
/// waiting for the user ([`wake_reason`]), at most once per `interval`.
/// Does nothing while the relay does not offer push. Errors (offline,
/// rate limited) are logged at debug and dropped: a wake is best effort.
pub fn run_wake_watcher(
    sink: Arc<dyn WakeSink>,
    events: broadcast::Receiver<Value>,
    interval: Duration,
) -> WakeWatcher {
    WakeWatcher {
        task: tokio::spawn(watch(sink, events, interval)),
    }
}

async fn watch(
    sink: Arc<dyn WakeSink>,
    mut events: broadcast::Receiver<Value>,
    interval: Duration,
) {
    let mut throttle = WakeThrottle::new(interval);
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let Some(reason) = wake_reason(&event) else {
            continue;
        };
        let now = Instant::now();
        if !sink.push_enabled() || !throttle.ready(now) {
            continue;
        }
        // Only a wake the relay took, or refused as over its limit, uses
        // the interval: after a failure (socket down, timeout) the next
        // prompt tries again.
        match sink.request_wake().await {
            Ok(()) => throttle.record(now),
            Err(error) => {
                if error.remote_code() == Some(&ErrorCode::RateLimited) {
                    throttle.record(now);
                }
                tracing::debug!(target: "claudette::relay", ?reason, %error, "push wake not requested");
            }
        }
    }
}
