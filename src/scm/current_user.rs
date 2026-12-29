//! The provider login of the person using Claudette, so the project page can
//! mark "you" among reviewers and assignees.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, OnceCell};

use crate::db::Database;

/// Optional SCM plugin operation returning `{ login }`.
pub const CURRENT_USER_OPERATION: &str = "current_user";

/// The login decorates the PR list, so a slow lookup must not hold it up.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

type LoginCell = Arc<OnceCell<String>>;

/// Session cache of the login per `(provider, repo_id)`.
///
/// Keyed by repo as well as provider because one provider can serve several
/// hosts (github.com and GitHub Enterprise, gitlab.com and a self-managed
/// GitLab), each with its own login. The key alone doesn't make the login
/// right: the plugin has to ask the host the repo lives on, and return no
/// login when it can't tell which that is.
pub struct CurrentUserCache {
    lookup_timeout: Duration,
    cells: Mutex<HashMap<(String, String), LoginCell>>,
}

impl Default for CurrentUserCache {
    fn default() -> Self {
        Self {
            lookup_timeout: LOOKUP_TIMEOUT,
            cells: Mutex::default(),
        }
    }
}

impl CurrentUserCache {
    async fn cell(&self, provider: &str, repo_id: &str) -> LoginCell {
        self.cells
            .lock()
            .await
            .entry((provider.to_string(), repo_id.to_string()))
            .or_default()
            .clone()
    }

    /// The login if it is already known. Never calls the provider.
    pub async fn get(&self, provider: &str, repo_id: &str) -> Option<String> {
        self.cell(provider, repo_id).await.get().cloned()
    }

    /// The cached login, or the one `lookup` resolves to. Concurrent callers
    /// share a single lookup. `None` when the provider doesn't support it,
    /// fails, or is too slow; that is not cached, so the next call retries.
    pub async fn get_or_lookup<F, Fut, E>(
        &self,
        provider: &str,
        repo_id: &str,
        lookup: F,
    ) -> Option<String>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<serde_json::Value, E>>,
        E: std::fmt::Display,
    {
        let cell = self.cell(provider, repo_id).await;
        let init = cell.get_or_try_init(|| async {
            let value = lookup().await.map_err(|e| e.to_string())?;
            parse_login(&value).ok_or_else(|| "no login in response".to_string())
        });
        match tokio::time::timeout(self.lookup_timeout, init).await {
            Ok(Ok(login)) => Some(login.clone()),
            Ok(Err(error)) => {
                tracing::debug!(
                    target: "claudette::scm",
                    provider = %provider,
                    error = %error,
                    "current SCM user unavailable"
                );
                None
            }
            Err(_) => {
                tracing::debug!(
                    target: "claudette::scm",
                    provider = %provider,
                    "current SCM user lookup timed out"
                );
                None
            }
        }
    }

    /// [`Self::get_or_lookup`], falling back to the last login a lookup
    /// returned, in this session or an earlier one. Offline, "you" and "Mine"
    /// keep working; signing in as someone else replaces the remembered login
    /// on the next lookup that succeeds.
    pub async fn resolve<F, Fut, E>(
        &self,
        db_path: &Path,
        provider: &str,
        repo_id: &str,
        lookup: F,
    ) -> Option<String>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<serde_json::Value, E>>,
        E: std::fmt::Display,
    {
        let found = self.get_or_lookup(provider, repo_id, lookup).await;
        match found {
            Some(login) => {
                remember(db_path, provider, repo_id, &login);
                Some(login)
            }
            None => remembered(db_path, provider, repo_id),
        }
    }

    /// The login already known or remembered. Never calls the provider.
    pub async fn known(&self, db_path: &Path, provider: &str, repo_id: &str) -> Option<String> {
        match self.get(provider, repo_id).await {
            Some(login) => Some(login),
            None => remembered(db_path, provider, repo_id),
        }
    }

    /// Forget a repo's login, so signing in as someone else takes effect on
    /// the next manual refresh.
    pub async fn forget_repo(&self, repo_id: &str) {
        self.cells.lock().await.retain(|(_, id), _| id != repo_id);
    }
}

fn setting_key(provider: &str, repo_id: &str) -> String {
    format!("repo:{repo_id}:scm_login:{provider}")
}

fn remembered(db_path: &Path, provider: &str, repo_id: &str) -> Option<String> {
    Database::open(db_path)
        .ok()?
        .get_app_setting(&setting_key(provider, repo_id))
        .ok()?
}

/// Best-effort: an unwritable database only costs the offline fallback.
fn remember(db_path: &Path, provider: &str, repo_id: &str, login: &str) {
    if remembered(db_path, provider, repo_id).as_deref() == Some(login) {
        return;
    }
    let result = Database::open(db_path)
        .and_then(|db| db.set_app_setting(&setting_key(provider, repo_id), login));
    if let Err(error) = result {
        tracing::warn!(target: "claudette::scm", error = %error, "failed to remember SCM login");
    }
}

fn parse_login(value: &serde_json::Value) -> Option<String> {
    let login = value.get("login")?.as_str()?;
    (!login.is_empty()).then(|| login.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    async fn lookup(
        cache: &CurrentUserCache,
        repo: &str,
        calls: &AtomicUsize,
        result: Result<serde_json::Value, String>,
    ) -> Option<String> {
        cache
            .get_or_lookup("github", repo, || async {
                calls.fetch_add(1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                result
            })
            .await
    }

    fn login(name: &str) -> Result<serde_json::Value, String> {
        Ok(serde_json::json!({ "login": name }))
    }

    #[tokio::test]
    async fn concurrent_callers_share_one_lookup() {
        let cache = CurrentUserCache::default();
        let calls = AtomicUsize::new(0);
        let (a, b, c) = tokio::join!(
            lookup(&cache, "r1", &calls, login("tess")),
            lookup(&cache, "r1", &calls, login("tess")),
            lookup(&cache, "r1", &calls, login("tess")),
        );
        for got in [a, b, c] {
            assert_eq!(got.as_deref(), Some("tess"));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(cache.get("github", "r1").await.as_deref(), Some("tess"));
    }

    #[tokio::test]
    async fn failures_and_odd_responses_are_not_cached() {
        let cache = CurrentUserCache::default();
        let calls = AtomicUsize::new(0);
        for bad in [
            Err("not supported".to_string()),
            Ok(serde_json::json!({})),
            login(""),
        ] {
            assert_eq!(lookup(&cache, "r1", &calls, bad).await, None);
            assert_eq!(cache.get("github", "r1").await, None);
        }
        let ok = lookup(&cache, "r1", &calls, login("tess")).await;
        assert_eq!(ok.as_deref(), Some("tess"));
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn slow_lookup_gives_up() {
        let cache = CurrentUserCache {
            lookup_timeout: Duration::from_millis(10),
            ..Default::default()
        };
        let got = cache
            .get_or_lookup("github", "r1", || {
                std::future::pending::<Result<serde_json::Value, String>>()
            })
            .await;
        assert_eq!(got, None);
    }

    async fn resolve(
        cache: &CurrentUserCache,
        db_path: &Path,
        result: Result<serde_json::Value, String>,
    ) -> Option<String> {
        cache
            .resolve(db_path, "github", "r1", || async { result })
            .await
    }

    #[tokio::test]
    async fn last_login_survives_a_failed_refresh_and_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("claudette.db");
        let offline = || Err("offline".to_string());
        let cache = CurrentUserCache::default();
        resolve(&cache, &db, login("tess")).await;

        cache.forget_repo("r1").await;
        assert_eq!(
            resolve(&cache, &db, offline()).await.as_deref(),
            Some("tess")
        );
        assert_eq!(
            cache.known(&db, "github", "r1").await.as_deref(),
            Some("tess")
        );

        let restarted = CurrentUserCache::default();
        assert_eq!(
            resolve(&restarted, &db, offline()).await.as_deref(),
            Some("tess")
        );
        assert_eq!(restarted.known(&db, "gitlab", "r1").await, None);
    }

    #[tokio::test]
    async fn a_new_account_replaces_the_remembered_login() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("claudette.db");
        let cache = CurrentUserCache::default();
        resolve(&cache, &db, login("tess")).await;
        cache.forget_repo("r1").await;
        assert_eq!(
            resolve(&cache, &db, login("tess-work")).await.as_deref(),
            Some("tess-work")
        );
        let restarted = CurrentUserCache::default();
        assert_eq!(
            restarted.known(&db, "github", "r1").await.as_deref(),
            Some("tess-work")
        );
    }

    #[tokio::test]
    async fn repos_are_independent_and_can_be_forgotten() {
        let cache = CurrentUserCache::default();
        let calls = AtomicUsize::new(0);
        lookup(&cache, "r1", &calls, login("tess")).await;
        lookup(&cache, "r2", &calls, login("tess-work")).await;
        cache.forget_repo("r1").await;
        assert_eq!(cache.get("github", "r1").await, None);
        assert_eq!(
            cache.get("github", "r2").await.as_deref(),
            Some("tess-work")
        );
    }
}
