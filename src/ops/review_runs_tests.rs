use std::sync::Arc;

use super::*;
use crate::db::Database;
use crate::db::test_support::{make_repo, make_workspace};

fn link(workspace_id: &str) -> WorkspaceScmLinkRow {
    WorkspaceScmLinkRow {
        workspace_id: workspace_id.into(),
        repo_id: "r1".into(),
        kind: "pr".into(),
        number: 7,
        url: "u".into(),
        title: "t".into(),
        created_at: "2026-12-22 10:00:00".into(),
        purpose: "review".into(),
        reviewed_sha: None,
        reviewed_at: None,
        review_head_sha: Some("a".into()),
    }
}

fn run(runs: &ReviewRuns) -> ReviewRun {
    runs.view(link("w")).review_run.expect("a run")
}

/// The launch shows the run before its turn begins; "since when" is the launch.
#[test]
fn starting_the_same_run_again_keeps_its_start_time() {
    let runs = ReviewRuns::default();
    let id = runs.start("s", "w", "a");
    runs.runs().by_workspace.get_mut("w").unwrap().1.started_at = "then".into();
    assert_eq!(runs.start("s", "w", "a"), id);
    assert_eq!(run(&runs).started_at, "then");
    assert_ne!(runs.start("s", "w", "b"), id);
    assert_ne!(run(&runs).started_at, "then");
}

/// A turn that ends late must not end the review that replaced its own, and
/// stopping a follow-up chat must not turn a finished review into a stopped one.
#[test]
fn only_the_running_run_can_end() {
    let runs = ReviewRuns::default();
    let old = runs.start("s", "w", "a");
    runs.set(old, ReviewRunState::Finished);
    let ended = run(&runs);
    assert!(ended.ended_at.is_some());
    runs.end_in_session("s", ReviewRunState::Stopped);
    assert_eq!(run(&runs), ended);
    runs.set(old, ReviewRunState::Running);
    assert_eq!(run(&runs), ended);

    runs.start("s", "w", "a");
    runs.set(old, ReviewRunState::Failed);
    assert_eq!(run(&runs).state, ReviewRunState::Running);
    runs.end_in_session("other", ReviewRunState::Stopped);
    assert_eq!(run(&runs).state, ReviewRunState::Running);
}

/// The listener reads the state, so it must run after the change, unlocked.
#[test]
fn every_change_is_told_once() {
    let runs = Arc::new(ReviewRuns::default());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (reader, log) = (Arc::downgrade(&runs), seen.clone());
    runs.on_change(Box::new(move |workspace_id| {
        assert_eq!(workspace_id, "w");
        let runs = reader.upgrade().unwrap();
        log.lock().unwrap().push(run(&runs).state);
    }));
    let id = runs.start("s", "w", "a");
    runs.start("s", "w", "a");
    runs.set(id, ReviewRunState::Waiting);
    runs.set(id, ReviewRunState::Waiting);
    assert_eq!(run(&runs).ended_at, None);
    runs.set(id, ReviewRunState::Failed);
    runs.set(id, ReviewRunState::Stopped);
    use ReviewRunState::{Failed, Running, Waiting};
    assert_eq!(*seen.lock().unwrap(), [Running, Waiting, Failed]);
}

/// The wire form: the plain row's keys at the top level, as before, and
/// `review_run` only when there is one.
#[test]
fn a_link_serializes_flat_with_its_run() {
    let runs = ReviewRuns::default();
    let json = |runs: &ReviewRuns| serde_json::to_value(runs.view(link("w"))).unwrap();
    let plain = json(&runs);
    assert_eq!(plain["workspace_id"], "w");
    assert_eq!(plain["review_head_sha"], "a");
    assert!(plain.get("review_run").is_none());

    runs.start("s", "w", "a");
    let running = json(&runs);
    assert_eq!(running["review_run"]["state"], "running");
    assert_eq!(running["review_run"]["chat_session_id"], "s");
    assert!(running["review_run"]["ended_at"].is_null());
}

/// After a restart nothing is in memory: the two commits tell a review that
/// was cut short from a finished one.
#[test]
fn the_link_tells_an_unfinished_review_after_a_restart() {
    let db = Database::open_in_memory().unwrap();
    db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
        .unwrap();
    let new = crate::db::NewReviewLink {
        number: 7,
        url: "u",
        title: "t",
        head_sha: "a",
    };
    db.insert_review_workspace(&make_workspace("w", "r1", "review-7"), new)
        .unwrap();
    let shas = || {
        let link = db.load_all_workspace_scm_links().unwrap().remove(0);
        (link.review_head_sha, link.reviewed_sha)
    };
    assert_eq!(shas(), (Some("a".into()), None));
    db.mark_reviewed("w", "a").unwrap();
    assert_eq!(shas(), (Some("a".into()), Some("a".into())));
    db.set_review_head("w", "b", "u", "t").unwrap();
    assert_eq!(shas(), (Some("b".into()), Some("a".into())));
}
