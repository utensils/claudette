//! Which source control plugin a repository's pull requests go to, and whether
//! it can be asked.

use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};

use super::super::pull_request::{OPERATIONS, code};
use super::{Executor, WorkflowEnv};
use crate::git::get_remote_url;
use crate::plugin_runtime::host_api::WorkspaceInfo;
use crate::plugin_runtime::manifest::PluginKind;
use crate::plugin_runtime::{LoadedPlugin, PluginError, says_nobody_is_signed_in};
use crate::scm::detect::{detect_provider, parse_hostname};
use crate::scm::workspace_pr::ScmOperations;

/// How long a start waits to hear whether the owner is signed in.
const SIGN_IN_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

/// The app's plugins, asked as the app asks them.
pub(super) struct Through<'a>(pub &'a dyn WorkflowEnv);

impl ScmOperations for Through<'_> {
    async fn call(
        &self,
        provider: &str,
        operation: &str,
        args: Value,
        workspace: WorkspaceInfo,
    ) -> Result<Value, PluginError> {
        (self.0)
            .call_scm(provider, operation, args, workspace)
            .await
    }
}

/// Why no plugin can open a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NoProvider {
    /// What git said.
    NoRemote(String),
    /// None is for the remote's host.
    Unknown,
    /// The one the owner picked for the repository is not there, or off.
    Off(String),
    /// It does not have this operation.
    Cannot {
        provider: String,
        operation: &'static str,
    },
    /// Its command line tool is not installed.
    NoTool { provider: String, tool: String },
}

impl NoProvider {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoRemote(_) => code::NO_REMOTE,
            Self::Unknown | Self::Off(_) => code::NO_PROVIDER,
            Self::Cannot { .. } => code::PROVIDER_CANNOT,
            Self::NoTool { .. } => code::PROVIDER_TOOL_MISSING,
        }
    }
}

impl fmt::Display for NoProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRemote(e) => write!(f, "the repository has no remote to push to: {e}"),
            Self::Unknown => write!(
                f,
                "no source control provider is known for the repository's remote"
            ),
            Self::Off(name) => write!(
                f,
                "the repository's source control provider `{name}` is missing or turned off"
            ),
            Self::Cannot {
                provider,
                operation,
            } => write!(
                f,
                "the plugin `{provider}` cannot open a pull request for a workflow: it has no \
                 operation `{operation}`"
            ),
            Self::NoTool { provider, tool } => {
                write!(f, "{provider} needs `{tool}`, which is not installed")
            }
        }
    }
}

impl Executor {
    /// The plugin for the repository, chosen as the app does everywhere: the
    /// one the owner picked, or the one for the remote's host.
    pub(super) async fn find_provider(
        &self,
        repository_id: &str,
        repo_path: &str,
        remote: Option<&str>,
    ) -> Result<String, NoProvider> {
        // Without a remote there is nothing to push to, whoever was picked.
        let url = get_remote_url(repo_path, remote).await;
        let url = url.map_err(|e| NoProvider::NoRemote(e.to_string()))?;
        let key = format!("repo:{repository_id}:scm_provider");
        let picked = self.open().and_then(|db| db.get_app_setting(&key));
        let picked = picked.ok().flatten().filter(|name| !name.is_empty());
        let plugins = self.env.plugins().await;
        let name = (picked.clone())
            .or_else(|| detect_provider(&url, &plugins.plugins))
            .or_else(|| without_tool(&url, plugins.plugins.iter()));
        let Some(name) = name else {
            return Err(NoProvider::Unknown);
        };
        let Some(plugin) = (plugins.plugins.get(&name)).filter(|_| !plugins.is_disabled(&name))
        else {
            return Err(NoProvider::Off(name));
        };
        let has = |operation: &str| plugin.manifest.operations.iter().any(|o| o == operation);
        if let Some(operation) = OPERATIONS.into_iter().find(|operation| !has(operation)) {
            return Err(NoProvider::Cannot {
                provider: plugin.manifest.display_name.clone(),
                operation,
            });
        }
        if !plugin.cli_available_now() {
            return Err(NoProvider::NoTool {
                provider: plugin.manifest.display_name.clone(),
                tool: plugin.manifest.required_clis.join("`, `"),
            });
        }
        Ok(name)
    }

    /// Whether `provider` says that nobody is signed in. No answer in a short
    /// time says nothing, and nor does any other error.
    pub(super) async fn not_signed_in(
        &self,
        provider: &str,
        repository_id: &str,
        repo_path: &str,
    ) -> bool {
        let workspace = WorkspaceInfo {
            id: format!("repo:{repository_id}"),
            worktree_path: repo_path.into(),
            repo_path: repo_path.into(),
            repo_id: Some(repository_id.into()),
            ..WorkspaceInfo::default()
        };
        let asked = async {
            let calls = self.env.scm_calls();
            let _permit = calls.acquire().await.ok()?;
            let asked = self
                .env
                .call_scm(provider, "current_user", json!({}), workspace);
            Some(asked.await)
        };
        let said = tokio::time::timeout(SIGN_IN_LIMIT, asked).await;
        // The runtime takes more for it than is, and that must not keep a
        // workflow from starting.
        matches!(said, Ok(Some(Err(PluginError::CliAuthError { said, .. })))
            if says_nobody_is_signed_in(&said))
    }
}

/// The plugin for the host of `url` that [`detect_provider`] leaves out,
/// because its tool is missing.
fn without_tool<'a>(
    url: &str,
    plugins: impl Iterator<Item = (&'a String, &'a LoadedPlugin)>,
) -> Option<String> {
    let host = parse_hostname(url)?;
    let mut fits: Vec<(usize, &String)> = plugins
        .filter(|(_, p)| p.manifest.kind == PluginKind::Scm)
        .flat_map(|(name, p)| p.manifest.remote_patterns.iter().map(move |of| (of, name)))
        .filter(|(pattern, _)| host.contains(&pattern.to_lowercase()))
        .map(|(pattern, name)| (pattern.len(), name))
        .collect();
    fits.sort();
    fits.pop().map(|(_, name)| name.clone())
}
