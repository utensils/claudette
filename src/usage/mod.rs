//! Multi-provider usage telemetry.
//!
//! The composer's battery indicator + popover used to be hard-wired to
//! Anthropic's OAuth Usage API (subscription bucket utilization). With
//! Codex Native, OpenAI-compatible (incl. OpenRouter) and Pi/local
//! backends now first-class, the indicator surfaces provider-appropriate
//! data per session and the Anthropic source becomes one of several.
//!
//! Source dispatch happens in [`commands::usage`](crate) on the Tauri side
//! (it needs `AppState`/`Database`). This module owns:
//! - the unified wire shape [`UsageSnapshot`] / [`UsageBucket`],
//! - per-source fetchers (`anthropic_oauth`, `local_aggregate`,
//!   `codex_account`, `openrouter`) that each return a `UsageSnapshot`,
//! - the [`pricing`] table used by the OpenAI/OpenRouter cost path.

pub mod anthropic_oauth;
pub mod antigravity_account;
pub mod claude_model_access;
pub mod codex_account;
pub mod local_aggregate;
pub mod openrouter;
pub mod plan_limits;
pub mod pricing;
pub mod session_cost;
pub mod turn_attribution;
pub mod turn_usage_metrics;

use serde::{Deserialize, Serialize};

use crate::agent_backend::AgentBackendKind;

/// Unified usage snapshot returned to the frontend regardless of which
/// underlying source produced it. Each source maps its native shape onto
/// a list of [`UsageBucket`]s plus a `source_label` ("Pro/Max",
/// "Codex Plus", "OpenRouter credits", "Local").
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageSnapshot {
    /// Provider this snapshot represents. The frontend uses this to pick
    /// styling / footnotes.
    pub provider_kind: AgentBackendKind,
    /// Short label shown in the popover header. Examples: `"Max"`,
    /// `"Codex Plus"`, `"OpenRouter credits"`, `"Local"`.
    pub source_label: String,
    /// Buckets in display order. Empty when the source has nothing to
    /// surface (e.g. brand-new session with zero tokens yet).
    pub buckets: Vec<UsageBucket>,
    /// Optional one-line footnote shown under the bucket list. Replaces
    /// the legacy "Burn-rate weighted..." footer when present.
    pub note: Option<String>,
    /// `Date.now()` millis when this snapshot was produced. The frontend
    /// uses it to age out stale snapshots when switching sessions
    /// rapidly.
    pub fetched_at_ms: i64,
}

/// One row in the popover's bucket list. Shape is intentionally
/// renderer-agnostic so the same React component handles Anthropic
/// subscription buckets and local token aggregates.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageBucket {
    /// Stable key. Sources pick from a small set: `"session_5h"`,
    /// `"week_all"`, `"week_sonnet"`, `"week_opus"`, `"extra_usage"`,
    /// `"local_session"`, `"local_24h"`, `"openrouter_credits"`,
    /// `"codex_plan"`. New keys are fine — the frontend only switches
    /// on a couple of them for special-case rendering.
    pub key: String,
    /// User-visible label, e.g. `"Session (5h)"`, `"This session"`.
    pub label: String,
    /// 0.0..1.0 fraction of the limit consumed. `0.0` for unbounded
    /// buckets (token totals with no cap). The frontend caps at 1.0
    /// when rendering the bar fill.
    pub utilization: f32,
    /// Primary readout: `"24%"`, `"12.4M tok"`, `"$2.41 / $5"`.
    pub primary_text: String,
    /// Secondary readout under the bar: `"resets in 2h 20m"`,
    /// `"since 09:00 local time"`. Optional.
    pub secondary_text: Option<String>,
    /// `false` for unbounded buckets — frontend renders the bar as
    /// a throughput indicator rather than a fill-toward-limit.
    pub is_bounded: bool,
    /// True when `utilization >= 1.0`. Frontend uses this to swap the
    /// readout for a reset-countdown chip.
    pub exhausted: bool,
}

/// Account-level usage sources the Usage panel can query independently
/// of the active chat session. Claude is not listed: the panel reads the
/// richer `ClaudeCodeUsage` shape through `get_claude_code_usage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountUsageProvider {
    Codex,
    Antigravity,
}

// -- Backwards-compat re-exports ----------------------------------------
//
// The ClaudeCodeUsage shape from `anthropic_oauth` is still consumed by
// the Usage panel's Claude card (plan tier, extra usage) through
// `get_claude_code_usage`. Re-export the types it uses at the
// module root so existing callers can keep `claudette::usage::{...}`
// imports unchanged through the refactor.
pub use anthropic_oauth::{
    ClaudeCodeUsage, CredentialFile, ExtraUsage, NamedUsageLimit, OAuthCredentials,
    UsageCacheEntry, UsageData, UsageLimit, get_usage, warm_user_agent_cache_sync,
};

#[cfg(test)]
mod tests {
    use super::AccountUsageProvider;

    #[test]
    fn account_usage_provider_uses_snake_case_wire_names() {
        // The frontend invokes `get_account_usage` with these literals.
        assert_eq!(
            serde_json::to_string(&AccountUsageProvider::Codex).unwrap(),
            "\"codex\""
        );
        assert_eq!(
            serde_json::from_str::<AccountUsageProvider>("\"antigravity\"").unwrap(),
            AccountUsageProvider::Antigravity
        );
    }
}
