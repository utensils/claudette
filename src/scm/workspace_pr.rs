//! The provider calls behind a workspace's pull request and checks.
//!
//! The desktop's SCM commands (`src-tauri/src/commands/scm.rs`) and the
//! mobile RPCs share these, so a phone reads checks and opens a pull
//! request through exactly the calls the desktop makes. The provider is
//! reached through [`ScmOperations`], which [`PluginRegistry`] implements
//! and tests replace with a fake.

use std::future::Future;

use serde_json::{Value, json};

use super::types::PullRequest;
use super::write_error;
use crate::plugin_runtime::host_api::WorkspaceInfo;
use crate::plugin_runtime::{PluginError, PluginRegistry};

/// Calls an operation on an SCM provider plugin.
pub trait ScmOperations: Sync {
    fn call(
        &self,
        provider: &str,
        operation: &str,
        args: Value,
        workspace: WorkspaceInfo,
    ) -> impl Future<Output = Result<Value, PluginError>> + Send;
}

impl ScmOperations for PluginRegistry {
    fn call(
        &self,
        provider: &str,
        operation: &str,
        args: Value,
        workspace: WorkspaceInfo,
    ) -> impl Future<Output = Result<Value, PluginError>> + Send {
        self.call_operation(provider, operation, args, workspace)
    }
}

/// The rows of a `list_pull_requests` result. A Lua plugin's empty list
/// arrives as an empty object, because Lua has one type for both.
pub(crate) fn listed(value: &Value) -> Result<&[Value], String> {
    match value {
        Value::Array(rows) => Ok(rows),
        Value::Object(fields) if fields.is_empty() => Ok(&[]),
        _ => Err("the provider's pull request listing is not a list".into()),
    }
}

/// The pull request for `branch` in a `list_pull_requests` result:
/// `Ok(None)` when the listing has none for it.
///
/// Only rows for `branch` are decoded, so a row this build cannot read on
/// another branch (a GitLab MR in state `locked`, say) does not hide this
/// branch's. A listing that is not a list, or a row for `branch` that does
/// not decode, is an error: "could not tell", never "none".
pub fn pull_request_for_branch(value: &Value, branch: &str) -> Result<Option<PullRequest>, String> {
    for row in listed(value)? {
        if row.get("branch").and_then(Value::as_str) != Some(branch) {
            continue;
        }
        return serde_json::from_value::<PullRequest>(row.clone())
            .map(Some)
            .map_err(|e| format!("could not read the provider's pull request for {branch}: {e}"));
    }
    Ok(None)
}

/// The raw results of `list_pull_requests` and `ci_status` for `branch`.
///
/// Checks are fetched only when the branch has a pull request, or when
/// the listing failed (so a transient listing error does not hide them).
/// Each call holds one `semaphore` permit.
pub async fn fetch_pr_and_checks<O: ScmOperations>(
    ops: &O,
    semaphore: &tokio::sync::Semaphore,
    provider: &str,
    branch: &str,
    workspace: WorkspaceInfo,
) -> Result<(Result<Value, PluginError>, Result<Value, PluginError>), String> {
    let args = json!({"branch": branch});
    let permit = semaphore.acquire().await.map_err(|e| e.to_string())?;
    let prs_result = ops
        .call(
            provider,
            "list_pull_requests",
            args.clone(),
            workspace.clone(),
        )
        .await;
    drop(permit);

    let should_fetch_ci = match &prs_result {
        Ok(value) => !matches!(pull_request_for_branch(value, branch), Ok(None)),
        Err(_) => true,
    };
    if !should_fetch_ci {
        return Ok((prs_result, Ok(Value::Array(vec![]))));
    }

    let _permit = semaphore.acquire().await.map_err(|e| e.to_string())?;
    let ci_result = ops.call(provider, "ci_status", args, workspace).await;
    Ok((prs_result, ci_result))
}

/// What the person asked for when opening a pull request. The head
/// branch is never part of it: it is always the workspace's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPullRequest {
    pub title: String,
    pub body: String,
    pub base: String,
    pub draft: bool,
}

impl NewPullRequest {
    /// The `create_pull_request` arguments for a PR from `branch`.
    pub fn provider_args(&self, branch: &str) -> Value {
        json!({
            "title": self.title,
            "body": self.body,
            "base": self.base,
            "branch": branch,
            "draft": self.draft,
        })
    }
}

/// Ask `provider` to open `request` from the workspace's branch. One call
/// to `create_pull_request`; the raw result is returned for the caller to
/// decode. An error after which the PR may exist says so (`write_error`).
pub async fn open_pull_request<O: ScmOperations>(
    ops: &O,
    provider: &str,
    workspace: WorkspaceInfo,
    request: &NewPullRequest,
) -> Result<Value, String> {
    create_pull_request(ops, provider, workspace, request)
        .await
        .map_err(|e| write_error::describe("create_pull_request", &e))
}

/// The same with the provider's own error, for a caller that has to know
/// whether it was a clear no ([`write_error::refused_to_create`]).
pub async fn create_pull_request<O: ScmOperations>(
    ops: &O,
    provider: &str,
    workspace: WorkspaceInfo,
    request: &NewPullRequest,
) -> Result<Value, PluginError> {
    let args = request.provider_args(&workspace.branch);
    ops.call(provider, "create_pull_request", args, workspace)
        .await
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A provider that records each call and answers from a script.
    #[derive(Default)]
    struct FakeProvider {
        calls: Mutex<Vec<(String, String, Value)>>,
        list: Option<Value>,
        ci: Value,
    }

    impl FakeProvider {
        fn ops(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(_, op, _)| op.clone())
                .collect()
        }
    }

    impl ScmOperations for FakeProvider {
        fn call(
            &self,
            provider: &str,
            operation: &str,
            args: Value,
            _workspace: WorkspaceInfo,
        ) -> impl Future<Output = Result<Value, PluginError>> + Send {
            self.calls.lock().unwrap().push((
                provider.to_string(),
                operation.to_string(),
                args.clone(),
            ));
            let out = match operation {
                "list_pull_requests" => self
                    .list
                    .clone()
                    .ok_or_else(|| PluginError::ScriptError("list failed".into())),
                "ci_status" => Ok(self.ci.clone()),
                "create_pull_request" => Ok(json!({"number": 9})),
                other => Err(PluginError::OperationNotSupported(other.into())),
            };
            async move { out }
        }
    }

    fn ws(branch: &str) -> WorkspaceInfo {
        WorkspaceInfo {
            id: "ws-1".into(),
            branch: branch.into(),
            ..Default::default()
        }
    }

    fn pr_json(number: u64, branch: &str, state: &str) -> Value {
        json!({
            "number": number, "title": "t", "state": state, "url": "https://example.test",
            "author": "a", "branch": branch, "base": "main", "draft": false, "ci_status": null,
        })
    }

    #[tokio::test]
    async fn checks_are_fetched_for_a_branch_with_a_pull_request() {
        let fake = FakeProvider {
            list: Some(json!([
                pr_json(1, "other", "open"),
                pr_json(2, "feat", "open")
            ])),
            ci: json!([{"name": "build", "status": "success", "url": null, "started_at": null}]),
            ..Default::default()
        };
        let sem = tokio::sync::Semaphore::new(1);
        let (prs, ci) = fetch_pr_and_checks(&fake, &sem, "github", "feat", ws("feat"))
            .await
            .unwrap();
        assert_eq!(
            pull_request_for_branch(&prs.unwrap(), "feat")
                .unwrap()
                .map(|p| p.number),
            Some(2)
        );
        assert_eq!(ci.unwrap()[0]["name"], "build");
        assert_eq!(fake.ops(), ["list_pull_requests", "ci_status"]);
        let calls = fake.calls.lock().unwrap();
        assert!(
            calls
                .iter()
                .all(|(p, _, args)| p == "github" && *args == json!({"branch": "feat"}))
        );
    }

    #[tokio::test]
    async fn checks_are_skipped_for_a_branch_without_a_pull_request() {
        let fake = FakeProvider {
            list: Some(json!([pr_json(1, "other", "open")])),
            ..Default::default()
        };
        let sem = tokio::sync::Semaphore::new(1);
        let (_, ci) = fetch_pr_and_checks(&fake, &sem, "github", "feat", ws("feat"))
            .await
            .unwrap();
        assert_eq!(ci.unwrap(), json!([]));
        assert_eq!(fake.ops(), ["list_pull_requests"]);
    }

    #[tokio::test]
    async fn checks_are_still_fetched_when_the_listing_fails() {
        let fake = FakeProvider::default();
        let sem = tokio::sync::Semaphore::new(1);
        let (prs, _) = fetch_pr_and_checks(&fake, &sem, "github", "feat", ws("feat"))
            .await
            .unwrap();
        assert!(prs.is_err());
        assert_eq!(fake.ops(), ["list_pull_requests", "ci_status"]);
    }

    #[test]
    fn an_unreadable_row_for_the_branch_is_an_error_not_none() {
        let mut locked = pr_json(3, "feat", "open");
        locked["state"] = json!("locked");
        assert!(pull_request_for_branch(&json!([locked.clone()]), "feat").is_err());
        assert!(pull_request_for_branch(&json!({"not": "a list"}), "feat").is_err());
        // Another branch's unreadable row does not hide this branch's.
        let mut other = locked;
        other["branch"] = json!("other");
        let listing = json!([other, pr_json(4, "feat", "open")]);
        assert_eq!(
            pull_request_for_branch(&listing, "feat")
                .unwrap()
                .map(|p| p.number),
            Some(4)
        );
        assert!(
            pull_request_for_branch(&json!([]), "feat")
                .unwrap()
                .is_none()
        );
    }

    /// The arguments the desktop's `scm_create_pr` has always sent.
    #[tokio::test]
    async fn opening_a_pull_request_calls_the_provider_once_with_the_request() {
        let fake = FakeProvider::default();
        let request = NewPullRequest {
            title: "Add thing".into(),
            body: "Body".into(),
            base: "main".into(),
            draft: true,
        };
        let out = open_pull_request(&fake, "github", ws("feat/x"), &request)
            .await
            .unwrap();
        assert_eq!(out["number"], 9);
        let calls = fake.calls.lock().unwrap();
        assert_eq!(
            *calls,
            [(
                "github".to_string(),
                "create_pull_request".to_string(),
                json!({
                    "title": "Add thing",
                    "body": "Body",
                    "base": "main",
                    "branch": "feat/x",
                    "draft": true,
                })
            )]
        );
    }

    /// Every route to a new pull request (desktop, phone) goes through here.
    #[tokio::test]
    async fn a_create_that_times_out_says_the_pull_request_may_exist() {
        struct TimesOut;
        impl ScmOperations for TimesOut {
            async fn call(
                &self,
                _provider: &str,
                _operation: &str,
                _args: Value,
                _workspace: WorkspaceInfo,
            ) -> Result<Value, PluginError> {
                Err(PluginError::Timeout)
            }
        }
        let request = NewPullRequest {
            title: "Add thing".into(),
            body: String::new(),
            base: "main".into(),
            draft: false,
        };
        let err = open_pull_request(&TimesOut, "github", ws("feat/x"), &request)
            .await
            .unwrap_err();
        assert!(err.contains("may have been created"), "{err}");
    }
}
