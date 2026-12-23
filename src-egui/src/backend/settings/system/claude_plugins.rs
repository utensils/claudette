//! Claude Code plugin operations. Resolve a local repository from its ID
//! on the worker. Neither a missing checkout nor a remote repository may
//! silently turn a scoped change into an operation in the home directory.

use crate::backend::{Worker, blocking, with_db};
use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::plugin::{
    self, BulkPluginUpdateResult, InstalledPlugin, PluginCatalog, PluginConfiguration,
    PluginMarketplace, PluginScope,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginOp {
    Install,
    Update,
    Enable,
    Disable,
    Uninstall,
}

/// Scope follows the verb, even for update and install.
pub fn op_args(op: PluginOp, plugin_id: &str, scope: PluginScope) -> Vec<String> {
    let verb = match op {
        PluginOp::Install => "install",
        PluginOp::Update => "update",
        PluginOp::Enable => "enable",
        PluginOp::Disable => "disable",
        PluginOp::Uninstall => "uninstall",
    };
    vec![
        "plugin".into(),
        verb.into(),
        "--scope".into(),
        scope.as_cli_arg().into(),
        plugin_id.into(),
    ]
}

/// Only user-scope installs are editable without a repository context
/// (managed is never editable; project / local need the repo's path).
pub fn editable(scope: PluginScope) -> bool {
    scope == PluginScope::User
}

/// `summarizeInstalledPlugins`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Summary {
    pub installation_count: usize,
    pub plugin_count: usize,
    pub updates_available: usize,
    pub unknown_version_count: usize,
}

pub fn summarize(plugins: &[InstalledPlugin]) -> Summary {
    let ids: std::collections::HashSet<&str> =
        plugins.iter().map(|p| p.plugin_id.as_str()).collect();
    Summary {
        installation_count: plugins.len(),
        plugin_count: ids.len(),
        updates_available: plugins.iter().filter(|p| p.update_available).count(),
        unknown_version_count: plugins
            .iter()
            .filter(|p| p.latest_known_version.is_none())
            .count(),
    }
}

/// `matchesInstalledPlugin`.
pub fn matches(p: &InstalledPlugin, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    [
        p.plugin_id.as_str(),
        p.name.as_str(),
        p.marketplace.as_deref().unwrap_or(""),
        p.description.as_deref().unwrap_or(""),
        p.version.as_str(),
        p.latest_known_version.as_deref().unwrap_or(""),
    ]
    .iter()
    .any(|v| v.to_lowercase().contains(&needle))
}

#[derive(Clone, Debug)]
pub struct Listings {
    pub catalog: PluginCatalog,
    pub marketplaces: Vec<PluginMarketplace>,
    pub marketplace_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Market {
    Add { source: String, scope: PluginScope },
    Update(Option<String>),
    Remove(String),
}

#[derive(Clone)]
pub struct Values(pub BTreeMap<String, Value>);

impl std::fmt::Debug for Values {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("plugin configuration (redacted)")
    }
}

#[derive(Debug, Clone)]
pub enum Task {
    List,
    Change(PluginOp, String, PluginScope),
    Bulk,
    Marketplace(Market),
    Configure(String),
    Save {
        id: String,
        server: Option<String>,
        values: Values,
    },
}

#[derive(Debug, Clone)]
pub struct Request {
    pub serial: u64,
    pub repo: Option<String>,
    pub task: Task,
}

#[derive(Debug, Clone)]
pub enum Reply {
    Listings(Arc<Listings>),
    Changed,
    Bulk(BulkPluginUpdateResult),
    Configuration(Box<PluginConfiguration>),
}

fn target(value: &str) -> Result<String, String> {
    let v = value.trim();
    if v.is_empty() || v.starts_with('-') || v.contains('\0') {
        Err("Choose a plugin or marketplace identifier.".into())
    } else {
        Ok(v.to_owned())
    }
}

pub fn requires_repo(scope: PluginScope) -> bool {
    matches!(scope, PluginScope::Local | PluginScope::Project)
}

fn operation_scope(
    scope: PluginScope,
    update: bool,
    repo: Option<&str>,
) -> Result<Option<&str>, String> {
    if requires_repo(scope) {
        repo.map(Some)
            .ok_or_else(|| "A local repository is required for project/local scope".into())
    } else if update || editable(scope) {
        Ok(None)
    } else {
        Err("Managed scope is not editable in Claudette".into())
    }
}

fn market_args(op: &Market) -> Result<Vec<String>, String> {
    let mut args = vec!["plugin".into(), "marketplace".into()];
    match op {
        Market::Add { source, scope } => {
            args.extend([
                "add".into(),
                "--scope".into(),
                scope.as_cli_arg().into(),
                target(source)?,
            ]);
        }
        Market::Remove(name) => args.extend(["remove".into(), target(name)?]),
        Market::Update(name) => {
            args.push("update".into());
            if let Some(name) = name {
                args.push(target(name)?);
            }
        }
    }
    Ok(args)
}

async fn checkout(w: &Worker, repo: Option<&str>) -> Result<Option<PathBuf>, String> {
    let Some(repo) = repo else { return Ok(None) };
    let id = repo.to_owned();
    with_db(w, move |db| {
        let item = db
            .get_repository(&id)
            .map_err(|e| e.to_string())?
            .ok_or("Repository not found")?;
        let path = PathBuf::from(item.path);
        if !path.is_absolute() || !path.is_dir() {
            return Err("The selected repository is unavailable.".into());
        }
        Ok(Some(path))
    })
    .await
}

async fn listings(dir: Option<&Path>) -> Result<Reply, String> {
    // Older CLIs can still manage installed plugins if marketplace listing fails.
    let installed = plugin::list_installed_plugins(dir).await?;
    let (marketplaces, marketplace_error) = match plugin::list_marketplaces(dir).await {
        Ok(ms) => (ms, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let mut catalog = plugin::catalog_from_listings(installed, &marketplaces);
    catalog.available.sort_by(|a, b| {
        b.update_available
            .cmp(&a.update_available)
            .then_with(|| a.installed.cmp(&b.installed))
            .then_with(|| b.install_count.cmp(&a.install_count))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.marketplace.cmp(&b.marketplace))
    });
    Ok(Reply::Listings(Arc::new(Listings {
        catalog,
        marketplaces,
        marketplace_error,
    })))
}

async fn invalidate(w: &Worker, repo: Option<&str>) -> Result<(), String> {
    crate::backend::settings::agents::mcp::invalidate(
        w,
        repo,
        Some(AgentBackendRuntimeHarness::ClaudeCode),
    )
    .await
}

async fn bulk(w: &Worker, repo: Option<&str>, dir: Option<&Path>) -> Result<Reply, String> {
    let mut result = BulkPluginUpdateResult {
        attempted: 0,
        succeeded: 0,
        failed: vec![],
    };
    let mut global = false;
    for p in plugin::list_installed_plugins(dir).await? {
        if !p.update_available && p.latest_known_version.is_some() {
            continue;
        }
        result.attempted += 1;
        let update = async {
            operation_scope(p.scope, true, repo)?;
            let args = op_args(PluginOp::Update, &target(&p.plugin_id)?, p.scope);
            plugin::run_claude_plugin_command(dir, &args).await
        }
        .await;
        match update {
            Ok(_) => {
                result.succeeded += 1;
                global |= !requires_repo(p.scope);
            }
            Err(err) => result.failed.push(format!(
                "{} ({}) — {err}",
                p.plugin_id,
                p.scope.as_cli_arg()
            )),
        }
    }
    if result.succeeded > 0 {
        invalidate(w, if global { None } else { repo }).await?;
    }
    Ok(Reply::Bulk(result))
}

pub async fn run(w: &Worker, request: Request) -> Result<Reply, String> {
    let repo = request.repo.as_deref();
    let selected = match &request.task {
        Task::Change(op, _, scope) => operation_scope(*scope, *op == PluginOp::Update, repo)?,
        Task::Marketplace(Market::Add { scope, .. }) => operation_scope(*scope, false, repo)?,
        _ => repo,
    };
    let path = checkout(w, selected).await?;
    match request.task {
        Task::List => return listings(path.as_deref()).await,
        Task::Change(op, id, scope) => {
            let id = target(&id)?;
            plugin::run_claude_plugin_command(path.as_deref(), &op_args(op, &id, scope)).await?;
            invalidate(w, selected).await?;
            if op == PluginOp::Uninstall {
                blocking(move || plugin::cleanup_plugin_configuration_if_not_installed(&id))
                    .await
                    .map_err(|e| e.to_string())??;
            }
        }
        Task::Bulk => return bulk(w, repo, path.as_deref()).await,
        Task::Marketplace(op) => {
            plugin::run_claude_plugin_command(path.as_deref(), &market_args(&op)?).await?;
        }
        Task::Configure(id) => {
            let config = blocking(move || plugin::load_plugin_configuration(&id, path.as_deref()))
                .await
                .map_err(|e| e.to_string())??;
            return Ok(Reply::Configuration(Box::new(config)));
        }
        Task::Save { id, server, values } => {
            blocking(move || match server {
                Some(server) => plugin::save_plugin_channel_configuration(
                    &id,
                    path.as_deref(),
                    &server,
                    values.0,
                ),
                None => plugin::save_plugin_top_level_configuration(&id, path.as_deref(), values.0),
            })
            .await
            .map_err(|e| e.to_string())??;
            invalidate(w, None).await?;
        }
    }
    Ok(Reply::Changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_stay_in_the_requested_context() {
        use PluginScope::*;
        for scope in [Project, Local] {
            assert!(operation_scope(scope, false, None).is_err());
            assert_eq!(
                operation_scope(scope, false, Some("fixture")).unwrap(),
                Some("fixture")
            );
        }
        assert_eq!(operation_scope(User, false, Some("fixture")).unwrap(), None);
        assert!(operation_scope(Managed, false, Some("fixture")).is_err());
        assert_eq!(
            operation_scope(Managed, true, Some("fixture")).unwrap(),
            None
        );
        assert_eq!(
            op_args(PluginOp::Install, "first@lab", Project),
            ["plugin", "install", "--scope", "project", "first@lab"]
        );
        assert_eq!(
            op_args(PluginOp::Update, "first@lab", Managed),
            ["plugin", "update", "--scope", "managed", "first@lab"]
        );
    }

    #[test]
    fn marketplace_verbs_and_targets_follow_the_cli() {
        assert_eq!(
            market_args(&Market::Add {
                source: " demo/repo ".into(),
                scope: PluginScope::Local
            })
            .unwrap(),
            [
                "plugin",
                "marketplace",
                "add",
                "--scope",
                "local",
                "demo/repo"
            ]
        );
        assert_eq!(
            market_args(&Market::Update(None)).unwrap(),
            ["plugin", "marketplace", "update"]
        );
        assert_eq!(
            market_args(&Market::Update(Some("lab".into()))).unwrap(),
            ["plugin", "marketplace", "update", "lab"]
        );
        assert_eq!(
            market_args(&Market::Remove("lab".into())).unwrap(),
            ["plugin", "marketplace", "remove", "lab"]
        );
        assert!(market_args(&Market::Remove("--all".into())).is_err());
        assert!(target(" ").is_err());
        assert!(target("-s").is_err());
    }

    #[test]
    fn configuration_inputs_are_not_formatted_with_the_command() {
        let task = Task::Save {
            id: "fixture".into(),
            server: None,
            values: Values(BTreeMap::from([(
                "test".into(),
                Value::String("private user input".into()),
            )])),
        };
        assert!(!format!("{task:?}").contains("private user input"));
    }
}
