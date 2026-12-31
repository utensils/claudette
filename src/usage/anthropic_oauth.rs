//! Anthropic OAuth Usage API source (Pro/Max subscription limits).
//!
//! This is the original 839-line `src-tauri/src/usage.rs`, moved into
//! the lib crate so the Tauri side can compose it with other usage
//! sources. It reads the OAuth credentials from the platform keychain /
//! credentials file and calls `https://api.anthropic.com/api/oauth/usage`.
//! It never refreshes or writes credentials: the `claude` CLI owns them.
//!
//! Requires a Pro/Max subscription token in the keychain. API-key-only
//! installs (CLAUDE_CODE_OAUTH_TOKEN) intentionally return
//! [`ENV_AUTH_ERROR`] — that token only has `user:inference` scope and
//! the usage endpoint requires the full OAuth scope set.

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

// ---------------------------------------------------------------------------
// Credential types (stored in macOS Keychain / Linux credentials file)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialFile {
    pub claude_ai_oauth: OAuthCredentials,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthCredentials {
    pub access_token: String,
    pub refresh_token: String,
    /// Expiry as unix milliseconds.
    pub expires_at: u64,
    pub subscription_type: Option<String>,
    pub rate_limit_tier: Option<String>,
}

// ---------------------------------------------------------------------------
// Usage API response types (returned to frontend)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageLimit {
    #[serde(alias = "used_percentage")]
    pub utilization: f64,
    pub resets_at: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtraUsage {
    pub is_enabled: bool,
    #[serde(default)]
    pub monthly_limit: Option<f64>,
    #[serde(default)]
    pub used_credits: Option<f64>,
    #[serde(default)]
    pub utilization: Option<f64>,
}

/// The usage API response. We accept unknown fields gracefully since the
/// API shape is not officially documented and may contain extra fields.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UsageData {
    #[serde(default)]
    pub five_hour: Option<UsageLimit>,
    #[serde(default)]
    pub seven_day: Option<UsageLimit>,
    #[serde(default)]
    pub seven_day_sonnet: Option<UsageLimit>,
    #[serde(default)]
    pub seven_day_opus: Option<UsageLimit>,
    #[serde(default)]
    pub extra_usage: Option<ExtraUsage>,
    /// Limit buckets the API returned that we don't model by name, such as
    /// a per-model weekly limit (`seven_day_fable`). Sorted by key. Filled by
    /// [`UsageData::from_api_value`]; the API itself never sends this key.
    #[serde(default)]
    pub other_limits: Vec<NamedUsageLimit>,
}

/// A usage limit bucket keyed by the API field it came from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamedUsageLimit {
    pub key: String,
    #[serde(flatten)]
    pub limit: UsageLimit,
}

/// Top-level response keys handled by named [`UsageData`] fields, or
/// parsed separately (`limits`).
const KNOWN_USAGE_KEYS: &[&str] = &[
    "five_hour",
    "seven_day",
    "seven_day_sonnet",
    "seven_day_opus",
    "extra_usage",
    "other_limits",
    "limits",
];

/// Top-level keys the API has used for the weekly Fable limit, stored under
/// one canonical key so the same limit never shows twice. The rate-limit
/// reset API calls the Fable limit `seven_day_overage_included`.
const FABLE_WEEKLY_ALIASES: &[&str] = &[
    "fable_weekly",
    "fable_seven_day",
    "seven_day_overage_included",
];

/// One entry of the response's `limits` array, the shape the API uses for
/// model-scoped limits such as weekly Fable:
/// `{"kind": "weekly_scoped", "percent": 31, "resets_at": "…",
///   "scope": {"model": {"display_name": "Fable"}}}`.
#[derive(Deserialize)]
struct ScopedLimitEntry {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    percent: Option<f64>,
    #[serde(default)]
    resets_at: serde_json::Value,
    #[serde(default)]
    scope: Option<ScopedLimitScope>,
}

#[derive(Deserialize)]
struct ScopedLimitScope {
    #[serde(default)]
    model: Option<ScopedLimitModel>,
}

#[derive(Deserialize)]
struct ScopedLimitModel {
    #[serde(default)]
    display_name: Option<String>,
}

/// Canonical key for a `limits` entry: `weekly_scoped` + model "Fable" ->
/// `seven_day_fable`, `session_scoped` -> `five_hour_<model>`.
fn scoped_limit_key(entry: &ScopedLimitEntry) -> Option<String> {
    let model = entry
        .scope
        .as_ref()?
        .model
        .as_ref()?
        .display_name
        .as_deref()?
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("_");
    if model.is_empty() {
        return None;
    }
    let prefix = match entry.kind.as_deref()? {
        "weekly_scoped" => "seven_day",
        "session_scoped" | "five_hour_scoped" => "five_hour",
        _ => return None,
    };
    Some(format!("{prefix}_{model}"))
}

impl UsageData {
    /// Parse the usage API response. Known buckets land in their named
    /// fields. Model-scoped limits (the `limits` array, then any other
    /// top-level value shaped like a limit, `{utilization, resets_at}`) go
    /// in `other_limits`, so a new per-model bucket shows up without a code
    /// change. When the same limit appears in more than one place, the
    /// `limits` array wins.
    pub fn from_api_value(raw: serde_json::Value) -> Result<Self, serde_json::Error> {
        let mut data: UsageData = serde_json::from_value(raw.clone())?;
        data.other_limits.clear();
        let serde_json::Value::Object(map) = raw else {
            return Ok(data);
        };
        let mut found: std::collections::BTreeMap<String, UsageLimit> = Default::default();

        if let Some(serde_json::Value::Array(entries)) = map.get("limits") {
            for value in entries {
                let Ok(entry) = serde_json::from_value::<ScopedLimitEntry>(value.clone()) else {
                    continue;
                };
                let (Some(key), Some(percent)) = (scoped_limit_key(&entry), entry.percent) else {
                    continue;
                };
                if !percent.is_finite() {
                    continue;
                }
                found.entry(key).or_insert(UsageLimit {
                    utilization: percent,
                    resets_at: entry.resets_at,
                });
            }
        }

        for (key, value) in map {
            if KNOWN_USAGE_KEYS.contains(&key.as_str()) || value.is_null() {
                continue;
            }
            let Ok(limit) = serde_json::from_value::<UsageLimit>(value) else {
                continue;
            };
            let key = if FABLE_WEEKLY_ALIASES.contains(&key.as_str()) {
                "seven_day_fable".to_string()
            } else {
                key
            };
            found.entry(key).or_insert(limit);
        }

        data.other_limits = found
            .into_iter()
            .map(|(key, limit)| NamedUsageLimit { key, limit })
            .collect();
        Ok(data)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ClaudeCodeUsage {
    pub subscription_type: Option<String>,
    pub rate_limit_tier: Option<String>,
    pub usage: UsageData,
    pub fetched_at: u64,
}

// ---------------------------------------------------------------------------
// In-memory cache
// ---------------------------------------------------------------------------

pub struct UsageCacheEntry {
    pub access_token: String,
    /// Kept for potential future token refresh from cache.
    #[allow(dead_code)]
    pub refresh_token: String,
    pub token_expires_at: u64,
    pub subscription_type: Option<String>,
    pub rate_limit_tier: Option<String>,
    /// Cached usage response to avoid hammering the API.
    pub last_usage: Option<ClaudeCodeUsage>,
    /// When the usage was last fetched (unix millis).
    pub last_usage_fetched_at: u64,
}

/// Cache TTL for successful usage data (5 minutes).
const USAGE_CACHE_TTL_MS: u64 = 5 * 60 * 1000;

/// Backoff after a failed fetch (2 minutes). Short enough to recover
/// quickly once a rate limit clears, long enough to avoid hammering.
const USAGE_ERROR_BACKOFF_MS: u64 = 2 * 60 * 1000;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
pub(super) const ANTHROPIC_BETA: &str = "oauth-2025-04-20";

pub(super) fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Cached Claude Code User-Agent string (e.g. `claude-code/2.1.104`).
/// Pre-warmed at app startup via `warm_user_agent_cache()` so the first
/// usage API call doesn't block the async runtime with a sync subprocess.
static USER_AGENT_CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Pre-warm the User-Agent cache at startup. Uses `std::process::Command`
/// (sync) and is intended to run on a background `std::thread`, not tokio,
/// since the tokio runtime may not be available during Tauri's `setup()`.
///
/// Goes through `crate::agent::resolve_claude_path_blocking` instead of
/// a bare `Command::new("claude")` so npm-installed Windows shims
/// (`claude.cmd` / `claude.ps1`) and the official installer paths under
/// `%LOCALAPPDATA%` are honoured. Without the resolver the warm step
/// silently no-ops on those installs and every later usage call pays the
/// full UA detection cost on the first hit.
pub fn warm_user_agent_cache_sync() {
    let claude_path = crate::agent::resolve_claude_path_blocking();
    let output = crate::process::std_command(&claude_path)
        .arg("--version")
        .env("PATH", crate::env::enriched_path())
        .output();
    let ua = match output {
        Ok(o) if o.status.success() => {
            let raw = String::from_utf8_lossy(&o.stdout);
            let version = raw.split_whitespace().next().unwrap_or("0.0.0");
            format!("claude-code/{version}")
        }
        _ => "claude-code/0.0.0".to_string(),
    };
    let _ = USER_AGENT_CACHE.set(ua);
}

pub(super) fn claude_code_user_agent() -> String {
    USER_AGENT_CACHE
        .get()
        .cloned()
        .unwrap_or_else(|| "claude-code/0.0.0".to_string())
}

// ---------------------------------------------------------------------------
// Credential reading (platform-specific)
// ---------------------------------------------------------------------------

/// Sentinel error prefix returned when Claude Code is using env-var auth
/// (CLAUDE_CODE_OAUTH_TOKEN) instead of keychain. The usage API requires
/// full OAuth scopes that env-var tokens don't have.
const ENV_AUTH_ERROR: &str = "ENV_AUTH:";

/// Returned when the stored Claude Code access token has expired. Worded
/// to stay clear of the frontend's auth-error patterns: the login is fine,
/// the CLI just hasn't renewed it yet.
const TOKEN_EXPIRED_ERROR: &str = "Claude Code's access token has expired. \
     Usage updates after your next Claude Code turn renews it.";

/// The keychain entry holding the login for `config_dir`. Claude Code keeps
/// the default config dir's login under a fixed name and appends a hash of
/// the path when `CLAUDE_CONFIG_DIR` is set.
#[cfg(any(target_os = "macos", test))]
fn keychain_service(config_dir: Option<&std::path::Path>) -> String {
    use sha2::{Digest, Sha256};
    const SERVICE: &str = "Claude Code-credentials";
    match config_dir {
        None => SERVICE.to_string(),
        Some(dir) => {
            let hash = Sha256::digest(dir.to_string_lossy().as_bytes());
            format!("{SERVICE}-{}", hex::encode(&hash[..4]))
        }
    }
}

async fn read_credentials_platform() -> Result<CredentialFile, String> {
    read_credentials(None).await
}

/// The stored Claude Code login for `config_dir`, or the default one.
#[cfg(target_os = "macos")]
pub(super) async fn read_credentials(
    config_dir: Option<&std::path::Path>,
) -> Result<CredentialFile, String> {
    // Claude Code stores credentials under $USER, not a fixed account name.
    let user = std::env::var("USER").unwrap_or_else(|_| "root".to_string());
    let output = crate::process::command("security")
        .args([
            "find-generic-password",
            "-s",
            &keychain_service(config_dir),
            "-a",
            &user,
            "-w",
        ])
        .output()
        .await
        .map_err(|e| format!("Failed to run security command: {e}"))?;

    if !output.status.success() {
        // No keychain entry — check if they're using env-var auth instead.
        if std::env::var("CLAUDE_CODE_OAUTH_TOKEN").is_ok() {
            return Err(format!(
                "{ENV_AUTH_ERROR}Claude Code is using environment variable authentication. \
                 Usage tracking requires a standard login. Run 'claude auth login' to enable."
            ));
        }
        return Err("Claude Code credentials not found. Sign in with 'claude auth login'.".into());
    }

    let json = String::from_utf8(output.stdout)
        .map_err(|e| format!("Invalid UTF-8 in credentials: {e}"))?;

    serde_json::from_str(&json).map_err(|e| format!("Failed to parse credentials: {e}"))
}

/// The stored Claude Code login for `config_dir`, or the default one.
#[cfg(not(target_os = "macos"))]
pub(super) async fn read_credentials(
    config_dir: Option<&std::path::Path>,
) -> Result<CredentialFile, String> {
    let dir = match config_dir {
        Some(dir) => dir.to_path_buf(),
        None => dirs::home_dir()
            .ok_or("Cannot determine home directory")?
            .join(".claude"),
    };
    let path = dir.join(".credentials.json");

    let content = tokio::fs::read_to_string(&path).await.map_err(|e| {
        if std::env::var("CLAUDE_CODE_OAUTH_TOKEN").is_ok() {
            return format!(
                "{ENV_AUTH_ERROR}Claude Code is using environment variable authentication. \
                 Usage tracking requires a standard login. Run 'claude auth login' to enable."
            );
        }
        format!(
            "Failed to read Claude Code credentials at {}: {e}",
            path.display()
        )
    })?;

    serde_json::from_str(&content).map_err(|e| format!("Failed to parse credentials: {e}"))
}

/// The access token, unless it has expired. An expired token is reported,
/// not refreshed: see [`resolve_token`].
pub(super) fn unexpired_access_token(credentials: &CredentialFile) -> Result<String, String> {
    let oauth = &credentials.claude_ai_oauth;
    if oauth.expires_at <= now_millis() + 60_000 {
        return Err("Claude Code's login needs renewing. Your next Claude turn does that.".into());
    }
    Ok(oauth.access_token.clone())
}

// ---------------------------------------------------------------------------
// Shared HTTP client (reuse connections across requests)
// ---------------------------------------------------------------------------

pub(super) fn http_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(reqwest::Client::new)
}

// ---------------------------------------------------------------------------
// Usage API fetch
// ---------------------------------------------------------------------------

async fn fetch_usage(url: &str, access_token: &str) -> Result<UsageData, String> {
    let client = http_client();
    let resp = client
        .get(url)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("anthropic-beta", ANTHROPIC_BETA)
        .header("Content-Type", "application/json")
        .header("User-Agent", claude_code_user_agent())
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("Usage API request failed: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("Usage API error ({status}): {body}"));
    }

    let body = resp
        .text()
        .await
        .map_err(|e| format!("Failed to read usage response: {e}"))?;

    // Parse permissively: named buckets plus any other limit-shaped field;
    // everything else is ignored.
    let raw: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("Usage API returned invalid JSON: {e}"))?;

    if let serde_json::Value::Object(ref map) = raw {
        // Key names only: enough to spot a new limit bucket the parser misses.
        let keys: Vec<&str> = map.keys().map(String::as_str).collect();
        tracing::debug!(target: "claudette::usage", ?keys, "usage API response keys");
    }
    UsageData::from_api_value(raw).map_err(|e| format!("Failed to parse usage data: {e}"))
}

// ---------------------------------------------------------------------------
// High-level: resolve a valid access token
// ---------------------------------------------------------------------------

/// Resolve an access token, trying in order:
/// 1. In-memory cache (if token not expired)
/// 2. Platform keychain / credentials file (error if expired; see below)
///
/// Note: CLAUDE_CODE_OAUTH_TOKEN env var is intentionally NOT used here.
/// Those tokens only have `user:inference` scope and cannot access the
/// usage API which requires full OAuth scopes.
async fn resolve_token(
    cache: &RwLock<Option<UsageCacheEntry>>,
    credentials: CredentialRead,
) -> Result<(String, Option<String>, Option<String>), String> {
    let now = now_millis();

    // 1. Check cache — return if token is still valid.
    {
        let cached = cache.read().await;
        if let Some(entry) = cached.as_ref()
            && entry.token_expires_at > now + 60_000
        {
            return Ok((
                entry.access_token.clone(),
                entry.subscription_type.clone(),
                entry.rate_limit_tier.clone(),
            ));
        }
    }

    // 2. Read from platform keychain / credentials file, if allowed.
    if credentials == CredentialRead::CacheOnly {
        return Err(CREDENTIALS_NOT_LOADED_ERROR.to_string());
    }
    let creds = read_credentials_platform().await?;
    let oauth = &creds.claude_ai_oauth;

    // An expired token is reported, not refreshed. Claudette never writes
    // credentials back, so refreshing here would leave the `claude` CLI
    // holding a refresh token the server may already have rotated out,
    // signing it out. The CLI renews the token on its next run.
    if oauth.expires_at <= now + 60_000 {
        return Err(TOKEN_EXPIRED_ERROR.to_string());
    }
    let (token, rt, expires) = (
        oauth.access_token.clone(),
        oauth.refresh_token.clone(),
        oauth.expires_at,
    );

    let sub_type = oauth.subscription_type.clone();
    let tier = oauth.rate_limit_tier.clone();

    let mut w = cache.write().await;
    let (prev_usage, prev_fetched) = w
        .as_ref()
        .map(|e| (e.last_usage.clone(), e.last_usage_fetched_at))
        .unwrap_or((None, 0));
    *w = Some(UsageCacheEntry {
        access_token: token.clone(),
        refresh_token: rt,
        token_expires_at: expires,
        subscription_type: sub_type.clone(),
        rate_limit_tier: tier.clone(),
        last_usage: prev_usage,
        last_usage_fetched_at: prev_fetched,
    });

    Ok((token, sub_type, tier))
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Where [`get_usage_with`] may look for the OAuth access token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialRead {
    /// The in-memory cache, then the platform keychain / credentials file
    /// (the desktop's own panels).
    CacheThenPlatform,
    /// Only a token already in the in-memory cache. Never touches the
    /// keychain or the credentials file, so it can't raise a prompt on
    /// the host or start a sign-in (remote callers). It is not
    /// network-free: with a cached token and usage past its TTL it calls
    /// the usage API, and a 401 there clears the cached token.
    CacheOnly,
}

/// Returned by [`CredentialRead::CacheOnly`] when no token is cached yet.
pub const CREDENTIALS_NOT_LOADED_ERROR: &str =
    "Claude usage has not been loaded on this machine yet.";

pub async fn get_usage(cache: &RwLock<Option<UsageCacheEntry>>) -> Result<ClaudeCodeUsage, String> {
    get_usage_with(cache, CredentialRead::CacheThenPlatform).await
}

/// [`get_usage`] with an explicit credential policy. Same caching, TTLs
/// and error backoff either way.
pub async fn get_usage_with(
    cache: &RwLock<Option<UsageCacheEntry>>,
    credentials: CredentialRead,
) -> Result<ClaudeCodeUsage, String> {
    get_usage_from(cache, credentials, USAGE_URL).await
}

/// [`get_usage_with`] against `url`, so tests can point it at a local
/// fake server.
async fn get_usage_from(
    cache: &RwLock<Option<UsageCacheEntry>>,
    credentials: CredentialRead,
    url: &str,
) -> Result<ClaudeCodeUsage, String> {
    let now = now_millis();

    // Return cached data or respect error backoff.
    {
        let cached = cache.read().await;
        if let Some(entry) = cached.as_ref()
            && entry.last_usage_fetched_at > 0
        {
            let age = now.saturating_sub(entry.last_usage_fetched_at);
            if let Some(ref usage) = entry.last_usage {
                // Have data — use success TTL (5 minutes).
                if age < USAGE_CACHE_TTL_MS {
                    return Ok(usage.clone());
                }
            } else {
                // No data (previous fetch failed) — use 2-minute backoff.
                if age < USAGE_ERROR_BACKOFF_MS {
                    return Err("Usage data temporarily unavailable. Try again later.".into());
                }
            }
        }
    }

    let (access_token, sub_type, tier) = resolve_token(cache, credentials).await?;

    match fetch_usage(url, &access_token).await {
        Ok(usage_data) => {
            let result = ClaudeCodeUsage {
                subscription_type: sub_type,
                rate_limit_tier: tier,
                usage: usage_data,
                fetched_at: now,
            };
            let mut w = cache.write().await;
            if let Some(entry) = w.as_mut() {
                entry.last_usage = Some(result.clone());
                entry.last_usage_fetched_at = now;
            }
            Ok(result)
        }
        Err(e) => {
            // On 401, invalidate token cache so next call re-resolves.
            if e.contains("401") {
                let mut w = cache.write().await;
                *w = None;
                return Err(e);
            }

            // For all other errors (429, 5xx, timeout, network):
            // 1. Stamp fetch time so error backoff prevents hammering
            // 2. Return stale cached data if available (better than blank)
            let mut w = cache.write().await;
            if let Some(entry) = w.as_mut() {
                entry.last_usage_fetched_at = now;
                if let Some(ref usage) = entry.last_usage {
                    return Ok(usage.clone());
                }
            }
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// Multi-provider snapshot adapter
// ---------------------------------------------------------------------------

/// Map the Anthropic OAuth usage shape onto the unified
/// [`UsageSnapshot`](super::UsageSnapshot) the dispatcher hands to the
/// frontend. Keeps the indicator UI shape-agnostic so the same React
/// component renders Anthropic subscription buckets and local token
/// aggregates side by side.
pub fn snapshot_from_usage(
    usage: &ClaudeCodeUsage,
    provider_kind: crate::agent_backend::AgentBackendKind,
    fetched_at_ms: i64,
) -> super::UsageSnapshot {
    use super::{UsageBucket, UsageSnapshot};

    fn bucket(
        key: &str,
        label: &str,
        limit: &UsageLimit,
        secondary: Option<String>,
    ) -> UsageBucket {
        let pct = (limit.utilization / 100.0).clamp(0.0, 1.0) as f32;
        UsageBucket {
            key: key.to_string(),
            label: label.to_string(),
            utilization: pct,
            primary_text: format!("{}%", limit.utilization.floor() as i64),
            secondary_text: secondary,
            is_bounded: true,
            exhausted: limit.utilization >= 100.0,
        }
    }

    let mut buckets = Vec::new();
    if let Some(ref b) = usage.usage.five_hour {
        buckets.push(bucket("session_5h", "Session (5h)", b, None));
    }
    if let Some(ref b) = usage.usage.seven_day {
        buckets.push(bucket("week_all", "Week (all)", b, None));
    }
    if let Some(ref b) = usage.usage.seven_day_sonnet {
        buckets.push(bucket("week_sonnet", "Week (Sonnet)", b, None));
    }
    if let Some(ref b) = usage.usage.seven_day_opus {
        buckets.push(bucket("week_opus", "Week (Opus)", b, None));
    }
    for named in &usage.usage.other_limits {
        let (key, label) = other_limit_key_and_label(&named.key);
        buckets.push(bucket(&key, &label, &named.limit, None));
    }

    let source_label = usage
        .subscription_type
        .as_deref()
        .map(|t| {
            let mut chars = t.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::from("Anthropic"),
            }
        })
        .unwrap_or_else(|| String::from("Anthropic"));

    UsageSnapshot {
        provider_kind,
        source_label,
        buckets,
        note: Some(String::from(
            "Burn-rate weighted: the indicator surfaces whichever limit you'll hit first at your current pace.",
        )),
        fetched_at_ms,
    }
}

/// Bucket key and English label for an unmodelled API limit field:
/// `seven_day_fable` -> (`week_fable`, `Week (Fable)`),
/// `five_hour_fable` -> (`session_5h_fable`, `Session (5h, Fable)`).
pub(crate) fn other_limit_key_and_label(api_key: &str) -> (String, String) {
    fn title(part: &str) -> String {
        part.split('_')
            .filter(|w| !w.is_empty())
            .map(|w| {
                let mut c = w.chars();
                match c.next() {
                    Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
    if let Some(rest) = api_key.strip_prefix("seven_day_") {
        (format!("week_{rest}"), format!("Week ({})", title(rest)))
    } else if let Some(rest) = api_key.strip_prefix("five_hour_") {
        (
            format!("session_5h_{rest}"),
            format!("Session (5h, {})", title(rest)),
        )
    } else {
        (api_key.to_string(), title(api_key))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    // -- Credential parsing --------------------------------------------------

    #[test]
    fn parse_credential_file() {
        let json = r#"{
            "claudeAiOauth": {
                "accessToken": "sk-ant-oat01-test",
                "refreshToken": "sk-ant-ort01-test",
                "expiresAt": 1769163729172,
                "scopes": ["user:inference", "user:profile"],
                "subscriptionType": "max",
                "rateLimitTier": "default_claude_max_20x"
            }
        }"#;
        let creds: CredentialFile = serde_json::from_str(json).unwrap();
        assert_eq!(creds.claude_ai_oauth.access_token, "sk-ant-oat01-test");
        assert_eq!(creds.claude_ai_oauth.refresh_token, "sk-ant-ort01-test");
        assert_eq!(creds.claude_ai_oauth.expires_at, 1769163729172);
        assert_eq!(
            creds.claude_ai_oauth.subscription_type.as_deref(),
            Some("max")
        );
        assert_eq!(
            creds.claude_ai_oauth.rate_limit_tier.as_deref(),
            Some("default_claude_max_20x")
        );
    }

    #[test]
    fn parse_credential_file_minimal() {
        // subscription_type and rate_limit_tier are optional.
        let json = r#"{
            "claudeAiOauth": {
                "accessToken": "tok",
                "refreshToken": "ref",
                "expiresAt": 0
            }
        }"#;
        let creds: CredentialFile = serde_json::from_str(json).unwrap();
        assert_eq!(creds.claude_ai_oauth.subscription_type, None);
        assert_eq!(creds.claude_ai_oauth.rate_limit_tier, None);
    }

    #[test]
    fn only_an_unexpired_token_is_handed_out() {
        let login = |expires_at: u64| -> CredentialFile {
            serde_json::from_value(serde_json::json!({"claudeAiOauth": {
                "accessToken": "tok", "refreshToken": "ref", "expiresAt": expires_at
            }}))
            .unwrap()
        };
        let now = now_millis();
        assert_eq!(
            unexpired_access_token(&login(now + 3_600_000)).unwrap(),
            "tok"
        );
        // About to expire counts as expired.
        for expires_at in [0, now, now + 30_000] {
            let err = unexpired_access_token(&login(expires_at)).unwrap_err();
            assert!(err.contains("needs renewing"), "{err}");
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn reads_the_login_of_the_given_config_dir() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".credentials.json");
        std::fs::write(
            &file,
            r#"{"claudeAiOauth":{"accessToken":"extra","refreshToken":"r","expiresAt":1}}"#,
        )
        .unwrap();
        let login = read_credentials(Some(dir.path())).await.unwrap();
        assert_eq!(login.claude_ai_oauth.access_token, "extra");

        std::fs::write(&file, "not json").unwrap();
        let err = read_credentials(Some(dir.path())).await.unwrap_err();
        assert!(err.contains("Failed to parse credentials"), "{err}");
    }

    // -- Usage data parsing --------------------------------------------------

    #[test]
    fn parse_usage_with_iso_timestamps() {
        let json = r#"{
            "five_hour": {
                "utilization": 42.5,
                "resets_at": "2026-04-13T17:59:59.859408+00:00"
            },
            "seven_day": {
                "utilization": 15.3,
                "resets_at": "2026-04-19T00:00:00+00:00"
            }
        }"#;
        let data: UsageData = serde_json::from_str(json).unwrap();
        let five = data.five_hour.unwrap();
        assert!((five.utilization - 42.5).abs() < f64::EPSILON);
        assert_eq!(
            five.resets_at.as_str().unwrap(),
            "2026-04-13T17:59:59.859408+00:00"
        );
        assert!(data.seven_day.is_some());
        assert!(data.seven_day_sonnet.is_none());
        assert!(data.seven_day_opus.is_none());
        assert!(data.extra_usage.is_none());
    }

    #[test]
    fn parse_usage_with_numeric_timestamps() {
        let json = r#"{
            "five_hour": {
                "utilization": 10.0,
                "resets_at": 1681234567
            }
        }"#;
        let data: UsageData = serde_json::from_str(json).unwrap();
        let five = data.five_hour.unwrap();
        assert_eq!(five.resets_at.as_f64().unwrap() as u64, 1681234567);
    }

    #[test]
    fn parse_usage_with_extra_usage() {
        let json = r#"{
            "five_hour": {
                "utilization": 0.0,
                "resets_at": "2026-04-13T18:00:00Z"
            },
            "extra_usage": {
                "is_enabled": true,
                "monthly_limit": 10000,
                "used_credits": 1234,
                "utilization": 12.34
            }
        }"#;
        let data: UsageData = serde_json::from_str(json).unwrap();
        let extra = data.extra_usage.unwrap();
        assert!(extra.is_enabled);
        assert_eq!(extra.monthly_limit, Some(10000.0));
        assert_eq!(extra.used_credits, Some(1234.0));
        assert!((extra.utilization.unwrap() - 12.34).abs() < f64::EPSILON);
    }

    #[test]
    fn parse_usage_with_extra_usage_unlimited() {
        let json = r#"{
            "extra_usage": {
                "is_enabled": true,
                "monthly_limit": null,
                "used_credits": 500,
                "utilization": null
            }
        }"#;
        let data: UsageData = serde_json::from_str(json).unwrap();
        let extra = data.extra_usage.unwrap();
        assert!(extra.is_enabled);
        assert_eq!(extra.monthly_limit, None);
        assert_eq!(extra.used_credits, Some(500.0));
        assert_eq!(extra.utilization, None);
    }

    #[test]
    fn parse_usage_ignores_unknown_fields() {
        // The API may include fields we don't model (e.g. seven_day_oauth_apps).
        let json = r#"{
            "five_hour": {
                "utilization": 5.0,
                "resets_at": "2026-04-13T18:00:00Z"
            },
            "seven_day_oauth_apps": {
                "utilization": 1.0,
                "resets_at": "2026-04-19T00:00:00Z"
            },
            "some_future_field": "whatever"
        }"#;
        let raw: serde_json::Value = serde_json::from_str(json).unwrap();
        let data = UsageData::from_api_value(raw).unwrap();
        assert!(data.five_hour.is_some());
        // Limit-shaped unknown fields are kept; anything else is dropped.
        assert_eq!(data.other_limits.len(), 1);
        assert_eq!(data.other_limits[0].key, "seven_day_oauth_apps");
    }

    #[test]
    fn parse_usage_keeps_unmodelled_model_buckets() {
        let json = r#"{
            "seven_day": {"utilization": 64.0, "resets_at": "2026-12-09T02:00:00Z"},
            "seven_day_fable": {"utilization": 31.0, "resets_at": "2026-12-09T02:00:00Z"},
            "seven_day_cowork": null,
            "five_hour_fable": {"utilization": 7.0, "resets_at": null},
            "not_a_limit": {"foo": 1},
            "extra_usage": {"is_enabled": false}
        }"#;
        let raw: serde_json::Value = serde_json::from_str(json).unwrap();
        let data = UsageData::from_api_value(raw).unwrap();
        let keys: Vec<&str> = data.other_limits.iter().map(|l| l.key.as_str()).collect();
        assert_eq!(keys, ["five_hour_fable", "seven_day_fable"]);
        assert!((data.other_limits[1].limit.utilization - 31.0).abs() < f64::EPSILON);
        assert!(data.extra_usage.is_some());
    }

    #[test]
    fn parse_usage_reads_scoped_fable_limit_from_limits_array() {
        // The shape Orca reads the weekly Fable limit from.
        let json = r#"{
            "five_hour": null,
            "seven_day": {"utilization": 65.0, "resets_at": "2026-12-09T02:00:00Z"},
            "seven_day_overage_included": {"utilization": 12.0, "resets_at": null},
            "limits": [
                {"kind": "weekly", "percent": 65},
                {"kind": "weekly_scoped", "percent": 31.5, "resets_at": "2026-12-09T02:00:00Z",
                 "is_active": true, "scope": {"model": {"display_name": "Fable"}}},
                {"kind": "weekly_scoped", "percent": 4, "scope": {"model": null}},
                {"kind": "weekly_scoped", "scope": {"model": {"display_name": "Opus"}}}
            ]
        }"#;
        let raw: serde_json::Value = serde_json::from_str(json).unwrap();
        let data = UsageData::from_api_value(raw).unwrap();
        assert_eq!(data.other_limits.len(), 1, "{:?}", data.other_limits);
        assert_eq!(data.other_limits[0].key, "seven_day_fable");
        // The `limits` entry wins over the top-level alias.
        assert!((data.other_limits[0].limit.utilization - 31.5).abs() < f64::EPSILON);
        assert_eq!(
            data.other_limits[0].limit.resets_at,
            serde_json::Value::String("2026-12-09T02:00:00Z".into())
        );
    }

    #[test]
    fn parse_usage_maps_fable_aliases_to_one_bucket() {
        let json = r#"{
            "fable_weekly": {"used_percentage": 22.0, "resets_at": 1765245600},
            "seven_day_overage_included": {"utilization": 99.0, "resets_at": null}
        }"#;
        let raw: serde_json::Value = serde_json::from_str(json).unwrap();
        let data = UsageData::from_api_value(raw).unwrap();
        assert_eq!(data.other_limits.len(), 1);
        assert_eq!(data.other_limits[0].key, "seven_day_fable");
        assert!((data.other_limits[0].limit.utilization - 22.0).abs() < f64::EPSILON);
    }

    #[test]
    fn other_limits_serialize_flat_and_old_payloads_still_parse() {
        let data = UsageData {
            other_limits: vec![NamedUsageLimit {
                key: "seven_day_fable".into(),
                limit: UsageLimit {
                    utilization: 31.0,
                    resets_at: serde_json::Value::String("2026-12-09T02:00:00Z".into()),
                },
            }],
            ..Default::default()
        };
        let json = serde_json::to_value(&data).unwrap();
        assert_eq!(json["other_limits"][0]["key"], "seven_day_fable");
        assert_eq!(json["other_limits"][0]["utilization"], 31.0);
        // A payload from a release without `other_limits` still parses.
        let old: UsageData = serde_json::from_str(r#"{"seven_day": null}"#).unwrap();
        assert!(old.other_limits.is_empty());
    }

    #[test]
    fn other_limit_labels() {
        assert_eq!(
            other_limit_key_and_label("seven_day_fable"),
            ("week_fable".into(), "Week (Fable)".into())
        );
        assert_eq!(
            other_limit_key_and_label("five_hour_fable"),
            ("session_5h_fable".into(), "Session (5h, Fable)".into())
        );
        assert_eq!(
            other_limit_key_and_label("monthly_thing"),
            ("monthly_thing".into(), "Monthly Thing".into())
        );
    }

    #[test]
    fn parse_usage_empty_response() {
        let json = "{}";
        let data: UsageData = serde_json::from_str(json).unwrap();
        assert!(data.five_hour.is_none());
        assert!(data.seven_day.is_none());
        assert!(data.extra_usage.is_none());
    }

    // -- Cache TTL (sync tests using tokio::runtime::Runtime) ----------------

    fn make_cache_with_usage(fetched_at: u64) -> RwLock<Option<UsageCacheEntry>> {
        RwLock::new(Some(UsageCacheEntry {
            // Deliberately invalid header value so stale-cache tests exercise
            // the non-401 fallback path without making a live authenticated
            // API request when network is available locally.
            access_token: "tok\ninvalid".into(),
            refresh_token: "ref".into(),
            token_expires_at: now_millis() + 3_600_000,
            subscription_type: Some("max".into()),
            rate_limit_tier: None,
            last_usage: Some(ClaudeCodeUsage {
                subscription_type: Some("max".into()),
                rate_limit_tier: None,
                usage: UsageData::default(),
                fetched_at: 0,
            }),
            last_usage_fetched_at: fetched_at,
        }))
    }

    #[test]
    fn cache_returns_fresh_usage() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let cache = make_cache_with_usage(now_millis());

        let result = rt.block_on(get_usage(&cache)).unwrap();
        assert_eq!(result.subscription_type.as_deref(), Some("max"));
    }

    #[test]
    fn stale_cache_triggers_refetch_but_falls_back() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        // Fetched > TTL ago — cache is stale.
        let cache = make_cache_with_usage(now_millis() - USAGE_CACHE_TTL_MS - 1);

        // Cache is stale, so get_usage tries the API. Without a real server
        // the fetch fails, but the error handler returns the stale cached
        // data as a fallback (better than showing nothing).
        let result = rt.block_on(get_usage(&cache));
        assert!(result.is_ok());
    }

    #[test]
    fn empty_cache_returns_error_on_failure() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        // Cache with token but no usage data at all.
        let cache = RwLock::new(Some(UsageCacheEntry {
            access_token: "tok".into(),
            refresh_token: "ref".into(),
            token_expires_at: now_millis() + 3_600_000,
            subscription_type: Some("max".into()),
            rate_limit_tier: None,
            last_usage: None,
            last_usage_fetched_at: 0,
        }));

        // No stale data to fall back to — should return an error.
        let result = rt.block_on(get_usage(&cache));
        assert!(result.is_err());
    }

    #[test]
    fn error_backoff_shorter_than_success_ttl() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        // Simulate a failed fetch: no usage data, fetched recently.
        let cache = RwLock::new(Some(UsageCacheEntry {
            access_token: "tok".into(),
            refresh_token: "ref".into(),
            token_expires_at: now_millis() + 3_600_000,
            subscription_type: Some("max".into()),
            rate_limit_tier: None,
            last_usage: None,
            // Fetched 3 minutes ago — past error backoff (2min) but within success TTL (5min).
            last_usage_fetched_at: now_millis() - 3 * 60 * 1000,
        }));

        // Should NOT return the "temporarily unavailable" error — the 2-minute
        // backoff has expired, so it should retry the API (which fails without
        // a real server, returning an error different from the backoff message).
        let result = rt.block_on(get_usage(&cache));
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            !err.contains("temporarily unavailable"),
            "Should retry after error backoff expires, got: {err}"
        );
    }

    #[test]
    fn error_backoff_blocks_retry_within_window() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        // Simulate a failed fetch: no usage data, fetched 30 seconds ago.
        let cache = RwLock::new(Some(UsageCacheEntry {
            access_token: "tok".into(),
            refresh_token: "ref".into(),
            token_expires_at: now_millis() + 3_600_000,
            subscription_type: Some("max".into()),
            rate_limit_tier: None,
            last_usage: None,
            last_usage_fetched_at: now_millis() - 30_000, // 30s ago
        }));

        // Within the 2-minute backoff — should return the backoff message
        // without hitting the API.
        let result = rt.block_on(get_usage(&cache));
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("temporarily unavailable"));
    }

    #[test]
    fn keychain_entry_is_named_after_the_config_dir() {
        assert_eq!(keychain_service(None), "Claude Code-credentials");
        // Observed from Claude Code 2.1.358 with CLAUDE_CONFIG_DIR set: the
        // first 8 hex digits of the path's SHA-256.
        assert_eq!(
            keychain_service(Some(std::path::Path::new("/tmp/claude-account"))),
            "Claude Code-credentials-ae4ef741"
        );
    }

    /// A remote caller's fetch never reads the keychain or the
    /// credentials file: with nothing cached it reports "not loaded".
    #[test]
    fn cache_only_never_reads_platform_credentials() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let cache = RwLock::new(None);
        let err = rt
            .block_on(get_usage_with(&cache, CredentialRead::CacheOnly))
            .unwrap_err();
        assert_eq!(err, CREDENTIALS_NOT_LOADED_ERROR);
        assert!(rt.block_on(cache.read()).is_none());
    }

    /// A cached token with fresh usage is served the same either way.
    #[test]
    fn cache_only_serves_fresh_cached_usage() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let cache = make_cache_with_usage(now_millis());
        let usage = rt
            .block_on(get_usage_with(&cache, CredentialRead::CacheOnly))
            .unwrap();
        assert_eq!(usage.subscription_type.as_deref(), Some("max"));
    }

    /// A one-shot HTTP server on loopback that answers the first request
    /// with `status` and `body`, and hands back the request it read.
    pub(in crate::usage) async fn fake_usage_api(
        status: &'static str,
        body: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/oauth/usage", listener.local_addr().unwrap());
        let served = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = sock.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
            }
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&req).into_owned()
        });
        (url, served)
    }

    fn cache_with_token_and_stale_usage() -> RwLock<Option<UsageCacheEntry>> {
        let cache = make_cache_with_usage(now_millis() - USAGE_CACHE_TTL_MS - 1_000);
        cache.try_write().unwrap().as_mut().unwrap().access_token = "cached-token".into();
        cache
    }

    /// Cache-only is not network-free: a cached token with stale usage
    /// refreshes from the usage API (here a loopback fake), without
    /// reading the keychain.
    #[tokio::test]
    async fn cache_only_refreshes_stale_usage_with_the_cached_token() {
        let (url, served) = fake_usage_api(
            "200 OK",
            r#"{"five_hour": {"utilization": 42.0, "resets_at": "2026-04-13T17:59:59+00:00"}}"#,
        )
        .await;
        let cache = cache_with_token_and_stale_usage();
        let usage = get_usage_from(&cache, CredentialRead::CacheOnly, &url)
            .await
            .unwrap();
        assert_eq!(usage.usage.five_hour.as_ref().unwrap().utilization, 42.0);
        let request = served.await.unwrap().to_ascii_lowercase();
        assert!(
            request.contains("authorization: bearer cached-token"),
            "{request}"
        );
        let entry = cache.read().await;
        let entry = entry.as_ref().unwrap();
        assert_eq!(entry.access_token, "cached-token");
        assert!(now_millis() - entry.last_usage_fetched_at < USAGE_CACHE_TTL_MS);
    }

    /// A 401 on that refresh clears the cached token, so the next
    /// cache-only call reports "not loaded" rather than reading the keychain.
    #[tokio::test]
    async fn cache_only_401_clears_the_cached_token() {
        let (url, served) = fake_usage_api("401 Unauthorized", r#"{"error":"nope"}"#).await;
        let cache = cache_with_token_and_stale_usage();
        let err = get_usage_from(&cache, CredentialRead::CacheOnly, &url)
            .await
            .unwrap_err();
        assert!(err.contains("401"), "{err}");
        served.await.unwrap();
        assert!(cache.read().await.is_none());
        let err = get_usage_from(&cache, CredentialRead::CacheOnly, &url)
            .await
            .unwrap_err();
        assert_eq!(err, CREDENTIALS_NOT_LOADED_ERROR);
    }

    // -- User-Agent detection -------------------------------------------------

    #[test]
    fn claude_code_user_agent_returns_valid_format() {
        let ua = claude_code_user_agent();
        assert!(
            ua.starts_with("claude-code/"),
            "Expected 'claude-code/...' but got: {ua}"
        );
    }

    // -- Real API response parsing --------------------------------------------

    #[test]
    fn parse_real_api_response() {
        // Actual response shape from the production API.
        let json = r#"{
            "five_hour": {"utilization": 56.0, "resets_at": "2026-04-13T17:59:59.656569+00:00"},
            "seven_day": {"utilization": 12.0, "resets_at": "2026-04-19T01:00:00.656587+00:00"},
            "seven_day_oauth_apps": null,
            "seven_day_opus": null,
            "seven_day_sonnet": {"utilization": 2.0, "resets_at": "2026-04-14T01:00:00.656595+00:00"},
            "seven_day_cowork": null,
            "iguana_necktie": null,
            "extra_usage": {"is_enabled": true, "monthly_limit": 30000, "used_credits": 0.0, "utilization": null}
        }"#;
        let raw: serde_json::Value = serde_json::from_str(json).unwrap();
        let data: UsageData = serde_json::from_value(raw).unwrap();

        let five = data.five_hour.unwrap();
        assert!((five.utilization - 56.0).abs() < f64::EPSILON);

        let seven = data.seven_day.unwrap();
        assert!((seven.utilization - 12.0).abs() < f64::EPSILON);

        let sonnet = data.seven_day_sonnet.unwrap();
        assert!((sonnet.utilization - 2.0).abs() < f64::EPSILON);

        assert!(data.seven_day_opus.is_none());

        let extra = data.extra_usage.unwrap();
        assert!(extra.is_enabled);
        assert_eq!(extra.monthly_limit, Some(30000.0));
        assert_eq!(extra.used_credits, Some(0.0));
        assert_eq!(extra.utilization, None);
    }

    // -- Multi-provider snapshot adapter -------------------------------------

    #[test]
    fn snapshot_maps_anthropic_buckets_to_unified_shape() {
        use crate::agent_backend::AgentBackendKind;

        let usage = ClaudeCodeUsage {
            subscription_type: Some("max".into()),
            rate_limit_tier: None,
            usage: UsageData {
                five_hour: Some(UsageLimit {
                    utilization: 42.0,
                    resets_at: serde_json::Value::String("2026-05-17T00:00:00Z".into()),
                }),
                seven_day: Some(UsageLimit {
                    utilization: 12.0,
                    resets_at: serde_json::Value::String("2026-05-23T00:00:00Z".into()),
                }),
                seven_day_sonnet: None,
                seven_day_opus: None,
                extra_usage: None,
                other_limits: vec![NamedUsageLimit {
                    key: "seven_day_fable".into(),
                    limit: UsageLimit {
                        utilization: 31.0,
                        resets_at: serde_json::Value::String("2026-05-23T00:00:00Z".into()),
                    },
                }],
            },
            fetched_at: 0,
        };

        let snap = snapshot_from_usage(&usage, AgentBackendKind::Anthropic, 1_000);

        assert_eq!(snap.source_label, "Max");
        assert_eq!(snap.buckets.len(), 3);
        assert_eq!(snap.buckets[0].key, "session_5h");
        assert_eq!(snap.buckets[2].key, "week_fable");
        assert_eq!(snap.buckets[2].label, "Week (Fable)");
        assert!((snap.buckets[0].utilization - 0.42).abs() < 0.001);
        assert!(snap.buckets[0].is_bounded);
        assert!(!snap.buckets[0].exhausted);
    }
}
