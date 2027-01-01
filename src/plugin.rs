use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum PluginScope {
    Managed,
    User,
    Project,
    Local,
}

impl PluginScope {
    fn precedence(self) -> u8 {
        match self {
            Self::Local => 0,
            Self::Project => 1,
            Self::User => 2,
            Self::Managed => 3,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstalledPluginsFile {
    #[allow(dead_code)]
    version: Option<u8>,
    #[serde(default)]
    plugins: BTreeMap<String, Vec<InstalledPluginEntry>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstalledPluginEntry {
    scope: PluginScope,
    #[serde(default)]
    project_path: Option<String>,
    install_path: String,
}
#[derive(Default)]
struct SettingsDocs {
    user: Value,
    project: Value,
    local: Value,
}

pub fn enabled_plugin_install_paths(project_path: Option<&Path>) -> Vec<PathBuf> {
    let installed = load_installed_plugins_file();
    let docs = load_settings_docs(project_path);
    let mut roots = Vec::new();

    for (plugin_id, installs) in installed.plugins {
        if !effective_plugin_enabled(&docs, &plugin_id) {
            continue;
        }
        if let Some(install) = select_installation(&installs, project_path) {
            roots.push(PathBuf::from(&install.install_path));
        }
    }

    roots.sort();
    roots.dedup();
    roots
}

fn ensure_object<'a>(map: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    if !map.get(key).is_some_and(Value::is_object) {
        map.insert(key.to_string(), Value::Object(Map::new()));
    }
    map.get_mut(key)
        .and_then(Value::as_object_mut)
        .expect("value was just initialized as object")
}

fn read_json_object(path: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(path) {
        Ok(contents) => serde_json::from_str::<Value>(&contents)
            .map_err(|e| format!("Failed to parse {}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Object(Map::new())),
        Err(e) => Err(format!("Failed to read {}: {e}", path.display())),
    }
}

fn write_json_object(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }

    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| format!("Failed to serialize {}: {e}", path.display()))?;
    std::fs::write(path, bytes).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

fn read_secure_storage_object() -> Result<Value, String> {
    if let Some(path) = secure_storage_file_override() {
        return read_json_object(&path);
    }

    #[cfg(target_os = "macos")]
    {
        let account = std::env::var("USER").unwrap_or_else(|_| "root".to_string());
        let output = crate::process::std_command("security")
            .args([
                "find-generic-password",
                "-s",
                "Claude Code-credentials",
                "-a",
                &account,
                "-w",
            ])
            .output()
            .map_err(|e| format!("Failed to run security command: {e}"))?;

        if output.status.success() {
            let stdout = String::from_utf8(output.stdout)
                .map_err(|e| format!("Invalid UTF-8 in keychain payload: {e}"))?;
            return serde_json::from_str::<Value>(&stdout)
                .map_err(|e| format!("Failed to parse Claude Code keychain payload: {e}"));
        }

        Ok(Value::Object(Map::new()))
    }

    #[cfg(not(target_os = "macos"))]
    {
        let path = claude_config_home_dir().join(".credentials.json");
        read_json_object(&path)
    }
}

fn write_secure_storage_object(value: &Value) -> Result<(), String> {
    if let Some(path) = secure_storage_file_override() {
        return write_json_object(&path, value);
    }

    #[cfg(target_os = "macos")]
    {
        let account = std::env::var("USER").unwrap_or_else(|_| "root".to_string());
        let json = serde_json::to_string(value)
            .map_err(|e| format!("Failed to serialize keychain payload: {e}"))?;
        let output = crate::process::std_command("security")
            .args([
                "add-generic-password",
                "-U",
                "-a",
                &account,
                "-s",
                "Claude Code-credentials",
                "-w",
                &json,
            ])
            .output()
            .map_err(|e| format!("Failed to update Claude Code keychain entry: {e}"))?;

        if output.status.success() {
            return Ok(());
        }

        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }

    #[cfg(not(target_os = "macos"))]
    {
        let path = claude_config_home_dir().join(".credentials.json");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
        }

        let bytes = serde_json::to_vec_pretty(value)
            .map_err(|e| format!("Failed to serialize {}: {e}", path.display()))?;
        std::fs::write(&path, bytes)
            .map_err(|e| format!("Failed to write {}: {e}", path.display()))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mut permissions = std::fs::metadata(&path)
                .map_err(|e| format!("Failed to read {} metadata: {e}", path.display()))?
                .permissions();
            permissions.set_mode(0o600);
            std::fs::set_permissions(&path, permissions)
                .map_err(|e| format!("Failed to chmod {}: {e}", path.display()))?;
        }

        Ok(())
    }
}

pub fn load_secure_secret(bucket: &str, key: &str) -> Result<Option<String>, String> {
    let storage = read_secure_storage_object()?;
    Ok(storage
        .get(bucket)
        .and_then(Value::as_object)
        .and_then(|secrets| secrets.get(key))
        .and_then(Value::as_str)
        .map(String::from))
}

pub fn save_secure_secret(bucket: &str, key: &str, value: &str) -> Result<(), String> {
    let mut storage = read_secure_storage_object()?;
    let root = storage
        .as_object_mut()
        .ok_or("Secure storage must be a JSON object")?;
    let bucket = ensure_object(root, bucket);
    bucket.insert(key.to_string(), Value::String(value.to_string()));
    write_secure_storage_object(&storage)
}

pub fn delete_secure_secret(bucket: &str, key: &str) -> Result<(), String> {
    let mut storage = read_secure_storage_object()?;
    if let Some(root) = storage.as_object_mut()
        && let Some(secrets) = root.get_mut(bucket).and_then(Value::as_object_mut)
    {
        secrets.remove(key);
        if secrets.is_empty() {
            root.remove(bucket);
        }
    }
    write_secure_storage_object(&storage)
}

fn load_settings_docs(repo_path: Option<&Path>) -> SettingsDocs {
    let user =
        read_json_object(&user_settings_path()).unwrap_or_else(|_| Value::Object(Map::new()));
    let project = repo_path
        .map(|repo_path| {
            read_json_object(&repo_path.join(".claude/settings.json"))
                .unwrap_or_else(|_| Value::Object(Map::new()))
        })
        .unwrap_or_else(|| Value::Object(Map::new()));
    let local = repo_path
        .map(|repo_path| {
            read_json_object(&repo_path.join(".claude/settings.local.json"))
                .unwrap_or_else(|_| Value::Object(Map::new()))
        })
        .unwrap_or_else(|| Value::Object(Map::new()));

    SettingsDocs {
        user,
        project,
        local,
    }
}

fn effective_plugin_enabled(docs: &SettingsDocs, plugin_id: &str) -> bool {
    plugin_enabled_at(&docs.local, plugin_id)
        .or_else(|| plugin_enabled_at(&docs.project, plugin_id))
        .or_else(|| plugin_enabled_at(&docs.user, plugin_id))
        .unwrap_or(false)
}

fn plugin_enabled_at(doc: &Value, plugin_id: &str) -> Option<bool> {
    doc.get("enabledPlugins")
        .and_then(Value::as_object)
        .and_then(|plugins| plugins.get(plugin_id))
        .map(|value| value.as_bool() == Some(true))
}

fn load_installed_plugins_file() -> InstalledPluginsFile {
    let path = plugins_root().join("installed_plugins.json");
    let Ok(contents) = std::fs::read_to_string(path) else {
        return InstalledPluginsFile {
            plugins: BTreeMap::new(),
            version: None,
        };
    };

    serde_json::from_str::<InstalledPluginsFile>(&contents).unwrap_or(InstalledPluginsFile {
        plugins: BTreeMap::new(),
        version: None,
    })
}

/// Install directory of the active installation of the plugin named
/// `plugin_name` (the part of `name@marketplace` before the `@`), for the
/// given repository. Used to find a plugin's agent definitions.
pub fn plugin_install_dir(plugin_name: &str, repo_path: Option<&Path>) -> Option<PathBuf> {
    let installed = load_installed_plugins_file();
    installed
        .plugins
        .iter()
        .filter(|(id, _)| id.split('@').next() == Some(plugin_name))
        .find_map(|(_, installs)| select_installation(installs, repo_path))
        .map(|install| PathBuf::from(&install.install_path))
}

/// Claude Code's config directory: `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub fn claude_config_dir() -> PathBuf {
    claude_config_home_dir()
}

fn select_installation<'a>(
    installs: &'a [InstalledPluginEntry],
    repo_path: Option<&Path>,
) -> Option<&'a InstalledPluginEntry> {
    let repo_path = repo_path.map(normalize_path_for_compare);
    installs
        .iter()
        .filter(|install| match install.scope {
            PluginScope::Managed | PluginScope::User => true,
            PluginScope::Project | PluginScope::Local => repo_path
                .as_ref()
                .zip(install.project_path.as_ref())
                .is_some_and(|(repo_path, project_path)| repo_path == project_path),
        })
        .min_by_key(|install| install.scope.precedence())
}

pub(crate) fn plugin_manifest_candidate_paths(install_path: &Path) -> [PathBuf; 2] {
    [
        install_path.join(".claude-plugin/plugin.json"),
        install_path.join("plugin.json"),
    ]
}

fn user_settings_path() -> PathBuf {
    claude_config_home_dir().join("settings.json")
}

fn plugins_root() -> PathBuf {
    if let Some(override_dir) = std::env::var_os("CLAUDE_CODE_PLUGIN_CACHE_DIR") {
        PathBuf::from(override_dir)
    } else {
        claude_config_home_dir().join("plugins")
    }
}

fn claude_config_home_dir() -> PathBuf {
    if let Some(override_dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        PathBuf::from(override_dir)
    } else {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".claude")
    }
}

fn secure_storage_file_override() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_TEST_CREDENTIALS_FILE").map(PathBuf::from)
}

fn normalize_path_for_compare(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, sync::Mutex};

    /// Serialize the few tests that override Claude-specific env vars so they
    /// never leak into one another.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct ClaudeEnvGuard {
        claude_config_dir: Option<OsString>,
        credentials_file: Option<OsString>,
    }

    impl ClaudeEnvGuard {
        fn override_with(
            claude_config_dir: Option<&Path>,
            credentials_file: Option<&Path>,
        ) -> Self {
            let guard = Self {
                claude_config_dir: std::env::var_os("CLAUDE_CONFIG_DIR"),
                credentials_file: std::env::var_os("CLAUDE_TEST_CREDENTIALS_FILE"),
            };
            match claude_config_dir {
                Some(path) => unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", path) },
                None => unsafe { std::env::remove_var("CLAUDE_CONFIG_DIR") },
            }
            match credentials_file {
                Some(path) => unsafe { std::env::set_var("CLAUDE_TEST_CREDENTIALS_FILE", path) },
                None => unsafe { std::env::remove_var("CLAUDE_TEST_CREDENTIALS_FILE") },
            }
            guard
        }
    }

    impl Drop for ClaudeEnvGuard {
        fn drop(&mut self) {
            match &self.claude_config_dir {
                Some(value) => unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", value) },
                None => unsafe { std::env::remove_var("CLAUDE_CONFIG_DIR") },
            }
            match &self.credentials_file {
                Some(value) => unsafe { std::env::set_var("CLAUDE_TEST_CREDENTIALS_FILE", value) },
                None => unsafe { std::env::remove_var("CLAUDE_TEST_CREDENTIALS_FILE") },
            }
        }
    }

    #[test]
    fn effective_plugin_enabled_prefers_more_specific_sources() {
        let docs = SettingsDocs {
            local: serde_json::json!({
                "enabledPlugins": { "plugin@market": false }
            }),
            project: serde_json::json!({
                "enabledPlugins": { "plugin@market": true }
            }),
            user: serde_json::json!({
                "enabledPlugins": { "plugin@market": true }
            }),
        };

        assert!(!effective_plugin_enabled(&docs, "plugin@market"));
    }

    #[test]
    fn select_installation_prefers_local_then_project_then_user() {
        let repo = Path::new("/tmp/repo");
        let installs = vec![
            InstalledPluginEntry {
                install_path: "/user".into(),
                project_path: None,
                scope: PluginScope::User,
            },
            InstalledPluginEntry {
                install_path: "/project".into(),
                project_path: Some("/tmp/repo".into()),
                scope: PluginScope::Project,
            },
            InstalledPluginEntry {
                install_path: "/local".into(),
                project_path: Some("/tmp/repo".into()),
                scope: PluginScope::Local,
            },
        ];

        let selected = select_installation(&installs, Some(repo)).unwrap();
        assert_eq!(selected.install_path, "/local");
    }

    #[test]
    fn enabled_plugin_install_paths_reads_fixture_state() {
        let _guard = ENV_LOCK.lock().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let claude_dir = temp.path().join(".claude");
        let plugins_dir = claude_dir.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();
        std::fs::write(
            claude_dir.join("settings.json"),
            serde_json::json!({
                "enabledPlugins": {
                    "demo@market": true
                }
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            plugins_dir.join("installed_plugins.json"),
            serde_json::json!({
                "version": 2,
                "plugins": {
                    "demo@market": [
                        {
                            "scope": "user",
                            "installPath": "/tmp/demo"
                        }
                    ]
                }
            })
            .to_string(),
        )
        .unwrap();

        let _env = ClaudeEnvGuard::override_with(Some(&claude_dir), None);
        let paths = enabled_plugin_install_paths(None);

        assert_eq!(paths, vec![PathBuf::from("/tmp/demo")]);
    }
}
