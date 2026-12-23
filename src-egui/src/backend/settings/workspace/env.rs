//! Environment › the shell-env snapshot (`ShellEnvCard`) and the per-repo
//! env-provider panel (`EnvPanel`).
//!
//! Covers (`list_shell_env`,
//! `set_shell_env_denylist`, `reload_shell_env`, `get_env_sources`,
//! `set_env_provider_enabled`, `reload_env`, `repo_worktree_paths`) and
//! (`list_claudette_plugins`, the per-repo
//! plugin setting read/write). The plugin registry and the env cache are the
//! ones the terminal launcher already uses (`terminal::launch`), so a toggle
//! or reload here applies to the next terminal / agent spawn.

use std::collections::HashMap;
use std::path::Path;

use claudette::db::Database;
use claudette::plugin_runtime::host_api::WorkspaceInfo;
use claudette::plugin_runtime::manifest::{PluginKind, PluginSettingField};

use crate::terminal::launch::{env_cache, plugin_registry};

#[derive(Clone, PartialEq)]
pub struct ShellVar {
    pub name: String,
    pub value: String,
}

impl std::fmt::Debug for ShellVar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellVar")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShellEnvSnapshot {
    pub captured_at_ms: u128,
    pub forwarded: Vec<ShellVar>,
    pub inherited: Vec<ShellVar>,
    pub denied_built_in: Vec<String>,
    pub denied_user: Vec<String>,
    pub disabled: bool,
    pub source_files: Vec<String>,
    pub error: Option<String>,
}

fn user_denylist(db: &Database) -> Vec<String> {
    db.get_app_setting("shell_env:denylist")
        .ok()
        .flatten()
        .map(|s| {
            s.lines()
                .map(str::to_string)
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// `shell_rc_file_list`: the rc files the probe reads that exist.
fn shell_rc_files() -> Vec<String> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    let home = std::path::PathBuf::from(home);
    [
        ".zshrc",
        ".zprofile",
        ".zlogin",
        ".zshenv",
        ".bashrc",
        ".bash_profile",
        ".profile",
        ".config/fish/config.fish",
    ]
    .iter()
    .map(|rel| home.join(rel))
    .filter(|p| p.exists())
    .map(|p| p.to_string_lossy().into_owned())
    .collect()
}

/// `list_shell_env`.
pub fn shell_env_snapshot(db: &Database) -> ShellEnvSnapshot {
    let disabled = db
        .get_app_setting("shell_env:disabled")
        .ok()
        .flatten()
        .is_some_and(|v| v == "true");
    let base = ShellEnvSnapshot {
        denied_built_in: claudette::env::built_in_denylist(),
        denied_user: user_denylist(db),
        disabled,
        source_files: shell_rc_files(),
        ..Default::default()
    };
    let Some(env) = claudette::env::shell_env() else {
        return ShellEnvSnapshot {
            error: Some("Shell environment probe has not completed yet.".to_string()),
            ..base
        };
    };
    let vars = |m: &std::collections::BTreeMap<String, String>| {
        m.iter()
            .map(|(k, v)| ShellVar {
                name: k.clone(),
                value: v.clone(),
            })
            .collect()
    };
    ShellEnvSnapshot {
        captured_at_ms: env
            .captured_at
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0),
        forwarded: vars(&env.vars),
        inherited: vars(&env.inherited),
        ..base
    }
}

/// `set_shell_env_denylist`.
pub fn set_shell_env_denylist(db: &Database, patterns: Vec<String>) -> Result<(), String> {
    db.set_app_setting("shell_env:denylist", &patterns.join("\n"))
        .map_err(|e| e.to_string())?;
    claudette::env::invalidate_shell_env();
    claudette::env::prewarm_shell_env(patterns.into_iter().filter(|s| !s.is_empty()).collect());
    Ok(())
}

/// `reload_shell_env`.
pub fn reload_shell_env(db: &Database) {
    claudette::env::invalidate_shell_env();
    claudette::env::prewarm_shell_env(user_denylist(db));
}

/// One env-provider row (`EnvSourceInfo`).
#[derive(Debug, Clone, PartialEq)]
pub struct EnvSourceInfo {
    pub plugin_name: String,
    pub display_name: String,
    pub detected: bool,
    pub enabled: bool,
    /// The provider's CLI is not on PATH.
    pub unavailable: bool,
    pub vars_contributed: usize,
    pub cached: bool,
    pub evaluated_at_ms: u128,
    pub error: Option<String>,
}

/// The parts of `ClaudettePluginInfo` the panel reads.
#[derive(Debug, Clone, PartialEq)]
pub struct EnvPluginInfo {
    pub name: String,
    pub display_name: String,
    pub enabled: bool,
    pub settings_schema: Vec<PluginSettingField>,
    pub setting_values: HashMap<String, serde_json::Value>,
}

/// The repository's main checkout as a resolve target
/// (`workspace_info_for_repo`).
pub(super) fn repo_target(db: &Database, repo_id: &str) -> Result<(String, WorkspaceInfo), String> {
    let repo = db
        .get_repository(repo_id)
        .map_err(|e| e.to_string())?
        .ok_or("Repository not found")?;
    let info = WorkspaceInfo {
        id: format!("repo:{}", repo.id),
        name: repo.name.clone(),
        branch: String::new(),
        worktree_path: repo.path.clone(),
        repo_path: repo.path.clone(),
        repo_id: Some(repo.id.clone()),
        code_trust: None,
    };
    Ok((repo.path, info))
}

/// Env-provider manifests, sorted by name, and the repo's disabled set.
pub fn placeholders(db: &Database, repo_id: &str) -> (Vec<EnvPluginInfo>, Vec<String>) {
    let registry = plugin_registry(Some(db));
    let mut plugins: Vec<EnvPluginInfo> = registry
        .plugins
        .iter()
        .filter(|(_, p)| p.manifest.kind == PluginKind::EnvProvider)
        .map(|(name, p)| {
            let effective = registry.effective_config(name);
            EnvPluginInfo {
                name: p.manifest.name.clone(),
                display_name: p.manifest.display_name.clone(),
                enabled: !registry.is_disabled(name),
                settings_schema: p.manifest.settings.clone(),
                setting_values: p
                    .manifest
                    .settings
                    .iter()
                    .map(|f| {
                        let k = f.key().to_string();
                        let v = effective
                            .get(&k)
                            .cloned()
                            .unwrap_or(serde_json::Value::Null);
                        (k, v)
                    })
                    .collect(),
            }
        })
        .collect();
    plugins.sort_by(|a, b| a.name.cmp(&b.name));
    let mut disabled: Vec<String> = claudette::env_provider::load_disabled_providers(db, repo_id)
        .into_iter()
        .collect();
    disabled.sort();
    (plugins, disabled)
}

/// `enabled_key`.
pub fn enabled_key(repo_id: &str, plugin: &str) -> String {
    format!("repo:{repo_id}:env_provider:{plugin}:enabled")
}

/// `repo_worktree_paths`: the main checkout plus every workspace worktree.
pub(super) fn repo_worktree_paths(db: &Database, repo_id: &str) -> Vec<String> {
    let Ok(Some(repo)) = db.get_repository(repo_id) else {
        return Vec::new();
    };
    let mut paths = vec![repo.path.clone()];
    if let Ok(workspaces) = db.list_workspaces() {
        paths.extend(
            workspaces
                .into_iter()
                .filter(|w| w.repository_id == repo_id)
                .filter_map(|w| w.worktree_path)
                .filter(|p| *p != repo.path),
        );
    }
    paths
}

/// `set_env_provider_enabled`: only the disabled case is stored.
pub fn set_provider_enabled(
    db: &Database,
    repo_id: &str,
    plugin: &str,
    enabled: bool,
) -> Result<(), String> {
    let key = enabled_key(repo_id, plugin);
    if enabled {
        db.delete_app_setting(&key).map_err(|e| e.to_string())?;
    } else {
        db.set_app_setting(&key, "false")
            .map_err(|e| e.to_string())?;
    }
    for path in repo_worktree_paths(db, repo_id) {
        env_cache().invalidate(Path::new(&path), Some(plugin));
    }
    Ok(())
}

/// `reload_env` with no plugin: evict every provider for the checkout.
pub fn reload_env(db: &Database, repo_id: &str) -> Result<(), String> {
    let (worktree, _) = repo_target(db, repo_id)?;
    env_cache().invalidate(Path::new(&worktree), None);
    Ok(())
}

fn override_prefix(repo_id: &str, plugin: &str) -> String {
    format!("repo:{repo_id}:plugin:{plugin}:setting:")
}

/// `get_claudette_plugin_repo_settings`: only the keys set per repo.
pub fn repo_overrides(
    db: &Database,
    repo_id: &str,
    plugin: &str,
) -> HashMap<String, serde_json::Value> {
    let prefix = override_prefix(repo_id, plugin);
    db.list_app_settings_with_prefix(&prefix)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| {
            let value = serde_json::from_str(&v).ok()?;
            Some((k[prefix.len()..].to_string(), value))
        })
        .collect()
}

/// `set_claudette_plugin_repo_setting` (`None` clears it). The registry is
/// rediscovered per resolve, so only the stored value and the cache change.
pub fn set_repo_override(
    db: &Database,
    repo_id: &str,
    plugin: &str,
    key: &str,
    value: Option<serde_json::Value>,
) -> Result<(), String> {
    let storage_key = format!("{}{key}", override_prefix(repo_id, plugin));
    match value.filter(|v| !v.is_null()) {
        None => db.delete_app_setting(&storage_key),
        Some(v) => {
            let text = serde_json::to_string(&v).map_err(|e| e.to_string())?;
            db.set_app_setting(&storage_key, &text)
        }
    }
    .map_err(|e| e.to_string())?;
    for path in repo_worktree_paths(db, repo_id) {
        env_cache().invalidate(Path::new(&path), Some(plugin));
    }
    Ok(())
}

/// The disabled set as a `HashSet` (tests).
#[cfg(test)]
pub fn disabled_set(db: &Database, repo_id: &str) -> std::collections::HashSet<String> {
    claudette::env_provider::load_disabled_providers(db, repo_id)
}
