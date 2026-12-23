//! Apply the same workspace-scoped providers and input values to
//! interactive turns, setup and archive scripts.

use super::{Worker, with_db};
use claudette::db::Database;
use claudette::env_provider::ResolvedEnv;
use claudette::model::{Repository, Workspace};
use claudette::plugin_runtime::PluginRegistry;
use claudette::plugin_runtime::host_api::{StreamingSink, WorkspaceInfo};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// Selecting a workspace can race the first PTY, setup script or agent.
/// Share the first cold export across runtimes without serializing other paths.
pub(crate) async fn resolve_gate(path: &Path) -> tokio::sync::OwnedMutexGuard<()> {
    type Gate = tokio::sync::Mutex<()>;
    static GATES: OnceLock<Mutex<HashMap<PathBuf, Weak<Gate>>>> = OnceLock::new();
    let gate = {
        let mut gates = GATES
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        gates.retain(|_, g| g.strong_count() > 0);
        if let Some(g) = gates.get(path).and_then(Weak::upgrade) {
            g
        } else {
            let g = Arc::new(Gate::new(()));
            gates.insert(path.to_owned(), Arc::downgrade(&g));
            g
        }
    };
    gate.lock_owned().await
}

pub(super) fn info(ws: &Workspace, repo: &Repository, worktree_path: String) -> WorkspaceInfo {
    WorkspaceInfo {
        id: ws.id.clone(),
        name: ws.name.clone(),
        branch: ws.branch_name.clone(),
        worktree_path,
        repo_path: repo.path.clone(),
        repo_id: Some(repo.id.clone()),
        code_trust: Some(ws.code_trust),
    }
}

struct Sources {
    registry: PluginRegistry,
    disabled: HashSet<String>,
    inputs: HashMap<String, String>,
}

impl Sources {
    fn load(db: &Database, repo: &str, workspace: &str) -> Self {
        Self {
            disabled: claudette::env_provider::load_disabled_providers(db, repo),
            registry: crate::terminal::launch::plugin_registry(Some(db)),
            inputs: db
                .get_workspace_input_values(workspace)
                .ok()
                .flatten()
                .unwrap_or_default(),
        }
    }

    async fn resolve(
        self,
        info: &WorkspaceInfo,
        sink: Option<Arc<dyn StreamingSink>>,
        review: bool,
    ) -> ResolvedEnv {
        let mut resolved = claudette::env_provider::resolve_with_registry_streaming(
            &self.registry,
            crate::terminal::launch::env_cache(),
            std::path::Path::new(&info.worktree_path),
            info,
            &self.disabled,
            None,
            sink,
        )
        .await;
        super::env_watch::follow_resolved(Path::new(&info.worktree_path), &resolved.sources);
        if review {
            resolved.keep_users_gh_target();
        }
        resolved.add_inputs(self.inputs);
        resolved
    }
}

/// `spawn_repo_env_warmup`: fill the env cache and watch a new repository's
/// main checkout, so its first use does not pay the cold evaluation.
pub(super) fn warm_repo(w: &Worker, repo: &Repository) {
    let info = WorkspaceInfo {
        id: format!("repo:{}", repo.id),
        name: repo.name.clone(),
        branch: String::new(),
        worktree_path: repo.path.clone(),
        repo_path: repo.path.clone(),
        repo_id: Some(repo.id.clone()),
        code_trust: None,
    };
    let w = w.clone();
    tokio::spawn(async move {
        resolve(&w, &info, false).await;
    });
}

/// `review`: the workspace reviews a pull request, whose author's env files
/// must not choose where `gh` posts.
pub(super) async fn resolve(w: &Worker, info: &WorkspaceInfo, review: bool) -> ResolvedEnv {
    let _gate = resolve_gate(Path::new(&info.worktree_path)).await;
    let repo_id = info.repo_id.clone().unwrap_or_default();
    let workspace_id = info.id.clone();
    let sources = with_db(w, move |db| Ok(Sources::load(db, &repo_id, &workspace_id))).await;
    match sources {
        Ok(sources) => {
            sources
                .resolve(
                    info,
                    crate::terminal::transcript::Sink::new(&info.id)
                        .map(|s| s as Arc<dyn StreamingSink>),
                    review,
                )
                .await
        }
        Err(_) => without_providers(info).await,
    }
}

/// What a script gets that runs before the providers may: the user's shell
/// environment, unless they turned it off, and the workspace's inputs. `PATH`
/// is left to the script's own command, which has the shell's and the app's.
pub(super) async fn before_providers(w: &Worker, info: &WorkspaceInfo) -> ResolvedEnv {
    let repo_id = info.repo_id.clone().unwrap_or_default();
    let workspace_id = info.id.clone();
    let sources = with_db(w, move |db| Ok(Sources::load(db, &repo_id, &workspace_id))).await;
    let Ok(mut sources) = sources else {
        return without_providers(info).await;
    };
    sources.registry.plugins.clear();
    let inputs = std::mem::take(&mut sources.inputs);
    let mut env = sources.resolve(info, None, false).await;
    env.vars.remove("PATH");
    env.add_inputs(inputs);
    env
}

/// The environment when the plugins can't be read. Untrusted code still gets
/// the git guard and the mark a spawn reads its trust from.
async fn without_providers(info: &WorkspaceInfo) -> ResolvedEnv {
    let mut env = claudette::env::enriched_env();
    if info.effective_code_trust().is_untrusted() {
        let guard =
            claudette::code_trust::git_guard::env_overlay(Path::new(&info.worktree_path), |key| {
                match env.vars.get(key) {
                    Some(value) => value.clone(),
                    None => std::env::var(key).ok(),
                }
            })
            .await;
        env.vars.extend(guard);
    }
    env
}

/// Archive already runs on the lifecycle worker with an open database.
/// There is no active conversation to receive provider progress.
pub(super) async fn for_archive(
    db: &Database,
    ws: &Workspace,
    repo: &Repository,
    worktree: &str,
) -> ResolvedEnv {
    let _gate = resolve_gate(Path::new(worktree)).await;
    Sources::load(db, &repo.id, &ws.id)
        .resolve(&info(ws, repo, worktree.into()), None, false)
        .await
}
