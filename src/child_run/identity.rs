//! Per-chat agent identity: which chat an agent process belongs to and the
//! credential its descendants present to `child_run.*`.
//!
//! The credential is attribution and least privilege, not a sandbox: it lets
//! a launcher write runs in its own chat only. It lives in memory for the
//! life of the app, is never persisted, and never appears in logs, errors or
//! `Debug` output.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Mutex;

use rand::TryRngCore;

use crate::env::WorkspaceEnv;

pub const ENV_CHAT_SESSION_ID: &str = "CLAUDETTE_CHAT_SESSION_ID";
/// Deliberately free of KEY/SECRET/TOKEN: Codex's default shell env policy
/// strips variables whose names contain those words.
pub const ENV_CHILD_AUTH: &str = "CLAUDETTE_CHILD_AUTH";

/// Replacement text for a redacted credential.
pub const REDACTED: &str = "<redacted>";

/// Credential bytes. 256 bits from the OS RNG, hex-encoded.
const CREDENTIAL_BYTES: usize = 32;

/// The env an agent process gets so its descendants can register child runs.
#[derive(Clone, PartialEq, Eq)]
pub struct AgentIdentity {
    chat_session_id: String,
    child_auth: String,
}

impl std::fmt::Debug for AgentIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentIdentity")
            .field("chat_session_id", &self.chat_session_id)
            .field("child_auth", &"<redacted>")
            .finish()
    }
}

impl AgentIdentity {
    pub fn chat_session_id(&self) -> &str {
        &self.chat_session_id
    }

    /// The credential itself. Callers must only place it in a child's env
    /// (or a Codex thread's shell env override), never in argv, a log or a
    /// message.
    pub fn child_auth(&self) -> &str {
        &self.child_auth
    }

    pub fn vars(&self) -> [(&'static str, &str); 2] {
        [
            (ENV_CHAT_SESSION_ID, &self.chat_session_id),
            (ENV_CHILD_AUTH, &self.child_auth),
        ]
    }
}

/// The one place agent spawns set (or clear) the identity vars. Clearing
/// when there is no identity stops a GUI that was itself launched from a
/// Claudette chat from passing that chat's identity to unrelated agents.
pub fn apply_agent_identity(cmd: &mut tokio::process::Command, identity: Option<&AgentIdentity>) {
    match identity {
        Some(identity) => {
            for (k, v) in identity.vars() {
                cmd.env(k, v);
            }
        }
        None => {
            cmd.env_remove(ENV_CHAT_SESSION_ID);
            cmd.env_remove(ENV_CHILD_AUTH);
        }
    }
}

/// `-c shell_environment_policy.set.<VAR>=<value>` pairs for the Codex
/// app-server, carrying the non-secret workspace vars. Codex builds
/// shell-command env from its policy, not from its own process env
/// (`inherit = "core"` drops everything else), and `set` entries apply
/// regardless of `inherit` and the default excludes. Place the result before
/// the `app-server` subcommand.
///
/// The identity vars are deliberately not here: argv is readable by every
/// local user (`ps`), so they travel in each thread's `config` instead
/// ([`codex_thread_shell_env_entries`]).
pub fn codex_shell_env_config_args(workspace_env: Option<&WorkspaceEnv>) -> Vec<String> {
    let Some(env) = workspace_env else {
        return Vec::new();
    };
    let mut args = Vec::new();
    for (key, value) in env.vars() {
        args.push("-c".to_string());
        args.push(format!(
            "shell_environment_policy.set.{key}={}",
            toml_string(value)
        ));
    }
    args
}

/// Entries for the `config` of a Codex `thread/start` or `thread/resume`
/// request: one dotted `shell_environment_policy.set.<VAR>` key per identity
/// var. Dotted keys matter: in codex-cli 0.172.0 a nested
/// `{"shell_environment_policy": {"set": {...}}}` replaces the `set` table
/// from the argv `-c` overrides, dropping the workspace vars, while dotted
/// keys merge into it. Codex does not persist the override, so every start
/// and resume must send it again. Empty without an identity.
///
/// The result holds the credential: never log it.
pub fn codex_thread_shell_env_entries(
    identity: Option<&AgentIdentity>,
) -> Vec<(String, serde_json::Value)> {
    identity
        .map(|identity| {
            identity
                .vars()
                .into_iter()
                .map(|(k, v)| {
                    (
                        format!("shell_environment_policy.set.{k}"),
                        serde_json::Value::String(v.to_string()),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Codex parses `-c` values as TOML (falling back to a raw string when that
/// fails). Prefer a literal string, which has no escapes and keeps `"` out of
/// argv (Windows `.cmd` shims mangle it); fall back to a basic string, whose
/// escapes are a superset of JSON's.
fn toml_string(value: &str) -> String {
    if !value.contains('\'') && !value.chars().any(char::is_control) {
        format!("'{value}'")
    } else {
        serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
    }
}

/// Remove credentials from free text: every exact occurrence of `secret`
/// (when given), and the value of any `CLAUDETTE_CHILD_AUTH=` assignment,
/// which also covers Codex's `shell_environment_policy.set.CLAUDETTE_CHILD_AUTH='…'`
/// override. A quoted value runs to its closing quote; a bare one to the
/// next whitespace.
pub fn redact_child_auth_text<'a>(text: &'a str, secret: Option<&str>) -> Cow<'a, str> {
    let marker = "CLAUDETTE_CHILD_AUTH=";
    let secret = secret.filter(|s| !s.is_empty());
    if !text.contains(marker) && !secret.is_some_and(|s| text.contains(s)) {
        return Cow::Borrowed(text);
    }
    let mut text = match secret {
        Some(secret) => text.replace(secret, REDACTED),
        None => text.to_string(),
    };
    let mut from = 0;
    while let Some(found) = text[from..].find(marker) {
        let start = from + found + marker.len();
        let rest = &text[start..];
        let len = match rest.chars().next() {
            Some(q @ ('\'' | '"')) => rest[1..].find(q).map_or(rest.len(), |end| end + 2),
            _ => rest.find(char::is_whitespace).unwrap_or(rest.len()),
        };
        text.replace_range(start..start + len, REDACTED);
        from = start + REDACTED.len();
    }
    Cow::Owned(text)
}

/// [`redact_child_auth_text`] over an argv, for process listings: the
/// `-c shell_environment_policy.set.CLAUDETTE_CHILD_AUTH=…` value Codex is
/// launched with, or an `env CLAUDETTE_CHILD_AUTH=…` prefix.
pub fn redact_child_auth_args(argv: &[String]) -> Vec<String> {
    argv.iter()
        .map(|arg| redact_child_auth_text(arg, None).into_owned())
        .collect()
}

#[derive(Default)]
struct Credentials {
    by_session: HashMap<String, String>,
    by_credential: HashMap<String, String>,
}

/// In-memory credential store for one app run. Hold one per process (in
/// `AppState`); tests create their own.
pub struct ChildAuthRegistry {
    instance_id: String,
    credentials: Mutex<Credentials>,
}

impl Default for ChildAuthRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ChildAuthRegistry {
    pub fn new() -> Self {
        Self {
            instance_id: uuid::Uuid::new_v4().to_string(),
            credentials: Mutex::new(Credentials::default()),
        }
    }

    /// Identifies this app run. Stored on each child run so rows left open
    /// by an earlier run (whose credentials died with it) can be found.
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// Get or create the identity for a chat. Stable for the registry's
    /// lifetime.
    pub fn identity_for(&self, chat_session_id: &str) -> AgentIdentity {
        let mut creds = self
            .credentials
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let child_auth = match creds.by_session.get(chat_session_id) {
            Some(existing) => existing.clone(),
            None => {
                let fresh = new_credential();
                creds
                    .by_session
                    .insert(chat_session_id.to_string(), fresh.clone());
                creds
                    .by_credential
                    .insert(fresh.clone(), chat_session_id.to_string());
                fresh
            }
        };
        AgentIdentity {
            chat_session_id: chat_session_id.to_string(),
            child_auth,
        }
    }

    /// The chat a credential was issued for, if this app run issued it.
    pub fn session_for(&self, child_auth: &str) -> Option<String> {
        if child_auth.is_empty() {
            return None;
        }
        self.credentials
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .by_credential
            .get(child_auth)
            .cloned()
    }
}

fn new_credential() -> String {
    let mut bytes = [0u8; CREDENTIAL_BYTES];
    rand::rngs::OsRng
        .try_fill_bytes(&mut bytes)
        .expect("OS RNG unavailable");
    hex::encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_run_identity_is_stable_per_session_and_distinct_across_sessions() {
        let registry = ChildAuthRegistry::new();
        let a1 = registry.identity_for("chat-a");
        let a2 = registry.identity_for("chat-a");
        let b = registry.identity_for("chat-b");
        assert_eq!(a1, a2);
        assert_ne!(a1.child_auth(), b.child_auth());
        assert_eq!(a1.child_auth().len(), CREDENTIAL_BYTES * 2);
        assert!(a1.child_auth().chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(
            registry.session_for(a1.child_auth()).as_deref(),
            Some("chat-a")
        );
        assert_eq!(
            registry.session_for(b.child_auth()).as_deref(),
            Some("chat-b")
        );
    }

    #[test]
    fn child_run_credential_from_another_registry_or_empty_is_unknown() {
        let registry = ChildAuthRegistry::new();
        let other = ChildAuthRegistry::new();
        let foreign = other.identity_for("chat-a");
        registry.identity_for("chat-a");
        assert_eq!(registry.session_for(foreign.child_auth()), None);
        assert_eq!(registry.session_for(""), None);
        assert_ne!(registry.instance_id(), other.instance_id());
    }

    #[test]
    fn child_run_identity_debug_redacts_the_credential() {
        let identity = ChildAuthRegistry::new().identity_for("chat-a");
        let debug = format!("{identity:?}");
        assert!(debug.contains("chat-a"));
        assert!(!debug.contains(identity.child_auth()));
    }

    #[test]
    fn child_run_identity_is_applied_or_cleared_on_agent_commands() {
        let identity = ChildAuthRegistry::new().identity_for("chat-a");
        let mut cmd = crate::process::command("true");
        apply_agent_identity(&mut cmd, Some(&identity));
        let envs: HashMap<_, _> = cmd
            .as_std()
            .get_envs()
            .map(|(k, v)| (k.to_owned(), v.map(ToOwned::to_owned)))
            .collect();
        assert_eq!(
            envs[std::ffi::OsStr::new(ENV_CHAT_SESSION_ID)].as_deref(),
            Some(std::ffi::OsStr::new("chat-a"))
        );
        assert_eq!(
            envs[std::ffi::OsStr::new(ENV_CHILD_AUTH)].as_deref(),
            Some(std::ffi::OsStr::new(identity.child_auth()))
        );

        let mut cleared = crate::process::command("true");
        apply_agent_identity(&mut cleared, None);
        let envs: HashMap<_, _> = cleared
            .as_std()
            .get_envs()
            .map(|(k, v)| (k.to_owned(), v.map(ToOwned::to_owned)))
            .collect();
        // `None` value = explicitly removed from the inherited env.
        assert_eq!(envs[std::ffi::OsStr::new(ENV_CHAT_SESSION_ID)], None);
        assert_eq!(envs[std::ffi::OsStr::new(ENV_CHILD_AUTH)], None);
    }

    #[test]
    fn child_run_codex_argv_overrides_carry_workspace_vars_only() {
        let ws = WorkspaceEnv {
            workspace_name: "it's".into(),
            workspace_id: "w1".into(),
            workspace_path: r"C:\Users\me\wt".into(),
            root_path: "/repo".into(),
            default_branch: "main".into(),
            branch_name: "feat/x".into(),
            session_vars: Vec::new(),
        };
        let args = codex_shell_env_config_args(Some(&ws));
        assert_eq!(args.len(), 12);
        assert!(args.iter().step_by(2).all(|a| a == "-c"));
        let values: Vec<&str> = args.iter().skip(1).step_by(2).map(String::as_str).collect();
        // Backslashes survive a literal string untouched.
        assert!(
            values.contains(
                &r"shell_environment_policy.set.CLAUDETTE_WORKSPACE_PATH='C:\Users\me\wt'"
            )
        );
        // A single quote forces a basic (escaped) string.
        assert!(
            values.contains(&r#"shell_environment_policy.set.CLAUDETTE_WORKSPACE_NAME="it's""#)
        );
        // The identity vars never reach argv.
        assert!(
            values
                .iter()
                .all(|v| !v.contains(ENV_CHILD_AUTH) && !v.contains(ENV_CHAT_SESSION_ID))
        );

        assert!(codex_shell_env_config_args(None).is_empty());
    }

    #[test]
    fn child_run_codex_thread_entries_are_dotted_identity_vars() {
        let identity = ChildAuthRegistry::new().identity_for("chat-a");
        assert_eq!(
            codex_thread_shell_env_entries(Some(&identity)),
            vec![
                (
                    format!("shell_environment_policy.set.{ENV_CHAT_SESSION_ID}"),
                    serde_json::json!("chat-a")
                ),
                (
                    format!("shell_environment_policy.set.{ENV_CHILD_AUTH}"),
                    serde_json::json!(identity.child_auth())
                ),
            ]
        );
        assert!(codex_thread_shell_env_entries(None).is_empty());
    }

    #[test]
    fn child_run_redacts_credentials_in_text_and_argv() {
        let secret = "ab12cd34";
        assert!(matches!(
            redact_child_auth_text("plain text", Some(secret)),
            Cow::Borrowed("plain text")
        ));
        assert_eq!(
            redact_child_auth_text("echo ab12cd34 twice ab12cd34", Some(secret)),
            "echo <redacted> twice <redacted>"
        );
        assert_eq!(
            redact_child_auth_text(
                "env CLAUDETTE_CHILD_AUTH=zzz9 CLAUDETTE_CHILD_AUTH=\"q q\" run",
                None
            ),
            "env CLAUDETTE_CHILD_AUTH=<redacted> CLAUDETTE_CHILD_AUTH=<redacted> run"
        );
        // An empty secret redacts nothing extra.
        assert_eq!(redact_child_auth_text("a", Some("")), "a");

        // Codex argv no longer carries the credential, but an older
        // Claudette (or a user's own wrapper) may still launch it this way.
        let identity = ChildAuthRegistry::new().identity_for("chat-a");
        let argv: Vec<String> = vec![
            "codex".into(),
            "-c".into(),
            "shell_environment_policy.set.CLAUDETTE_CHAT_SESSION_ID='chat-a'".into(),
            "-c".into(),
            format!(
                "shell_environment_policy.set.CLAUDETTE_CHILD_AUTH='{}'",
                identity.child_auth()
            ),
            "app-server".into(),
        ];
        let redacted = redact_child_auth_args(&argv);
        assert!(redacted.iter().all(|a| !a.contains(identity.child_auth())));
        assert!(
            redacted.contains(
                &"shell_environment_policy.set.CLAUDETTE_CHILD_AUTH=<redacted>".to_string()
            )
        );
        assert!(redacted.contains(
            &"shell_environment_policy.set.CLAUDETTE_CHAT_SESSION_ID='chat-a'".to_string()
        ));
        assert_eq!(redacted.len(), argv.len());
    }

    #[test]
    fn child_run_toml_string_escapes_controls_and_quotes() {
        assert_eq!(toml_string("abc"), "'abc'");
        assert_eq!(toml_string("a\nb"), "\"a\\nb\"");
        assert_eq!(toml_string("a'\"b"), "\"a'\\\"b\"");
    }
}
