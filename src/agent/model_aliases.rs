//! Pins Claude Code's model nicknames to concrete model ids.
//!
//! Claude Code resolves `opus`, `sonnet`, `haiku` and `fable` through its own
//! alias table, so the version behind a nickname depends on which CLI is
//! installed: 2.1.346 resolves `opus` to Opus 5.5, 2.1.355 to Opus 5.6. The
//! `Agent` tool only accepts those nicknames for a subagent's `model`, so a
//! subagent can't be asked for a version directly. Claude Code reads
//! `ANTHROPIC_DEFAULT_<FAMILY>_MODEL` to override what each nickname means,
//! for the session and its subagents alike. Claudette sets them on every
//! `claude` it spawns, so the version the picker names is the version that
//! runs, whatever CLI is installed.
//!
//! Bump [`PINNED_MODEL_ALIASES`] together with the labels in
//! `src/ui/src/components/chat/modelRegistry.ts` when a new model ships.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use tokio::process::Command;

/// Nickname override variable and the concrete id it pins.
pub const PINNED_MODEL_ALIASES: &[(&str, &str)] = &[
    ("ANTHROPIC_DEFAULT_OPUS_MODEL", "claude-opus-5-6"),
    ("ANTHROPIC_DEFAULT_SONNET_MODEL", "claude-sonnet-5-6"),
    ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "claude-haiku-5-5"),
    ("ANTHROPIC_DEFAULT_FABLE_MODEL", "claude-fable-5-2"),
];

/// Providers whose model ids differ from the Anthropic API's
/// (`us.anthropic.…` on Bedrock, `…@date` on Vertex), so a pinned
/// Anthropic id would not resolve there.
const THIRD_PARTY_PROVIDER_FLAGS: &[&str] = &[
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

/// A custom endpoint (a proxy or LLM gateway) may not serve Anthropic ids.
const BASE_URL: &str = "ANTHROPIC_BASE_URL";

/// Set the nickname overrides on a `claude` command bound for the Anthropic API.
///
/// Call it after every other env change, including the working directory. It
/// leaves the command alone when `alternative_backend` is set (the backend's
/// runtime env routes the CLI to another provider and names its own models),
/// or when the process env or the `env` block of a Claude Code settings file
/// turns on a third-party provider or points the CLI at a custom endpoint. It
/// never replaces an override the user set; one set in a settings file wins
/// over the process env anyway.
pub fn apply_pinned_model_aliases(cmd: &mut Command, alternative_backend: bool) {
    if alternative_backend {
        return;
    }
    let parent = |key: &str| std::env::var_os(key);
    let config_dir = effective_env(cmd, "CLAUDE_CONFIG_DIR", parent)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".claude")));
    let working_dir = cmd.as_std().get_current_dir().map(Path::to_path_buf);
    let settings_env = settings_files(config_dir.as_deref(), working_dir.as_deref())
        .iter()
        .flat_map(|path| read_settings_env(path))
        .collect::<Vec<_>>();
    let in_settings = |key: &str| {
        settings_env
            .iter()
            .filter(|(name, _)| name == key)
            .map(|(_, value)| OsString::from(value))
            .collect::<Vec<_>>()
    };
    if skip_pinning(|key| {
        let mut values = in_settings(key);
        values.extend(effective_env(cmd, key, parent));
        values
    }) {
        return;
    }
    for (key, model) in PINNED_MODEL_ALIASES {
        if effective_env(cmd, key, parent).is_none_or(|value| value.is_empty()) {
            cmd.env(key, model);
        }
    }
}

/// Variables that make Claude Code authenticate with something other than its
/// stored Claude login.
const LOGIN_OVERRIDES: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

/// The variable, if any, that stops Claude Code from using its stored login
/// on the Anthropic API: a third-party provider, a custom endpoint or another
/// credential, set in the user's environment or in a settings file. A
/// workspace's own env isn't seen. `account` is true for one of Claudette's
/// extra accounts, which run with `ANTHROPIC_API_KEY` removed.
pub fn anthropic_login_blocker(config_dir: Option<&Path>, account: bool) -> Option<&'static str> {
    let shell = crate::env::enriched_env();
    let default_dir = dirs::home_dir().map(|home| home.join(".claude"));
    let settings_env = settings_files(config_dir.or(default_dir.as_deref()), None)
        .iter()
        .flat_map(|path| read_settings_env(path))
        .collect::<Vec<_>>();
    login_blocker(|key| {
        let mut values: Vec<OsString> = settings_env
            .iter()
            .filter(|(name, _)| name == key)
            .map(|(_, value)| OsString::from(value))
            .collect();
        let inherited = match shell.vars.get(key) {
            Some(value) => value.as_ref().map(OsString::from),
            None => std::env::var_os(key),
        };
        if !(account && key == "ANTHROPIC_API_KEY") {
            values.extend(inherited);
        }
        values
    })
}

fn login_blocker(values_of: impl Fn(&str) -> Vec<OsString>) -> Option<&'static str> {
    let set = |key: &str| {
        values_of(key)
            .iter()
            .any(|v| !v.to_string_lossy().trim().is_empty())
    };
    THIRD_PARTY_PROVIDER_FLAGS
        .iter()
        .find(|key| values_of(key).iter().any(|v| is_enabled(Some(v))))
        .or_else(|| LOGIN_OVERRIDES.iter().find(|key| set(key)))
        .copied()
        .or_else(|| set(BASE_URL).then_some(BASE_URL))
}

/// Whether any value seen for a provider flag or the base URL routes the CLI
/// away from the Anthropic API.
fn skip_pinning(values_of: impl Fn(&str) -> Vec<OsString>) -> bool {
    THIRD_PARTY_PROVIDER_FLAGS
        .iter()
        .any(|key| values_of(key).iter().any(|v| is_enabled(Some(v))))
        || values_of(BASE_URL)
            .iter()
            .any(|v| !v.to_string_lossy().trim().is_empty())
}

/// The settings files whose `env` block Claude Code applies: managed, the
/// project's local and shared files, and the user's. Server-managed settings
/// and MDM profiles aren't files here, so they aren't seen.
fn settings_files(config_dir: Option<&Path>, working_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut files = vec![managed_settings_path()];
    if let Some(dir) = working_dir {
        files.push(dir.join(".claude").join("settings.local.json"));
        files.push(dir.join(".claude").join("settings.json"));
    }
    if let Some(dir) = config_dir {
        files.push(dir.join("settings.json"));
    }
    files
}

fn managed_settings_path() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/ClaudeCode/managed-settings.json")
    } else if cfg!(windows) {
        PathBuf::from(r"C:\Program Files\ClaudeCode\managed-settings.json")
    } else {
        PathBuf::from("/etc/claude-code/managed-settings.json")
    }
}

/// The string entries of a settings file's `env` block. A missing or
/// unparsable file contributes nothing.
fn read_settings_env(path: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(serde_json::Value::Object(root)) = serde_json::from_str(&text) else {
        return Vec::new();
    };
    let Some(serde_json::Value::Object(env)) = root.get("env") else {
        return Vec::new();
    };
    env.iter()
        .filter_map(|(key, value)| match value {
            serde_json::Value::String(s) => Some((key.clone(), s.clone())),
            serde_json::Value::Bool(b) => Some((key.clone(), b.to_string())),
            serde_json::Value::Number(n) => Some((key.clone(), n.to_string())),
            _ => None,
        })
        .collect()
}

/// The value `key` will have in the child: the command's own setting if it
/// sets or removes the variable, otherwise what it inherits from `parent`.
fn effective_env(
    cmd: &Command,
    key: &str,
    parent: impl Fn(&str) -> Option<OsString>,
) -> Option<OsString> {
    let explicit = cmd
        .as_std()
        .get_envs()
        .find(|(name, _)| *name == OsStr::new(key));
    match explicit {
        Some((_, value)) => value.map(OsStr::to_os_string),
        None => parent(key),
    }
}

/// Claude Code treats a provider flag as on unless it is empty, `0` or `false`.
fn is_enabled(value: Option<&OsStr>) -> bool {
    match value.and_then(OsStr::to_str).map(str::trim) {
        None => value.is_some_and(|v| !v.is_empty()),
        Some(v) => !(v.is_empty() || v == "0" || v.eq_ignore_ascii_case("false")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(cmd: &Command, key: &str) -> Option<String> {
        effective_env(cmd, key, |_| None).map(|v| v.to_string_lossy().into_owned())
    }

    fn command() -> Command {
        let mut cmd = crate::process::command("true");
        // Isolate from the test runner's own environment.
        for (key, _) in PINNED_MODEL_ALIASES {
            cmd.env_remove(key);
        }
        for key in THIRD_PARTY_PROVIDER_FLAGS {
            cmd.env_remove(key);
        }
        cmd.env_remove(BASE_URL);
        // Point the settings lookup at a directory with no settings files.
        let none = std::env::temp_dir().join("claudette-model-aliases-no-settings");
        cmd.env("CLAUDE_CONFIG_DIR", &none).current_dir(&none);
        cmd
    }

    #[test]
    fn pins_every_nickname_on_the_anthropic_path() {
        let mut cmd = command();
        apply_pinned_model_aliases(&mut cmd, false);
        for (key, model) in PINNED_MODEL_ALIASES {
            assert_eq!(env_of(&cmd, key).as_deref(), Some(*model), "{key}");
        }
        assert_eq!(
            env_of(&cmd, "ANTHROPIC_DEFAULT_OPUS_MODEL").as_deref(),
            Some("claude-opus-5-6")
        );
    }

    #[test]
    fn keeps_an_override_the_user_set() {
        let mut cmd = command();
        cmd.env("ANTHROPIC_DEFAULT_OPUS_MODEL", "claude-opus-5-5");
        apply_pinned_model_aliases(&mut cmd, false);
        assert_eq!(
            env_of(&cmd, "ANTHROPIC_DEFAULT_OPUS_MODEL").as_deref(),
            Some("claude-opus-5-5")
        );
        // The other nicknames are still pinned.
        assert_eq!(
            env_of(&cmd, "ANTHROPIC_DEFAULT_SONNET_MODEL").as_deref(),
            Some("claude-sonnet-5-6")
        );
    }

    #[test]
    fn replaces_an_empty_override() {
        let mut cmd = command();
        cmd.env("ANTHROPIC_DEFAULT_SONNET_MODEL", "");
        apply_pinned_model_aliases(&mut cmd, false);
        assert_eq!(
            env_of(&cmd, "ANTHROPIC_DEFAULT_SONNET_MODEL").as_deref(),
            Some("claude-sonnet-5-6")
        );
    }

    #[test]
    fn leaves_alternative_backends_alone() {
        let mut cmd = command();
        apply_pinned_model_aliases(&mut cmd, true);
        for (key, _) in PINNED_MODEL_ALIASES {
            assert_eq!(env_of(&cmd, key), None, "{key}");
        }
    }

    #[test]
    fn leaves_third_party_providers_alone() {
        for flag in THIRD_PARTY_PROVIDER_FLAGS {
            let mut cmd = command();
            cmd.env(flag, "1");
            apply_pinned_model_aliases(&mut cmd, false);
            for (key, _) in PINNED_MODEL_ALIASES {
                assert_eq!(env_of(&cmd, key), None, "{flag} → {key}");
            }
        }
    }

    #[test]
    fn a_disabled_provider_flag_does_not_block_pinning() {
        for value in ["", "0", "false", "FALSE"] {
            let mut cmd = command();
            cmd.env("CLAUDE_CODE_USE_BEDROCK", value);
            apply_pinned_model_aliases(&mut cmd, false);
            assert_eq!(
                env_of(&cmd, "ANTHROPIC_DEFAULT_OPUS_MODEL").as_deref(),
                Some("claude-opus-5-6"),
                "CLAUDE_CODE_USE_BEDROCK={value:?}"
            );
        }
    }

    #[test]
    fn leaves_a_custom_endpoint_alone() {
        let mut cmd = command();
        cmd.env(BASE_URL, "https://gateway.example");
        apply_pinned_model_aliases(&mut cmd, false);
        assert_eq!(env_of(&cmd, "ANTHROPIC_DEFAULT_OPUS_MODEL"), None);
    }

    #[test]
    fn a_provider_flag_in_user_settings_blocks_pinning() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"env":{"CLAUDE_CODE_USE_BEDROCK":"1"}}"#,
        )
        .unwrap();
        let mut cmd = command();
        cmd.env("CLAUDE_CONFIG_DIR", dir.path());
        apply_pinned_model_aliases(&mut cmd, false);
        assert_eq!(env_of(&cmd, "ANTHROPIC_DEFAULT_OPUS_MODEL"), None);
    }

    #[test]
    fn a_base_url_in_project_settings_blocks_pinning() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".claude")).unwrap();
        std::fs::write(
            dir.path().join(".claude").join("settings.local.json"),
            r#"{"env":{"ANTHROPIC_BASE_URL":"http://localhost:4000"}}"#,
        )
        .unwrap();
        let mut cmd = command();
        cmd.current_dir(dir.path());
        apply_pinned_model_aliases(&mut cmd, false);
        assert_eq!(env_of(&cmd, "ANTHROPIC_DEFAULT_OPUS_MODEL"), None);
    }

    #[test]
    fn unrelated_or_broken_settings_still_pin() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"env":{"CLAUDE_CODE_USE_BEDROCK":"0","FOO":"bar"}}"#,
        )
        .unwrap();
        std::fs::create_dir(dir.path().join(".claude")).unwrap();
        std::fs::write(dir.path().join(".claude").join("settings.json"), "not json").unwrap();
        let mut cmd = command();
        cmd.env("CLAUDE_CONFIG_DIR", dir.path())
            .current_dir(dir.path());
        apply_pinned_model_aliases(&mut cmd, false);
        assert_eq!(
            env_of(&cmd, "ANTHROPIC_DEFAULT_OPUS_MODEL").as_deref(),
            Some("claude-opus-5-6")
        );
    }

    #[test]
    fn login_blocker_reads_the_config_dirs_settings() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"env":{"CLAUDE_CODE_USE_BEDROCK":"1"}}"#,
        )
        .unwrap();
        for account in [false, true] {
            assert_eq!(
                anthropic_login_blocker(Some(dir.path()), account),
                Some("CLAUDE_CODE_USE_BEDROCK")
            );
        }
    }

    #[test]
    fn login_blocker_names_what_replaces_the_login() {
        let with = |name: &'static str, value: &'static str| {
            login_blocker(move |key| {
                (key == name)
                    .then(|| OsString::from(value))
                    .into_iter()
                    .collect()
            })
        };
        assert_eq!(login_blocker(|_| Vec::new()), None);
        assert_eq!(
            with("CLAUDE_CODE_USE_BEDROCK", "1"),
            Some("CLAUDE_CODE_USE_BEDROCK")
        );
        assert_eq!(with("CLAUDE_CODE_USE_BEDROCK", "0"), None);
        assert_eq!(with("ANTHROPIC_API_KEY", "k"), Some("ANTHROPIC_API_KEY"));
        assert_eq!(with("ANTHROPIC_API_KEY", " "), None);
        assert_eq!(
            with("ANTHROPIC_BASE_URL", "http://x"),
            Some("ANTHROPIC_BASE_URL")
        );
    }

    #[test]
    fn effective_env_prefers_the_command_over_the_parent() {
        let mut cmd = command();
        let parent = |key: &str| (key == "X").then(|| "parent".into());
        assert_eq!(effective_env(&cmd, "X", parent), Some("parent".into()));
        cmd.env("X", "child");
        assert_eq!(effective_env(&cmd, "X", parent), Some("child".into()));
        cmd.env_remove("X");
        assert_eq!(effective_env(&cmd, "X", parent), None);
    }
}
