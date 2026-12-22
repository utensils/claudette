//! The provider login of the person using Claudette, so the project page can
//! mark "you" among reviewers and assignees.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, OnceCell};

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

    /// Forget a repo's login, so signing in as someone else takes effect on
    /// the next manual refresh.
    pub async fn forget_repo(&self, repo_id: &str) {
        self.cells.lock().await.retain(|(_, id), _| id != repo_id);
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
