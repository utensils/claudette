//! Dashboard usage breakdown: per-turn usage rows grouped by harness,
//! backend kind and model. IO-free; `crate::usage::turn_usage_metrics`
//! computes it.

use serde::{Deserialize, Serialize};

/// Model name used for rows whose `turn_usage.model` is NULL.
pub const UNKNOWN_MODEL: &str = "unknown";

/// Time window of a [`UsageBreakdown`], counted back from now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsageRange {
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
}

impl UsageRange {
    /// SQLite `datetime('now', ...)` modifier for the window start.
    pub fn sqlite_modifier(&self) -> &'static str {
        match self {
            UsageRange::Day => "-24 hours",
            UsageRange::Week => "-7 days",
            UsageRange::Month => "-30 days",
        }
    }
}

/// One (harness, backend kind, model) group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBreakdownRow {
    pub harness: Option<String>,
    pub backend_kind: Option<String>,
    /// `"unknown"` when the turns recorded no model.
    pub model: String,
    pub turns: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_creation_tokens: i64,
    pub subagent_tokens: i64,
    /// Summed cost; `None` when every turn in the group has no known cost.
    pub cost: Option<f64>,
    /// The part of `cost` whose `cost_source` is `estimated`.
    pub estimated_cost: f64,
    /// Turns in the group whose cost was estimated, even when it came to $0.
    pub estimated_turns: i64,
    /// Turns in the group with no known cost.
    pub unpriced_turns: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBreakdown {
    pub range: UsageRange,
    /// Highest cost first, then most tokens.
    pub rows: Vec<UsageBreakdownRow>,
}

/// Cost attributed to one model: one row of the split of the dashboard's
/// cost figure (`crate::metrics::dashboard_metrics_with_cost_by_model`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCost {
    /// The model id its turns recorded (`turn_usage.model`), the id the
    /// desktop's usage breakdown shows. `None` for cost with no model
    /// recorded: turns before per-turn usage existed, turns that recorded
    /// no model, and the frozen totals of workspaces deleted before then.
    #[serde(default)]
    pub model: Option<String>,
    pub cost_usd: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_serializes_as_the_ui_strings() {
        for (range, s) in [
            (UsageRange::Day, "\"24h\""),
            (UsageRange::Week, "\"7d\""),
            (UsageRange::Month, "\"30d\""),
        ] {
            assert_eq!(serde_json::to_string(&range).unwrap(), s);
            assert_eq!(serde_json::from_str::<UsageRange>(s).unwrap(), range);
        }
    }
}
