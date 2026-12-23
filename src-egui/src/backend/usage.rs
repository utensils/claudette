//! Dashboard "Plan usage left" readings.
//!
//! Everything here runs on the worker runtime. Reads happen when the
//! dashboard mounts (honouring the same 5-minute caches) and when the
//! user presses refresh; never on a timer, since Codex and Antigravity
//! readings spawn their CLIs. The chat indicator in [`session`] shares
//! those caches and updates when a turn finishes.

pub(crate) mod session;

use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use claudette::agent::{CodexAppServerOptions, CodexAppServerSession, CodexRateLimitSnapshot};
use claudette::agent_backend::AgentBackendKind;
use claudette::usage::anthropic_oauth::{
    self, ClaudeCodeUsage, ExtraUsage, UsageCacheEntry, UsageLimit,
};
use claudette::usage::{UsageBucket, UsageSnapshot, antigravity_account, codex_account};
use tokio::sync::{Mutex, RwLock};

use super::{Event, Worker, with_db};

const ACCOUNT_USAGE_TTL_MS: i64 = 5 * 60 * 1000;

/// A reading older than this is shown as out of date.
pub const USAGE_STALE_MS: i64 = 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UsageProvider {
    Claude,
    Codex,
    Antigravity,
}

impl UsageProvider {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
        }
    }

    /// The localized name (`usage_provider_*`).
    pub fn label(self) -> &'static str {
        let key = match self {
            Self::Claude => "usage_provider_claude",
            Self::Codex => "usage_provider_codex",
            Self::Antigravity => "usage_provider_antigravity",
        };
        crate::i18n::t("settings", key)
    }

    /// "Nothing to report".
    pub fn unavailable(self) -> &'static str {
        let key = match self {
            Self::Claude => "usage_no_data",
            Self::Codex => "usage_codex_unavailable",
            Self::Antigravity => "usage_antigravity_unavailable",
        };
        crate::i18n::t("settings", key)
    }
}

/// What the Usage panel's provider card adds to the buckets: the plan
/// badge, a footnote and Claude's extra usage.
#[derive(Debug, Clone, Default)]
pub struct UsageMeta {
    /// Plan badge: `subscription_type` for Claude, `source_label` for the
    /// others when it differs from the provider name.
    pub plan: Option<String>,
    /// Claude's rate-limit tier, formatted.
    pub tier: Option<String>,
    /// The snapshot's one-line footnote.
    pub note: Option<String>,
    pub extra: Option<ExtraUsage>,
}

/// What one provider row shows on the usage strip.
#[derive(Debug, Clone)]
pub enum ProviderUsage {
    Reading,
    Message {
        text: String,
        /// Signed out: show the "Sign in" link.
        sign_in: bool,
        /// Reading again can help (the panel's Retry).
        retry: bool,
    },
    Ready {
        /// 0 when the reading predates this run (no age shown for it).
        fetched_at_ms: i64,
        buckets: Vec<UsageBucket>,
        meta: UsageMeta,
    },
}

/// The dashboard strip's state, owned by `AppState`.
#[derive(Debug, Clone, Default)]
pub struct UsageState {
    pub(crate) session: session::State,
    /// Providers in display order; Claude until the gate settings load.
    pub providers: Vec<UsageProvider>,
    pub readings: HashMap<UsageProvider, ProviderUsage>,
    /// Frame the strip was last painted on, to spot a dashboard remount.
    pub last_frame: Option<u64>,
    /// The local plan-usage overlay is open.
    pub open: bool,
    pub scroll_to_top: bool,
    /// The panel's "Usage by model" list.
    pub breakdown: super::metric_detail::BreakdownState,
}

impl UsageState {
    pub fn providers(&self) -> Vec<UsageProvider> {
        if self.providers.is_empty() {
            vec![UsageProvider::Claude]
        } else {
            self.providers.clone()
        }
    }

    pub fn reading(&self, p: UsageProvider) -> ProviderUsage {
        self.readings
            .get(&p)
            .cloned()
            .unwrap_or(ProviderUsage::Reading)
    }

    pub fn apply(&mut self, provider: UsageProvider, usage: ProviderUsage) {
        // A refresh keeps the last figures on screen
        // while the new read runs instead of flashing "Reading…".
        if matches!(usage, ProviderUsage::Reading)
            && matches!(
                self.readings.get(&provider),
                Some(ProviderUsage::Ready { .. })
            )
        {
            return;
        }
        if matches!(usage, ProviderUsage::Ready { .. }) {
            self.session.new_reading(provider);
        }
        self.readings.insert(provider, usage);
    }

    /// The oldest reading time across the visible providers.
    pub fn oldest_fetched_ms(&self) -> Option<i64> {
        self.providers()
            .iter()
            .filter_map(|p| match self.readings.get(p) {
                Some(ProviderUsage::Ready { fetched_at_ms, .. }) if *fetched_at_ms > 0 => {
                    Some(*fetched_at_ms)
                }
                _ => None,
            })
            .min()
    }
}

// ------------------------------------------------------------ pure helpers

/// Whole percent of a bounded bucket still available, 0..100.
pub fn percent_left(b: &UsageBucket) -> u32 {
    let used = b.utilization.clamp(0.0, 1.0);
    ((1.0 - used) * 100.0).round().max(0.0) as u32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageBand {
    Ok,
    Warn,
    Stop,
}

pub fn usage_band(pct_left: u32) -> UsageBand {
    if pct_left <= 15 {
        UsageBand::Stop
    } else if pct_left <= 40 {
        UsageBand::Warn
    } else {
        UsageBand::Ok
    }
}

/// The bounded window with the least left; ties keep provider order.
pub fn tightest_bucket(buckets: &[UsageBucket]) -> Option<&UsageBucket> {
    let mut best: Option<&UsageBucket> = None;
    for b in buckets.iter().filter(|b| b.is_bounded) {
        if best.is_none_or(|cur| b.utilization > cur.utilization) {
            best = Some(b);
        }
    }
    best
}

pub fn is_usage_stale(fetched_at_ms: i64, now_ms: i64) -> bool {
    fetched_at_ms > 0 && now_ms - fetched_at_ms > USAGE_STALE_MS
}

/// How old a reading is, localized.
pub fn reading_age_label(fetched_at_ms: i64, now_ms: i64) -> String {
    let sec = ((now_ms - fetched_at_ms) / 1000).max(0);
    if sec < 60 {
        return crate::i18n::t("settings", "usage_left_age_now").into();
    }
    let ago = |key, n: i64| crate::i18n::tf("settings", key, &[("n", &n)]);
    let min = sec / 60;
    if min < 60 {
        return ago("usage_left_age_minutes", min);
    }
    let hr = min / 60;
    if hr < 24 {
        return ago("usage_left_age_hours", hr);
    }
    ago("usage_left_age_days", hr / 24)
}

/// ISO string, or epoch seconds / milliseconds.
fn parse_reset_ms(v: &serde_json::Value) -> Option<i64> {
    match v {
        serde_json::Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.timestamp_millis()),
        serde_json::Value::Number(n) => {
            let n = n.as_f64()?;
            Some(if n < 1e12 { n * 1000.0 } else { n } as i64)
        }
        _ => None,
    }
}

/// "resets in 1h 23m" / "resets in 2d 5h" / "resetting now".
pub fn format_reset_in(resets_at: &serde_json::Value, now_ms: i64) -> Option<String> {
    let at = parse_reset_ms(resets_at)?;
    let diff_sec = (at - now_ms) as f64 / 1000.0;
    if diff_sec <= 0.0 {
        return Some(crate::i18n::t("modals", "usage_resetting_now").into());
    }
    let total_hours = (diff_sec / 3600.0).floor() as i64;
    let minutes = ((diff_sec % 3600.0) / 60.0).floor() as i64;
    let days = total_hours / 24;
    let hours = total_hours % 24;
    Some(if days > 0 {
        crate::i18n::tf(
            "modals",
            "usage_resets_in_dh",
            &[("days", &days), ("hours", &hours)],
        )
    } else if total_hours > 0 {
        crate::i18n::tf(
            "modals",
            "usage_resets_in_hm",
            &[("hours", &total_hours), ("minutes", &minutes)],
        )
    } else {
        crate::i18n::tf("modals", "usage_resets_in_m", &[("minutes", &minutes)])
    })
}

fn title_case(part: &str) -> String {
    part.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The Claude usage buckets, labelled from the
/// `settings` catalog (`usage_limit_*`, `usage_pct_used`).
pub fn claude_buckets(usage: &ClaudeCodeUsage, now_ms: i64) -> Vec<UsageBucket> {
    use crate::i18n::{t, tf};
    let u = &usage.usage;
    let mut rows: Vec<(String, String, Option<&UsageLimit>)> = vec![
        (
            "session_5h".into(),
            t("settings", "usage_limit_session").into(),
            u.five_hour.as_ref(),
        ),
        (
            "week_all".into(),
            t("settings", "usage_limit_week_all").into(),
            u.seven_day.as_ref(),
        ),
        (
            "week_sonnet".into(),
            t("settings", "usage_limit_week_sonnet").into(),
            u.seven_day_sonnet.as_ref(),
        ),
        (
            "week_opus".into(),
            t("settings", "usage_limit_week_opus").into(),
            u.seven_day_opus.as_ref(),
        ),
    ];
    for named in &u.other_limits {
        let (key, label) = if let Some(m) = named.key.strip_prefix("seven_day_") {
            (
                format!("week_{m}"),
                tf(
                    "settings",
                    "usage_limit_week_model",
                    &[("model", &title_case(m))],
                ),
            )
        } else if let Some(m) = named.key.strip_prefix("five_hour_") {
            (
                format!("session_5h_{m}"),
                tf(
                    "settings",
                    "usage_limit_session_model",
                    &[("model", &title_case(m))],
                ),
            )
        } else {
            (named.key.clone(), title_case(&named.key))
        };
        rows.push((key, label, Some(&named.limit)));
    }
    rows.into_iter()
        .filter_map(|(key, label, limit)| {
            let limit = limit?;
            let pct = limit.utilization.clamp(0.0, 100.0);
            Some(UsageBucket {
                key,
                label,
                utilization: (pct / 100.0) as f32,
                primary_text: tf(
                    "settings",
                    "usage_pct_used",
                    &[("pct", &(pct.floor() as i64))],
                ),
                secondary_text: format_reset_in(&limit.resets_at, now_ms),
                is_bounded: true,
                exhausted: limit.utilization >= 100.0,
            })
        })
        .collect()
}

/// `default_claude_max_20x` → `MAX 20X`.
pub fn format_tier(tier: &str) -> String {
    tier.replacen("default_claude_", "", 1)
        .replace('_', " ")
        .to_uppercase()
}

/// The Claude card's badge and extra usage.
pub fn claude_meta(usage: &ClaudeCodeUsage) -> UsageMeta {
    let has_plan = usage.subscription_type.is_some() || usage.rate_limit_tier.is_some();
    UsageMeta {
        plan: has_plan.then(|| {
            usage
                .subscription_type
                .clone()
                .unwrap_or_else(|| "Pro".into())
        }),
        tier: usage
            .rate_limit_tier
            .as_deref()
            .filter(|t| !t.is_empty())
            .map(format_tier),
        note: None,
        extra: usage.usage.extra_usage.clone(),
    }
}

/// Whether `error` is a Claude authentication failure.
pub fn is_claude_auth_error(error: &str) -> bool {
    if error.contains("ENV_AUTH:") {
        return false;
    }
    const PATTERNS: &[&str] = &[
        "api error: 401",
        "401 invalid authentication credentials",
        "invalid authentication credentials",
        "token refresh failed",
        "credentials not found",
        "not logged in",
        "please run /login",
        "run /login",
        "expired or been revoked",
        "run claude auth login",
        "failed to authenticate",
    ];
    let n = error.to_lowercase();
    PATTERNS.iter().any(|p| n.contains(p))
}

/// Tidy a Claude usage error for display.
pub fn clean_claude_error(error: &str) -> String {
    let mut s = error.trim();
    for prefix in ["Error:", "ENV_AUTH:"] {
        if s.as_bytes()
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
        {
            s = s[prefix.len()..].trim_start();
        }
    }
    s.to_string()
}

/// The providers to show, after the backend gate:
/// Claude always; Codex / Antigravity when their gate is on and a backend
/// of that kind is enabled. `backends_json` is `agent_backends_config`.
pub fn visible_providers(
    setting: impl Fn(&str) -> Option<String>,
    backends_json: Option<&str>,
) -> Vec<UsageProvider> {
    let promoted = setting("agent_backends_first_class_promoted").as_deref() == Some("true");
    let alt_on = !promoted || setting("alternative_backends_enabled").as_deref() != Some("false");
    let codex_gate = !promoted
        || setting("codex_enabled")
            .or_else(|| setting("experimental_codex_enabled"))
            .as_deref()
            != Some("false");
    let antigravity_gate = match setting("antigravity_enabled") {
        None => alt_on,
        Some(v) => v != "false",
    };
    // Built-in defaults (`builtin_codex_native` on, `builtin_antigravity`
    // off), overridden by stored entries.
    let mut codex_on = true;
    let mut antigravity_on = false;
    if let Some(entries) =
        backends_json.and_then(|j| serde_json::from_str::<Vec<serde_json::Value>>(j).ok())
    {
        for e in entries {
            let enabled = e.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
            match e.get("kind").and_then(|v| v.as_str()) {
                Some("codex_native") => codex_on = enabled,
                Some("antigravity") => antigravity_on = enabled,
                _ => {}
            }
        }
    }
    let mut out = vec![UsageProvider::Claude];
    if codex_gate && codex_on {
        out.push(UsageProvider::Codex);
    }
    if antigravity_gate && antigravity_on {
        out.push(UsageProvider::Antigravity);
    }
    out
}

// ---------------------------------------------------------------- worker

static CLAUDE_CACHE: LazyLock<RwLock<Option<UsageCacheEntry>>> =
    LazyLock::new(|| RwLock::new(None));
static UA_WARMED: AtomicBool = AtomicBool::new(false);
static ANTIGRAVITY_CACHE: LazyLock<RwLock<Option<(i64, UsageSnapshot)>>> =
    LazyLock::new(|| RwLock::new(None));
static CODEX_PROBE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
static CODEX_PROBED_AT: AtomicI64 = AtomicI64::new(0);
static CODEX_SNAPSHOT: LazyLock<RwLock<Option<CodexRateLimitSnapshot>>> =
    LazyLock::new(|| RwLock::new(None));
static CODEX_SEEDED: AtomicBool = AtomicBool::new(false);

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn emit(w: &Worker, provider: UsageProvider, usage: ProviderUsage) {
    w.emitter.emit(Event::Usage { provider, usage });
}

/// Read every visible provider. `force` bypasses the Codex and
/// Antigravity caches (the refresh button); Claude always honours its
/// 5-minute cache.
pub async fn load(w: &Worker, force: bool) {
    let providers = with_db(w, |db| {
        let setting = |k: &str| db.get_app_setting(k).ok().flatten();
        let json = setting("agent_backends_config");
        Ok(visible_providers(setting, json.as_deref()))
    })
    .await
    .unwrap_or_else(|_| vec![UsageProvider::Claude]);
    w.emitter.emit(Event::UsageProviders(providers.clone()));

    let mut tasks = Vec::new();
    for p in providers {
        let w = w.clone();
        tasks.push(tokio::spawn(async move {
            emit(&w, p, ProviderUsage::Reading);
            // Automated mounts in isolated/no-background windows must
            // never access the login keychain or start a provider CLI.
            let probe = force || crate::os::background::enabled();
            let usage = match p {
                UsageProvider::Claude => claude(probe).await,
                UsageProvider::Codex => codex(&w, force, probe).await,
                UsageProvider::Antigravity => {
                    account_usage(p, read_antigravity(force, probe).await)
                }
            };
            emit(&w, p, usage);
        }));
    }
    for t in tasks {
        let _ = t.await;
    }
}

async fn claude_usage() -> Result<ClaudeCodeUsage, String> {
    if !UA_WARMED.swap(true, Ordering::SeqCst) {
        // `claude --version` once, off the async threads.
        let _ = crate::backend::blocking(anthropic_oauth::warm_user_agent_cache_sync).await;
    }
    anthropic_oauth::get_usage(&CLAUDE_CACHE).await
}

async fn claude(probe: bool) -> ProviderUsage {
    let result = if probe {
        claude_usage().await
    } else {
        let cache = CLAUDE_CACHE.read().await;
        let Some(usage) = cache.as_ref().and_then(|c| c.last_usage.clone()) else {
            return account_usage(UsageProvider::Claude, None);
        };
        Ok(usage)
    };
    match result {
        Ok(usage) => {
            let buckets = claude_buckets(&usage, now_ms());
            let meta = claude_meta(&usage);
            // Extra usage alone still fills the panel's card.
            if buckets.is_empty() && meta.extra.is_none() {
                ProviderUsage::Message {
                    text: UsageProvider::Claude.unavailable().into(),
                    sign_in: false,
                    retry: false,
                }
            } else {
                ProviderUsage::Ready {
                    fetched_at_ms: usage.fetched_at as i64,
                    buckets,
                    meta,
                }
            }
        }
        Err(e) => claude_failure(&e),
    }
}

fn claude_failure(e: &str) -> ProviderUsage {
    ProviderUsage::Message {
        text: clean_claude_error(e),
        sign_in: is_claude_auth_error(e),
        // An environment credential is fixed outside the app.
        retry: !e.contains("ENV_AUTH:"),
    }
}

fn account_usage(provider: UsageProvider, snap: Option<UsageSnapshot>) -> ProviderUsage {
    match snap {
        Some(s) if !s.buckets.is_empty() => ProviderUsage::Ready {
            fetched_at_ms: s.fetched_at_ms,
            meta: UsageMeta {
                plan: (s.source_label != provider.label()).then(|| s.source_label.clone()),
                tier: None,
                note: s.note.clone(),
                extra: None,
            },
            buckets: s.buckets,
        },
        _ => ProviderUsage::Message {
            text: provider.unavailable().into(),
            sign_in: false,
            retry: false,
        },
    }
}

async fn read_codex(w: &Worker, force: bool, probe: bool) -> Option<CodexRateLimitSnapshot> {
    let _probe = CODEX_PROBE_LOCK.lock().await;
    if !CODEX_SEEDED.swap(true, Ordering::SeqCst) {
        // The last persisted snapshot, so a cold start has figures before
        // the probe answers.
        if let Ok(Some(seed)) = with_db(w, |db| {
            db.load_codex_rate_limits().map_err(|e| e.to_string())
        })
        .await
        {
            let mut cur = CODEX_SNAPSHOT.write().await;
            if cur.is_none() {
                *cur = Some(seed);
            }
        }
    }
    if probe {
        let now = now_ms();
        let probed_at = CODEX_PROBED_AT.load(Ordering::SeqCst);
        let needs_probe = if force {
            probed_at < now
        } else {
            now.saturating_sub(probed_at) >= ACCOUNT_USAGE_TTL_MS
        };
        if needs_probe && probe_codex(w).await {
            CODEX_PROBED_AT.store(now_ms(), Ordering::SeqCst);
        }
    }
    CODEX_SNAPSHOT.read().await.clone()
}

async fn codex(w: &Worker, force: bool, probe: bool) -> ProviderUsage {
    let snap = read_codex(w, force, probe).await.map(|s| {
        let mut u = codex_account::snapshot_from_rate_limits(
            AgentBackendKind::CodexNative,
            &s,
            "Codex",
            now_ms(),
        );
        u.fetched_at_ms = CODEX_PROBED_AT.load(Ordering::SeqCst);
        u
    });
    account_usage(UsageProvider::Codex, snap)
}

/// A short-lived probe-mode app-server that
/// reads `account/rateLimits`, stores and persists the result, and exits.
async fn probe_codex(w: &Worker) -> bool {
    let cwd = std::env::current_dir()
        .ok()
        .filter(|p| p.exists())
        .or_else(|| std::env::var_os("HOME").map(std::path::PathBuf::from))
        .unwrap_or_else(std::env::temp_dir);
    let session = match CodexAppServerSession::start_with_options(
        &cwd,
        env!("CARGO_PKG_VERSION"),
        CodexAppServerOptions {
            probe_mode: true,
            ..Default::default()
        },
    )
    .await
    {
        Ok(s) => s,
        Err(e) => {
            tracing::debug!(target: "claudette::usage", error = %e, "Codex usage probe failed to start");
            return false;
        }
    };
    let pid = session.pid();
    let outcome = session.read_rate_limits().await;
    if let Err(e) = claudette::agent::stop_agent_graceful(pid).await {
        tracing::debug!(target: "claudette::usage", pid, error = %e, "failed to stop Codex usage probe");
    }
    match outcome {
        Ok(resp) => {
            remember_codex(w, resp.rate_limits).await;
            true
        }
        Err(e) => {
            tracing::debug!(target: "claudette::usage", error = %e, "Codex usage probe RPC failed");
            false
        }
    }
}

async fn remember_codex(w: &Worker, snapshot: CodexRateLimitSnapshot) {
    *CODEX_SNAPSHOT.write().await = Some(snapshot.clone());
    let _ = with_db(w, move |db| {
        db.save_codex_rate_limits(&snapshot)
            .map_err(|e| e.to_string())
    })
    .await;
}

/// The app-server broadcasts changes on a separate channel. Do not keep
/// the agent session alive while waiting for the next notification.
pub(super) fn watch_codex(w: &Worker, session: &std::sync::Arc<claudette::agent::AgentSession>) {
    use claudette::agent::AgentSession;
    use tokio::sync::broadcast::error::RecvError;
    let AgentSession::CodexAppServer(server) = session.as_ref() else {
        return;
    };
    let mut updates = server.subscribe_rate_limits();
    let session = std::sync::Arc::downgrade(session);
    let w = w.clone();
    tokio::spawn(async move {
        if let Some(agent) = session.upgrade()
            && let AgentSession::CodexAppServer(codex) = agent.as_ref()
        {
            codex.seed_rate_limits().await;
        }
        loop {
            let snapshot = match updates.recv().await {
                Ok(v) => v,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            };
            {
                let _guard = CODEX_PROBE_LOCK.lock().await;
                remember_codex(&w, snapshot).await;
                CODEX_PROBED_AT.store(now_ms(), Ordering::SeqCst);
            }
            emit(&w, UsageProvider::Codex, codex(&w, false, false).await);
        }
    });
}

async fn read_antigravity(force: bool, probe: bool) -> Option<UsageSnapshot> {
    let now = now_ms();
    if !force
        && let Some((at, cached)) = ANTIGRAVITY_CACHE.read().await.as_ref()
        && now.saturating_sub(*at) < ACCOUNT_USAGE_TTL_MS
    {
        return Some(cached.clone());
    }
    if !probe {
        return None;
    }
    match antigravity_account::fetch_usage_snapshot(now).await {
        Ok(Some(s)) => {
            *ANTIGRAVITY_CACHE.write().await = Some((now, s.clone()));
            Some(s)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_environment_credential_error_offers_no_retry() {
        let retry = |e| match claude_failure(e) {
            ProviderUsage::Message { retry, .. } => retry,
            _ => unreachable!(),
        };
        assert!(!retry("ENV_AUTH: ANTHROPIC_API_KEY was rejected"));
        assert!(retry("request timed out"));
    }

    fn bucket(key: &str, util: f32, bounded: bool) -> UsageBucket {
        UsageBucket {
            key: key.into(),
            label: key.into(),
            utilization: util,
            primary_text: String::new(),
            secondary_text: None,
            is_bounded: bounded,
            exhausted: false,
        }
    }

    #[test]
    fn percent_left_and_bands() {
        assert_eq!(percent_left(&bucket("a", 0.08, true)), 92);
        assert_eq!(percent_left(&bucket("a", 1.4, true)), 0);
        assert_eq!(usage_band(92), UsageBand::Ok);
        assert_eq!(usage_band(41), UsageBand::Ok);
        assert_eq!(usage_band(40), UsageBand::Warn);
        assert_eq!(usage_band(16), UsageBand::Warn);
        assert_eq!(usage_band(15), UsageBand::Stop);
    }

    #[test]
    fn tightest_skips_unbounded_and_keeps_order_on_ties() {
        let b = vec![
            bucket("credits", 0.99, false),
            bucket("session", 0.5, true),
            bucket("week", 0.5, true),
        ];
        assert_eq!(tightest_bucket(&b).unwrap().key, "session");
        assert!(tightest_bucket(&[bucket("c", 0.9, false)]).is_none());
    }

    #[test]
    fn ages_and_staleness() {
        let now = 10_000_000_000;
        assert_eq!(reading_age_label(now - 30_000, now), "now");
        assert_eq!(reading_age_label(now - 5 * 60_000, now), "5m ago");
        assert_eq!(reading_age_label(now - 3 * 3_600_000, now), "3h ago");
        assert_eq!(reading_age_label(now - 50 * 3_600_000, now), "2d ago");
        assert!(!is_usage_stale(0, now));
        assert!(is_usage_stale(now - USAGE_STALE_MS - 1, now));
    }

    #[test]
    fn reset_countdown_formats() {
        let now = 1_700_000_000_000;
        let secs = serde_json::json!((now + 32 * 60_000 + 5_000) / 1000);
        assert_eq!(format_reset_in(&secs, now).unwrap(), "resets in 32m");
        let ms = serde_json::json!(now + 2 * 3_600_000 + 20 * 60_000);
        assert_eq!(format_reset_in(&ms, now).unwrap(), "resets in 2h 20m");
        let days = serde_json::json!(now + 53 * 3_600_000);
        assert_eq!(format_reset_in(&days, now).unwrap(), "resets in 2d 5h");
        assert_eq!(
            format_reset_in(&serde_json::json!(now - 1), now).unwrap(),
            "resetting now"
        );
        assert!(format_reset_in(&serde_json::Value::Null, now).is_none());

        crate::i18n::set_language("fr");
        let localized = format_reset_in(&days, now).unwrap();
        let args: &[(&str, &dyn std::fmt::Display)] = &[("days", &2), ("hours", &5)];
        assert_eq!(
            localized,
            crate::i18n::tf("modals", "usage_resets_in_dh", args)
        );
        assert_ne!(localized, "resets in 2d 5h");
        crate::i18n::set_language("en");
    }

    #[test]
    fn claude_buckets_cover_per_model_weekly_limits() {
        use claudette::usage::anthropic_oauth::{NamedUsageLimit, UsageData};
        let limit = |u: f64| UsageLimit {
            utilization: u,
            resets_at: serde_json::Value::Null,
        };
        let usage = ClaudeCodeUsage {
            subscription_type: Some("max".into()),
            rate_limit_tier: Some("default_claude_max_20x".into()),
            usage: UsageData {
                five_hour: Some(limit(12.6)),
                seven_day: Some(limit(40.0)),
                seven_day_sonnet: None,
                seven_day_opus: Some(limit(100.0)),
                extra_usage: None,
                other_limits: vec![NamedUsageLimit {
                    key: "seven_day_fable".into(),
                    limit: limit(5.0),
                }],
            },
            fetched_at: 1,
        };
        let b = claude_buckets(&usage, 0);
        let rows: Vec<(&str, &str, &str)> = b
            .iter()
            .map(|b| (b.key.as_str(), b.label.as_str(), b.primary_text.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("session_5h", "Current session", "12% used"),
                ("week_all", "Current week (all models)", "40% used"),
                ("week_opus", "Current week (Opus)", "100% used"),
                ("week_fable", "Current week (Fable)", "5% used"),
            ]
        );
        assert!(b[2].exhausted && !b[1].exhausted);
        let meta = claude_meta(&usage);
        assert_eq!(meta.plan.as_deref(), Some("max"));
        assert_eq!(meta.tier.as_deref(), Some("MAX 20X"));
    }

    #[test]
    fn auth_errors_classify() {
        assert!(is_claude_auth_error(
            "Claude Code credentials not found. Sign in with 'claude auth login'."
        ));
        assert!(!is_claude_auth_error("ENV_AUTH: not logged in"));
        assert!(!is_claude_auth_error("Usage API error (500): boom"));
        assert_eq!(clean_claude_error("Error: ENV_AUTH: x"), "x");
    }

    #[test]
    fn provider_visibility_follows_gates_and_backends() {
        let settings = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        use UsageProvider::*;
        // Fresh install: Codex built-in is on, Antigravity off.
        assert_eq!(visible_providers(settings(&[]), None), vec![Claude, Codex]);
        let json =
            r#"[{"kind":"antigravity","enabled":true},{"kind":"codex_native","enabled":true}]"#;
        assert_eq!(
            visible_providers(settings(&[]), Some(json)),
            vec![Claude, Codex, Antigravity]
        );
        let off = &[
            ("agent_backends_first_class_promoted", "true"),
            ("codex_enabled", "false"),
            ("antigravity_enabled", "false"),
        ];
        assert_eq!(visible_providers(settings(off), Some(json)), vec![Claude]);
    }

    #[test]
    fn usage_state_keeps_figures_during_refresh() {
        let mut s = UsageState::default();
        let ready = ProviderUsage::Ready {
            fetched_at_ms: 5,
            buckets: vec![],
            meta: UsageMeta::default(),
        };
        s.apply(UsageProvider::Claude, ready);
        s.apply(UsageProvider::Claude, ProviderUsage::Reading);
        assert!(matches!(
            s.reading(UsageProvider::Claude),
            ProviderUsage::Ready {
                fetched_at_ms: 5,
                ..
            }
        ));
        assert_eq!(s.oldest_fetched_ms(), Some(5));
        assert!(matches!(
            s.reading(UsageProvider::Codex),
            ProviderUsage::Reading
        ));
    }

    #[test]
    fn clean_claude_error_handles_multibyte_prefix_without_panicking() {
        assert_eq!(clean_claude_error("Error: bad token"), "bad token");
        assert_eq!(clean_claude_error("ENV_AUTH: expired"), "expired");
        assert_eq!(clean_claude_error("日本語エラー詳細"), "日本語エラー詳細");
    }
}
