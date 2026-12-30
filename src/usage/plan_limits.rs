//! Plan limits for remote callers (the phone's Usage tab): each provider
//! window the desktop's Usage panel shows, as name, percent used and reset
//! time.
//!
//! Built from the same sources and caches as the desktop panel
//! (`get_claude_code_usage` and `get_account_usage`), with one rule the
//! panel does not need: no credential read, no sign-in, no CLI spawned.
//! It is not network-free: Claude is fetched with
//! [`CredentialRead::CacheOnly`](super::anthropic_oauth::CredentialRead),
//! which calls the usage API with the token the desktop already cached
//! when its cached usage is older than five minutes; Codex and
//! Antigravity are read from the caches the desktop fills when its panel
//! or a chat turn probes them. A provider with nothing cached is reported
//! `unavailable` (`not_loaded`) rather than probed.

use serde::{Deserialize, Serialize};

use crate::agent::CodexRateLimitSnapshot;
use crate::agent_backend::AgentBackendKind;

use super::anthropic_oauth::{self, ClaudeCodeUsage, UsageLimit};
use super::{UsageBucket, UsageSnapshot, codex_account};

/// Why a provider has no windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    /// Nothing cached yet: the desktop has not read this provider since it
    /// started (or its token expired). Opening the desktop's Usage panel,
    /// or a chat turn on that provider, fills it. Not proof of sign-out.
    NotLoaded,
    /// The provider refused the cached sign-in (401).
    NotSignedIn,
    /// The provider answered with an error (rate limited, offline).
    FetchFailed,
}

/// One limit window: `label` at `percent_used`, resetting at `resets_at_ms`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanWindow {
    /// Stable key, the desktop's bucket key (`session_5h`, `week_all`,
    /// `codex_primary`, ...).
    pub key: String,
    /// English label, as the desktop panel shows it.
    pub label: String,
    /// 0 to 100 (may exceed 100 when the provider reports overage).
    /// `None` for an unbounded readout such as a credit balance.
    #[serde(default)]
    pub percent_used: Option<f64>,
    /// Unix milliseconds; `None` when the provider gave no reset time.
    #[serde(default)]
    pub resets_at_ms: Option<i64>,
    /// The desktop's primary readout (`"24%"`, `"$4.20"`).
    pub display: String,
    #[serde(default)]
    pub exhausted: bool,
}

/// One provider's plan limits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderPlanLimits {
    /// `"claude"`, `"codex"` or `"antigravity"`.
    pub provider: String,
    pub available: bool,
    /// Set when `available` is false.
    #[serde(default)]
    pub reason: Option<UnavailableReason>,
    /// Plan label (`"Max"`, `"Codex Plus"`), when known.
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub windows: Vec<PlanWindow>,
    /// When the data was read from the provider (Unix ms); `None` when
    /// unknown (for example a Codex quota seeded from the database).
    #[serde(default)]
    pub fetched_at_ms: Option<i64>,
}

/// The `get_plan_limits` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanLimits {
    /// Always Claude, Codex, Antigravity, in that order.
    pub providers: Vec<ProviderPlanLimits>,
}

/// What each source returned. The host fills it from its caches.
pub struct PlanLimitSources<'a> {
    /// `get_usage_with(.., CacheOnly)`'s result.
    pub claude: Result<ClaudeCodeUsage, String>,
    /// The cached Codex rate limits and when they were probed (0 = unknown).
    pub codex: Option<(&'a CodexRateLimitSnapshot, i64)>,
    /// The cached Antigravity snapshot and when it was fetched.
    pub antigravity: Option<(i64, &'a UsageSnapshot)>,
    pub now_ms: i64,
}

fn unavailable(provider: &str, reason: UnavailableReason) -> ProviderPlanLimits {
    ProviderPlanLimits {
        provider: provider.to_string(),
        available: false,
        reason: Some(reason),
        plan: None,
        windows: Vec::new(),
        fetched_at_ms: None,
    }
}

fn window(bucket: &UsageBucket, resets_at_ms: Option<i64>) -> PlanWindow {
    PlanWindow {
        key: bucket.key.clone(),
        label: bucket.label.clone(),
        // The bucket's f32 fraction, back to a percent at 0.01 precision.
        percent_used: bucket
            .is_bounded
            .then(|| (f64::from(bucket.utilization) * 10_000.0).round() / 100.0),
        resets_at_ms,
        display: bucket.primary_text.clone(),
        exhausted: bucket.exhausted,
    }
}

/// A Claude limit's `resets_at` (an RFC 3339 string, or null) in Unix ms.
fn claude_reset_ms(limit: &UsageLimit) -> Option<i64> {
    let text = limit.resets_at.as_str()?;
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.timestamp_millis())
}

fn claude(usage: &ClaudeCodeUsage) -> ProviderPlanLimits {
    let snapshot = anthropic_oauth::snapshot_from_usage(usage, AgentBackendKind::Anthropic, 0);
    let data = &usage.usage;
    let limit_for = |key: &str| -> Option<&UsageLimit> {
        match key {
            "session_5h" => data.five_hour.as_ref(),
            "week_all" => data.seven_day.as_ref(),
            "week_sonnet" => data.seven_day_sonnet.as_ref(),
            "week_opus" => data.seven_day_opus.as_ref(),
            other => data
                .other_limits
                .iter()
                .find(|n| anthropic_oauth::other_limit_key_and_label(&n.key).0 == other)
                .map(|n| &n.limit),
        }
    };
    ProviderPlanLimits {
        provider: "claude".into(),
        available: true,
        reason: None,
        plan: Some(snapshot.source_label.clone()),
        windows: snapshot
            .buckets
            .iter()
            .map(|b| {
                // Claude reports percent directly; keep its precision
                // rather than the bucket's clamped fraction.
                let limit = limit_for(&b.key);
                let mut w = window(b, limit.and_then(claude_reset_ms));
                if let Some(limit) = limit {
                    w.percent_used = Some(limit.utilization);
                }
                w
            })
            .collect(),
        fetched_at_ms: i64::try_from(usage.fetched_at).ok().filter(|t| *t > 0),
    }
}

fn codex(snapshot: &CodexRateLimitSnapshot, probed_at_ms: i64, now_ms: i64) -> ProviderPlanLimits {
    let usage = codex_account::snapshot_from_rate_limits(
        AgentBackendKind::CodexNative,
        snapshot,
        "Codex",
        now_ms,
    );
    let window_for = |key: &str| match key {
        "codex_primary" => snapshot.primary.as_ref(),
        "codex_secondary" => snapshot.secondary.as_ref(),
        _ => None,
    };
    ProviderPlanLimits {
        provider: "codex".into(),
        available: true,
        reason: None,
        plan: Some(usage.source_label.clone()),
        windows: usage
            .buckets
            .iter()
            .map(|b| {
                let raw = window_for(&b.key);
                let mut w = window(b, raw.and_then(|r| r.resets_at));
                if let Some(raw) = raw {
                    w.percent_used = Some(f64::from(raw.used_percent));
                }
                w
            })
            .collect(),
        fetched_at_ms: (probed_at_ms > 0).then_some(probed_at_ms),
    }
}

fn antigravity(fetched_at_ms: i64, snapshot: &UsageSnapshot) -> ProviderPlanLimits {
    ProviderPlanLimits {
        provider: "antigravity".into(),
        available: true,
        reason: None,
        plan: Some(snapshot.source_label.clone()),
        windows: snapshot.buckets.iter().map(|b| window(b, None)).collect(),
        fetched_at_ms: Some(fetched_at_ms),
    }
}

/// Assemble the reply from what the host's caches hold.
pub fn plan_limits(sources: PlanLimitSources<'_>) -> PlanLimits {
    let claude = match &sources.claude {
        Ok(usage) => claude(usage),
        Err(e) if e == anthropic_oauth::CREDENTIALS_NOT_LOADED_ERROR => {
            unavailable("claude", UnavailableReason::NotLoaded)
        }
        Err(e) if is_signed_out_error(e) => unavailable("claude", UnavailableReason::NotSignedIn),
        Err(_) => unavailable("claude", UnavailableReason::FetchFailed),
    };
    let codex = match sources.codex {
        Some((snapshot, probed_at)) => codex(snapshot, probed_at, sources.now_ms),
        None => unavailable("codex", UnavailableReason::NotLoaded),
    };
    let antigravity = match sources.antigravity {
        Some((fetched_at, snapshot)) => antigravity(fetched_at, snapshot),
        None => unavailable("antigravity", UnavailableReason::NotLoaded),
    };
    PlanLimits {
        providers: vec![claude, codex, antigravity],
    }
}

/// Whether a Claude fetch error means "no usable sign-in" rather than a
/// failed request.
fn is_signed_out_error(error: &str) -> bool {
    error.contains("401")
        || error.contains("credentials not found")
        || error.contains("access token has expired")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::anthropic_oauth::UsageData;

    fn claude_usage() -> ClaudeCodeUsage {
        let raw = serde_json::json!({
            "five_hour": {"utilization": 24.5, "resets_at": "2026-12-09T20:00:00+00:00"},
            "seven_day": {"utilization": 61.0, "resets_at": null},
            "seven_day_fable": {"utilization": 100.0, "resets_at": "2026-12-12T00:00:00Z"},
        });
        ClaudeCodeUsage {
            subscription_type: Some("max".into()),
            rate_limit_tier: None,
            usage: UsageData::from_api_value(raw).unwrap(),
            fetched_at: 1_765_000_000_000,
        }
    }

    fn codex_snapshot() -> CodexRateLimitSnapshot {
        serde_json::from_value(serde_json::json!({
            "planType": "plus",
            "primary": {"usedPercent": 40, "resetsAt": 2_000_000_000_000_i64, "windowDurationMins": 300},
            "secondary": {"usedPercent": 100, "windowDurationMins": 10080},
        }))
        .unwrap()
    }

    /// The desktop's labels, keys and percentages, with reset times.
    #[test]
    fn seeded_caches_give_the_desktops_windows() {
        let codex_snap = codex_snapshot();
        let agy = UsageSnapshot {
            provider_kind: AgentBackendKind::Antigravity,
            source_label: "Antigravity".into(),
            buckets: vec![UsageBucket {
                key: "agy_quota".into(),
                label: "Quota".into(),
                utilization: 0.5,
                primary_text: "50%".into(),
                secondary_text: None,
                is_bounded: true,
                exhausted: false,
            }],
            note: None,
            fetched_at_ms: 7,
        };
        let reply = plan_limits(PlanLimitSources {
            claude: Ok(claude_usage()),
            codex: Some((&codex_snap, 123)),
            antigravity: Some((99, &agy)),
            now_ms: 1_000,
        });
        let [claude, codex, agy] = &reply.providers[..] else {
            panic!("three providers")
        };

        assert!(claude.available);
        assert_eq!(claude.plan.as_deref(), Some("Max"));
        let keys: Vec<_> = claude.windows.iter().map(|w| w.key.as_str()).collect();
        assert_eq!(keys, ["session_5h", "week_all", "week_fable"]);
        assert_eq!(claude.windows[0].label, "Session (5h)");
        assert_eq!(claude.windows[0].percent_used, Some(24.5));
        assert_eq!(claude.windows[0].resets_at_ms, Some(1_796_846_400_000));
        assert_eq!(claude.windows[1].resets_at_ms, None);
        assert!(claude.windows[2].exhausted);
        assert_eq!(claude.fetched_at_ms, Some(1_765_000_000_000));

        assert!(codex.available);
        assert_eq!(codex.windows[0].percent_used, Some(40.0));
        assert_eq!(codex.windows[0].resets_at_ms, Some(2_000_000_000_000));
        assert!(codex.windows[1].exhausted);
        assert_eq!(codex.fetched_at_ms, Some(123));

        assert_eq!(agy.windows[0].percent_used, Some(50.0));
        assert_eq!(agy.fetched_at_ms, Some(99));
    }

    /// Nothing cached: every provider says so explicitly; a refused
    /// sign-in is told apart from a cold cache.
    #[test]
    fn uncached_and_signed_out_providers_are_unavailable() {
        let reply = plan_limits(PlanLimitSources {
            claude: Err(anthropic_oauth::CREDENTIALS_NOT_LOADED_ERROR.into()),
            codex: None,
            antigravity: None,
            now_ms: 0,
        });
        for p in &reply.providers {
            assert!(!p.available, "{}", p.provider);
            assert_eq!(p.reason, Some(UnavailableReason::NotLoaded));
            assert!(p.windows.is_empty());
        }
        let refused = plan_limits(PlanLimitSources {
            claude: Err("Usage API error (401 Unauthorized): bad token".into()),
            codex: None,
            antigravity: None,
            now_ms: 0,
        });
        assert_eq!(
            refused.providers[0].reason,
            Some(UnavailableReason::NotSignedIn)
        );
        let failed = plan_limits(PlanLimitSources {
            claude: Err("Usage API error (429): slow down".into()),
            codex: None,
            antigravity: None,
            now_ms: 0,
        });
        assert_eq!(
            failed.providers[0].reason,
            Some(UnavailableReason::FetchFailed)
        );
    }
}
