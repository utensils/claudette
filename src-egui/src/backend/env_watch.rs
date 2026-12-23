//! Filesystem watches behind the env caches (`commands/env.rs`): provider
//! files of every worktree something was spawned in, and the shell rc files.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use claudette::db::Database;
use claudette::env_provider::{EnvWatcher, ResolvedSource};

use super::Emitter;
use super::settings::workspace::providers::Message;
use crate::terminal::launch::env_cache;

/// The synthetic plugin name `watch_rc_files` registers under.
const SHELL_ENV: &str = "shell-env";

static WATCHER: OnceLock<EnvWatcher> = OnceLock::new();

fn new(emitter: Emitter, db_path: PathBuf) -> Option<EnvWatcher> {
    let changed = move |path: &Path, plugin: &str| {
        if plugin == SHELL_ENV {
            claudette::env::invalidate_shell_env();
            claudette::env::prewarm_shell_env(denylist(&db_path));
        } else if env_cache().invalidate_if_stale(path, plugin) {
            Message::Changed(path.into()).send(&emitter);
        }
    };
    EnvWatcher::new(Arc::new(changed))
        .map_err(|e| {
            tracing::warn!(target: "claudette::env-watcher", error = %e,
                "failed to start, reactive invalidation disabled");
        })
        .ok()
}

fn denylist(db_path: &Path) -> Vec<String> {
    let stored = Database::open(db_path)
        .ok()
        .and_then(|db| db.get_app_setting("shell_env:denylist").ok().flatten());
    let lines = stored.iter().flat_map(|s| s.lines());
    lines.filter(|l| !l.is_empty()).map(str::to_owned).collect()
}

/// Once per process. Needs a tokio runtime in scope.
pub fn start(emitter: Emitter, db_path: PathBuf) {
    let Some(watcher) = new(emitter, db_path) else {
        return;
    };
    if let Err(e) = watcher.watch_rc_files() {
        tracing::warn!(target: "claudette::env-watcher", error = %e,
            "shell-env will only refresh on restart");
    }
    let _ = WATCHER.set(watcher);
}

/// A worktree that was archived, deleted, put to sleep or removed with its
/// repository: release its OS watches and drop its cached exports.
pub fn forget(worktree: &Path) {
    if let Some(watcher) = WATCHER.get() {
        watcher.unregister(worktree, None);
    }
    env_cache().invalidate(worktree, None);
}

/// Watch what each active provider of `worktree` read, and drop the rest.
pub fn follow<'a>(worktree: &Path, sources: impl IntoIterator<Item = (&'a str, bool)>) {
    if let Some(watcher) = WATCHER.get() {
        register(watcher, worktree, sources);
    }
}

/// [`follow`] for the result of a resolve.
pub fn follow_resolved(worktree: &Path, sources: &[ResolvedSource]) {
    let active = |s: &ResolvedSource| s.detected && s.error.is_none();
    follow(
        worktree,
        sources.iter().map(|s| (s.plugin_name.as_str(), active(s))),
    );
}

fn register<'a>(
    watcher: &EnvWatcher,
    worktree: &Path,
    sources: impl IntoIterator<Item = (&'a str, bool)>,
) {
    for (plugin, active) in sources {
        let paths = env_cache().watched_paths(worktree, plugin);
        if active && !paths.is_empty() {
            watcher.register(worktree, plugin, &paths);
        } else {
            watcher.unregister(worktree, Some(plugin));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_watched_edit_evicts_the_export_and_tells_the_shell() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".env");
        std::fs::write(&file, "A=1").unwrap();
        let export = claudette::env_provider::types::ProviderExport {
            env: Default::default(),
            watched: vec![file.clone()],
        };
        env_cache().put(dir.path(), "env-test", &export);
        let (emitter, rx) = Emitter::test_pair();
        let watcher = new(emitter, dir.path().join("db")).unwrap();
        register(&watcher, dir.path(), [("env-test", true)]);
        tokio::time::sleep(Duration::from_millis(300)).await;
        std::fs::write(&file, "A=2").unwrap();
        rx.recv_timeout(Duration::from_secs(10)).expect("a change");
        assert!(env_cache().watched_paths(dir.path(), "env-test").is_empty());
    }

    #[test]
    fn forgetting_a_worktree_drops_its_cached_exports() {
        let dir = tempfile::tempdir().unwrap();
        let export = claudette::env_provider::types::ProviderExport {
            env: Default::default(),
            watched: vec![dir.path().join(".env")],
        };
        env_cache().put(dir.path(), "env-forget", &export);
        assert!(
            !env_cache()
                .watched_paths(dir.path(), "env-forget")
                .is_empty()
        );
        forget(dir.path());
        assert!(
            env_cache()
                .watched_paths(dir.path(), "env-forget")
                .is_empty()
        );
    }
}
