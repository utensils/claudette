//! What a terminal pane executes and with which environment — the
//! program and env a workspace's terminals have always been given.
//!
//! Precedence, lowest first:
//! 1. this process's environment (portable-pty's `CommandBuilder` base);
//! 2. `TERM=xterm-256color`, `CLAUDETTE_PTY=1`;
//! 3. the env-provider stack (`shell-env`, dotenv, nix-devshell, mise,
//!    direnv, …) plus the workspace's input values — skipped when the
//!    terminal is wrapped in `nix develop`, whose devshell is its own
//!    activation path. Merge PATH with the enriched PATH. Keep the PTY
//!    default if the shell probe supplied an empty TERM.
//! 4. the `CLAUDETTE_*` workspace markers.
//!
//! The program is `nix develop` (no `--command`, so the devshell's own
//! shell runs) when the `env-nix-devshell` provider detects a devshell for
//! the worktree, and the user's shell ([`super::shell::user_shell`])
//! otherwise.
//!
//! Resolution can run plugins (`direnv export`, `nix print-dev-env`), so
//! [`resolve`] blocks; callers run it on the PTY launcher thread, never on
//! the UI thread.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Once, OnceLock};

use claudette::env_provider::{EnvCache, ResolvedEnv};
use claudette::model::CodeTrust;
use claudette::plugin_runtime::PluginRegistry;
use claudette::plugin_runtime::host_api::WorkspaceInfo;

/// One environment change on the spawned command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvOp {
    Set(String, OsString),
    Remove(String),
}

/// The program, its arguments and the env changes layered on this
/// process's environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<EnvOp>,
}

/// The workspace a pane's shell belongs to .
#[derive(Debug, Clone)]
pub struct WorkspaceLaunch {
    pub db_path: PathBuf,
    pub workspace_id: String,
    pub repo_id: Option<String>,
    pub workspace_name: String,
    pub branch_name: String,
    /// The worktree: env-provider resolution and the devshell are keyed
    /// on it even when the pane starts elsewhere (an OSC 7 split), unless
    /// that is another workspace's ([`Self::entering`]).
    pub worktree: String,
    pub repo_path: String,
    /// The repository has no base branch stored and git is still being asked
    /// for it, so `CLAUDETTE_DEFAULT_BRANCH` is a guess.
    pub no_base_branch: bool,
}

/// `CLAUDETTE_DEFAULT_BRANCH` for a base branch, which is remote-tracking
/// ("origin/main"): the bare name.
pub fn bare_branch(base: &str) -> &str {
    base.split_once('/').map_or(base, |(_, rest)| rest)
}

impl WorkspaceLaunch {
    /// Whose files a shell of this workspace runs that starts in `cwd`. A
    /// split follows a `cd` into another workspace's worktree, and a paired
    /// client names the two apart from each other.
    pub(crate) fn entering(&self, cwd: &Path) -> Result<Self, String> {
        use claudette::code_trust;
        let error = |e| format!("Could not read the workspace of {}: {e}", cwd.display());
        let db = claudette::db::Database::open(&self.db_path).map_err(error)?;
        let mut at = self.clone();
        match code_trust::entered_workspace(&db, cwd).map_err(error)? {
            Some(ws) if ws.id != self.workspace_id => {
                let repo = db.get_repository(&ws.repository_id).map_err(error)?;
                at.workspace_id = ws.id;
                at.workspace_name = ws.name;
                at.branch_name = ws.branch_name;
                at.worktree = ws.worktree_path.unwrap_or_default();
                at.repo_path = repo.map(|r| r.path).unwrap_or_default();
                at.repo_id = Some(ws.repository_id);
            }
            // Untrusted code that no workspace has any more.
            None if code_trust::trust_at(cwd).is_untrusted() => {
                at.worktree = cwd.to_string_lossy().into_owned();
            }
            _ => {}
        }
        Ok(at)
    }
}

/// The markers every Claudette PTY carries.
fn pty_markers() -> [EnvOp; 2] {
    [
        EnvOp::Set("TERM".into(), "xterm-256color".into()),
        EnvOp::Set("CLAUDETTE_PTY".into(), "1".into()),
    ]
}

/// An exact program with only the PTY markers and `extra` env (tests and
/// callers that bypass workspace resolution).
pub fn exact(program: String, args: Vec<String>, extra: &[(String, String)]) -> LaunchPlan {
    let mut env = pty_markers().to_vec();
    env.extend(extra.iter().map(|(k, v)| EnvOp::Set(k.clone(), v.into())));
    LaunchPlan { program, args, env }
}

/// Assemble the plan from a resolved env. `nix_wrap` is the
/// `nix_develop_wrap` argv; `merge_path` / `enriched_path` are
/// `claudette::env::{merge_path_with_enriched, enriched_path}` (injected
/// so tests do not depend on the captured login-shell PATH).
pub fn compose(
    shell: String,
    nix_wrap: Option<Vec<String>>,
    resolved: &ResolvedEnv,
    workspace_vars: &[(String, String)],
    merge_path: impl Fn(&str) -> OsString,
    enriched_path: impl Fn() -> OsString,
) -> LaunchPlan {
    let wrapped = nix_wrap.is_some();
    let (program, args) = match nix_wrap {
        Some(mut argv) if !argv.is_empty() => {
            let program = argv.remove(0);
            (program, argv)
        }
        _ => (shell, Vec::new()),
    };
    let mut env = pty_markers().to_vec();
    if !wrapped {
        let mut keys: Vec<&String> = resolved.vars.keys().collect();
        keys.sort();
        for k in keys {
            let op = match (k.as_str(), &resolved.vars[k]) {
                // zsh launched outside a terminal can export TERM="".
                // Forwarding it breaks clear, tput and full-screen programs.
                ("TERM", Some(v)) if v.trim().is_empty() => continue,
                ("PATH", Some(v)) => EnvOp::Set(k.clone(), merge_path(v)),
                ("PATH", None) => EnvOp::Set(k.clone(), enriched_path()),
                (_, Some(v)) => EnvOp::Set(k.clone(), v.into()),
                (_, None) => EnvOp::Remove(k.clone()),
            };
            env.push(op);
        }
    }
    env.extend(
        workspace_vars
            .iter()
            .map(|(k, v)| EnvOp::Set(k.clone(), v.into())),
    );
    LaunchPlan { program, args, env }
}

/// Resolve the full plan for a pane of `ws` that starts in `at`
/// ([`WorkspaceLaunch::entering`]; blocking, see module docs).
pub(super) fn resolve(
    ws: &WorkspaceLaunch,
    at: &WorkspaceLaunch,
    workspace_vars: &[(String, String)],
) -> Result<LaunchPlan, String> {
    resolve_with(ws, at, workspace_vars, registry)
}

/// The environment is that of `at`. The pane stays one of `ws`: its input
/// values, its transcript, and nothing runs there while `ws` is untrusted.
pub(crate) fn resolve_with(
    ws: &WorkspaceLaunch,
    at: &WorkspaceLaunch,
    workspace_vars: &[(String, String)],
    registry: fn(Option<&claudette::db::Database>) -> PluginRegistry,
) -> Result<LaunchPlan, String> {
    let worktree = Path::new(claudette::path::strip_verbatim_prefix(&at.worktree)).to_path_buf();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let _gate = rt
        .as_ref()
        .ok()
        .map(|rt| rt.block_on(crate::backend::workspace_env::resolve_gate(&worktree)));
    let db = claudette::db::Database::open(&ws.db_path)
        .map_err(|e| tracing::warn!(target: "claudette::terminal", "open db for env resolve: {e}"))
        .ok();
    let mut workspace_vars = workspace_vars.to_vec();
    if ws.no_base_branch
        && let Ok(rt) = &rt
        && let Some(branch) = rt.block_on(crate::backend::repo_ops::base_branch(
            db.as_ref(),
            ws.repo_id.as_deref(),
            &ws.repo_path,
        ))
    {
        let key = "CLAUDETTE_DEFAULT_BRANCH";
        let var = workspace_vars.iter_mut().find(|(k, _)| k == key);
        if let Some((_, value)) = var {
            *value = bare_branch(&branch).to_owned();
        }
    }
    let workspace_vars = &workspace_vars[..];
    let disabled: HashSet<String> = match (&db, &at.repo_id) {
        (Some(db), Some(repo)) => claudette::env_provider::load_disabled_providers(db, repo),
        _ => HashSet::new(),
    };
    let registry = registry(db.as_ref());
    let info = WorkspaceInfo {
        id: at.workspace_id.clone(),
        name: at.workspace_name.clone(),
        branch: at.branch_name.clone(),
        worktree_path: worktree.to_string_lossy().into_owned(),
        repo_path: at.repo_path.clone(),
        repo_id: at.repo_id.clone(),
        code_trust: Some(match &db {
            Some(db) => match claudette::code_trust::for_workspace(db, &at.workspace_id) {
                CodeTrust::Trusted => claudette::code_trust::for_workspace(db, &ws.workspace_id),
                untrusted => untrusted,
            },
            None => CodeTrust::Untrusted,
        }),
    };
    let mut resolved = match rt {
        Ok(rt) => rt.block_on(claudette::env_provider::resolve_with_registry_streaming(
            &registry,
            env_cache(),
            &worktree,
            &info,
            &disabled,
            None,
            crate::terminal::transcript::Sink::new(&ws.workspace_id).map(|sink| {
                sink as std::sync::Arc<dyn claudette::plugin_runtime::host_api::StreamingSink>
            }),
        )),
        Err(e) => {
            // Without a runtime the git guard can't be put in place either.
            if info.effective_code_trust().is_untrusted() {
                return Err(format!("Could not prepare the environment: {e}"));
            }
            tracing::warn!(target: "claudette::terminal", "env resolve runtime: {e}");
            ResolvedEnv::default()
        }
    };
    crate::backend::env_watch::follow_resolved(&worktree, &resolved.sources);
    // Workspace input values sit over the providers, under CLAUDETTE_*
    // (`merge_workspace_input_env`).
    if let Some(db) = &db {
        match db.get_workspace_input_values(&ws.workspace_id) {
            Ok(Some(values)) => resolved.add_inputs(values),
            Ok(None) => {}
            Err(e) => tracing::warn!(target: "claudette::terminal", "workspace input values: {e}"),
        }
    }
    let wrap = claudette::env_provider::nix_develop_wrap(&worktree, &resolved);
    tracing::debug!(
        target: "claudette::terminal",
        workspace_id = %ws.workspace_id,
        nix_develop = wrap.is_some(),
        providers = resolved.sources.len(),
        "terminal env resolved"
    );
    Ok(compose(
        super::shell::user_shell(),
        wrap,
        &resolved,
        workspace_vars,
        claudette::env::merge_path_with_enriched,
        claudette::env::enriched_path,
    ))
}

/// The mtime-keyed provider cache, shared by every pane of the process.
pub(crate) fn env_cache() -> &'static EnvCache {
    static CACHE: OnceLock<EnvCache> = OnceLock::new();
    CACHE.get_or_init(EnvCache::new)
}

/// [`registry`] for the Settings env panel (`views::settings`).
pub(crate) fn plugin_registry(db: Option<&claudette::db::Database>) -> PluginRegistry {
    registry(db)
}

#[cfg(not(test))]
fn plugin_dir() -> PathBuf {
    claudette::path::claudette_home().join("plugins")
}

/// Never the profile of whoever runs the tests.
#[cfg(test)]
fn plugin_dir() -> PathBuf {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let dir = DIR.get_or_init(|| tempfile::tempdir().unwrap());
    dir.path().join("plugins")
}

/// The env-provider plugins, discovered fresh per spawn so enable/disable
/// toggles and settings made in another Claudette window apply to the next
/// terminal. Bundled plugins are seeded once per process, as
/// `claudette-server` does at startup.
fn registry(db: Option<&claudette::db::Database>) -> PluginRegistry {
    static SEEDED: Once = Once::new();
    let dir = plugin_dir();
    SEEDED.call_once(|| {
        let _ = std::fs::create_dir_all(&dir);
        for warning in claudette::plugin_runtime::seed::seed_bundled_plugins(&dir) {
            tracing::warn!(target: "claudette::plugin", "{warning}");
        }
    });
    let registry = PluginRegistry::discover(&dir);
    if let Some(db) = db {
        hydrate_registry(&registry, db);
    }
    registry
}

/// Global disables and setting overrides from `app_settings` (as
/// `claudette-server`'s `hydrate_plugin_registry_from_db` does).
fn hydrate_registry(registry: &PluginRegistry, db: &claudette::db::Database) {
    if let Ok(entries) = db.list_app_settings_with_prefix("plugin:") {
        for (key, value) in entries {
            let rest = &key["plugin:".len()..];
            if let Some((plugin, tail)) = rest.split_once(':') {
                if tail == "enabled" && value == "false" {
                    registry.set_disabled(plugin, true);
                } else if let Some(setting) = tail.strip_prefix("setting:")
                    && let Ok(v) = serde_json::from_str::<serde_json::Value>(&value)
                {
                    registry.set_setting(plugin, setting, Some(v));
                }
            }
        }
    }
    if let Ok(entries) = db.list_app_settings_with_prefix("repo:") {
        for (key, value) in entries {
            let rest = &key["repo:".len()..];
            let Some((repo_id, tail)) = rest.split_once(':') else {
                continue;
            };
            let Some(rest) = tail.strip_prefix("plugin:") else {
                continue;
            };
            let Some((plugin, tail)) = rest.split_once(':') else {
                continue;
            };
            if let Some(setting) = tail.strip_prefix("setting:")
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&value)
            {
                registry.set_repo_setting(repo_id, plugin, setting, Some(v));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::env_provider::ResolvedSource;

    fn resolved(vars: &[(&str, Option<&str>)]) -> ResolvedEnv {
        ResolvedEnv {
            vars: vars
                .iter()
                .map(|(k, v)| (k.to_string(), v.map(str::to_string)))
                .collect(),
            sources: vec![ResolvedSource {
                plugin_name: "env-direnv".into(),
                detected: true,
                vars_contributed: vars.len(),
                cached: false,
                evaluated_at: std::time::SystemTime::now(),
                error: None,
            }],
        }
    }

    fn ws_vars() -> Vec<(String, String)> {
        vec![
            ("CLAUDETTE_WORKSPACE_ID".into(), "ws-1".into()),
            ("FOO".into(), "from-marker".into()),
        ]
    }

    fn get<'a>(plan: &'a LaunchPlan, key: &str) -> Vec<&'a EnvOp> {
        plan.env
            .iter()
            .filter(|op| match op {
                EnvOp::Set(k, _) | EnvOp::Remove(k) => k == key,
            })
            .collect()
    }

    #[test]
    fn plain_shell_layers_providers_then_markers() {
        let env = resolved(&[
            ("PATH", Some("/devshell/bin")),
            ("FOO", Some("provider")),
            ("GONE", None),
        ]);
        let plan = compose(
            "/bin/zsh".into(),
            None,
            &env,
            &ws_vars(),
            |p| format!("{p}:/enriched").into(),
            || "/enriched".into(),
        );
        assert_eq!(plan.program, "/bin/zsh");
        assert!(plan.args.is_empty(), "the shell runs with no arguments");
        assert_eq!(
            &plan.env[..2],
            &[
                EnvOp::Set("TERM".into(), "xterm-256color".into()),
                EnvOp::Set("CLAUDETTE_PTY".into(), "1".into()),
            ]
        );
        assert_eq!(
            get(&plan, "PATH"),
            vec![&EnvOp::Set("PATH".into(), "/devshell/bin:/enriched".into())],
            "a provider PATH is merged with the enriched PATH"
        );
        assert_eq!(get(&plan, "GONE"), vec![&EnvOp::Remove("GONE".into())]);
        // CLAUDETTE_* markers are applied last, so they win.
        let foo = get(&plan, "FOO");
        assert_eq!(
            foo.last(),
            Some(&&EnvOp::Set("FOO".into(), "from-marker".into()))
        );
        assert!(
            get(&plan, "COLORTERM").is_empty(),
            "COLORTERM is left unset"
        );
    }

    #[test]
    fn empty_probe_term_cannot_disable_the_pty_but_valid_overrides_survive() {
        for (probe, expected) in [
            ("", "xterm-256color"),
            ("  ", "xterm-256color"),
            ("xterm-direct", "xterm-direct"),
        ] {
            let plan = compose(
                "/bin/zsh".into(),
                None,
                &resolved(&[("TERM", Some(probe))]),
                &[],
                |_| unreachable!(),
                || unreachable!(),
            );
            assert_eq!(
                get(&plan, "TERM").last(),
                Some(&&EnvOp::Set("TERM".into(), expected.into()))
            );
        }
    }

    #[test]
    fn unset_path_falls_back_to_enriched() {
        let plan = compose(
            "/bin/bash".into(),
            None,
            &resolved(&[("PATH", None)]),
            &[],
            |_| unreachable!(),
            || "/enriched".into(),
        );
        assert_eq!(
            get(&plan, "PATH"),
            vec![&EnvOp::Set("PATH".into(), "/enriched".into())]
        );
    }

    #[test]
    fn nix_develop_wrap_skips_provider_env() {
        let plan = compose(
            "/bin/zsh".into(),
            Some(vec!["/nix/bin/nix".into(), "develop".into()]),
            &resolved(&[("PATH", Some("/direnv/bin")), ("FOO", Some("x"))]),
            &ws_vars(),
            |_| unreachable!(),
            || unreachable!(),
        );
        assert_eq!(plan.program, "/nix/bin/nix");
        assert_eq!(plan.args, vec!["develop".to_string()]);
        assert!(get(&plan, "PATH").is_empty());
        assert_eq!(
            plan.env.len(),
            4,
            "markers + workspace vars only: {:?}",
            plan.env
        );
    }

    #[test]
    fn exact_programs_carry_only_markers_and_extra() {
        let plan = exact(
            "/bin/sh".into(),
            vec!["-c".into(), "true".into()],
            &ws_vars(),
        );
        assert_eq!(plan.program, "/bin/sh");
        assert_eq!(plan.env.len(), 4);
    }

    #[test]
    fn registry_hydrates_disables_from_app_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let db = claudette::db::Database::open(&tmp.path().join("t.db")).unwrap();
        db.set_app_setting("plugin:env-dotenv:enabled", "false")
            .unwrap();
        let plugins = tmp.path().join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        claudette::plugin_runtime::seed::seed_bundled_plugins(&plugins);
        let registry = PluginRegistry::discover(&plugins);
        hydrate_registry(&registry, &db);
        assert!(registry.is_disabled("env-dotenv"));
        assert!(!registry.is_disabled("env-direnv"));
    }

    /// An upgraded repository, whose base branch git has not told yet.
    #[test]
    fn a_missing_base_branch_is_looked_up() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let mut cmd = claudette::process::std_command("git");
            let out = cmd.current_dir(dir.path()).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}");
        };
        git(&["init", "-q"]);
        git(&["remote", "add", "origin", "."]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ]);
        git(&["update-ref", "refs/remotes/origin/develop", "HEAD"]);
        let path = dir.path().to_string_lossy().into_owned();
        let mut ws = WorkspaceLaunch {
            db_path: dir.path().join("claudette.db"),
            workspace_id: "ws-1".into(),
            repo_id: None,
            workspace_name: "w".into(),
            branch_name: "b".into(),
            worktree: path.clone(),
            repo_path: path,
            no_base_branch: true,
        };
        let vars = [("CLAUDETTE_DEFAULT_BRANCH".to_owned(), "main".to_owned())];
        let branch = |ws: &WorkspaceLaunch| {
            let plan = resolve(ws, ws, &vars).unwrap();
            match get(&plan, "CLAUDETTE_DEFAULT_BRANCH").last() {
                Some(EnvOp::Set(_, v)) => v.to_string_lossy().into_owned(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(branch(&ws), "develop");
        ws.no_base_branch = false;
        assert_eq!(branch(&ws), "main", "one that is stored is not asked for");
    }
}
