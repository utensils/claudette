//! Shared checkout inspection, selected-workspace preparation and trust actions.
//! The GUI receives provider metadata only, never exported variable values.

mod trust;
pub(crate) use trust::{Provider, excerpt};

use super::{EnvSourceInfo, env};
use crate::backend::{Emitter, Event, Worker, env_watch, with_db, workspace_env};
use crate::terminal::launch::{env_cache, plugin_registry};
use claudette::db::Database;
use claudette::env_provider::{self, EnvProgressSink};
use claudette::model::WorkspaceStatus;
use claudette::plugin_runtime::host_api::{StreamingSink, WorkspaceInfo};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Target {
    pub repo: String,
    pub workspace: Option<String>,
}

impl Target {
    pub fn checkout(repo: &str) -> Self {
        Self {
            repo: repo.into(),
            workspace: None,
        }
    }

    pub fn key(&self) -> String {
        self.workspace
            .clone()
            .unwrap_or_else(|| format!("repo:{}", self.repo))
    }

    fn info(&self, db: &Database) -> Result<WorkspaceInfo, String> {
        let Some(id) = &self.workspace else {
            return env::repo_target(db, &self.repo).map(|(_, info)| info);
        };
        let ws = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|w| w.id == *id && w.repository_id == self.repo)
            .ok_or("Workspace not found")?;
        // Only a missing row drops the sidebar entry.
        if ws.sleeping || ws.status != WorkspaceStatus::Active {
            return Err("Workspace is not active".into());
        }
        let repo = db
            .get_repository(&self.repo)
            .map_err(|e| e.to_string())?
            .ok_or("Repository not found")?;
        let path = ws
            .worktree_path
            .as_deref()
            .ok_or("Workspace has no worktree")?;
        Ok(workspace_env::info(
            &ws,
            &repo,
            claudette::path::strip_verbatim_prefix(path).into(),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Inspect,
    Reload(Option<String>),
    Toggle { plugin: String, enabled: bool },
    Trust(Provider),
}

#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub target: Target,
    pub action: Action,
    pub id: String,
}

impl Request {
    pub fn new(target: Target, action: Action) -> Self {
        Self {
            target,
            action,
            id: uuid::Uuid::new_v4().to_string(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Progress {
    pub workspace_id: String,
    pub resolve_id: String,
    pub plugin: String,
    pub phase: &'static str,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
}

#[derive(Debug, Clone)]
pub(crate) enum Message {
    Progress(Progress),
    Changed(PathBuf),
    Done(Request, Result<(PathBuf, Vec<EnvSourceInfo>), String>),
}

impl Message {
    pub fn progress_payload(&self) -> Option<serde_json::Value> {
        if let Self::Progress(p) = self {
            serde_json::to_value(p).ok()
        } else {
            None
        }
    }

    pub(crate) fn send(self, emitter: &Emitter) {
        emitter.emit(Event::Environment(Box::new(self)));
    }
}

struct Stream<'a> {
    emitter: &'a Emitter,
    request: &'a Request,
}

impl Stream<'_> {
    fn emit(&self, plugin: &str, phase: &'static str, elapsed_ms: u64, ok: Option<bool>) {
        Message::Progress(Progress {
            workspace_id: self.request.target.key(),
            resolve_id: self.request.id.clone(),
            plugin: plugin.into(),
            phase,
            elapsed_ms,
            ok,
        })
        .send(self.emitter);
    }
}

impl EnvProgressSink for Stream<'_> {
    fn started(&self, plugin: &str) {
        self.emit(plugin, "started", 0, None);
    }
    fn finished(&self, plugin: &str, ok: bool, elapsed: Duration) {
        self.emit(plugin, "finished", elapsed.as_millis() as u64, Some(ok));
    }
}

impl Drop for Stream<'_> {
    fn drop(&mut self) {
        self.emit("", "complete", 0, None);
    }
}

fn watch(path: &Path, rows: &[EnvSourceInfo]) {
    let active = |r: &EnvSourceInfo| r.enabled && r.detected && r.error.is_none();
    env_watch::follow(
        path,
        rows.iter().map(|r| (r.plugin_name.as_str(), active(r))),
    );
}

pub(crate) async fn run(w: &Worker, request: Request) {
    let result = {
        let stream = Stream {
            emitter: &w.emitter,
            request: &request,
        };
        resolve(w, &request, &stream).await
    };
    Message::Done(request, result).send(&w.emitter);
}

async fn resolve(
    w: &Worker,
    request: &Request,
    progress: &Stream<'_>,
) -> Result<(PathBuf, Vec<EnvSourceInfo>), String> {
    let target = request.target.clone();
    let info = with_db(w, move |db| target.info(db)).await?;
    let path = PathBuf::from(&info.worktree_path);
    if !path.is_dir() {
        return Err("Worktree directory is missing".into());
    }
    let repo = request.target.repo.clone();
    // Turning a provider off must work while a cold export is running.
    // The earlier resolve re-reads this flag before publishing its rows.
    if let Action::Toggle { plugin, enabled } = &request.action {
        let (id, name, on) = (repo.clone(), plugin.clone(), *enabled);
        with_db(w, move |db| env::set_provider_enabled(db, &id, &name, on)).await?;
    }
    // A new workspace's setup script goes first, and has a time limit itself.
    let _gate = workspace_env::resolve_gate(&path).await;
    tokio::time::timeout(
        Duration::from_secs(300),
        resolve_now(w, request, progress, info, path, repo),
    )
    .await
    .unwrap_or_else(|_| Err(crate::i18n::t("modals", "env_preparation_timeout").into()))
}

/// [`resolve`] once nothing else resolves the environment of `path`.
async fn resolve_now(
    w: &Worker,
    request: &Request,
    progress: &Stream<'_>,
    info: WorkspaceInfo,
    path: PathBuf,
    repo: String,
) -> Result<(PathBuf, Vec<EnvSourceInfo>), String> {
    let _in_use = claudette::code_trust::in_use::in_use(&w.db_path, &path).await?;
    match &request.action {
        Action::Inspect | Action::Toggle { .. } => {}
        Action::Reload(None) if request.target.workspace.is_none() => {
            let id = repo.clone();
            with_db(w, move |db| env::reload_env(db, &id)).await?;
        }
        Action::Reload(plugin) => env_cache().invalidate(&path, plugin.as_deref()),
        Action::Trust(provider) => trust::approve(w, &repo, *provider, &path).await?,
    }
    let id = repo.clone();
    let (registry, disabled) = with_db(w, move |db| {
        Ok((
            plugin_registry(Some(db)),
            env_provider::load_disabled_providers(db, &id),
        ))
    })
    .await?;
    let sink = request
        .target
        .workspace
        .as_deref()
        .and_then(crate::terminal::transcript::Sink::new)
        .map(|s| s as Arc<dyn StreamingSink>);
    let resolved = env_provider::resolve_with_registry_streaming(
        &registry,
        env_cache(),
        &path,
        &info,
        &disabled,
        Some(progress),
        sink,
    )
    .await;
    let after = with_db(w, move |db| {
        Ok(env_provider::load_disabled_providers(db, &repo))
    })
    .await?;
    for plugin in after.difference(&disabled) {
        env_cache().invalidate(&path, Some(plugin));
    }
    let rows: Vec<_> = resolved
        .sources
        .into_iter()
        .filter(|s| !registry.is_disabled(&s.plugin_name))
        .map(|s| {
            let display_name = registry
                .plugins
                .get(&s.plugin_name)
                .map(|p| p.manifest.display_name.clone())
                .unwrap_or_else(|| s.plugin_name.clone());
            let unavailable = s.error.as_deref() == Some("unavailable");
            EnvSourceInfo {
                enabled: !after.contains(&s.plugin_name),
                display_name,
                detected: s.detected,
                unavailable,
                vars_contributed: s.vars_contributed,
                cached: s.cached,
                evaluated_at_ms: s
                    .evaluated_at
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0),
                error: if unavailable { None } else { s.error },
                plugin_name: s.plugin_name,
            }
        })
        .collect();
    watch(&path, &rows);
    Ok((path, rows))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{repository, workspace};
    use claudette::env_provider::types::ProviderExport;

    #[test]
    fn env_target_distinguishes_checkout_and_active_worktree() {
        let scratch = tempfile::tempdir().unwrap();
        let db = Database::open(&scratch.path().join("db")).unwrap();
        let mut repo = repository("r");
        repo.path = scratch.path().to_string_lossy().into();
        db.insert_repository(&repo).unwrap();
        let mut ws = workspace("w");
        ws.worktree_path = Some(scratch.path().join("branch").to_string_lossy().into());
        db.insert_workspace(&ws).unwrap();
        let main = Target::checkout("r").info(&db).unwrap();
        let mut target = Target {
            repo: "r".into(),
            workspace: Some("w".into()),
        };
        let worktree = target.info(&db).unwrap();
        assert_eq!(main.id, "repo:r");
        assert_eq!(main.worktree_path, repo.path);
        assert_eq!(worktree.id, "w");
        assert_eq!(worktree.repo_path, repo.path);
        assert_eq!(worktree.worktree_path, ws.worktree_path.unwrap());
        target.repo = "other".into();
        assert!(target.info(&db).is_err());
        let mut asleep = workspace("sleep");
        asleep.sleeping = true;
        db.insert_workspace(&asleep).unwrap();
        assert!(db.set_workspace_sleeping("sleep", true).unwrap());
        assert!(
            Target {
                repo: "r".into(),
                workspace: Some("sleep".into())
            }
            .info(&db)
            .is_err()
        );
    }

    #[test]
    fn env_settings_eviction_is_scoped_to_provider_and_project() {
        let scratch = tempfile::tempdir().unwrap();
        let db = Database::open(&scratch.path().join("db")).unwrap();
        let mut repo = repository("r");
        let root = scratch.path().join("checkout");
        let branch = scratch.path().join("workspace");
        let other = scratch.path().join("unrelated");
        repo.path = root.to_string_lossy().into();
        db.insert_repository(&repo).unwrap();
        let mut ws = workspace("w");
        ws.worktree_path = Some(branch.to_string_lossy().into());
        db.insert_workspace(&ws).unwrap();
        let cache = env_cache();
        // The cache is process-wide, and the plugin settings tests evict real
        // providers for every path. Nothing else uses these names.
        let plugin = "env-scoped-override-test";
        let other_plugin = "env-scoped-eviction-test";
        let export = ProviderExport {
            env: Default::default(),
            watched: vec![],
        };
        for path in [&root, &branch, &other] {
            cache.put(path, plugin, &export);
            cache.put(path, other_plugin, &export);
        }
        env::set_repo_override(
            &db,
            "r",
            plugin,
            "repo_trust",
            Some(serde_json::json!("allow")),
        )
        .unwrap();
        for path in [&root, &branch, &other] {
            assert_eq!(cache.get_fresh(path, plugin).is_some(), path == &other);
            assert!(cache.get_fresh(path, other_plugin).is_some());
        }
        env::reload_env(&db, "r").unwrap();
        assert!(cache.get_fresh(&root, other_plugin).is_none());
        assert!(cache.get_fresh(&branch, other_plugin).is_some());
        assert!(cache.get_fresh(&other, other_plugin).is_some());
        for path in [&root, &branch, &other] {
            cache.invalidate(path, None)
        }
    }

    #[test]
    fn env_progress_is_paired_and_omits_exports_errors_and_settings() {
        let (emitter, rx) = Emitter::test_pair();
        let request = Request::new(Target::checkout("r"), Action::Inspect);
        {
            let stream = Stream {
                emitter: &emitter,
                request: &request,
            };
            stream.started("env-mise");
            stream.finished("env-mise", false, Duration::from_millis(23));
        }
        let events: Vec<_> = rx
            .try_iter()
            .map(|e| crate::backend::remote::forward::wire(&e).unwrap())
            .collect();
        assert_eq!(events.len(), 3);
        for (idx, (event, p)) in events.iter().enumerate() {
            assert_eq!(*event, "workspace_env_progress");
            assert_eq!(p["workspace_id"], "repo:r");
            assert_eq!(p["resolve_id"], request.id);
            assert_eq!(p["phase"], ["started", "finished", "complete"][idx]);
            assert_eq!(p.get("ok").is_some(), idx == 1);
            assert_eq!(p.as_object().unwrap().len(), if idx == 1 { 6 } else { 5 });
        }
        assert_eq!(events[1].1["elapsed_ms"], 23);
        assert_eq!(events[1].1["ok"], false);
        assert!(
            Message::Done(request, Err("private error".into()))
                .progress_payload()
                .is_none()
        );
    }

    #[tokio::test]
    async fn env_cold_exports_serialize_by_worktree_only() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path();
        let guard = workspace_env::resolve_gate(path).await;
        let mut wait = Box::pin(workspace_env::resolve_gate(path));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut wait)
                .await
                .is_err()
        );
        let _other = tokio::time::timeout(
            Duration::from_secs(1),
            workspace_env::resolve_gate(&path.join("other")),
        )
        .await
        .unwrap();
        drop(guard);
        let _next = tokio::time::timeout(Duration::from_secs(1), wait)
            .await
            .unwrap();
    }
}
