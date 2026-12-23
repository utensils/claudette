//! Git in an untrusted worktree.
//!
//! A git command can run worktree files without being asked to: a relative
//! `core.hooksPath` or `core.fsmonitor`, and the filter, textconv and
//! diff/merge drivers the user configured with a relative command and the
//! PR's `.gitattributes` selects. Even `git status` fires
//! `post-index-change`. These overrides switch all of that off, as `-c`
//! arguments for git commands Claudette runs ([`command_in`]) and as
//! `GIT_CONFIG_*` variables for processes that run git themselves
//! ([`env_overlay`]): agents, terminals, `gh`.

use std::ffi::OsString;
use std::io;
use std::path::Path;

use super::{ENV_UNTRUSTED, trust_at};
use crate::env_provider::types::EnvMap;
use crate::git::resolve_git_path_blocking;

/// Config keys that name a command git may run.
const DRIVER_KEYS: &str = r"^(filter\..*\.(clean|smudge|process)|diff\..*\.(textconv|command)|merge\..*\.driver|hook\..*\.command|diff\.external)$";

/// A hooks directory that can never exist, on any platform: it is under
/// `.git/HEAD`, which is a file (or, in a worktree, under the `.git` file).
fn no_hooks_dir(dir: &Path) -> String {
    dir.join(".git")
        .join("HEAD")
        .join("no-hooks")
        .to_string_lossy()
        .into_owned()
}

/// Overrides that need nothing from the repository's config.
fn fixed_overrides(dir: &Path) -> Vec<(String, String)> {
    [
        ("core.hooksPath", no_hooks_dir(dir).as_str()),
        ("core.fsmonitor", "false"),
        ("submodule.recurse", "false"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .to_vec()
}

/// Drivers that are installed programs which take no script from the
/// worktree. Everything else is switched off; an allowlist because "does this
/// command read a worktree file" has no general answer.
pub(super) fn is_known_safe_driver(command: &str) -> bool {
    if command.contains(['/', '\\', ';', '&', '|', '$', '`', '<', '>', '(', '\n']) {
        return false;
    }
    let mut words = command.split_whitespace();
    match words.next() {
        Some("git-lfs") => true,
        Some("git") => words.next() == Some("lfs"),
        Some("difft" | "delta") => true,
        _ => false,
    }
}

/// The override that disarms one configured driver.
fn driver_override(key: &str, value: &str) -> Vec<(String, String)> {
    if is_known_safe_driver(value) {
        return Vec::new();
    }
    let set = |k: String, v: &str| (k, v.to_string());
    let Some((prefix, leaf)) = key.rsplit_once('.') else {
        return Vec::new();
    };
    match leaf {
        // An empty filter passes content through; `required` would turn that
        // into an error.
        "clean" | "smudge" | "process" => vec![
            set(key.to_string(), ""),
            set(format!("{prefix}.required"), "false"),
        ],
        "textconv" => vec![set(key.to_string(), "cat")],
        // Conflicts are left for a person instead of being merged.
        "driver" => vec![set(key.to_string(), "false")],
        "command" if prefix.starts_with("hook.") => {
            vec![set(format!("{prefix}.enabled"), "false")]
        }
        // An external diff can't be replaced by the built-in one from
        // config. Empty makes git fail loudly rather than hide the change;
        // Claudette's own diffs pass `--no-ext-diff`.
        _ => vec![set(key.to_string(), "")],
    }
}

fn parse_drivers(stdout: &[u8]) -> Vec<(String, String)> {
    String::from_utf8_lossy(stdout)
        .split('\0')
        .filter_map(|entry| entry.split_once('\n'))
        .flat_map(|(key, value)| driver_override(key, value))
        .collect()
}

/// Every override for git running in `dir`. `Err` when the configured
/// drivers can't be listed: without them the guard would have holes.
async fn overrides(dir: &Path) -> io::Result<Vec<(String, String)>> {
    let output = crate::process::command(resolve_git_path_blocking())
        .stdin(std::process::Stdio::null())
        .arg("-C")
        .arg(dir)
        .args(["config", "--null", "--get-regexp", DRIVER_KEYS])
        .output()
        .await?;
    // Exit code 1 is "no such key".
    if !output.status.success() && output.status.code() != Some(1) {
        return Err(io::Error::other(format!(
            "could not read the git config of an untrusted workspace: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let mut out = fixed_overrides(dir);
    out.extend(parse_drivers(&output.stdout));
    Ok(out)
}

fn as_config_args(overrides: Vec<(String, String)>) -> impl Iterator<Item = OsString> {
    overrides
        .into_iter()
        .flat_map(|(k, v)| [OsString::from("-c"), OsString::from(format!("{k}={v}"))])
}

/// `-c` arguments for a git command in the trusted repository `repo` that
/// checks out untrusted files (`git worktree add`), before a marker exists.
pub(crate) async fn checkout_args(repo: &Path) -> io::Result<Vec<OsString>> {
    Ok(as_config_args(overrides(repo).await?).collect())
}

/// `git -C <dir>`, with the overrides when the code there is untrusted. Every
/// git command Claudette runs in a worktree starts here.
pub async fn command_in(dir: impl AsRef<Path>) -> io::Result<tokio::process::Command> {
    let dir = dir.as_ref();
    let mut cmd = crate::process::command(resolve_git_path_blocking());
    cmd.stdin(std::process::Stdio::null());
    if trust_at(dir).is_untrusted() {
        cmd.args(as_config_args(overrides(dir).await?));
        // A directory in the PR laid out like a bare repository brings its
        // own config, so git must not discover one.
        cmd.args(["-c", "safe.bareRepository=explicit"]);
    }
    cmd.arg("-C").arg(dir);
    Ok(cmd)
}

/// Whether [`env_overlay`] may set this variable. Windows reads names without
/// regard to case.
pub(crate) fn is_guard_var(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name.starts_with("GIT_CONFIG_") || name == ENV_UNTRUSTED
}

/// Variables for a process in an untrusted worktree, so the git commands it
/// starts are guarded too. `lookup` reads the env the process would
/// otherwise get, because `GIT_CONFIG_COUNT` entries there are kept.
pub async fn env_overlay(dir: &Path, lookup: impl Fn(&str) -> Option<String>) -> EnvMap {
    let mut pairs = match overrides(dir).await {
        Ok(pairs) => pairs,
        Err(error) => {
            // If git can't read its config here, it can't run a driver from
            // it either.
            tracing::warn!(target: "claudette::code_trust", %error, "using fixed git overrides only");
            fixed_overrides(dir)
        }
    };
    pairs.push(("safe.bareRepository".into(), "explicit".into()));

    let mut next = lookup("GIT_CONFIG_COUNT")
        .and_then(|n| n.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let mut env = EnvMap::new();
    for (key, value) in pairs {
        env.insert(format!("GIT_CONFIG_KEY_{next}"), Some(key));
        env.insert(format!("GIT_CONFIG_VALUE_{next}"), Some(value));
        next += 1;
    }
    env.insert("GIT_CONFIG_COUNT".into(), Some(next.to_string()));
    env.insert(ENV_UNTRUSTED.into(), Some("1".into()));
    env
}

/// Add [`env_overlay`] to a command about to start in `dir`, when the code
/// there is untrusted and the command doesn't have it yet.
pub async fn guard_command_env(cmd: &mut tokio::process::Command, dir: &Path) {
    let current = |key: &str| -> Option<String> {
        cmd.as_std()
            .get_envs()
            .find(|(k, _)| *k == std::ffi::OsStr::new(key))
            .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
            .unwrap_or_else(|| std::env::var(key).ok())
    };
    if trust_at(dir).is_trusted() || current(ENV_UNTRUSTED).is_some() {
        return;
    }
    let overlay = env_overlay(dir, current).await;
    for (key, value) in overlay {
        if let Some(value) = value {
            cmd.env(key, value);
        }
    }
}
