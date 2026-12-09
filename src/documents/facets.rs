//! The values the library's filters offer: the repositories, workspaces,
//! harnesses and tags that some document actually has, so a choice never
//! leads to an empty list.

use std::collections::HashSet;

use crate::model::{DocumentFacetEntry, DocumentFacets};

use super::error::DocumentError;
use super::store::DocumentStore;

impl DocumentStore<'_> {
    /// Filter choices over the documents the library is showing: archived
    /// ones only when `archived` is true (that filter returns only them),
    /// the rest otherwise, so a choice never leads to an empty list. Names
    /// are the newest recorded for each id and stay after the repository or
    /// workspace is deleted. Sorted by name, case-insensitively.
    pub fn facets(&self, archived: bool) -> Result<DocumentFacets, DocumentError> {
        let conn = self.conn();
        let mut facets = DocumentFacets::default();

        // Newest version first, so the first name seen for an id is its latest.
        let mut stmt = conn.prepare(
            "SELECT v.repository_id, v.repository_name, v.workspace_id, v.workspace_name, v.harness
             FROM document_versions v JOIN documents d ON d.id = v.document_id
             WHERE d.archived = ?1 ORDER BY v.created_at DESC, v.number DESC",
        )?;
        let rows = stmt.query_map([i64::from(archived)], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;
        let mut seen_repos = HashSet::new();
        let mut seen_workspaces = HashSet::new();
        let mut seen_harnesses = HashSet::new();
        for row in rows {
            let (repo_id, repo_name, ws_id, ws_name, harness) = row?;
            if let Some(id) = repo_id.clone().filter(|i| seen_repos.insert(i.clone())) {
                facets.repositories.push(DocumentFacetEntry {
                    id,
                    name: repo_name,
                    repository_id: None,
                });
            }
            if let Some(id) = ws_id.filter(|i| seen_workspaces.insert(i.clone())) {
                facets.workspaces.push(DocumentFacetEntry {
                    id,
                    name: ws_name,
                    repository_id: repo_id,
                });
            }
            if let Some(h) = harness.filter(|h| !h.is_empty() && seen_harnesses.insert(h.clone())) {
                facets.harnesses.push(h);
            }
        }
        let by_name = |a: &DocumentFacetEntry, b: &DocumentFacetEntry| {
            let key = |e: &DocumentFacetEntry| {
                e.name
                    .clone()
                    .unwrap_or_else(|| e.id.clone())
                    .to_lowercase()
            };
            key(a).cmp(&key(b)).then_with(|| a.id.cmp(&b.id))
        };
        facets.repositories.sort_by(by_name);
        facets.workspaces.sort_by(by_name);
        facets.harnesses.sort_by_key(|h| h.to_lowercase());

        let mut tags = conn.prepare(
            "SELECT DISTINCT t.tag FROM document_tags t JOIN documents d ON d.id = t.document_id
             WHERE d.archived = ?1",
        )?;
        facets.tags = tags
            .query_map([i64::from(archived)], |r| r.get::<_, String>(0))?
            .collect::<Result<_, _>>()?;
        facets.tags.sort_by_key(|t| t.to_lowercase());

        let pinned: i64 = conn.query_row(
            "SELECT COUNT(*) FROM documents WHERE pinned = 1 AND archived = 0",
            [],
            |r| r.get(0),
        )?;
        facets.pinned_count = pinned.max(0) as u64;
        Ok(facets)
    }
}

#[cfg(test)]
mod tests {
    use crate::db::test_support::setup_db_with_workspace;
    use crate::documents::store::DocumentStore;
    use crate::model::{DocumentAuthor, NewDocument, WriteOrigin, WriteSource};

    fn origin(harness: &str, workspace: Option<&str>) -> WriteOrigin {
        WriteOrigin {
            source: WriteSource::Mcp,
            author: DocumentAuthor {
                harness: Some(harness.into()),
                workspace_id: workspace.map(str::to_string),
                ..Default::default()
            },
        }
    }

    fn doc(title: &str, tags: &[&str]) -> NewDocument {
        NewDocument {
            title: Some(title.into()),
            html: "<p>x</p>".into(),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn facets_list_only_values_documents_have() {
        let db = setup_db_with_workspace();
        let dir = tempfile::tempdir().unwrap();
        let store = DocumentStore::new(&db, dir.path().to_path_buf());
        assert_eq!(store.facets(false).unwrap(), Default::default());

        let a = store
            .create(&doc("A", &["ci", "perf"]), &origin("codex", Some("w1")))
            .unwrap()
            .document
            .id;
        let b = store
            .create(&doc("B", &["CI"]), &origin("claude_code", None))
            .unwrap()
            .document
            .id;
        store.set_pinned(&a, true).unwrap();
        store.set_pinned(&b, true).unwrap();
        store.set_archived(&b, true).unwrap();

        let f = store.facets(false).unwrap();
        assert_eq!(
            f.harnesses,
            vec!["codex"],
            "archived-only values are not offered"
        );
        assert_eq!(f.tags, vec!["ci", "perf"]);
        assert_eq!(f.workspaces.len(), 1);
        assert_eq!(f.workspaces[0].id, "w1");
        assert!(f.workspaces[0].name.is_some());
        assert_eq!(f.repositories.len(), 1, "only the workspace's repository");
        assert_eq!(f.pinned_count, 1, "archived pins do not count");
    }

    #[test]
    fn archived_facets_come_from_archived_documents_only() {
        let db = setup_db_with_workspace();
        let dir = tempfile::tempdir().unwrap();
        let store = DocumentStore::new(&db, dir.path().to_path_buf());
        store
            .create(&doc("A", &["perf"]), &origin("codex", Some("w1")))
            .unwrap();
        let b = store
            .create(&doc("B", &["old"]), &origin("claude_code", None))
            .unwrap()
            .document
            .id;
        store.set_archived(&b, true).unwrap();

        let f = store.facets(true).unwrap();
        assert_eq!(f.harnesses, vec!["claude_code"]);
        assert_eq!(f.tags, vec!["old"]);
        assert!(f.workspaces.is_empty());
    }

    #[test]
    fn facets_keep_names_after_the_workspace_is_deleted() {
        let db = setup_db_with_workspace();
        let dir = tempfile::tempdir().unwrap();
        let store = DocumentStore::new(&db, dir.path().to_path_buf());
        store
            .create(&doc("A", &[]), &origin("codex", Some("w1")))
            .unwrap();
        let before = store.facets(false).unwrap();
        db.delete_workspace("w1").unwrap();
        assert_eq!(store.facets(false).unwrap(), before);
    }

    #[test]
    fn card_and_facet_names_come_from_the_newest_version() {
        let db = setup_db_with_workspace();
        let dir = tempfile::tempdir().unwrap();
        let store = DocumentStore::new(&db, dir.path().to_path_buf());
        let r = store
            .create(&doc("A", &[]), &origin("codex", Some("w1")))
            .unwrap();
        let old_name = r.version.author.workspace_name.clone().unwrap();

        db.documents_conn()
            .execute("UPDATE workspaces SET name = 'renamed' WHERE id = 'w1'", [])
            .unwrap();
        store
            .replace(
                &r.document.id,
                1,
                "<p>y</p>",
                None,
                &origin("codex", Some("w1")),
            )
            .unwrap();

        let hit = store
            .search(&crate::model::DocumentSearch::default())
            .unwrap()
            .remove(0);
        assert_eq!(hit.current.workspace_name.as_deref(), Some("renamed"));
        assert_eq!(
            hit.document.provenance.workspace_name.as_deref(),
            Some(old_name.as_str()),
            "the document row still records version 1"
        );
        let f = store.facets(false).unwrap();
        assert_eq!(f.workspaces[0].name.as_deref(), Some("renamed"));
    }
}
