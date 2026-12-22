//! Agent launches in an untrusted workspace.
//!
//! The agent may read the worktree, but its CLI must not load the worktree's
//! own config (hooks, MCP servers, helpers), and no MCP server may start
//! there: a stdio server's cwd is the worktree, and even `npx <pkg>` runs
//! `node_modules/.bin` from it.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::agent::AgentSettings;
use crate::agent_backend::AgentBackendRuntime;
use crate::agent_mcp::server::SERVER_NAME;
use crate::env_provider::ResolvedEnv;
use crate::model::CodeTrust;

/// Claudette's own MCP server: this executable, nothing from the worktree.
fn is_claudette_server(name: &str, server: &Value) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    name == SERVER_NAME
        && server["command"].as_str() == Some(exe.to_string_lossy().as_ref())
        && server["args"] == json!(["--agent-mcp"])
}

/// A server reached over the network. `headersHelper` is a local command.
fn is_remote_server(server: &Value) -> bool {
    server.get("command").is_none()
        && server.get("headersHelper").is_none()
        && server.get("url").and_then(Value::as_str).is_some()
}

/// Drop every server from a Claude `--mcp-config` that would start a process
/// in the worktree. Unreadable config drops everything.
pub fn safe_mcp_config(config: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(config).ok()?;
    let kept: serde_json::Map<String, Value> = parsed
        .get("mcpServers")?
        .as_object()?
        .iter()
        .filter(|(name, server)| is_claudette_server(name, server) || is_remote_server(server))
        .map(|(name, server)| (name.clone(), server.clone()))
        .collect();
    (!kept.is_empty()).then(|| json!({ "mcpServers": kept }).to_string())
}

/// Settings for a Claude launch. Untrusted code gets only safe MCP servers
/// and none of the user's extra flags, which could load project config again.
pub(crate) fn claude_settings(
    settings: &AgentSettings,
    trust: CodeTrust,
) -> Cow<'_, AgentSettings> {
    if trust.is_trusted() {
        return Cow::Borrowed(settings);
    }
    let mut safe = settings.clone();
    safe.mcp_config = settings.mcp_config.as_deref().and_then(safe_mcp_config);
    safe.extra_claude_flags.clear();
    Cow::Owned(safe)
}

/// Keep Claude from loading the worktree's `.claude/` and `.mcp.json`, and
/// switch off the plugins listed in `plugins`. The flags go first, so the
/// prompt stays the last argument.
pub(crate) fn claude_args(
    args: Vec<String>,
    trust: CodeTrust,
    plugins: impl FnOnce() -> Result<Vec<String>, String>,
) -> Result<Vec<String>, String> {
    if trust.is_trusted() {
        return Ok(args);
    }
    let args = without_plugins(args, plugins()?)?;
    Ok(["--setting-sources", "user", "--strict-mcp-config"]
        .map(str::to_string)
        .into_iter()
        .chain(args)
        .collect())
}

/// Turn `plugins` off in the `--settings` JSON of a Claude launch.
///
/// A plugin can bring a language server, which Claude starts in the worktree:
/// typescript-language-server then loads the worktree's own `tsserver.js`.
/// `--strict-mcp-config` stops only a plugin's MCP servers. Our hook bridge is
/// in the same JSON and keeps working. Checked with Claude 2.1.355.
pub(crate) fn without_plugins(
    mut args: Vec<String>,
    plugins: Vec<String>,
) -> Result<Vec<String>, String> {
    if plugins.is_empty() {
        return Ok(args);
    }
    let off: serde_json::Map<String, Value> = plugins
        .into_iter()
        .map(|id| (id, Value::Bool(false)))
        .collect();
    match args.iter().position(|a| a == "--settings") {
        Some(flag) => {
            let mut settings: Value = args
                .get(flag + 1)
                .and_then(|json| serde_json::from_str(json).ok())
                .filter(Value::is_object)
                .ok_or("Could not read the settings of this Claude launch")?;
            settings["enabledPlugins"] = Value::Object(off);
            args[flag + 1] = settings.to_string();
        }
        None => {
            let settings = json!({ "enabledPlugins": off }).to_string();
            args.splice(0..0, ["--settings".to_string(), settings]);
        }
    }
    Ok(args)
}

/// Every plugin the user has installed or enabled, as Claude will see it with
/// this backend and env. `Err` when a list exists but can't be read, because
/// Claude may still read it and start what we missed.
pub(crate) fn claude_plugins(
    runtime: &AgentBackendRuntime,
    env: Option<&ResolvedEnv>,
) -> Result<Vec<String>, String> {
    let var = |key: &str| -> Option<PathBuf> {
        let from_runtime = runtime.env.iter().rev().find(|(k, _)| k == key);
        let value = match (from_runtime, env.and_then(|env| env.vars.get(key))) {
            (Some((_, value)), _) => Some(value.into()),
            (None, Some(value)) => value.as_ref().map(Into::into),
            (None, None) => std::env::var_os(key),
        };
        value.filter(|v| !v.is_empty()).map(PathBuf::from)
    };
    let config_dir = runtime
        .claude_config_dir
        .clone()
        .or_else(|| var(crate::claude_accounts::CLAUDE_CONFIG_DIR_ENV))
        .or_else(|| dirs::home_dir().map(|home| home.join(".claude")))
        .ok_or("Could not find Claude's config folder")?;
    let plugins_dir =
        var("CLAUDE_CODE_PLUGIN_CACHE_DIR").unwrap_or_else(|| config_dir.join("plugins"));
    list_claude_plugins(&config_dir, &plugins_dir)
}

fn list_claude_plugins(config_dir: &Path, plugins_dir: &Path) -> Result<Vec<String>, String> {
    let mut ids = BTreeSet::new();
    for (file, key, required) in [
        (config_dir.join("settings.json"), "enabledPlugins", false),
        (plugins_dir.join("installed_plugins.json"), "plugins", true),
    ] {
        let unreadable = |why: String| {
            format!(
                "Claude can't start here: this workspace holds code from a fork, and the list of \
                 plugins to switch off could not be read from {}: {why}",
                file.display()
            )
        };
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(unreadable(e.to_string())),
        };
        let doc: Value = serde_json::from_str(&text).map_err(|e| unreadable(e.to_string()))?;
        match doc.get(key) {
            Some(Value::Object(plugins)) => ids.extend(plugins.keys().cloned()),
            None if !required && doc.is_object() => {}
            _ => return Err(unreadable(format!("unexpected \"{key}\""))),
        }
    }
    Ok(ids.into_iter().collect())
}

/// Codex flags that keep the worktree's `.codex/` disabled.
///
/// Codex loads it once the repository is trusted, and trusts the repository
/// by itself when a thread starts with a writable sandbox. An explicit
/// `untrusted` entry for the worktree wins over both. Verified with codex
/// 0.174: `project_root_markers=[]` does not stop it, and neither does the
/// dotted `projects."<path>".trust_level=` form.
pub(crate) fn codex_args(working_dir: &Path) -> Vec<String> {
    let mut paths = vec![working_dir.to_string_lossy().into_owned()];
    if let Ok(canonical) = working_dir.canonicalize() {
        let canonical = canonical.to_string_lossy();
        paths.push(crate::path::strip_verbatim_prefix(&canonical).to_string());
    }
    paths.dedup();
    let entries: Vec<String> = paths
        .iter()
        // A JSON string is also a valid TOML basic string.
        .map(|path| {
            format!(
                "{}={{trust_level=\"untrusted\"}}",
                Value::from(path.as_str())
            )
        })
        .collect();
    vec![
        "-c".into(),
        format!("projects={{{}}}", entries.join(",")),
        // A plugin can bring stdio MCP servers of its own.
        "-c".into(),
        "features.plugins=false".into(),
    ]
}

/// Switch off the command-based servers in the user's own Codex config:
/// Codex starts them in the worktree. `effective` is the `config` object of
/// Codex's `config/read`. The result is Claude-shaped, like `mcp_config`.
pub(crate) fn disable_codex_servers(mcp_config: Option<&str>, effective: &Value) -> Option<String> {
    let mut servers = mcp_config
        .and_then(|c| serde_json::from_str::<Value>(c).ok())
        .and_then(|v| v.get("mcpServers")?.as_object().cloned())
        .unwrap_or_default();
    for (name, server) in effective
        .get("mcp_servers")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        if let Some(command) = server.get("command").and_then(Value::as_str)
            && !servers.contains_key(name)
        {
            servers.insert(
                name.clone(),
                json!({ "command": command, "enabled": false }),
            );
        }
    }
    (!servers.is_empty()).then(|| json!({ "mcpServers": servers }).to_string())
}

/// ACP agents each load project config their own way, with no common switch.
pub(crate) fn refuse_acp(trust: CodeTrust, label: &str) -> Result<(), String> {
    if trust.is_trusted() {
        return Ok(());
    }
    Err(format!(
        "{label} can't run here: this workspace holds code from a fork, and {label} has no way \
         to ignore the fork's own config files. Use Claude Code or Codex, or allow this \
         workspace's code first."
    ))
}

/// Thread config that puts the git guard in the env of Codex's shell
/// commands. Codex builds that env from its own policy (`inherit = "core"`
/// drops everything else), so the process env alone does not reach them.
///
/// Starts from an empty env: the user's own `GIT_CONFIG_*` values can hold a
/// credential, and must not reach a shell they were kept out of.
pub(crate) async fn codex_shell_guard(working_dir: &Path) -> Vec<(String, Value)> {
    super::git_guard::env_overlay(working_dir, |_| None)
        .await
        .into_iter()
        .filter_map(|(key, value)| {
            let value = Value::String(value?);
            Some((format!("shell_environment_policy.set.{key}"), value))
        })
        .collect()
}

/// Add [`codex_shell_guard`] to a `thread/start` or `thread/resume` request.
pub(crate) fn add_codex_thread_config(params: &mut Option<Value>, entries: &[(String, Value)]) {
    if entries.is_empty() {
        return;
    }
    let params = params.get_or_insert_with(|| json!({}));
    if !params["config"].is_object() {
        params["config"] = json!({});
    }
    for (key, value) in entries {
        params["config"][key] = value.clone();
    }
}
