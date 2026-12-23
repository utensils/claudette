//! Settings › Plugins: Claudette's Lua plugins (SCM, env providers,
//! language grammars) and the Rust built-ins. The app keeps no
//! long-lived registry (terminal launches rediscover per spawn), so every
//! read discovers fresh and hydrates the `app_settings` overrides; writes
//! go straight to `app_settings` with the desktop's keys:
//! `plugin:{name}:enabled = "false"`, `plugin:{name}:setting:{key} = <json>`,
//! `builtin_plugin:{name}:enabled = "false"`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use claudette::db::Database;
use claudette::plugin_runtime::PluginRegistry;
use claudette::plugin_runtime::manifest::{PluginKind, PluginSettingField};
use serde_json::Value;

/// `ClaudettePluginInfo`.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginInfo {
    pub name: String,
    pub display_name: String,
    pub version: String,
    pub description: String,
    pub kind: PluginKind,
    pub required_clis: Vec<String>,
    pub cli_available: bool,
    pub enabled: bool,
    pub settings_schema: Vec<PluginSettingField>,
    /// Effective value per declared setting (`Null` when unset).
    pub setting_values: HashMap<String, Value>,
    /// Grammar plugins: contributed file extensions, deduplicated in
    /// order; empty while disabled (the grammar registry lists enabled
    /// plugins only, which is the React UI's cue).
    pub extensions: Vec<String>,
}

/// `BuiltinPluginInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinInfo {
    pub name: String,
    pub title: String,
    pub description: String,
    pub enabled: bool,
}

pub fn plugin_dir() -> PathBuf {
    claudette::path::claudette_home().join("plugins")
}

/// Seed the bundled plugins once per process (the desktop does it at
/// startup; `terminal::launch` does the same for its own registry).
pub fn seed_once(dir: &Path) {
    static SEEDED: std::sync::Once = std::sync::Once::new();
    SEEDED.call_once(|| {
        let _ = std::fs::create_dir_all(dir);
        for w in claudette::plugin_runtime::seed::seed_bundled_plugins(dir) {
            tracing::warn!(target: "claudette::plugin", "{w}");
        }
    });
}

/// Discover `dir` and apply the persisted disables and setting overrides
/// (the desktop's startup hydration).
pub fn registry_for(dir: &Path, db: &Database) -> PluginRegistry {
    let registry = PluginRegistry::discover(dir);
    if let Ok(entries) = db.list_app_settings_with_prefix("plugin:") {
        for (key, value) in entries {
            let rest = &key["plugin:".len()..];
            if let Some((plugin, tail)) = rest.split_once(':') {
                if tail == "enabled" && value == "false" {
                    registry.set_disabled(plugin, true);
                } else if let Some(setting) = tail.strip_prefix("setting:")
                    && let Ok(v) = serde_json::from_str::<Value>(&value)
                {
                    registry.set_setting(plugin, setting, Some(v));
                }
            }
        }
    }
    registry
}

fn kind_sort_key(kind: PluginKind) -> u8 {
    match kind {
        PluginKind::Scm => 0,
        PluginKind::EnvProvider => 1,
        PluginKind::LanguageGrammar => 2,
    }
}

/// `list_claudette_plugins`: by kind (SCM, env, grammar), then name.
pub fn list(registry: &PluginRegistry) -> Vec<PluginInfo> {
    let mut out: Vec<PluginInfo> = registry
        .plugins
        .iter()
        .map(|(name, plugin)| {
            let m = &plugin.manifest;
            let effective = registry.effective_config(name);
            let setting_values = m
                .settings
                .iter()
                .map(|f| {
                    let key = f.key().to_string();
                    let v = effective.get(&key).cloned().unwrap_or(Value::Null);
                    (key, v)
                })
                .collect();
            let enabled = !registry.is_disabled(name);
            let mut extensions: Vec<String> = Vec::new();
            if enabled && m.kind == PluginKind::LanguageGrammar {
                for ext in m.languages.iter().flat_map(|l| l.extensions.iter()) {
                    if !extensions.contains(ext) {
                        extensions.push(ext.clone());
                    }
                }
            }
            PluginInfo {
                name: m.name.clone(),
                display_name: m.display_name.clone(),
                version: m.version.clone(),
                description: m.description.clone(),
                kind: m.kind,
                required_clis: m.required_clis.clone(),
                cli_available: plugin.cli_available,
                enabled,
                settings_schema: m.settings.clone(),
                setting_values,
                extensions,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        (kind_sort_key(a.kind), a.name.as_str()).cmp(&(kind_sort_key(b.kind), b.name.as_str()))
    });
    out
}

/// `list_builtin_claudette_plugins`.
pub fn builtins(db: &Database) -> Vec<BuiltinInfo> {
    claudette::agent_mcp::BUILTIN_PLUGINS
        .iter()
        .map(|p| BuiltinInfo {
            name: p.name.to_string(),
            title: p.title.to_string(),
            description: p.description.to_string(),
            enabled: claudette::agent_mcp::is_builtin_plugin_enabled(db, p.name),
        })
        .collect()
}

/// `set_claudette_plugin_enabled`: only the disabled state is stored.
pub fn set_enabled(db: &Database, dir: &Path, name: &str, enabled: bool) -> Result<(), String> {
    if !PluginRegistry::discover(dir).plugins.contains_key(name) {
        return Err(format!("unknown plugin: {name}"));
    }
    let key = format!("plugin:{name}:enabled");
    if enabled {
        db.delete_app_setting(&key)
    } else {
        db.set_app_setting(&key, "false")
    }
    .map_err(|e| e.to_string())?;
    forget_exports(name);
    Ok(())
}

/// Cached exports were produced under the old switch or setting. Also covers
/// trust granted while a provider was off, which no watched file shows.
fn forget_exports(plugin: &str) {
    crate::terminal::launch::env_cache().invalidate_plugin_everywhere(plugin);
}

/// `set_claudette_plugin_setting`: `None` clears the override.
pub fn set_setting(
    db: &Database,
    name: &str,
    key: &str,
    value: Option<&Value>,
) -> Result<(), String> {
    let storage = format!("plugin:{name}:setting:{key}");
    match value {
        None | Some(Value::Null) => db.delete_app_setting(&storage),
        Some(v) => db.set_app_setting(&storage, &v.to_string()),
    }
    .map_err(|e| e.to_string())?;
    forget_exports(name);
    Ok(())
}

/// `set_builtin_claudette_plugin_enabled`.
pub fn set_builtin_enabled(db: &Database, name: &str, enabled: bool) -> Result<(), String> {
    if !claudette::agent_mcp::BUILTIN_PLUGINS
        .iter()
        .any(|p| p.name == name)
    {
        return Err(format!("unknown built-in plugin: {name}"));
    }
    let key = claudette::agent_mcp::builtin_plugin_setting_key(name);
    if enabled {
        db.delete_app_setting(&key)
    } else {
        db.set_app_setting(&key, "false")
    }
    .map_err(|e| e.to_string())
}

/// `reseed_bundled_plugins`: overwrite unmodified bundled copies.
pub fn reseed(dir: &Path) -> Vec<String> {
    let warnings = claudette::plugin_runtime::seed::reseed_bundled_plugins_force(dir);
    for name in PluginRegistry::discover(dir).plugins.keys() {
        forget_exports(name);
    }
    warnings
}
