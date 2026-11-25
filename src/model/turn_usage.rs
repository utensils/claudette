//! Per-turn usage attribution (`turn_usage`). IO-free.

use serde::{Deserialize, Serialize};

pub use super::factory::ParseFactoryEnumError;
use super::factory::string_enum;

string_enum! {
    /// `turn_usage.cost_source`. The column is NULL when no cost is known.
    CostSource {
        Reported => "reported",
        Estimated => "estimated",
    }
}

/// One assistant turn's tokens, cost and the agent that produced it. Rows
/// are keyed by the assistant message id and outlive the workspace and
/// session they were recorded against.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnUsage {
    pub message_id: String,
    pub chat_session_id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub repository_id: Option<String>,
    #[serde(default)]
    pub backend_id: Option<String>,
    #[serde(default)]
    pub backend_kind: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub input_tokens: Option<i64>,
    #[serde(default)]
    pub output_tokens: Option<i64>,
    #[serde(default)]
    pub cache_read_tokens: Option<i64>,
    #[serde(default)]
    pub cache_creation_tokens: Option<i64>,
    #[serde(default)]
    pub subagent_tokens: Option<i64>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub cost_source: Option<CostSource>,
    #[serde(default)]
    pub duration_ms: Option<i64>,
    pub created_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn cost_source_round_trips_string_and_variant() {
        for v in CostSource::ALL {
            assert_eq!(CostSource::from_str(v.as_str()).unwrap(), *v);
            assert_eq!(
                serde_json::to_string(v).unwrap(),
                format!("\"{}\"", v.as_str())
            );
        }
        assert!(CostSource::from_str("guessed").is_err());
        let all: Vec<_> = CostSource::ALL.iter().map(|v| v.as_str()).collect();
        assert_eq!(all, ["reported", "estimated"]);
    }
}
