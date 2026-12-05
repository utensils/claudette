//! Time-window selector shared by the dashboard, analytics and per-workspace
//! usage queries.

use serde::{Deserialize, Serialize};

/// Window the metrics queries aggregate over. Days are local calendar days
/// ending today, so `Today` is the current local day and `SevenDays` is the
/// last seven local days including today.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MetricsRange {
    #[serde(rename = "today")]
    Today,
    #[serde(rename = "7d")]
    SevenDays,
    #[serde(rename = "30d")]
    ThirtyDays,
}

impl MetricsRange {
    /// How many days before today the window starts (0 = today only).
    pub fn days_back(self) -> i64 {
        match self {
            Self::Today => 0,
            Self::SevenDays => 6,
            Self::ThirtyDays => 29,
        }
    }
}

/// SQL expression for the UTC `datetime('now')`-form lower bound of a window
/// that starts `days_back` local days before today. Comparable with the naive
/// UTC timestamps stored in `created_at` / `started_at` columns.
pub(super) fn start_utc_sql(days_back: i64) -> String {
    format!("datetime('now', 'localtime', 'start of day', '-{days_back} days', 'utc')")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialises_as_ui_strings() {
        assert_eq!(
            serde_json::to_string(&MetricsRange::Today).unwrap(),
            "\"today\""
        );
        assert_eq!(
            serde_json::from_str::<MetricsRange>("\"7d\"").unwrap(),
            MetricsRange::SevenDays
        );
        assert_eq!(
            serde_json::from_str::<MetricsRange>("\"30d\"").unwrap(),
            MetricsRange::ThirtyDays
        );
    }
}
