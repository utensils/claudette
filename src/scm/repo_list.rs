//! The cache behind the project page's repo-wide lists (open issues, open
//! pull requests by scope).
//!
//! One rule runs through it: a failed fetch never costs the user what an
//! earlier successful one returned, neither the rows nor when they were
//! fetched. A manual refresh therefore marks entries for refetching instead
//! of dropping them, and only successful fetches are written to SQLite.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use tokio::sync::RwLock;

use super::types::list_hit_limit;
use crate::db::{Database, RepoScmListCacheRow};
use crate::plugin_runtime::PluginError;

/// TTL of a list entry. Project-view sections poll on a 60s cadence; the TTL
/// is shorter so a fetch inside the poll window still gets fresh data instead
/// of replaying the last poll result.
const CACHE_TTL: Duration = Duration::from_secs(10);

/// One cached repo-wide list: open issues or open PRs (per scope).
pub struct RepoListEntry {
    /// Plugin operation result, a JSON array of items. Stored as `Value` so
    /// state needs no typed enum and SQLite gets a single JSON string.
    pub payload: serde_json::Value,
    pub last_fetched: Instant,
    /// Set by a manual refresh: fetch again however recent `last_fetched` is.
    pub needs_fetch: bool,
    /// When `payload` was last fetched successfully (RFC 3339). `None` when
    /// no fetch has succeeded.
    pub fetched_at: Option<String>,
    pub error: Option<String>,
    /// `true` when the resolved plugin's manifest does not declare the
    /// operation (e.g. a user-authored SCM plugin without `list_issues`).
    /// Distinct from `error` so the UI can render a muted "not supported"
    /// hint instead of treating it as a transient failure.
    pub unsupported: bool,
    pub provider: Option<String>,
    /// The provider returned as many rows as were requested, so `payload`
    /// may be only part of the list.
    pub hit_limit: bool,
}

impl RepoListEntry {
    pub fn is_fresh(&self) -> bool {
        !self.needs_fetch && self.last_fetched.elapsed() < CACHE_TTL
    }
}

/// In-memory cache for repo-wide SCM lists, keyed by `(repo_id, list_kind)`.
#[derive(Default)]
pub struct RepoScmListsCache {
    pub entries: RwLock<HashMap<(String, String), RepoListEntry>>,
}

impl RepoScmListsCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Make the next request for any of this repo's lists go to the provider.
    /// The rows stay, so a fetch that then fails still has them to show.
    pub async fn expire_repo(&self, repo_id: &str) {
        for ((rid, _), entry) in self.entries.write().await.iter_mut() {
            if rid == repo_id {
                entry.needs_fetch = true;
            }
        }
    }
}

/// Build the entry for a finished plugin call. A failure carries the previous
/// entry's rows and their fetch time forward. `OperationNotSupported` becomes
/// `unsupported: true` with no rows, which is distinct from a failure.
pub async fn build_repo_list_entry(
    result: Result<serde_json::Value, PluginError>,
    provider: Option<String>,
    limit: u32,
    cache_key: &(String, String),
    cache: &RepoScmListsCache,
) -> RepoListEntry {
    let now = || Some(chrono::Utc::now().to_rfc3339());
    let mut entry = RepoListEntry {
        payload: serde_json::json!([]),
        last_fetched: Instant::now(),
        needs_fetch: false,
        fetched_at: None,
        error: None,
        unsupported: false,
        provider,
        hit_limit: false,
    };
    match result {
        Ok(value) => {
            entry.hit_limit = list_hit_limit(&value, limit);
            entry.payload = value;
            entry.fetched_at = now();
        }
        Err(PluginError::OperationNotSupported(_)) => {
            entry.unsupported = true;
            entry.fetched_at = now();
        }
        Err(e) => {
            if let Some(previous) = cache.entries.read().await.get(cache_key) {
                entry.payload = previous.payload.clone();
                entry.hit_limit = previous.hit_limit;
                entry.fetched_at = previous.fetched_at.clone();
            }
            entry.error = Some(e.to_string());
        }
    }
    entry
}

/// Write a successful fetch to SQLite. A failed one is skipped, which leaves
/// the last good row and its `fetched_at` for the next launch. Best-effort:
/// an unwritable cache never blocks the in-memory path.
pub fn persist_repo_list_entry(
    db_path: &Path,
    cache_key: &(String, String),
    entry: &RepoListEntry,
) {
    if entry.error.is_some() {
        return;
    }
    let (repo_id, list_kind) = cache_key;
    let result = Database::open(db_path).and_then(|db| {
        db.upsert_repo_scm_list_cache(&RepoScmListCacheRow {
            repo_id: repo_id.clone(),
            list_kind: list_kind.clone(),
            provider: entry.provider.clone(),
            payload: entry.payload.to_string(),
            error: None,
            fetched_at: String::new(),
        })
    });
    if let Err(e) = result {
        tracing::warn!(
            target: "claudette::scm",
            repo_id = %repo_id,
            list_kind = %list_kind,
            error = %e,
            "failed to persist repo SCM list cache"
        );
    }
}

/// SQLite's `datetime('now')` (UTC, no zone) as RFC 3339.
fn sqlite_utc_to_rfc3339(value: &str) -> Option<String> {
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .ok()
        .map(|t| t.and_utc().to_rfc3339())
}

/// Hydrate the cache from SQLite at boot. Every seeded entry is marked for
/// refetching so the first request refreshes it. `default_limit` is what both
/// lists are requested with; a row doesn't record its own.
pub async fn seed_repo_lists_from_db(
    db_path: &Path,
    cache: &RepoScmListsCache,
    default_limit: u32,
) {
    let rows = match Database::open(db_path).and_then(|db| db.load_all_repo_scm_list_cache()) {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(
                target: "claudette::scm",
                error = %e,
                "failed to load repo SCM list cache from DB on seed"
            );
            return;
        }
    };

    let mut entries = cache.entries.write().await;
    for row in rows {
        let payload = serde_json::from_str::<serde_json::Value>(&row.payload)
            .unwrap_or_else(|_| serde_json::json!([]));
        let hit_limit = list_hit_limit(&payload, default_limit);
        // Older releases also wrote failures; one with no rows never
        // succeeded, so it has no fetch time to report.
        let never_fetched =
            row.error.is_some() && payload.as_array().is_none_or(|rows| rows.is_empty());
        entries.insert(
            (row.repo_id, row.list_kind),
            RepoListEntry {
                payload,
                last_fetched: Instant::now(),
                needs_fetch: true,
                fetched_at: if never_fetched {
                    None
                } else {
                    sqlite_utc_to_rfc3339(&row.fetched_at)
                },
                error: row.error,
                unsupported: false,
                provider: row.provider,
                hit_limit,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::make_repo;

    fn key(list_kind: &str) -> (String, String) {
        ("r1".to_string(), list_kind.to_string())
    }

    fn offline() -> Result<serde_json::Value, PluginError> {
        Err(PluginError::ScriptError("offline".into()))
    }

    async fn fetch(
        cache: &RepoScmListsCache,
        db_path: &Path,
        key: &(String, String),
        result: Result<serde_json::Value, PluginError>,
    ) {
        let entry = build_repo_list_entry(result, Some("p".into()), 2, key, cache).await;
        persist_repo_list_entry(db_path, key, &entry);
        cache.entries.write().await.insert(key.clone(), entry);
    }

    fn database() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        Database::open(&path)
            .unwrap()
            .insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        (dir, path)
    }

    fn set_row_time(path: &Path, time: &str) {
        rusqlite::Connection::open(path)
            .unwrap()
            .execute("UPDATE repo_scm_lists_cache SET fetched_at = ?1", [time])
            .unwrap();
    }

    #[tokio::test]
    async fn failed_refresh_keeps_rows_and_fetch_time_for_prs_and_issues() {
        let (_dir, path) = database();
        let rows = serde_json::json!([{"number": 1}, {"number": 2}]);
        for list_kind in ["pull_requests:open", "issues:open"] {
            let cache = RepoScmListsCache::new();
            let key = key(list_kind);
            fetch(&cache, &path, &key, Ok(rows.clone())).await;
            let fetched_at = cache.entries.read().await[&key].fetched_at.clone();
            assert!(fetched_at.is_some());
            assert!(cache.entries.read().await[&key].is_fresh());

            cache.expire_repo("r1").await;
            assert!(!cache.entries.read().await[&key].is_fresh());
            fetch(&cache, &path, &key, offline()).await;

            let entries = cache.entries.read().await;
            let entry = &entries[&key];
            assert_eq!(entry.payload, rows);
            assert_eq!(entry.fetched_at, fetched_at);
            assert!(entry.hit_limit);
            assert!(entry.error.is_some());
        }
    }

    #[tokio::test]
    async fn expire_repo_leaves_other_repos_fresh() {
        let cache = RepoScmListsCache::new();
        let other = ("r2".to_string(), "issues:open".to_string());
        let entry = build_repo_list_entry(Ok(serde_json::json!([])), None, 2, &other, &cache).await;
        cache.entries.write().await.insert(other.clone(), entry);
        cache.expire_repo("r1").await;
        assert!(cache.entries.read().await[&other].is_fresh());
    }

    #[tokio::test]
    async fn failure_is_not_written_over_the_last_good_row() {
        let (_dir, path) = database();
        let cache = RepoScmListsCache::new();
        let key = key("pull_requests:open");
        let rows = serde_json::json!([{"number": 1}]);
        fetch(&cache, &path, &key, Ok(rows)).await;
        set_row_time(&path, "2026-01-02 03:04:05");
        fetch(&cache, &path, &key, offline()).await;

        // The next launch sees the successful fetch and its time.
        let restarted = RepoScmListsCache::new();
        seed_repo_lists_from_db(&path, &restarted, 50).await;
        let entries = restarted.entries.read().await;
        let entry = &entries[&key];
        assert_eq!(entry.payload, serde_json::json!([{"number": 1}]));
        assert_eq!(
            entry.fetched_at.as_deref(),
            Some("2026-01-02T03:04:05+00:00")
        );
        assert!(entry.error.is_none());
        assert!(!entry.is_fresh());
    }

    #[tokio::test]
    async fn a_list_that_never_fetched_has_no_time() {
        let (_dir, path) = database();
        let cache = RepoScmListsCache::new();
        let key = key("issues:open");
        fetch(&cache, &path, &key, offline()).await;
        assert_eq!(cache.entries.read().await[&key].fetched_at, None);

        // A failure row written by an older release.
        Database::open(&path)
            .unwrap()
            .upsert_repo_scm_list_cache(&RepoScmListCacheRow {
                repo_id: "r1".into(),
                list_kind: "issues:open".into(),
                provider: None,
                payload: "[]".into(),
                error: Some("offline".into()),
                fetched_at: String::new(),
            })
            .unwrap();
        seed_repo_lists_from_db(&path, &cache, 50).await;
        assert_eq!(cache.entries.read().await[&key].fetched_at, None);
    }
}
