//! Multiple Claude Code accounts.
//!
//! Each extra account signs in inside its own `CLAUDE_CONFIG_DIR`
//! (`~/.claudette/claude-accounts/<id>/`). Claude Code keys its stored login
//! on the config dir (a separate keychain entry on macOS, a separate
//! `.credentials.json` elsewhere), so accounts never see each other's
//! credentials.
//!
//! A bare config dir would also move transcripts, settings and plugins away
//! from the user's real one, breaking resume, fork and every reader of
//! `~/.claude`. So each account dir links the shared parts
//! ([`SHARED_DIRS`], [`SHARED_FILES`]) back to the system config dir and keeps
//! only identity (`.credentials.json`, `.claude.json`) to itself.
//!
//! The system login is not an account row: a workspace with no account
//! resolves to `None`, and its agent runs exactly as before this module.

use std::path::{Path, PathBuf};

use crate::agent_backend::{AgentBackendRuntime, AgentBackendRuntimeHarness};
use crate::db::Database;
use crate::model::{ClaudeAccount, WorkspaceClaudeAccountChoice};

/// Env var Claude Code reads its config dir from.
pub const CLAUDE_CONFIG_DIR_ENV: &str = "CLAUDE_CONFIG_DIR";

/// Directories every account shares with the system config dir. They are
/// created in the system dir when missing so the link always resolves.
pub const SHARED_DIRS: &[&str] = &[
    // Transcripts: resume, fork, rewind and naming read them.
    "projects",
    // Claude Code's own checkpoints for `/rewind`.
    "file-history",
    "plugins",
    "agents",
    "commands",
    "skills",
    "output-styles",
    "themes",
    "todos",
    "plans",
    // Agent teams: Claudette's teammate bridge reads `teams/<team>/inboxes`
    // from the system config dir.
    "teams",
    "tasks",
];

/// Files every account shares, linked only when they exist in the system
/// config dir.
pub const SHARED_FILES: &[&str] = &[
    "settings.json",
    "settings.local.json",
    "CLAUDE.md",
    "keybindings.json",
    // Prompt history.
    "history.jsonl",
];

/// Root of every account's config dir.
pub fn accounts_root() -> PathBuf {
    crate::path::claudette_home().join("claude-accounts")
}

/// Account ids become path components, so only accept the shape Claudette
/// generates (UUIDs and similar): ASCII alphanumerics and `-`.
pub fn is_valid_account_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The config dir for one account under `root`.
pub fn account_config_dir_in(root: &Path, id: &str) -> Result<PathBuf, String> {
    if !is_valid_account_id(id) {
        return Err(format!("Invalid Claude account id `{id}`"));
    }
    Ok(root.join(id))
}

/// The config dir for one account.
pub fn account_config_dir(id: &str) -> Result<PathBuf, String> {
    account_config_dir_in(&accounts_root(), id)
}

/// Create `dir` and link the shared parts of `shared_base` into it.
/// Idempotent: an entry already present in `dir` (link or real file) is left
/// alone, so nothing the account wrote is ever overwritten. Link failures are
/// logged and skipped; the account still works, with that part unshared.
pub fn ensure_account_dir(dir: &Path, shared_base: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;
    for name in SHARED_DIRS {
        let target = shared_base.join(name);
        if let Err(e) = std::fs::create_dir_all(&target) {
            tracing::warn!(target: "claudette::claude_accounts", path = %target.display(), error = %e, "could not create shared dir");
            continue;
        }
        link_if_absent(&target, &dir.join(name), true);
    }
    for name in SHARED_FILES {
        let target = shared_base.join(name);
        if target.is_file() {
            link_if_absent(&target, &dir.join(name), false);
        }
    }
    Ok(())
}

fn link_if_absent(target: &Path, link: &Path, is_dir: bool) {
    if std::fs::symlink_metadata(link).is_ok() {
        return;
    }
    if let Err(e) = make_link(target, link, is_dir) {
        tracing::warn!(
            target: "claudette::claude_accounts",
            link = %link.display(),
            error = %e,
            "could not link shared Claude config into account dir"
        );
    }
}

#[cfg(unix)]
fn make_link(target: &Path, link: &Path, _is_dir: bool) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn make_link(target: &Path, link: &Path, is_dir: bool) -> std::io::Result<()> {
    if is_dir {
        // Symlinks need Developer Mode or elevation; a junction needs
        // neither, so fall back to one.
        if std::os::windows::fs::symlink_dir(target, link).is_ok() {
            return Ok(());
        }
        let status = crate::process::std_command("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "mklink /J exited with {status}"
            )))
        }
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}

/// Remove an account's config dir. Shared links are unlinked first, so
/// nothing they point at is touched; `remove_dir_all` does not follow links
/// either, this is belt and braces.
pub fn remove_account_dir(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }
    for name in SHARED_DIRS.iter().chain(SHARED_FILES) {
        let link = dir.join(name);
        if std::fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink()) {
            let _ = std::fs::remove_file(&link).or_else(|_| std::fs::remove_dir(&link));
        }
        #[cfg(windows)]
        if is_junction(&link) {
            let _ = std::fs::remove_dir(&link);
        }
    }
    std::fs::remove_dir_all(dir).map_err(|e| format!("Failed to remove {}: {e}", dir.display()))
}

#[cfg(windows)]
fn is_junction(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    std::fs::symlink_metadata(path)
        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

/// The account a workspace's Claude agent runs as, or `None` for the system
/// login.
///
/// The workspace's explicit choice wins when it is still enabled for the
/// repository; otherwise the repository default applies. An account that was
/// removed from the repository therefore stops being used without the
/// workspace having to be updated.
pub fn resolve_workspace_account(
    db: &Database,
    workspace_id: &str,
) -> Result<Option<ClaudeAccount>, rusqlite::Error> {
    let Some(repository_id) = db.workspace_repository_id(workspace_id)? else {
        return Ok(None);
    };
    let repo = db.get_repository_claude_accounts(&repository_id)?;
    let chosen = match db.get_workspace_claude_account(workspace_id)? {
        WorkspaceClaudeAccountChoice::SystemLogin => return Ok(None),
        WorkspaceClaudeAccountChoice::Account(id) if repo.account_ids.contains(&id) => Some(id),
        WorkspaceClaudeAccountChoice::Account(_) | WorkspaceClaudeAccountChoice::Inherit => {
            repo.default_account_id
        }
    };
    match chosen {
        Some(id) => db.get_claude_account(&id),
        None => Ok(None),
    }
}

/// Point a resolved backend runtime at an account's config dir.
///
/// Only the first-party Claude Code path is affected: a runtime that carries
/// env (Ollama, a custom Anthropic endpoint, a gateway) authenticates through
/// that env, and other harnesses don't run `claude`. Changing the hash makes
/// a running session restart (and resume) under the new account when the
/// workspace switches.
pub fn apply_account_to_runtime(runtime: &mut AgentBackendRuntime, account_dir: &Path) {
    if runtime.harness != AgentBackendRuntimeHarness::ClaudeCode || !runtime.env.is_empty() {
        return;
    }
    runtime.claude_config_dir = Some(account_dir.to_path_buf());
    runtime.hash = format!("claude-account:{}", account_dir.display());
}

/// Point a `claude` command at an account's config dir. An
/// `ANTHROPIC_API_KEY` in the inherited or env-provider environment would
/// otherwise win over the account's login, so it is removed.
pub fn apply_config_dir_to_command(cmd: &mut tokio::process::Command, dir: &Path) {
    cmd.env(CLAUDE_CONFIG_DIR_ENV, dir);
    cmd.env_remove("ANTHROPIC_API_KEY");
}

/// Prepare `id`'s config dir and point a `claude` command at it, for the
/// account-scoped `claude auth` commands.
pub fn apply_account_to_command(
    cmd: &mut tokio::process::Command,
    id: &str,
) -> Result<PathBuf, String> {
    let dir = account_config_dir(id)?;
    ensure_account_dir(&dir, &crate::plugin::claude_config_dir())?;
    apply_config_dir_to_command(cmd, &dir);
    Ok(dir)
}

/// Resolve `workspace_id`'s account, make sure its config dir is ready, and
/// apply it to `runtime`. Returns the account used, `None` for the system
/// login.
pub fn apply_workspace_account(
    db: &Database,
    workspace_id: &str,
    runtime: &mut AgentBackendRuntime,
) -> Result<Option<ClaudeAccount>, String> {
    let account = resolve_workspace_account(db, workspace_id).map_err(|e| e.to_string())?;
    if let Some(account) = &account {
        let dir = account_config_dir(&account.id)?;
        ensure_account_dir(&dir, &crate::plugin::claude_config_dir())?;
        apply_account_to_runtime(runtime, &dir);
    }
    Ok(account)
}

/// Longest label an account may have.
pub const MAX_LABEL_LEN: usize = 80;

fn clean_label(label: &str) -> Result<String, String> {
    let label = label.trim();
    if label.is_empty() {
        return Err("Account name cannot be empty".into());
    }
    if label.chars().count() > MAX_LABEL_LEN {
        return Err(format!(
            "Account name is longer than {MAX_LABEL_LEN} characters"
        ));
    }
    Ok(label.to_string())
}

/// Add an account and prepare its config dir. The account is signed out
/// until `claude auth login` runs against it.
pub fn create_account(db: &Database, label: &str) -> Result<ClaudeAccount, String> {
    let label = clean_label(label)?;
    let id = uuid::Uuid::new_v4().to_string();
    let dir = account_config_dir(&id)?;
    ensure_account_dir(&dir, &crate::plugin::claude_config_dir())?;
    db.insert_claude_account(&id, &label)
        .map_err(|e| e.to_string())?;
    db.get_claude_account(&id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Account vanished after insert".to_string())
}

pub fn rename_account(db: &Database, id: &str, label: &str) -> Result<(), String> {
    let label = clean_label(label)?;
    if db
        .rename_claude_account(id, &label)
        .map_err(|e| e.to_string())?
    {
        Ok(())
    } else {
        Err(format!("No Claude account `{id}`"))
    }
}

const LOGOUT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Delete an account: its row (and with it every repository and workspace
/// assignment), its stored login, and its config dir. Workspaces that used it
/// fall back to their repository default on their next turn.
///
/// The login is removed with `claude auth logout` first, because on macOS it
/// lives in the keychain rather than the config dir. That step is best
/// effort: a missing CLI or a timeout still deletes the account.
pub async fn delete_account(db_path: &Path, id: &str) -> Result<(), String> {
    let dir = account_config_dir(id)?;
    {
        let db = Database::open(db_path).map_err(|e| e.to_string())?;
        if !db.delete_claude_account(id).map_err(|e| e.to_string())? {
            return Err(format!("No Claude account `{id}`"));
        }
        crate::usage::claude_model_access::forget_account(&db, id).map_err(|e| e.to_string())?;
    }
    if dir.exists() {
        let claude_path = crate::agent::resolve_claude_path().await;
        let mut cmd = crate::process::command(&claude_path);
        cmd.args(["auth", "logout"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .env("PATH", crate::env::enriched_path());
        crate::process::sanitize_claude_subprocess_env(&mut cmd);
        apply_config_dir_to_command(&mut cmd, &dir);
        match tokio::time::timeout(LOGOUT_TIMEOUT, cmd.status()).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                tracing::warn!(target: "claudette::claude_accounts", error = %e, "claude auth logout failed to run")
            }
            Err(_) => {
                tracing::warn!(target: "claudette::claude_accounts", "claude auth logout timed out")
            }
        }
    }
    remove_account_dir(&dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::*;
    use crate::model::RepositoryClaudeAccounts;

    #[tokio::test]
    async fn account_runtime_sets_config_dir_without_stripping_backend_env() {
        let mut runtime = AgentBackendRuntime::default();
        apply_account_to_runtime(&mut runtime, Path::new("/accounts/a"));
        let mut cmd = crate::process::command("true");
        cmd.env("ANTHROPIC_BASE_URL", "http://proxy")
            .env("ANTHROPIC_API_KEY", "sk-ant-api-x");
        runtime.apply_to_command(&mut cmd);
        let envs: Vec<_> = cmd.as_std().get_envs().collect();
        let get = |k: &str| envs.iter().find(|(key, _)| *key == k).map(|(_, v)| *v);
        assert_eq!(
            get(CLAUDE_CONFIG_DIR_ENV),
            Some(Some(std::ffi::OsStr::new("/accounts/a")))
        );
        assert_eq!(get("ANTHROPIC_API_KEY"), Some(None), "API key removed");
        assert_eq!(
            get("ANTHROPIC_BASE_URL"),
            Some(Some(std::ffi::OsStr::new("http://proxy"))),
            "other env is left alone"
        );

        // The system login leaves the command untouched.
        let mut cmd = crate::process::command("true");
        AgentBackendRuntime::default().apply_to_command(&mut cmd);
        assert_eq!(cmd.as_std().get_envs().count(), 0);
    }

    #[test]
    fn rejects_path_like_ids() {
        assert!(is_valid_account_id("0b4c6a1e-1f2a-4c3d-9e8f-0123456789ab"));
        for bad in ["", "..", "a/b", "a\\b", "a b", "../x"] {
            assert!(!is_valid_account_id(bad), "{bad:?}");
            assert!(account_config_dir_in(Path::new("/r"), bad).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn ensure_links_shared_parts_and_keeps_identity_private() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("base");
        std::fs::create_dir_all(base.join("projects/p")).unwrap();
        std::fs::write(base.join("projects/p/s.jsonl"), "x").unwrap();
        std::fs::write(base.join("settings.json"), "{}").unwrap();
        std::fs::write(base.join(".credentials.json"), "secret").unwrap();
        let dir = tmp.path().join("acct");

        ensure_account_dir(&dir, &base).unwrap();

        assert_eq!(
            std::fs::read_to_string(dir.join("projects/p/s.jsonl")).unwrap(),
            "x"
        );
        assert!(dir.join("settings.json").is_symlink());
        assert!(dir.join("plugins").is_symlink());
        assert!(
            base.join("plugins").is_dir(),
            "missing shared dir is created"
        );
        assert!(
            !dir.join("CLAUDE.md").exists(),
            "absent files are not linked"
        );
        assert!(!dir.join(".credentials.json").exists());

        // Idempotent and never clobbers what the account wrote itself.
        std::fs::write(dir.join("keybindings.json"), "mine").unwrap();
        std::fs::write(base.join("keybindings.json"), "theirs").unwrap();
        ensure_account_dir(&dir, &base).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("keybindings.json")).unwrap(),
            "mine"
        );
    }

    #[cfg(unix)]
    #[test]
    fn remove_account_dir_leaves_shared_data() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("base");
        std::fs::create_dir_all(base.join("projects")).unwrap();
        std::fs::write(base.join("projects/keep.jsonl"), "x").unwrap();
        let dir = tmp.path().join("acct");
        ensure_account_dir(&dir, &base).unwrap();
        std::fs::write(dir.join(".credentials.json"), "secret").unwrap();

        remove_account_dir(&dir).unwrap();

        assert!(!dir.exists());
        assert!(base.join("projects/keep.jsonl").exists());
    }

    #[test]
    fn apply_only_touches_first_party_claude_runtime() {
        let dir = Path::new("/accounts/a");

        let mut anthropic = AgentBackendRuntime::default();
        apply_account_to_runtime(&mut anthropic, dir);
        assert_eq!(anthropic.claude_config_dir.as_deref(), Some(dir));
        assert!(anthropic.env.is_empty(), "backend env stays untouched");
        assert!(!anthropic.hash.is_empty(), "hash change forces a respawn");

        let mut custom = AgentBackendRuntime {
            env: vec![("ANTHROPIC_BASE_URL".into(), "http://x".into())],
            hash: "h".into(),
            ..Default::default()
        };
        let before = custom.clone();
        apply_account_to_runtime(&mut custom, dir);
        assert_eq!(custom, before);

        let mut codex = AgentBackendRuntime {
            harness: AgentBackendRuntimeHarness::CodexAppServer,
            ..Default::default()
        };
        let before = codex.clone();
        apply_account_to_runtime(&mut codex, dir);
        assert_eq!(codex, before);
    }

    fn seed(db: &Database) {
        db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "w1"))
            .unwrap();
        db.insert_claude_account("a1", "Work").unwrap();
        db.insert_claude_account("a2", "Personal").unwrap();
    }

    #[test]
    fn no_configuration_resolves_to_system_login() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        assert_eq!(resolve_workspace_account(&db, "w1").unwrap(), None);
        assert_eq!(resolve_workspace_account(&db, "missing").unwrap(), None);
    }

    #[test]
    fn workspace_choice_overrides_repo_default_only_while_enabled() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        db.set_repository_claude_accounts(
            "r1",
            &RepositoryClaudeAccounts {
                account_ids: vec!["a1".into(), "a2".into()],
                default_account_id: Some("a1".into()),
            },
        )
        .unwrap();
        let id = |db: &Database| resolve_workspace_account(db, "w1").unwrap().map(|a| a.id);
        assert_eq!(id(&db).as_deref(), Some("a1"));

        db.set_workspace_claude_account("w1", &WorkspaceClaudeAccountChoice::Account("a2".into()))
            .unwrap();
        assert_eq!(id(&db).as_deref(), Some("a2"));

        db.set_workspace_claude_account("w1", &WorkspaceClaudeAccountChoice::SystemLogin)
            .unwrap();
        assert_eq!(id(&db), None);

        // A choice no longer enabled for the repo falls back to the default.
        db.set_workspace_claude_account("w1", &WorkspaceClaudeAccountChoice::Account("a2".into()))
            .unwrap();
        db.set_repository_claude_accounts(
            "r1",
            &RepositoryClaudeAccounts {
                account_ids: vec!["a1".into()],
                default_account_id: Some("a1".into()),
            },
        )
        .unwrap();
        assert_eq!(id(&db).as_deref(), Some("a1"));

        // Deleting the default account falls back to the system login.
        db.delete_claude_account("a1").unwrap();
        assert_eq!(id(&db), None);
        assert_eq!(
            db.get_workspace_claude_account("w1").unwrap(),
            WorkspaceClaudeAccountChoice::Account("a2".into())
        );
        db.delete_claude_account("a2").unwrap();
        assert_eq!(
            db.get_workspace_claude_account("w1").unwrap(),
            WorkspaceClaudeAccountChoice::Inherit
        );
    }

    #[test]
    fn default_is_enabled_with_it() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        db.set_repository_claude_accounts(
            "r1",
            &RepositoryClaudeAccounts {
                account_ids: vec![],
                default_account_id: Some("a2".into()),
            },
        )
        .unwrap();
        let got = db.get_repository_claude_accounts("r1").unwrap();
        assert_eq!(got.account_ids, vec!["a2".to_string()]);
        assert_eq!(got.default_account_id.as_deref(), Some("a2"));
    }
}
