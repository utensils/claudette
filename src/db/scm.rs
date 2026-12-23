//! SCM status cache CRUD methods on `Database`.
//!
//! This file contributes a `impl Database { ... }` block to the type defined
//! in `super::Database`. Multiple `impl` blocks on the same type across files
//! are idiomatic Rust; the public method paths resolve identically to a
//! single-block layout.

use rusqlite::params;

use serde::{Deserialize, Serialize};

use super::Database;

/// Persisted SCM status for a workspace, loaded on app startup for instant display.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScmStatusCacheRow {
    pub workspace_id: String,
    pub repo_id: String,
    pub branch_name: String,
    pub provider: Option<String>,
    pub pr_json: Option<String>,
    pub ci_json: Option<String>,
    pub error: Option<String>,
    pub fetched_at: String,
}

impl Database {
    // --- SCM Status Cache ---

    /// `row.fetched_at` is ignored; the database sets it to `datetime('now')` on every upsert.
    pub fn upsert_scm_status_cache(&self, row: &ScmStatusCacheRow) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT OR REPLACE INTO scm_status_cache
                (workspace_id, repo_id, branch_name, provider, pr_json, ci_json, error, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, datetime('now'))",
            params![
                row.workspace_id,
                row.repo_id,
                row.branch_name,
                row.provider,
                row.pr_json,
                row.ci_json,
                row.error
            ],
        )?;
        Ok(())
    }

    pub fn load_all_scm_status_cache(&self) -> Result<Vec<ScmStatusCacheRow>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT workspace_id, repo_id, branch_name, provider, pr_json, ci_json, error, fetched_at
             FROM scm_status_cache",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ScmStatusCacheRow {
                workspace_id: row.get(0)?,
                repo_id: row.get(1)?,
                branch_name: row.get(2)?,
                provider: row.get(3)?,
                pr_json: row.get(4)?,
                ci_json: row.get(5)?,
                error: row.get(6)?,
                fetched_at: row.get(7)?,
            })
        })?;
        rows.collect()
    }

    pub fn delete_scm_status_cache(&self, workspace_id: &str) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM scm_status_cache WHERE workspace_id = ?1",
            params![workspace_id],
        )?;
        Ok(())
    }

    // --- Repo-wide SCM lists cache (issues / PRs by scope) ---

    /// `row.fetched_at` is ignored; the database sets it to `datetime('now')`
    /// on every upsert. `list_kind` is one of `"issues:<scope>"` or
    /// `"pull_requests:<scope>"`. The pre-scope `"issues"` rows written
    /// before the issues filter toggle landed are read-tolerated by
    /// `load_all_repo_scm_list_cache` but no longer produced — they age
    /// out the next time the repo is polled.
    pub fn upsert_repo_scm_list_cache(
        &self,
        row: &RepoScmListCacheRow,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT OR REPLACE INTO repo_scm_lists_cache
                (repo_id, list_kind, provider, payload, error, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, datetime('now'))",
            params![
                row.repo_id,
                row.list_kind,
                row.provider,
                row.payload,
                row.error,
            ],
        )?;
        Ok(())
    }

    pub fn load_all_repo_scm_list_cache(
        &self,
    ) -> Result<Vec<RepoScmListCacheRow>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT repo_id, list_kind, provider, payload, error, fetched_at
             FROM repo_scm_lists_cache",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(RepoScmListCacheRow {
                repo_id: row.get(0)?,
                list_kind: row.get(1)?,
                provider: row.get(2)?,
                payload: row.get(3)?,
                error: row.get(4)?,
                fetched_at: row.get(5)?,
            })
        })?;
        rows.collect()
    }

    pub fn delete_repo_scm_list_cache(
        &self,
        repo_id: &str,
        list_kind: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM repo_scm_lists_cache WHERE repo_id = ?1 AND list_kind = ?2",
            params![repo_id, list_kind],
        )?;
        Ok(())
    }

    pub fn delete_repo_scm_list_cache_for_repo(
        &self,
        repo_id: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM repo_scm_lists_cache WHERE repo_id = ?1",
            params![repo_id],
        )?;
        Ok(())
    }

    // --- Workspace <-> SCM item links ---

    /// Record (or replace) the association between a workspace and the SCM
    /// item it was created for. `row.created_at` is ignored; the database
    /// sets it to `datetime('now')`.
    ///
    /// Always writes a `work` link, and never touches a `review` one: that
    /// link is what pins the workspace's agents to the read-only `review`
    /// level, so replacing it would lift the pin. Review links are written
    /// only by [`Database::insert_review_workspace`].
    pub fn upsert_workspace_scm_link(
        &self,
        row: &WorkspaceScmLinkRow,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT INTO workspace_scm_links
                (workspace_id, repo_id, kind, number, url, title, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, datetime('now'))
             ON CONFLICT (workspace_id) DO UPDATE SET
                repo_id = excluded.repo_id,
                kind = excluded.kind,
                number = excluded.number,
                url = excluded.url,
                title = excluded.title,
                created_at = excluded.created_at
             WHERE purpose = 'work'",
            params![
                row.workspace_id,
                row.repo_id,
                row.kind,
                row.number,
                row.url,
                row.title,
            ],
        )?;
        Ok(())
    }

    /// Load every workspace -> SCM item link. Consumed at boot by
    /// `load_initial_data` to hydrate the project-view badges. Rows for
    /// hard-deleted workspaces are already gone via the FK cascade.
    pub fn load_all_workspace_scm_links(
        &self,
    ) -> Result<Vec<WorkspaceScmLinkRow>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT workspace_id, repo_id, kind, number, url, title, created_at,
                    purpose, reviewed_sha, reviewed_at, review_head_sha
             FROM workspace_scm_links",
        )?;
        let rows = stmt.query_map([], read_scm_link)?;
        rows.collect()
    }
}

/// Reads the columns of [`Database::load_all_workspace_scm_links`], in order.
pub(super) fn read_scm_link(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkspaceScmLinkRow> {
    Ok(WorkspaceScmLinkRow {
        workspace_id: row.get(0)?,
        repo_id: row.get(1)?,
        kind: row.get(2)?,
        number: row.get(3)?,
        url: row.get(4)?,
        title: row.get(5)?,
        created_at: row.get(6)?,
        purpose: row.get(7)?,
        reviewed_sha: row.get(8)?,
        reviewed_at: row.get(9)?,
        review_head_sha: row.get(10)?,
    })
}

/// Persisted repo-wide SCM list (issues or PRs by scope).
/// Payload is a JSON-encoded array of items; on the wire it is always a
/// list, never wrapped in `{ items: [...] }` — the wrapper lives in the
/// Tauri command return shape, not the cache row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoScmListCacheRow {
    pub repo_id: String,
    pub list_kind: String,
    pub provider: Option<String>,
    pub payload: String,
    pub error: Option<String>,
    pub fetched_at: String,
}

/// Persisted association between a workspace and the SCM item (issue or
/// PR) it was spun up for. Powers the project-view "in progress" badge
/// and the workspace-side "what is this for" breadcrumb. `kind` is one of
/// `"issue"` or `"pr"`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceScmLinkRow {
    pub workspace_id: String,
    pub repo_id: String,
    pub kind: String,
    pub number: i64,
    pub url: String,
    pub title: String,
    pub created_at: String,
    /// `"work"` (made to do the item's work) or `"review"` (made to review
    /// the pull request, its agents pinned to the `review` level).
    #[serde(default = "work_purpose")]
    pub purpose: String,
    /// The pull request head whose review last finished successfully.
    #[serde(default)]
    pub reviewed_sha: Option<String>,
    #[serde(default)]
    pub reviewed_at: Option<String>,
    /// The pull request head the last review was started on. Differs from
    /// `reviewed_sha` until that review finishes.
    #[serde(default)]
    pub review_head_sha: Option<String>,
}

/// The purpose of a link written before purposes existed.
pub fn work_purpose() -> String {
    "work".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::*;

    fn make_scm_cache(
        workspace_id: &str,
        repo_id: &str,
        branch: &str,
        pr_json: Option<&str>,
    ) -> ScmStatusCacheRow {
        ScmStatusCacheRow {
            workspace_id: workspace_id.into(),
            repo_id: repo_id.into(),
            branch_name: branch.into(),
            provider: Some("github".into()),
            pr_json: pr_json.map(Into::into),
            ci_json: Some("[]".into()),
            error: None,
            fetched_at: String::new(),
        }
    }

    #[test]
    fn test_upsert_scm_status_cache() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();

        let pr = r#"{"number":1,"title":"Fix","state":"open","url":"","author":"me","branch":"fix-bug","base":"main","draft":false,"ci_status":null}"#;
        db.upsert_scm_status_cache(&make_scm_cache("w1", "r1", "fix-bug", Some(pr)))
            .unwrap();

        let rows = db.load_all_scm_status_cache().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].workspace_id, "w1");
        assert_eq!(rows[0].provider, Some("github".into()));
        assert!(rows[0].pr_json.is_some());
        assert!(rows[0].error.is_none());

        // Upsert same workspace — should replace, not duplicate.
        db.upsert_scm_status_cache(&make_scm_cache("w1", "r1", "fix-bug", Some("null")))
            .unwrap();
        let rows = db.load_all_scm_status_cache().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pr_json, Some("null".into()));
    }

    #[test]
    fn test_scm_status_cache_cascade_delete() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        db.upsert_scm_status_cache(&make_scm_cache("w1", "r1", "fix-bug", Some("null")))
            .unwrap();

        db.delete_workspace("w1").unwrap();
        let rows = db.load_all_scm_status_cache().unwrap();
        assert!(rows.is_empty());
    }

    #[test]
    fn test_delete_scm_status_cache() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        db.upsert_scm_status_cache(&make_scm_cache("w1", "r1", "fix-bug", Some("null")))
            .unwrap();

        db.delete_scm_status_cache("w1").unwrap();
        let rows = db.load_all_scm_status_cache().unwrap();
        assert!(rows.is_empty());
    }

    #[test]
    fn test_repo_scm_list_cache_upsert_and_delete() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();

        // Upsert issues + PRs:open + PRs:mine for the same repo.
        for (kind, payload) in [
            ("issues", r#"[{"number":1}]"#),
            ("pull_requests:open", r#"[{"number":42}]"#),
            ("pull_requests:mine", r#"[]"#),
        ] {
            db.upsert_repo_scm_list_cache(&RepoScmListCacheRow {
                repo_id: "r1".into(),
                list_kind: kind.into(),
                provider: Some("github".into()),
                payload: payload.into(),
                error: None,
                fetched_at: String::new(),
            })
            .unwrap();
        }

        let rows = db.load_all_repo_scm_list_cache().unwrap();
        assert_eq!(rows.len(), 3);

        // Upserting an existing key replaces (not duplicates).
        db.upsert_repo_scm_list_cache(&RepoScmListCacheRow {
            repo_id: "r1".into(),
            list_kind: "issues".into(),
            provider: Some("github".into()),
            payload: r#"[{"number":2}]"#.into(),
            error: None,
            fetched_at: String::new(),
        })
        .unwrap();
        let rows = db.load_all_repo_scm_list_cache().unwrap();
        assert_eq!(rows.len(), 3);
        let issues_row = rows
            .iter()
            .find(|r| r.list_kind == "issues")
            .expect("issues row");
        assert!(issues_row.payload.contains("\"number\":2"));

        // Per-kind delete drops only that row.
        db.delete_repo_scm_list_cache("r1", "issues").unwrap();
        let rows = db.load_all_repo_scm_list_cache().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.list_kind != "issues"));

        // Per-repo delete drops everything for that repo.
        db.delete_repo_scm_list_cache_for_repo("r1").unwrap();
        let rows = db.load_all_repo_scm_list_cache().unwrap();
        assert!(rows.is_empty());
    }

    /// A row written by the release before PRs carried labels and review
    /// status must still load as a PR list after an in-place upgrade.
    #[test]
    fn test_repo_scm_list_cache_reads_pre_review_fields_row() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.upsert_repo_scm_list_cache(&RepoScmListCacheRow {
            repo_id: "r1".into(),
            list_kind: "pull_requests:open".into(),
            provider: Some("github".into()),
            payload: r#"[{"author":"octocat","base":"main","branch":"fix","ci_status":"pending","draft":false,"number":42,"state":"open","title":"Fix","url":"https://github.com/o/r/pull/42"}]"#.into(),
            error: None,
            fetched_at: String::new(),
        })
        .unwrap();

        let rows = db.load_all_repo_scm_list_cache().unwrap();
        let prs: Vec<crate::scm::types::PullRequest> =
            serde_json::from_str(&rows[0].payload).unwrap();
        assert_eq!(prs[0].number, 42);
        assert!(prs[0].labels.is_empty());
        assert_eq!(prs[0].is_fork, None);
    }

    #[test]
    fn test_scm_status_cache_nullable_pr() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();

        // NULL pr_json = never fetched
        db.upsert_scm_status_cache(&make_scm_cache("w1", "r1", "fix-bug", None))
            .unwrap();
        let rows = db.load_all_scm_status_cache().unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].pr_json.is_none());

        // "null" string pr_json = fetched, no PR found
        db.upsert_scm_status_cache(&make_scm_cache("w1", "r1", "fix-bug", Some("null")))
            .unwrap();
        let rows = db.load_all_scm_status_cache().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pr_json, Some("null".into()));
    }

    fn make_scm_link(workspace_id: &str, repo_id: &str, number: i64) -> WorkspaceScmLinkRow {
        WorkspaceScmLinkRow {
            workspace_id: workspace_id.into(),
            repo_id: repo_id.into(),
            kind: "issue".into(),
            number,
            url: format!("https://example.com/issues/{number}"),
            title: format!("Issue {number}"),
            created_at: String::new(),
            purpose: work_purpose(),
            reviewed_sha: None,
            reviewed_at: None,
            review_head_sha: None,
        }
    }

    #[test]
    fn test_workspace_scm_link_upsert_and_load() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();

        db.upsert_workspace_scm_link(&make_scm_link("w1", "r1", 898))
            .unwrap();
        let rows = db.load_all_workspace_scm_links().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].workspace_id, "w1");
        assert_eq!(rows[0].number, 898);
        assert_eq!(rows[0].kind, "issue");
        assert!(!rows[0].created_at.is_empty(), "created_at is DB-set");

        // Re-linking the same workspace replaces, never duplicates.
        let mut updated = make_scm_link("w1", "r1", 900);
        updated.kind = "pr".into();
        db.upsert_workspace_scm_link(&updated).unwrap();
        let rows = db.load_all_workspace_scm_links().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].number, 900);
        assert_eq!(rows[0].kind, "pr");
    }

    #[test]
    fn test_workspace_scm_link_cascade_delete() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        db.upsert_workspace_scm_link(&make_scm_link("w1", "r1", 898))
            .unwrap();

        // Hard-deleting the workspace drops its link via the FK cascade.
        db.delete_workspace("w1").unwrap();
        let rows = db.load_all_workspace_scm_links().unwrap();
        assert!(rows.is_empty());
    }

    #[test]
    fn test_workspace_scm_link_kind_check_constraint() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();

        // The migration's `CHECK (kind IN ('issue', 'pr'))` rejects any
        // other value, so a bad `kind` can never reach link resolution.
        let mut bad = make_scm_link("w1", "r1", 1);
        bad.kind = "epic".into();
        assert!(db.upsert_workspace_scm_link(&bad).is_err());

        // The two valid values still insert.
        for kind in ["issue", "pr"] {
            let mut ok = make_scm_link("w1", "r1", 2);
            ok.kind = kind.into();
            db.upsert_workspace_scm_link(&ok).unwrap();
        }
    }
}
