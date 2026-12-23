//! The documents bridge against a throwaway SQLite database and blob folder.

use claudette::db::Database;
use claudette::documents::store::DocumentStore;
use claudette::model::{DiffKind, DocumentStatus};

use super::*;
use crate::views::documents::html_preview::{Node, Preview};

struct Fixture {
    _dir: tempfile::TempDir,
    db: Database,
    root: std::path::PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("claudette.db")).unwrap();
        let root = dir.path().join("documents");
        Self {
            _dir: dir,
            db,
            root,
        }
    }

    fn store(&self) -> DocumentStore<'_> {
        DocumentStore::new(&self.db, self.root.clone())
    }
}

fn seeded() -> (Fixture, Vec<String>) {
    let f = Fixture::new();
    let ids = seed::seed(&f.store(), None).unwrap();
    (f, ids)
}

#[test]
fn library_lists_counts_and_filters() {
    let (f, ids) = seeded();
    let s = f.store();
    let all = load_library(&s, &LibraryQuery::default()).unwrap();
    assert_eq!(all.hits.len(), 5);
    assert_eq!(all.count, 5);
    // [all, draft, in-review, accepted, superseded]
    assert_eq!(all.status_counts, [5, 2, 1, 1, 1]);
    assert_eq!(all.facets.pinned_count, 1);

    let drafts = load_library(
        &s,
        &LibraryQuery {
            status: Some(DocumentStatus::Draft),
            ..LibraryQuery::default()
        },
    )
    .unwrap();
    assert_eq!(drafts.hits.len(), 2);
    assert!(
        drafts
            .hits
            .iter()
            .all(|h| h.document.status == DocumentStatus::Draft)
    );
    assert_eq!(
        drafts.status_counts[0], 5,
        "chips keep counting every status"
    );

    let found = load_library(
        &s,
        &LibraryQuery {
            query: "latency".into(),
            ..LibraryQuery::default()
        },
    )
    .unwrap();
    assert_eq!(found.hits.len(), 1);
    assert_eq!(found.hits[0].document.id, ids[0]);
    assert!(found.hits[0].snippet.is_some(), "a query brings a snippet");

    let pinned = load_library(
        &s,
        &LibraryQuery {
            pinned_only: true,
            ..LibraryQuery::default()
        },
    )
    .unwrap();
    assert_eq!(pinned.hits.len(), 1);
    assert_eq!(pinned.hits[0].document.id, ids[3]);
}

#[test]
fn archiving_moves_a_document_out_of_the_library() {
    let (f, ids) = seeded();
    let s = f.store();
    s.set_archived(&ids[4], true).unwrap();
    let live = load_library(&s, &LibraryQuery::default()).unwrap();
    assert_eq!(live.hits.len(), 4);
    let archived = load_library(
        &s,
        &LibraryQuery {
            archived: true,
            ..LibraryQuery::default()
        },
    )
    .unwrap();
    assert_eq!(archived.hits.len(), 1);
    assert_eq!(archived.hits[0].document.id, ids[4]);
}

#[test]
fn decisions_follow_current_versions_and_the_supersede_chain() {
    let (f, ids) = seeded();
    let s = f.store();
    let d = load_decisions(&s, &decision_filter(None, None)).unwrap();
    assert_eq!(d.decisions.len(), 3, "latency v3, cache, revised cache");
    let cache = d
        .decisions
        .iter()
        .find(|x| x.document.id == ids[1])
        .unwrap();
    assert_eq!(cache.status, DocumentStatus::Superseded);
    assert_eq!(
        cache.superseded_by.as_ref().map(|r| r.id.as_str()),
        Some(ids[2].as_str())
    );
    assert!(crate::views::documents::model::decision_superseded(cache));
    let accepted =
        load_decisions(&s, &decision_filter(Some(DocumentStatus::Accepted), None)).unwrap();
    assert_eq!(accepted.decisions.len(), 1);
    assert_eq!(
        accepted.decisions[0].decided,
        "Use managed Redis for session tokens"
    );
    let latency = d
        .decisions
        .iter()
        .find(|x| x.document.id == ids[0])
        .unwrap();
    assert_eq!(latency.version, 3);
    assert_eq!(latency.rejected.len(), 2);
}

#[test]
fn open_reads_versions_and_the_chosen_one() {
    let (f, ids) = seeded();
    let s = f.store();
    let current = open(&s, &ids[0], None).unwrap();
    assert_eq!(current.versions.len(), 3);
    assert_eq!(current.versions[0].number, 3, "newest first");
    assert_eq!(current.content.version.number, 3);
    assert!(current.content.html.contains("cd-decision"));
    let first = open(&s, &ids[0], Some(1)).unwrap();
    assert_eq!(first.content.version.number, 1);
    assert!(!first.content.html.contains("cd-table"));
    assert!(open(&s, &ids[0], Some(9)).is_err());
    assert!(open(&s, "0f8fad5b-d9cb-469f-a165-70867728950e", None).is_err());

    // The native preview finds every block, and they all validate.
    let p = Preview::parse(&current.content.html);
    assert_eq!(p.extraction.blocks.len(), 5);
    assert!(
        p.extraction.blocks.iter().all(|b| b.is_valid()),
        "{:?}",
        p.extraction.blocks
    );
    assert!(matches!(p.nodes[0], Node::Heading { level: 1, .. }));
    assert!(!p.interactive);
    let live = open(&s, &ids[4], None).unwrap();
    assert!(Preview::parse(&live.content.html).interactive);
}

#[test]
fn version_diffs_render_hunks() {
    let (f, ids) = seeded();
    let s = f.store();
    let text = diff(&s, &ids[0], 1, 3, DiffKind::Text).unwrap();
    assert!(text.stats.added > 0);
    assert!(!text.hunks.is_empty());
    assert!(!text.too_large);
    assert!(text.summary.contains('\u{2212}'));
    let html = diff(&s, &ids[0], 2, 3, DiffKind::Html).unwrap();
    assert!(html.stats.added > html.stats.removed);
    let lines = crate::views::documents::diff::lines(&html);
    assert!(
        lines
            .iter()
            .any(|l| matches!(l, crate::views::documents::diff::Line::Row(_)))
    );
}

#[test]
fn status_transitions_follow_the_core_rules() {
    let (f, ids) = seeded();
    let s = f.store();
    let release = &ids[3];
    // Draft -> In review through the metadata rules.
    let (changed, notice) = set_status(&s, release, DocumentStatus::InReview, 1).unwrap();
    assert_eq!(changed, vec![release.clone()]);
    assert!(notice.is_none());
    assert_eq!(s.get(release).unwrap().status, DocumentStatus::InReview);
    // Superseded can never be chosen.
    assert!(set_status(&s, release, DocumentStatus::Superseded, 1).is_err());
    // Accept needs the current version.
    assert!(set_status(&s, &ids[0], DocumentStatus::Accepted, 2).is_err());
    set_status(&s, &ids[0], DocumentStatus::Accepted, 3).unwrap();
    let lat = s.get(&ids[0]).unwrap();
    assert_eq!(lat.status, DocumentStatus::Accepted);
    assert_eq!(lat.accepted_version, Some(3));
    // An accepted document's status no longer changes from the menu.
    assert!(set_status(&s, &ids[0], DocumentStatus::Draft, 3).is_err());
    // The menu model agrees with the core.
    assert!(crate::views::documents::model::status_choice(&lat, 3, DocumentStatus::Draft).is_err());
}

#[test]
fn restore_copies_an_old_version_forward() {
    let (f, ids) = seeded();
    let s = f.store();
    s.restore(&ids[0], 1, 3).unwrap();
    let o = open(&s, &ids[0], None).unwrap();
    assert_eq!(o.document.current_version, 4);
    assert_eq!(o.versions[0].restored_from, Some(1));
    // A stale base is a conflict, nothing saved.
    assert!(s.restore(&ids[0], 2, 3).is_err());
    assert_eq!(s.get(&ids[0]).unwrap().current_version, 4);
}

#[test]
fn export_for_browser_writes_a_private_page() {
    let (f, ids) = seeded();
    let s = f.store();
    let dir = f.root.parent().unwrap().join("export");
    let path = export_for_browser(&s, &ids[0], Some(2), &dir).unwrap();
    let html = std::fs::read_to_string(&path).unwrap();
    assert!(html.contains("Content-Security-Policy"));
    assert!(html.contains("(all regions)"));
    assert!(path.starts_with(&dir));
}

#[test]
fn library_facets_constrain_hits_and_status_counts_together() {
    let (fixture, _) = seeded();
    let store = fixture.store();
    let all = load_library(&store, &LibraryQuery::default()).unwrap();
    let query = LibraryQuery {
        tag: Some(all.facets.tags.first().expect("fixture tag").clone()),
        updated_days: Some(1),
        ..Default::default()
    };
    let tagged = load_library(&store, &query).unwrap();
    assert!(tagged.count > 0);
    assert_eq!(tagged.count, tagged.status_counts[0]);
    assert!(
        tagged
            .hits
            .iter()
            .all(|h| h.document.tags.contains(query.tag.as_ref().unwrap()))
    );
    for q in [
        LibraryQuery {
            workspace_id: Some("missing".into()),
            ..query.clone()
        },
        LibraryQuery {
            harness: Some("missing".into()),
            ..query.clone()
        },
        LibraryQuery {
            repository_id: Some("missing".into()),
            ..query
        },
    ] {
        let empty = load_library(&store, &q).unwrap();
        assert!(empty.hits.is_empty());
        assert_eq!(empty.status_counts, [0; 5]);
    }
}

#[test]
fn export_honors_the_shown_revision_dialog_and_cancellation() {
    let (f, ids) = seeded();
    let store = f.store();
    let path = f.root.parent().unwrap().join("picked name.html");
    let page = export_page(&store, &ids[0], 1).unwrap();
    assert!(page.file_name.ends_with("-v1.html"));
    assert!(!save_page(page.clone(), |_| Ok(None)).unwrap());
    assert!(!path.exists());
    let name = page.file_name.clone();
    assert!(
        save_page(page, |proposed| {
            assert_eq!(proposed, name);
            Ok(Some(path.clone()))
        })
        .unwrap()
    );
    let html = std::fs::read_to_string(path).unwrap();
    assert!(html.contains("Content-Security-Policy"));
    assert!(html.contains("p95 checkout latency"));
    assert!(!html.contains("(all regions)"));
    assert!(!html.contains("By region"));
    assert!(export_page(&store, &ids[0], 4).is_err());
    assert!(
        save_page(export_page(&store, &ids[0], 2).unwrap(), |_| Ok(Some(
            f.root.clone()
        )))
        .is_err()
    );
}

#[test]
fn tag_edit_keeps_versions_and_refuses_an_outdated_list() {
    let (f, ids) = seeded();
    let store = f.store();
    let id = &ids[0];
    let before = store.get(id).unwrap();
    let tags = vec!["Investigating".to_string()];
    set_tags(&store, id, &before.tags, tags.clone()).unwrap();
    assert!(set_tags(&store, id, &before.tags, vec![]).is_err());
    let after = store.get(id).unwrap();
    assert_eq!(after.tags, tags);
    assert_eq!(after.current_version, before.current_version);
    assert_eq!(after.status, before.status);
    set_tags(&store, id, &tags, vec![]).unwrap();
    assert!(store.get(id).unwrap().tags.is_empty());
}

#[test]
fn header_total_excludes_archived_but_ignores_search_and_pin_filters() {
    let (f, ids) = seeded();
    let s = f.store();
    let q = LibraryQuery {
        pinned_only: true,
        ..Default::default()
    };
    let view = load_library(&s, &q).unwrap();
    assert_eq!((view.count, view.total), (1, 5));
    s.set_archived(&ids[0], true).unwrap();
    let view = load_library(
        &s,
        &LibraryQuery {
            archived: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!((view.count, view.total), (1, 4));
}
