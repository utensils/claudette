//! Response shapes for `get_metric_detail`, the drill-down behind each
//! dashboard metric tile. IO-free; the queries live in `crate::metrics`.
//!
//! Wire format: camelCase fields, like the other metrics payloads. The
//! top-level [`MetricDetail`] is internally tagged with `"metric"`, so the
//! frontend can switch on `detail.metric`.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Which metric to drill into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MetricKind {
    Sessions,
    Success,
    Commits,
    Churn,
    Cost,
    Tokens,
}

impl MetricKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sessions => "sessions",
            Self::Success => "success",
            Self::Commits => "commits",
            Self::Churn => "churn",
            Self::Cost => "cost",
            Self::Tokens => "tokens",
        }
    }
}

impl fmt::Display for MetricKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How the daily series is split. Every metric accepts `none` and
/// `repository`. Sessions also accepts `model` and `backend_kind`; commits and
/// churn also accept `workspace`; cost and tokens also accept `model`,
/// `backend_kind` and `effort`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricSplit {
    None,
    Repository,
    Model,
    BackendKind,
    Effort,
    Workspace,
}

impl MetricSplit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Repository => "repository",
            Self::Model => "model",
            Self::BackendKind => "backend_kind",
            Self::Effort => "effort",
            Self::Workspace => "workspace",
        }
    }
}

impl fmt::Display for MetricSplit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One local calendar day of a metric's series.
///
/// `date` is the local `YYYY-MM-DD`. `splits` holds the same day's value per
/// split key (for `repository`, the repository id; names are in the detail's
/// `repositories` list) and is empty when the series is not split.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyPoint<T> {
    pub date: String,
    pub value: T,
    pub splits: BTreeMap<String, T>,
}

/// One repository's slice of a metric. `name` is `None` when the repository
/// has since been removed. `share` is this slice over the metric's total, in
/// `[0, 1]`, and 0 when the total is 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoSplit<T> {
    pub repository_id: String,
    pub name: Option<String>,
    pub value: T,
    pub share: f64,
}

/// A bounded list: at most a fixed number of `rows`, plus the number of rows
/// that matched, so the UI can say "N of M".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowList<T> {
    pub rows: Vec<T>,
    pub total: u64,
}

impl<T> Default for RowList<T> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            total: 0,
        }
    }
}

/// Drill-down payload for one metric.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "metric", rename_all = "lowercase")]
pub enum MetricDetail {
    Sessions(SessionsDetail),
    Success(SuccessDetail),
    Commits(CommitsDetail),
    Churn(ChurnDetail),
    Cost(CostDetail),
    Tokens(TokensDetail),
}

/// One agent session in a detail list. Timestamps are RFC3339 UTC
/// (`YYYY-MM-DDTHH:MM:SSZ`). `workspace_deleted` rows come from a deleted
/// workspace's frozen session rows: the UI cannot open them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    /// The agent backend's session id (`agent_sessions.id`). Not a chat id:
    /// open the conversation with `chat_session_id`.
    pub agent_session_id: String,
    /// The conversation (`chat_sessions.id`) to open for this row, or `None`
    /// when it cannot be resolved. Resolved through the chat's current agent
    /// session id, the only stored link, so it is `None` when the workspace or
    /// chat was deleted, or when the chat has since moved to a new agent
    /// session (cleared, rolled back or switched harness).
    pub chat_session_id: Option<String>,
    pub workspace_id: Option<String>,
    pub workspace_name: Option<String>,
    pub workspace_deleted: bool,
    pub repository_id: String,
    pub repository_name: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub turn_count: u64,
    pub completed_ok: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionsDetail {
    /// Sessions started in the range; matches the dashboard's `sessions_today`.
    pub total: u64,
    pub daily: Vec<DailyPoint<u64>>,
    pub repositories: Vec<RepoSplit<u64>>,
    /// Newest first.
    pub sessions: RowList<SessionRow>,
}

/// Successes over ended sessions. `rate` is 0 when `ended` is 0.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuccessCounts {
    pub completed_ok: u64,
    pub ended: u64,
    pub rate: f64,
}

/// A session that ended without completing cleanly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedSessionRow {
    #[serde(flatten)]
    pub session: SessionRow,
    /// Why the session ended. Always `None` until sessions record a reason.
    pub end_reason: Option<String>,
}

/// Failed sessions grouped by end reason.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndReasonCount {
    pub reason: String,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuccessDetail {
    /// Over every ended session in the range (total successes over total
    /// ended, not a mean of daily rates); matches `success_rate_30d`.
    pub average: SuccessCounts,
    /// Live sessions started in the range that have not ended. Excluded from
    /// every rate.
    pub running_count: u64,
    pub daily: Vec<DailyPoint<SuccessCounts>>,
    /// `share` is the repository's share of ended sessions.
    pub repositories: Vec<RepoSplit<SuccessCounts>>,
    /// Always empty until sessions record an end reason.
    pub reasons: Vec<EndReasonCount>,
    /// Most recently ended first.
    pub failed_sessions: RowList<FailedSessionRow>,
}

/// One commit an agent session made. `committed_at` is RFC3339 UTC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitRow {
    pub sha: String,
    /// The agent backend session that made the commit, when recorded.
    pub agent_session_id: Option<String>,
    /// The conversation (`chat_sessions.id`) to open for this row, or `None`
    /// when it cannot be resolved. Resolved through the chat's current agent
    /// session id, the only stored link, so it is `None` when the workspace or
    /// chat was deleted, or when the chat has since moved to a new agent
    /// session (cleared, rolled back or switched harness).
    pub chat_session_id: Option<String>,
    pub workspace_id: String,
    pub workspace_name: Option<String>,
    pub workspace_deleted: bool,
    pub repository_id: String,
    pub repository_name: Option<String>,
    pub committed_at: String,
    pub additions: u64,
    pub deletions: u64,
    pub files_changed: u64,
}

/// The commits one agent session made in one workspace on one local day.
/// Commits with no recorded session group per workspace and day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitSessionRow {
    /// The agent backend session that made the commits, when recorded.
    pub agent_session_id: Option<String>,
    /// The conversation (`chat_sessions.id`) to open for this row, resolved
    /// like [`CommitRow::chat_session_id`].
    pub chat_session_id: Option<String>,
    pub workspace_id: String,
    pub workspace_name: Option<String>,
    pub workspace_deleted: bool,
    pub repository_id: String,
    pub repository_name: Option<String>,
    /// Local `YYYY-MM-DD` the commits were made on, bucketed like `daily`.
    pub day: String,
    pub commits: u64,
    pub additions: u64,
    pub deletions: u64,
    /// RFC3339 UTC time of the group's newest commit.
    pub last_committed_at: String,
}

/// A workspace split key's name. `name` is `None` when neither the live
/// workspace nor a deleted-workspace summary records one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceLabel {
    pub workspace_id: String,
    pub name: Option<String>,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitsDetail {
    /// Commits in the range; matches the dashboard's `commits_today`.
    pub total: u64,
    pub daily: Vec<DailyPoint<u64>>,
    pub repositories: Vec<RepoSplit<u64>>,
    /// Newest first.
    pub commits: RowList<CommitRow>,
    /// The same commits grouped by session and day, newest first.
    #[serde(default)]
    pub sessions: RowList<CommitSessionRow>,
    /// Names for the daily split keys when split by `workspace`; else empty.
    #[serde(default)]
    pub workspaces: Vec<WorkspaceLabel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChurnCounts {
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChurnDetail {
    /// Lines in the range; matches `additions_7d` / `deletions_7d`.
    pub total: ChurnCounts,
    pub daily: Vec<DailyPoint<ChurnCounts>>,
    /// `share` is the repository's share of additions plus deletions.
    pub repositories: Vec<RepoSplit<ChurnCounts>>,
    /// Largest first, by additions plus deletions.
    pub commits: RowList<CommitRow>,
    /// The same commits grouped by session and day, largest first.
    #[serde(default)]
    pub sessions: RowList<CommitSessionRow>,
    /// Names for the daily split keys when split by `workspace`; else empty.
    #[serde(default)]
    pub workspaces: Vec<WorkspaceLabel>,
}

/// Where a session's cost figure came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostSource {
    /// Every turn's cost was reported by the agent.
    Reported,
    /// Every turn's cost was estimated from token counts and a price table.
    Estimated,
    /// Some turns reported, some estimated.
    Mixed,
    /// No cost figure.
    None,
}

/// A session in the cost or tokens top list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSessionRow {
    /// The agent backend's session id (`agent_sessions.id`).
    pub agent_session_id: String,
    /// The conversation (`chat_sessions.id`) to open for this row, or `None`
    /// when it cannot be resolved. Resolved through the chat's current agent
    /// session id, the only stored link, so it is `None` when the workspace or
    /// chat was deleted, or when the chat has since moved to a new agent
    /// session (cleared, rolled back or switched harness).
    pub chat_session_id: Option<String>,
    pub workspace_id: Option<String>,
    pub workspace_name: Option<String>,
    pub workspace_deleted: bool,
    pub repository_id: String,
    pub repository_name: Option<String>,
    /// Models the session's turns used; empty when none was recorded.
    pub models: Vec<String>,
    pub turn_count: u64,
    pub cost_source: CostSource,
    pub cost_usd: f64,
    pub total_tokens: u64,
}

/// Cost drill-down. Defined ahead of its query, which needs per-turn usage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostDetail {
    pub total_usd: f64,
    /// Share of `total_usd` the agent reported, in `[0, 1]`.
    pub reported_share: f64,
    /// Share of `total_usd` estimated from token counts, in `[0, 1]`.
    pub estimated_share: f64,
    /// Cost with no model recorded (the series' no-model bucket).
    pub no_model_usd: f64,
    /// Local date of the first turn with per-turn usage; earlier days have
    /// only per-message totals and cannot be split.
    pub first_turn_usage_date: Option<String>,
    /// Stacked by the requested split.
    pub daily: Vec<DailyPoint<f64>>,
    pub repositories: Vec<RepoSplit<f64>>,
    /// Most expensive first.
    pub top_sessions: RowList<UsageSessionRow>,
}

/// Token drill-down. Defined ahead of its query, which needs per-turn usage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokensDetail {
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    /// Share of `total_tokens` whose cost was reported, in `[0, 1]`.
    pub reported_share: f64,
    /// Share of `total_tokens` whose cost was estimated, in `[0, 1]`.
    pub estimated_share: f64,
    /// Tokens with no model recorded (the series' no-model bucket).
    pub no_model_tokens: u64,
    pub first_turn_usage_date: Option<String>,
    /// Stacked by the requested split.
    pub daily: Vec<DailyPoint<u64>>,
    pub repositories: Vec<RepoSplit<u64>>,
    /// Most tokens first.
    pub top_sessions: RowList<UsageSessionRow>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_is_tagged_with_metric_and_camel_cased() {
        let d = MetricDetail::Sessions(SessionsDetail {
            total: 1,
            daily: vec![],
            repositories: vec![],
            sessions: RowList::default(),
        });
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["metric"], "sessions");
        assert_eq!(v["total"], 1);
        assert!(v["sessions"]["rows"].is_array());

        let s = MetricDetail::Success(SuccessDetail {
            average: SuccessCounts::default(),
            running_count: 2,
            daily: vec![],
            repositories: vec![],
            reasons: vec![],
            failed_sessions: RowList::default(),
        });
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["metric"], "success");
        assert_eq!(v["runningCount"], 2);
        assert_eq!(v["average"]["completedOk"], 0);
    }

    #[test]
    fn failed_row_flattens_session_fields() {
        let row = FailedSessionRow {
            session: SessionRow {
                agent_session_id: "s".into(),
                chat_session_id: None,
                workspace_id: Some("w".into()),
                workspace_name: None,
                workspace_deleted: false,
                repository_id: "r".into(),
                repository_name: None,
                started_at: "2026-01-01T00:00:00Z".into(),
                ended_at: None,
                turn_count: 0,
                completed_ok: false,
            },
            end_reason: None,
        };
        let v = serde_json::to_value(&row).unwrap();
        assert_eq!(v["agentSessionId"], "s");
        assert!(v["chatSessionId"].is_null());
        assert!(v.get("sessionId").is_none());
        assert!(v["endReason"].is_null());
    }

    #[test]
    fn kinds_and_splits_parse_from_ui_strings() {
        for k in [
            MetricKind::Sessions,
            MetricKind::Success,
            MetricKind::Commits,
            MetricKind::Churn,
            MetricKind::Cost,
            MetricKind::Tokens,
        ] {
            let json = format!("\"{}\"", k.as_str());
            assert_eq!(serde_json::from_str::<MetricKind>(&json).unwrap(), k);
        }
        assert_eq!(
            serde_json::from_str::<MetricSplit>("\"backend_kind\"").unwrap(),
            MetricSplit::BackendKind
        );
        assert_eq!(
            serde_json::from_str::<MetricSplit>("\"repository\"").unwrap(),
            MetricSplit::Repository
        );
        assert_eq!(
            serde_json::from_str::<MetricSplit>("\"workspace\"").unwrap(),
            MetricSplit::Workspace
        );
    }
}
