//! The pull requests of one branch, asked of the provider itself. Not through
//! what the app remembers of them, which can be older than the last create.

use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::git::message::readable;
use crate::missing_cli;
use crate::plugin_runtime::PluginError;
use crate::plugin_runtime::host_api::WorkspaceInfo;
use crate::scm::types::{PrState, PullRequest};
use crate::scm::workspace_pr::{self, NewPullRequest, ScmOperations};

/// A source control plugin, for one workspace.
pub struct Provider<'a, O> {
    pub ops: &'a O,
    /// Limits how many calls the app makes at once.
    pub semaphore: &'a Semaphore,
    /// The plugin's name.
    pub name: &'a str,
    /// Its `branch` is the one the pull request comes from.
    pub workspace: WorkspaceInfo,
}

impl<O: ScmOperations> Provider<'_, O> {
    /// The open pull request from the workspace's branch, with the commit it is
    /// at. `Ok(None)` only when the provider says that there is none; a fork
    /// can have a branch of the same name, and its pull request is not ours.
    pub(super) async fn open_one(&self) -> Result<Option<PullRequest>, String> {
        let branch = self.workspace.branch.as_str();
        let listed = self
            .call("list_pull_requests", json!({ "branch": branch }))
            .await?;
        for row in workspace_pr::listed(&listed)? {
            if row.get("branch").and_then(Value::as_str) != Some(branch) {
                continue;
            }
            let row = decode(row.clone())?;
            if !is_open(&row) {
                continue;
            }
            let Some(one) = self.still_open(row.number).await? else {
                continue;
            };
            match one.is_fork {
                Some(false) => return Ok(Some(one)),
                Some(true) => {}
                None => {
                    return Err(format!(
                        "the provider does not say whether pull request {} comes from this \
                         repository or from a fork",
                        one.number
                    ));
                }
            }
        }
        Ok(None)
    }

    /// Pull request `number`, if it is open.
    pub(super) async fn still_open(&self, number: u64) -> Result<Option<PullRequest>, String> {
        let said = self
            .call("get_pull_request", json!({ "number": number }))
            .await?;
        // GitHub calls a closed draft a draft.
        let closed = said.get("is_open") == Some(&Value::Bool(false));
        let one = decode(said)?;
        Ok((!closed && is_open(&one)).then_some(one))
    }

    /// Open `request`. Whatever the error says, it may be open afterwards.
    pub(super) async fn create(&self, request: &NewPullRequest) -> Result<PullRequest, String> {
        let _permit = self.semaphore.acquire().await.map_err(|e| e.to_string())?;
        let made =
            workspace_pr::open_pull_request(self.ops, self.name, self.workspace.clone(), request)
                .await
                .map_err(|e| explain(&e))?;
        let made = decode(made)?;
        if made.number == 0 || made.url.is_empty() {
            return Err("the provider did not say which pull request it opened".into());
        }
        Ok(made)
    }

    async fn call(&self, operation: &str, args: Value) -> Result<Value, String> {
        let _permit = self.semaphore.acquire().await.map_err(|e| e.to_string())?;
        let called = self
            .ops
            .call(self.name, operation, args, self.workspace.clone());
        called
            .await
            .map_err(|e: PluginError| explain(&e.to_string()))
    }
}

pub(super) fn is_open(pr: &PullRequest) -> bool {
    matches!(pr.state, PrState::Open | PrState::Draft)
}

fn decode(value: Value) -> Result<PullRequest, String> {
    serde_json::from_value(value)
        .map_err(|e| format!("could not read the provider's pull request: {e}"))
}

/// A plugin's error, for a person.
fn explain(error: &str) -> String {
    let inner = error.find(missing_cli::SPAWN_ERR_PREFIX);
    match inner.and_then(|at| missing_cli::parse_err(&error[at..])) {
        Some(tool) => {
            let tool = tool.split_whitespace().next().unwrap_or(tool);
            format!("`{tool}` is not installed, or not on the PATH")
        }
        None => readable(error),
    }
}
