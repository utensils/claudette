//! The pure half of `backend::scm`: merging provider results with the
//! cache, freshness, the shell's `PrSummary`, list parsing, and the CI
//! auto-fix prompt and trigger rules (tested in `scm_tests.rs`).

use std::time::{Duration, Instant};

use claudette::plugin_runtime::PluginError;
use claudette::scm::repo_list::RepoListEntry;
use claudette::scm::types::{CiCheck, CiCheckStatus, CiFailureLog, CiOverallStatus, PullRequest};

use super::PrSummary;
use super::scm::{CacheEntry, CiTransition, ListKind, ListPayload, NO_PR_TTL};
use crate::views::pr_banner::{CheckStatus, PrCheck};

/// Rows asked for per list. Larger pull request lists time out on GitHub.
pub const LIST_LIMIT: u32 = 50;

/// `merge_scm_results`' outcome.
#[derive(Debug, Clone)]
pub struct FetchOutcome {
    pub pull_request: Option<PullRequest>,
    pub ci_checks: Vec<CiCheck>,
    pub error: Option<String>,
    pub should_persist: bool,
}

pub fn pull_request_for_branch(value: &serde_json::Value, branch: &str) -> Option<PullRequest> {
    serde_json::from_value::<Vec<PullRequest>>(value.clone())
        .ok()
        .and_then(|prs| prs.into_iter().find(|pr| pr.branch == branch))
}

/// The operation that finds a workspace's pull request: by its branch, or for
/// a review workspace, whose branch no pull request has, by number.
pub fn pr_lookup(review_pr: Option<u64>, branch: &str) -> (&'static str, serde_json::Value) {
    match review_pr {
        Some(number) => ("get_pull_request", serde_json::json!({ "number": number })),
        None => (
            "list_pull_requests",
            serde_json::json!({ "branch": branch }),
        ),
    }
}

type PluginResult = Result<serde_json::Value, PluginError>;

/// What [`pr_lookup`] answered as a list, the branch to match the pull request
/// by, and the arguments that ask for its checks.
pub fn found_by(
    review_pr: Option<u64>,
    result: PluginResult,
    branch: &str,
) -> (PluginResult, String, serde_json::Value) {
    let Some(number) = review_pr else {
        let args = serde_json::json!({ "branch": branch });
        return (result, branch.to_string(), args);
    };
    let pr_branch = result
        .as_ref()
        .ok()
        .and_then(|pr| pr.get("branch")?.as_str())
        .unwrap_or(branch)
        .to_string();
    let args = serde_json::json!({ "number": number, "branch": pr_branch });
    (result.map(|pr| serde_json::json!([pr])), pr_branch, args)
}

/// `merge_scm_results`: a failed call keeps that side's previous value; a
/// double failure (or a PR failure with CI skipped) over a prior entry is
/// not persisted and preserves cached CI checks.
pub fn merge_results(
    prs: Result<serde_json::Value, PluginError>,
    ci: Option<Result<serde_json::Value, PluginError>>,
    branch: &str,
    previous: Option<&CacheEntry>,
) -> FetchOutcome {
    let prs_failed = prs.is_err();
    let ci_failed_or_skipped_on_err = match &ci {
        Some(Err(_)) => true,
        None => prs_failed,
        Some(Ok(_)) => false,
    };
    let both_failed = prs_failed && ci_failed_or_skipped_on_err;
    let (pull_request, prs_err) = match prs {
        Ok(v) => (pull_request_for_branch(&v, branch), None),
        Err(e) => (
            previous.and_then(|p| p.pull_request.clone()),
            Some(e.to_string()),
        ),
    };
    let (ci_checks, ci_err) = match ci {
        Some(Ok(v)) => (
            serde_json::from_value::<Vec<CiCheck>>(v).unwrap_or_default(),
            None,
        ),
        Some(Err(e)) => (
            previous.map(|p| p.ci_checks.clone()).unwrap_or_default(),
            Some(e.to_string()),
        ),
        None if prs_failed => (
            previous.map(|p| p.ci_checks.clone()).unwrap_or_default(),
            None,
        ),
        None => (Vec::new(), None),
    };
    FetchOutcome {
        pull_request,
        ci_checks,
        error: prs_err.or(ci_err),
        should_persist: !(both_failed && previous.is_some()),
    }
}

fn is_no_pr(e: &CacheEntry) -> bool {
    e.pull_request.is_none() && e.error.is_none()
}

/// `scm_cache_entry_fresh`: a "no PR" entry keeps 10 minutes while HEAD
/// is unchanged.
pub fn entry_fresh(e: &CacheEntry, ttl: Duration, head: Option<&str>) -> bool {
    let ttl = if is_no_pr(e) { NO_PR_TTL } else { ttl };
    if e.last_fetched.elapsed() >= ttl {
        return false;
    }
    !(is_no_pr(e) && matches!((e.head_sha.as_deref(), head), (Some(a), Some(b)) if a != b))
}

fn snake<T: serde::Serialize>(v: &T) -> Option<String> {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
}

/// The shell's `PrSummary` for a fetched PR and its checks.
pub fn summary_of(pr: &PullRequest, checks: &[CiCheck]) -> PrSummary {
    PrSummary {
        number: Some(pr.number as i64),
        state: snake(&pr.state),
        title: Some(pr.title.clone()),
        url: Some(pr.url.clone()),
        draft: pr.draft,
        ci_status: pr.ci_status.as_ref().and_then(snake),
        checks: checks
            .iter()
            .map(|c| PrCheck {
                name: c.name.clone(),
                status: match c.status {
                    CiCheckStatus::Pending => CheckStatus::Pending,
                    CiCheckStatus::Success => CheckStatus::Success,
                    CiCheckStatus::Failure => CheckStatus::Failure,
                    CiCheckStatus::Cancelled => CheckStatus::Cancelled,
                    CiCheckStatus::Skipped => CheckStatus::Skipped,
                },
                url: c.url.clone(),
            })
            .collect(),
    }
}

/// Whether the banner offers Merge: an open, non-draft PR.
pub fn mergeable(pr: &PrSummary) -> bool {
    pr.number.is_some() && pr.state.as_deref() == Some("open") && !pr.draft
}

/// `deserialize_list_tolerant`: malformed rows are dropped, not the list.
pub fn parse_list<T: serde::de::DeserializeOwned>(value: &serde_json::Value) -> Vec<T> {
    value
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

pub fn payload_of(kind: ListKind, e: &RepoListEntry, stale: bool) -> ListPayload {
    let mut p = ListPayload {
        error: e.error.clone(),
        unsupported: e.unsupported,
        provider: e.provider.clone(),
        stale,
        hit_limit: e.hit_limit,
        fetched_at: e.fetched_at.clone(),
        ..ListPayload::default()
    };
    match kind {
        ListKind::Issues(_) => p.issues = parse_list(&e.payload),
        ListKind::Prs(_) => p.pull_requests = parse_list(&e.payload),
    }
    p
}

/// `list_repo_open_*` plugin arguments.
pub fn list_args(kind: ListKind) -> (&'static str, serde_json::Value) {
    match kind {
        ListKind::Issues(s) => (
            "list_issues",
            serde_json::json!({"state": "open", "scope": s.as_cache_segment(), "limit": LIST_LIMIT}),
        ),
        ListKind::Prs(s) => (
            "list_pull_requests",
            serde_json::json!({"scope": s.as_cache_segment(), "limit": LIST_LIMIT}),
        ),
    }
}

pub const DEFAULT_CI_AUTO_FIX_PROMPT: &str = "\
CI has failed on this branch. Please analyze the failures and fix the issues.

## Failed checks
{{failed_checks}}

## Failure logs
{{failure_logs}}

Branch: {{branch}}
PR: {{pr_title}} ({{pr_url}})

Investigate the failing checks, identify the root cause, and make the necessary code changes to fix the CI failures.";

fn check_status(s: &CiCheckStatus) -> &'static str {
    match s {
        CiCheckStatus::Success => "success",
        CiCheckStatus::Failure => "failure",
        CiCheckStatus::Pending => "pending",
        CiCheckStatus::Cancelled => "cancelled",
        CiCheckStatus::Skipped => "skipped",
    }
}

fn format_checks(checks: &[CiCheck], failed_only: bool) -> String {
    checks
        .iter()
        .filter(|c| !failed_only || c.status == CiCheckStatus::Failure)
        .map(|c| {
            format!(
                "- **{}**: {} — {}",
                c.name,
                check_status(&c.status),
                c.url.as_deref().unwrap_or("no URL")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn code_fence_for(text: &str) -> String {
    let (mut run, mut longest) = (0usize, 0usize);
    for ch in text.chars() {
        if ch == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat(longest.saturating_add(1).max(3))
}

pub fn format_failure_logs(logs: &[CiFailureLog]) -> String {
    if logs.is_empty() {
        return "*(Failure logs unavailable — check the URLs above for details.)*".to_string();
    }
    logs.iter()
        .map(|l| {
            let fence = code_fence_for(&l.log);
            format!("### {}\n{fence}\n{}\n{fence}", l.check_name, l.log)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// `format_ci_auto_fix_prompt`.
pub fn format_ci_prompt(
    template: &str,
    checks: &[CiCheck],
    logs: &[CiFailureLog],
    branch: &str,
    pr: Option<&PullRequest>,
) -> String {
    template
        .replace("{{failed_checks}}", &format_checks(checks, true))
        .replace("{{all_checks}}", &format_checks(checks, false))
        .replace("{{failure_logs}}", &format_failure_logs(logs))
        .replace("{{branch}}", branch)
        .replace("{{pr_title}}", pr.map(|p| p.title.as_str()).unwrap_or(""))
        .replace("{{pr_url}}", pr.map(|p| p.url.as_str()).unwrap_or(""))
        .replace(
            "{{pr_number}}",
            &pr.map(|p| p.number.to_string()).unwrap_or_default(),
        )
}

/// `is_ci_failure_transition`: only an observed move into failure fires.
pub fn is_failure_transition(
    prev: Option<&CiOverallStatus>,
    cur: Option<&CiOverallStatus>,
) -> bool {
    matches!((prev, cur), (Some(p), Some(CiOverallStatus::Failure)) if *p != CiOverallStatus::Failure)
}

/// Hard cap on consecutive automated CI fix attempts before requiring a
/// passing check (prevents unbounded overnight spend loops on flaky CI).
pub const MAX_CI_AUTO_FIX_ATTEMPTS: u32 = 3;

/// The auto-fix decision for one poll: fire only on a failure transition
/// outside the cooldown and under the consecutive attempt budget.
pub fn ci_should_fire(
    prev: Option<&CiTransition>,
    current: Option<&CiOverallStatus>,
    cooldown_secs: u64,
) -> bool {
    let prev_status = prev.and_then(|p| p.overall_status.as_ref());
    let in_cooldown = prev
        .and_then(|p| p.last_auto_fix_triggered)
        .is_some_and(|t| t.elapsed().as_secs() < cooldown_secs);
    let exhausted = prev.is_some_and(|p| p.attempts >= MAX_CI_AUTO_FIX_ATTEMPTS);
    is_failure_transition(prev_status, current) && !in_cooldown && !exhausted
}

/// `next_ci_transition_state`: record the status always; advance the
/// cooldown stamp and attempt count only when a session was created, and
/// reset the attempt budget when CI passes.
pub fn next_ci_state(
    current: Option<CiOverallStatus>,
    prev: Option<&CiTransition>,
    handled: bool,
    now: Instant,
) -> CiTransition {
    let prev_triggered = prev.and_then(|p| p.last_auto_fix_triggered);
    let prev_attempts = prev.map_or(0, |p| p.attempts);
    let attempts = if matches!(current, Some(CiOverallStatus::Success)) {
        0
    } else if handled {
        prev_attempts.saturating_add(1)
    } else {
        prev_attempts
    };
    CiTransition {
        overall_status: current,
        last_auto_fix_triggered: if handled { Some(now) } else { prev_triggered },
        attempts,
    }
}
