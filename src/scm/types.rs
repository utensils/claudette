use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    #[default]
    Open,
    Draft,
    Merged,
    Closed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CiOverallStatus {
    Pending,
    Success,
    Failure,
}

/// A reviewer's most recent review verdict, or the PR's overall one.
/// Serialized in GitHub's spelling (`CHANGES_REQUESTED`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReviewState {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
    /// A state this version doesn't know.
    #[serde(other)]
    Unknown,
}

/// The provider's overall review verdict for a PR.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
    /// A decision this version doesn't know.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewerKind {
    #[default]
    User,
    Team,
}

/// Someone (or a team) whose review is still outstanding.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RequestedReviewer {
    /// User login, or the team's slug (`org/team`).
    pub login: String,
    /// Display name. Set for teams, whose slug is less readable.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: ReviewerKind,
}

/// Where one person's review stands: their latest approval, change request or
/// dismissal, or their latest comment if they gave no verdict.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PullRequestReview {
    pub login: String,
    pub state: ReviewState,
    /// RFC 3339.
    #[serde(default)]
    pub submitted_at: Option<String>,
}

/// Decode a supplementary field, treating null or an unexpected shape as
/// absent. Rows that fail to decode are dropped from the list, so without
/// this a user-authored plugin that already returned, say, `labels` as plain
/// strings (ignored until now) would lose its PRs on upgrade.
fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// [`lenient`] for lists: a malformed entry drops only itself.
fn lenient_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let entries: Vec<serde_json::Value> = lenient(deserializer)?;
    Ok(entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect())
}

/// [`lenient_list`] that keeps "absent" apart from "empty".
fn lenient_optional_list<'de, D, T>(deserializer: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Array(entries) => Some(
            entries
                .into_iter()
                .filter_map(|entry| serde_json::from_value(entry).ok())
                .collect(),
        ),
        _ => None,
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub state: PrState,
    pub url: String,
    pub author: String,
    pub branch: String,
    pub base: String,
    pub draft: bool,
    pub ci_status: Option<CiOverallStatus>,
    /// When the PR was merged, as reported by the provider (RFC 3339).
    /// `None` for unmerged PRs, for providers that don't report it, and for
    /// `scm_status_cache` rows persisted before this field existed — hence
    /// `serde(default)`. Consumed by `crate::scm::auto_archive` to tell a
    /// merge that belongs to a workspace from one it inherited through a
    /// branch-name collision.
    #[serde(default)]
    pub merged_at: Option<String>,

    // The fields below are filled by the project-view list only. They are
    // absent from the per-workspace branch lookup, from cache rows written
    // before they existed, and from plugins that don't report them.
    #[serde(default, deserialize_with = "lenient_list")]
    pub labels: Vec<IssueLabel>,
    /// Logins.
    #[serde(default, deserialize_with = "lenient_list")]
    pub assignees: Vec<String>,
    #[serde(default, deserialize_with = "lenient_list")]
    pub requested_reviewers: Vec<RequestedReviewer>,
    /// `None` when the provider doesn't report reviews at all (GitLab), which
    /// is not the same as `Some` of an empty list: nobody has reviewed. The
    /// absence survives re-serialization so the UI can tell them apart.
    #[serde(
        default,
        deserialize_with = "lenient_optional_list",
        skip_serializing_if = "Option::is_none"
    )]
    pub latest_reviews: Option<Vec<PullRequestReview>>,
    #[serde(default, deserialize_with = "lenient")]
    pub review_decision: Option<ReviewDecision>,
    #[serde(default, deserialize_with = "lenient")]
    pub additions: Option<u64>,
    #[serde(default, deserialize_with = "lenient")]
    pub deletions: Option<u64>,
    /// RFC 3339.
    #[serde(default, deserialize_with = "lenient")]
    pub updated_at: Option<String>,
    /// Full commit id of the PR's head.
    #[serde(default, deserialize_with = "lenient")]
    pub head_sha: Option<String>,
    /// Whether the head lives in another repository. `None` means unknown,
    /// which callers deciding on trust must treat as a fork.
    #[serde(default, deserialize_with = "lenient")]
    pub is_fork: Option<bool>,
    /// Owner of the head repository.
    #[serde(default, deserialize_with = "lenient")]
    pub head_owner: Option<String>,
    /// Number of failing checks; `None` when the provider didn't say.
    #[serde(default, deserialize_with = "lenient")]
    pub failing_checks: Option<u32>,
}

/// Upper bound on one repo-wide PR request. The review and check fields make
/// each row expensive for the provider: at 100 rows GitHub timed out (502/504)
/// on half the attempts against a busy repository.
pub const PULL_REQUEST_LIST_MAX: u32 = 50;

/// The row limit to request for a repo-wide PR list.
pub fn pull_request_list_limit(requested: Option<u32>) -> u32 {
    requested
        .unwrap_or(PULL_REQUEST_LIST_MAX)
        .clamp(1, PULL_REQUEST_LIST_MAX)
}

/// Whether a list operation returned as many rows as were asked for, meaning
/// there may be more. Counts the raw rows, so one that later fails to decode
/// doesn't hide the truncation.
pub fn list_hit_limit(payload: &serde_json::Value, limit: u32) -> bool {
    payload
        .as_array()
        .is_some_and(|rows| rows.len() >= limit as usize)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CiCheckStatus {
    Pending,
    Success,
    Failure,
    Cancelled,
    /// Check that was deliberately not run (a GitHub workflow whose
    /// `if:` condition was false / a GitLab job whose `rules:` excluded
    /// it / a `manual` GitLab job that wasn't triggered). Distinct from
    /// `Cancelled` (interrupted mid-run) so the UI can render it as
    /// informational rather than soft-fail — without this variant the
    /// SCM plugins fell back to `Pending` and the frontend mapper
    /// surfaced merged-PR skipped checks as "Running".
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CiCheck {
    pub name: String,
    pub status: CiCheckStatus,
    pub url: Option<String>,
    pub started_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CiFailureLog {
    pub check_name: String,
    pub log: String,
    pub url: Option<String>,
}

pub fn derive_overall_ci_status(checks: &[CiCheck]) -> Option<CiOverallStatus> {
    if checks.is_empty() {
        return None;
    }
    if checks.iter().any(|c| c.status == CiCheckStatus::Pending) {
        return Some(CiOverallStatus::Pending);
    }
    if checks.iter().any(|c| c.status == CiCheckStatus::Failure) {
        return Some(CiOverallStatus::Failure);
    }
    Some(CiOverallStatus::Success)
}

/// Expected argument shape for create_pull_request operations.
/// Used by Lua plugins — the Rust side passes args as serde_json::Value.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct CreatePrArgs {
    pub title: String,
    pub body: String,
    pub base: String,
    pub draft: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum IssueState {
    Open,
    Closed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IssueLabel {
    pub name: String,
    /// Hex color without leading `#` (matches GitHub / GitLab payload shape).
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: IssueState,
    pub author: Option<String>,
    #[serde(default)]
    pub labels: Vec<IssueLabel>,
    #[serde(default)]
    pub comment_count: u32,
    pub created_at: String,
    pub updated_at: String,
}

/// Scope filter for repo-wide `list_pull_requests` calls (the project-view
/// aggregation path; the per-workspace branch lookup uses the `branch` arg
/// instead).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestScope {
    Open,
    Mine,
    ReviewRequested,
}

impl PullRequestScope {
    /// String form used as part of the `repo_scm_lists_cache.list_kind`
    /// composite key. Stable; do not rename without a migration.
    pub fn as_cache_segment(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Mine => "mine",
            Self::ReviewRequested => "review_requested",
        }
    }
}

/// Scope filter for repo-wide `list_issues` calls (the project-view
/// aggregation path). `Mine` matches issues you opened (authored);
/// `Assigned` matches issues assigned to you. The two are kept
/// separate rather than unioned because "what did I file?" and
/// "what's on my plate?" are meaningfully different workflows. There
/// is no `ReviewRequested` variant — GitHub issues have no
/// review-requested concept (that's PRs only, via [`PullRequestScope`]).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IssueScope {
    Open,
    Mine,
    Assigned,
}

impl IssueScope {
    /// String form used as part of the `repo_scm_lists_cache.list_kind`
    /// composite key. Stable; do not rename without a migration. The
    /// legacy `"issues"` row written before the scope tab existed is left
    /// to expire from the cache (the next poll repopulates under the
    /// scoped key).
    pub fn as_cache_segment(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Mine => "mine",
            Self::Assigned => "assigned",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ci_check_status_serializes_to_snake_case_strings() {
        let cases: &[(CiCheckStatus, &str)] = &[
            (CiCheckStatus::Pending, "\"pending\""),
            (CiCheckStatus::Success, "\"success\""),
            (CiCheckStatus::Failure, "\"failure\""),
            (CiCheckStatus::Cancelled, "\"cancelled\""),
            (CiCheckStatus::Skipped, "\"skipped\""),
        ];
        for (status, expected) in cases {
            let serialized = serde_json::to_string(status).unwrap();
            assert_eq!(&serialized, expected, "serializing {status:?}");
            let round: CiCheckStatus = serde_json::from_str(&serialized).unwrap();
            assert_eq!(&round, status, "round-trip {status:?}");
        }
    }

    /// A row exactly as the release before the review fields persisted it.
    const OLD_PR_ROW: &str = r#"{"number":42,"title":"Fix","state":"open",
        "url":"https://e/pull/42","author":"octocat","branch":"fix","base":"main",
        "draft":false,"ci_status":"success"}"#;

    #[test]
    fn pull_request_without_review_fields_deserializes() {
        let pr: PullRequest = serde_json::from_str(OLD_PR_ROW).unwrap();
        assert_eq!(pr.number, 42);
        assert!(pr.labels.is_empty());
        assert!(pr.assignees.is_empty());
        assert!(pr.requested_reviewers.is_empty());
        assert_eq!(pr.latest_reviews, None);
        assert_eq!(pr.review_decision, None);
        assert_eq!(pr.additions, None);
        assert_eq!(pr.updated_at, None);
        assert_eq!(pr.head_sha, None);
        assert_eq!(pr.is_fork, None, "absent must stay unknown, not false");
        assert_eq!(pr.failing_checks, None);
    }

    #[test]
    fn pull_request_review_fields_round_trip() {
        let mut row: serde_json::Value = serde_json::from_str(OLD_PR_ROW).unwrap();
        let extra = serde_json::json!({
            "merged_at": null,
            "labels": [{"name": "bug", "color": "ee0701"}],
            "assignees": ["tess"],
            "requested_reviewers": [
                {"login": "jonas", "name": null, "kind": "user"},
                {"login": "org/core", "name": "Core", "kind": "team"},
            ],
            "latest_reviews": [{
                "login": "maya", "state": "CHANGES_REQUESTED",
                "submitted_at": "2026-12-21T10:00:00Z",
            }],
            "review_decision": "REVIEW_REQUIRED",
            "additions": 12,
            "deletions": 3,
            "updated_at": "2026-12-22T10:00:00Z",
            "head_sha": "abc123",
            "is_fork": true,
            "head_owner": "maya",
            "failing_checks": 2,
        });
        row.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let pr: PullRequest = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(pr.requested_reviewers[1].kind, ReviewerKind::Team);
        assert_eq!(
            pr.latest_reviews.as_ref().unwrap()[0].state,
            ReviewState::ChangesRequested
        );
        assert_eq!(serde_json::to_value(&pr).unwrap(), row);
    }

    /// Supplementary fields must never cost the user the row itself.
    #[test]
    fn pull_request_survives_unexpected_review_field_shapes() {
        let mut row: serde_json::Value = serde_json::from_str(OLD_PR_ROW).unwrap();
        let odd = serde_json::json!({
            "labels": ["bug", {"color": "ee0701"}, {"name": "ui", "color": ""}],
            "assignees": {},
            "requested_reviewers": null,
            "latest_reviews": [{"login": "maya", "state": "PENDING"}],
            "review_decision": "SOMETHING_NEW",
            "additions": "12",
            "is_fork": "no",
        });
        row.as_object_mut()
            .unwrap()
            .extend(odd.as_object().unwrap().clone());
        let pr: PullRequest = serde_json::from_value(row).unwrap();
        assert_eq!(pr.labels.len(), 1, "only the valid label is kept");
        assert_eq!(pr.labels[0].name, "ui");
        assert!(pr.assignees.is_empty());
        assert!(pr.requested_reviewers.is_empty());
        assert_eq!(
            pr.latest_reviews.as_ref().unwrap()[0].state,
            ReviewState::Unknown
        );
        assert_eq!(pr.review_decision, Some(ReviewDecision::Unknown));
        assert_eq!(pr.additions, None);
        assert_eq!(pr.is_fork, None);
    }

    #[test]
    fn pull_request_list_limit_never_exceeds_the_cap() {
        assert_eq!(pull_request_list_limit(None), 50);
        assert_eq!(pull_request_list_limit(Some(100)), 50);
        assert_eq!(pull_request_list_limit(Some(10)), 10);
        assert_eq!(pull_request_list_limit(Some(0)), 1);
    }

    #[test]
    fn hit_limit_only_when_the_page_is_full() {
        let rows = serde_json::json!([{}, {}]);
        assert!(list_hit_limit(&rows, 2));
        assert!(!list_hit_limit(&rows, 3));
        // An empty Lua table reaches Rust as `{}`.
        assert!(!list_hit_limit(&serde_json::json!({}), 1));
    }

    #[test]
    fn derive_overall_empty() {
        assert_eq!(derive_overall_ci_status(&[]), None);
    }

    #[test]
    fn derive_overall_all_success() {
        let checks = vec![
            CiCheck {
                name: "build".into(),
                status: CiCheckStatus::Success,
                url: None,
                started_at: None,
            },
            CiCheck {
                name: "test".into(),
                status: CiCheckStatus::Success,
                url: None,
                started_at: None,
            },
        ];
        assert_eq!(
            derive_overall_ci_status(&checks),
            Some(CiOverallStatus::Success)
        );
    }

    #[test]
    fn derive_overall_any_pending() {
        let checks = vec![
            CiCheck {
                name: "build".into(),
                status: CiCheckStatus::Success,
                url: None,
                started_at: None,
            },
            CiCheck {
                name: "test".into(),
                status: CiCheckStatus::Pending,
                url: None,
                started_at: None,
            },
        ];
        assert_eq!(
            derive_overall_ci_status(&checks),
            Some(CiOverallStatus::Pending)
        );
    }

    #[test]
    fn derive_overall_failure_without_pending() {
        let checks = vec![
            CiCheck {
                name: "build".into(),
                status: CiCheckStatus::Failure,
                url: None,
                started_at: None,
            },
            CiCheck {
                name: "test".into(),
                status: CiCheckStatus::Success,
                url: None,
                started_at: None,
            },
        ];
        assert_eq!(
            derive_overall_ci_status(&checks),
            Some(CiOverallStatus::Failure)
        );
    }

    #[test]
    fn derive_overall_pending_takes_precedence_over_failure() {
        let checks = vec![
            CiCheck {
                name: "build".into(),
                status: CiCheckStatus::Failure,
                url: None,
                started_at: None,
            },
            CiCheck {
                name: "test".into(),
                status: CiCheckStatus::Pending,
                url: None,
                started_at: None,
            },
        ];
        assert_eq!(
            derive_overall_ci_status(&checks),
            Some(CiOverallStatus::Pending)
        );
    }

    #[test]
    fn issue_state_serializes_to_snake_case() {
        let cases: &[(IssueState, &str)] = &[
            (IssueState::Open, "\"open\""),
            (IssueState::Closed, "\"closed\""),
        ];
        for (state, expected) in cases {
            let serialized = serde_json::to_string(state).unwrap();
            assert_eq!(&serialized, expected);
            let round: IssueState = serde_json::from_str(&serialized).unwrap();
            assert_eq!(&round, state);
        }
    }

    #[test]
    fn pull_request_scope_cache_segments_are_stable() {
        assert_eq!(PullRequestScope::Open.as_cache_segment(), "open");
        assert_eq!(PullRequestScope::Mine.as_cache_segment(), "mine");
        assert_eq!(
            PullRequestScope::ReviewRequested.as_cache_segment(),
            "review_requested"
        );
    }

    #[test]
    fn issue_scope_cache_segments_are_stable() {
        assert_eq!(IssueScope::Open.as_cache_segment(), "open");
        assert_eq!(IssueScope::Mine.as_cache_segment(), "mine");
        assert_eq!(IssueScope::Assigned.as_cache_segment(), "assigned");
    }

    #[test]
    fn issue_scope_serializes_to_snake_case() {
        let cases: &[(IssueScope, &str)] = &[
            (IssueScope::Open, "\"open\""),
            (IssueScope::Mine, "\"mine\""),
            (IssueScope::Assigned, "\"assigned\""),
        ];
        for (scope, expected) in cases {
            let serialized = serde_json::to_string(scope).unwrap();
            assert_eq!(&serialized, expected);
            let round: IssueScope = serde_json::from_str(&serialized).unwrap();
            assert_eq!(&round, scope);
        }
    }

    #[test]
    fn issue_round_trips_through_json() {
        let issue = Issue {
            number: 42,
            title: "hello".into(),
            url: "https://example/issues/42".into(),
            state: IssueState::Open,
            author: Some("octocat".into()),
            labels: vec![IssueLabel {
                name: "bug".into(),
                color: "ee0701".into(),
            }],
            comment_count: 3,
            created_at: "2026-05-19T00:00:00Z".into(),
            updated_at: "2026-05-19T01:00:00Z".into(),
        };
        let s = serde_json::to_string(&issue).unwrap();
        let back: Issue = serde_json::from_str(&s).unwrap();
        assert_eq!(back.number, 42);
        assert_eq!(back.title, "hello");
        assert_eq!(back.state, IssueState::Open);
        assert_eq!(back.labels.len(), 1);
        assert_eq!(back.labels[0].name, "bug");
        assert_eq!(back.comment_count, 3);
    }

    #[test]
    fn issue_deserializes_with_missing_optional_fields() {
        // Plugins may omit `labels` and `comment_count` for repos that lack
        // the info (e.g. user-authored plugins). Defaults must kick in.
        let json = r#"{
            "number": 7,
            "title": "x",
            "url": "https://e/issues/7",
            "state": "open",
            "author": null,
            "created_at": "2026-05-19T00:00:00Z",
            "updated_at": "2026-05-19T00:00:00Z"
        }"#;
        let issue: Issue = serde_json::from_str(json).unwrap();
        assert!(issue.labels.is_empty());
        assert_eq!(issue.comment_count, 0);
        assert!(issue.author.is_none());
    }

    #[test]
    fn derive_overall_non_blocking_statuses_count_as_success() {
        let checks = vec![
            CiCheck {
                name: "build".into(),
                status: CiCheckStatus::Cancelled,
                url: None,
                started_at: None,
            },
            CiCheck {
                name: "test".into(),
                status: CiCheckStatus::Success,
                url: None,
                started_at: None,
            },
            CiCheck {
                name: "docs".into(),
                status: CiCheckStatus::Skipped,
                url: None,
                started_at: None,
            },
        ];
        assert_eq!(
            derive_overall_ci_status(&checks),
            Some(CiOverallStatus::Success)
        );
    }
}
