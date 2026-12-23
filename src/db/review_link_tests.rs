use super::*;
use crate::db::test_support::{make_repo, make_workspace};

const SHA: &str = "1111111111111111111111111111111111111111";

fn link(number: i64) -> NewReviewLink<'static> {
    NewReviewLink {
        number,
        url: "https://example.test/pull/7",
        title: "T",
        head_sha: SHA,
    }
}

fn file_db() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = Database::open(&path).unwrap();
    db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
        .unwrap();
    (dir, path)
}

/// The exactly-once guarantee itself, with nothing above the database: many
/// connections insert a review workspace for one pull request at once.
#[test]
fn concurrent_inserts_on_separate_connections_create_one() {
    const CALLERS: usize = 8;
    let (_dir, path) = file_db();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(CALLERS));
    let handles: Vec<_> = (0..CALLERS)
        .map(|i| {
            let (path, barrier) = (path.clone(), barrier.clone());
            std::thread::spawn(move || {
                let db = Database::open(&path).unwrap();
                let id = format!("w{i}");
                let ws = make_workspace(&id, "r1", &format!("review-7-{i}"));
                barrier.wait();
                (id, db.insert_review_workspace(&ws, link(7)).unwrap())
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();

    let winners: Vec<&String> = results
        .iter()
        .filter(|(_, existing)| existing.is_none())
        .map(|(id, _)| id)
        .collect();
    assert_eq!(winners.len(), 1, "{results:?}");
    for (_, existing) in results.iter().filter(|(_, e)| e.is_some()) {
        assert_eq!(&existing.as_ref().unwrap().workspace_id, winners[0]);
    }
    let db = Database::open(&path).unwrap();
    assert_eq!(db.list_workspaces().unwrap().len(), 1);
}

#[test]
fn different_pull_requests_and_repos_do_not_block_each_other() {
    let (_dir, path) = file_db();
    let db = Database::open(&path).unwrap();
    db.insert_repository(&make_repo("r2", "/tmp/r2", "r2"))
        .unwrap();
    for (id, repo, n) in [("a", "r1", 7), ("b", "r1", 8), ("c", "r2", 7)] {
        let ws = make_workspace(id, repo, id);
        assert_eq!(db.insert_review_workspace(&ws, link(n)).unwrap(), None);
    }
}

#[test]
fn a_new_review_workspace_is_pinned_and_keeps_its_branch() {
    let (_dir, path) = file_db();
    let db = Database::open(&path).unwrap();
    db.insert_review_workspace(&make_workspace("w", "r1", "review-7"), link(7))
        .unwrap();
    let session = db.default_session_id_for_workspace("w").unwrap().unwrap();
    let pr = db.reviewed_pr_for_session(&session).unwrap().unwrap();
    assert_eq!((pr.number, pr.url.as_str()), (7, link(7).url));
    assert!(db.is_branch_auto_rename_claimed("w").unwrap());

    // A work link on the same pull request pins nothing.
    db.insert_workspace(&make_workspace("plain", "r1", "plain"))
        .unwrap();
    let row = WorkspaceScmLinkRow {
        workspace_id: "plain".into(),
        ..db.review_link_row("w").unwrap().unwrap()
    };
    db.upsert_workspace_scm_link(&row).unwrap();
    let plain = db
        .default_session_id_for_workspace("plain")
        .unwrap()
        .unwrap();
    assert_eq!(db.reviewed_pr_for_session(&plain).unwrap(), None);
}

/// Relinking a review workspace must not turn it into a work one: that would
/// lift the pin on its agents.
#[test]
fn a_work_link_cannot_replace_a_review_link() {
    let (_dir, path) = file_db();
    let db = Database::open(&path).unwrap();
    db.insert_review_workspace(&make_workspace("w", "r1", "review-7"), link(7))
        .unwrap();
    let mut row = db.review_link_row("w").unwrap().unwrap();
    row.purpose = "work".into();
    row.number = 9;
    db.upsert_workspace_scm_link(&row).unwrap();
    let after = db.review_link_row("w").unwrap().unwrap();
    assert_eq!((after.purpose.as_str(), after.number), ("review", 7));
}

#[test]
fn an_archived_review_workspace_does_not_count() {
    let (_dir, path) = file_db();
    let db = Database::open(&path).unwrap();
    db.insert_review_workspace(&make_workspace("old", "r1", "review-7"), link(7))
        .unwrap();
    db.conn
        .execute(
            "UPDATE workspaces SET status = 'archived' WHERE id = 'old'",
            [],
        )
        .unwrap();
    assert_eq!(db.active_review_workspace("r1", 7).unwrap(), None);
    let ws = make_workspace("new", "r1", "review-7-2");
    assert_eq!(db.insert_review_workspace(&ws, link(7)).unwrap(), None);
}

/// Rows written before the migration load as work links.
#[test]
fn rows_from_before_the_migration_are_work_links() {
    let db = Database::open_in_memory().unwrap();
    db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
        .unwrap();
    db.insert_workspace(&make_workspace("w", "r1", "w"))
        .unwrap();
    // The column list the previous release writes.
    db.conn
        .execute(
            "INSERT INTO workspace_scm_links
                (workspace_id, repo_id, kind, number, url, title, created_at)
             VALUES ('w', 'r1', 'pr', 7, 'u', 't', datetime('now'))",
            [],
        )
        .unwrap();
    let rows = db.load_all_workspace_scm_links().unwrap();
    assert_eq!(rows[0].purpose, "work");
    assert_eq!(rows[0].reviewed_sha, None);
    assert_eq!(db.active_review_workspace("r1", 7).unwrap(), None);
    // And a serialized row without the new keys still parses.
    let old = serde_json::json!({
        "workspace_id": "w", "repo_id": "r1", "kind": "pr", "number": 7,
        "url": "u", "title": "t", "created_at": "x",
    });
    let row: WorkspaceScmLinkRow = serde_json::from_value(old).unwrap();
    assert_eq!(row.purpose, "work");
}
