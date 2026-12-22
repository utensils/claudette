use std::path::Path;
use std::sync::atomic::Ordering;

use super::*;
use crate::db::NewReviewLink;
use crate::db::test_support::{make_repo, make_workspace};

/// A bare "GitHub", the author's clone, and the user's clone of it.
struct Fixture {
    dir: tempfile::TempDir,
    repo: Repository,
    fetcher: HeadFetcher,
    now: Instant,
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = crate::process::std_command("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@t.test"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_out(root, &["init", "--bare", "-b", "main", "origin.git"]);
        git_out(root, &["init", "-b", "main", "author"]);
        let author = root.join("author");
        git_out(&author, &["remote", "add", "origin", "../origin.git"]);
        git_out(&author, &["commit", "--allow-empty", "-m", "base"]);
        git_out(&author, &["push", "origin", "main"]);
        git_out(root, &["clone", "origin.git", "clone"]);
        // A common setup that a fetch without a destination would follow too.
        let every_pr = "+refs/pull/*/head:refs/remotes/origin/pr/*";
        git_out(
            &root.join("clone"),
            &["config", "--add", "remote.origin.fetch", every_pr],
        );
        let repo = make_repo("r1", &root.join("clone").to_string_lossy(), "repo");
        Self {
            dir,
            repo,
            fetcher: HeadFetcher::default(),
            now: Instant::now(),
        }
    }

    fn clone_dir(&self) -> std::path::PathBuf {
        self.dir.path().join("clone")
    }

    fn author(&self, args: &[&str]) -> String {
        git_out(&self.dir.path().join("author"), args)
    }

    fn commit(&self, message: &str) -> String {
        self.author(&["commit", "--allow-empty", "-m", message]);
        self.author(&["rev-parse", "HEAD"])
    }

    fn push(&self, remote_ref: &str) {
        self.author(&["push", "--force", "origin", &format!("HEAD:{remote_ref}")]);
    }

    /// A reviewed commit the user has, then `new` commits on the pull request.
    fn reviewed_then(&self, new: usize) -> (String, String) {
        let reviewed = self.commit("reviewed");
        self.push("refs/pull/7/head");
        git_out(&self.clone_dir(), &["fetch", "origin", "refs/pull/7/head"]);
        let mut head = reviewed.clone();
        for i in 0..new {
            head = self.commit(&format!("new {i}"));
        }
        self.push("refs/pull/7/head");
        (reviewed, head)
    }

    async fn count(&self, provider: &str, reviewed: &str, head: &str) -> NewCommits {
        let change = change(reviewed, head);
        let mut out = self
            .fetcher
            .count(&self.repo, provider, vec![change], self.now)
            .await;
        out.remove(0).commits
    }

    fn fetches(&self) -> usize {
        self.fetcher.fetches.load(Ordering::SeqCst)
    }
}

fn change(reviewed: &str, head: &str) -> ReviewChange {
    ReviewChange {
        workspace_id: "w".into(),
        number: 7,
        reviewed_sha: reviewed.into(),
        head_sha: head.into(),
        commits: NewCommits::Unknown,
    }
}

const COUNTED_2: NewCommits = NewCommits::Counted { count: 2 };

#[tokio::test]
async fn counts_the_commits_since_the_review() {
    let f = Fixture::new();
    let (reviewed, head) = f.reviewed_then(2);
    assert_eq!(f.count("github", &reviewed, &head).await, COUNTED_2);
    // The commit is here now, so asking again fetches nothing.
    assert_eq!(f.count("github", &reviewed, &head).await, COUNTED_2);
    assert_eq!(f.fetches(), 1);
}

/// GitLab's merge requests have their own ref.
#[tokio::test]
async fn a_merge_request_is_fetched_from_gitlabs_ref() {
    let f = Fixture::new();
    let (reviewed, _) = f.reviewed_then(0);
    f.commit("a");
    let head = f.commit("b");
    f.push("refs/merge-requests/7/head");
    assert_eq!(f.count("scm-gitlab", &reviewed, &head).await, COUNTED_2);
}

/// The project page polls two lists, so two calls can ask at once.
#[tokio::test]
async fn callers_at_the_same_time_share_one_fetch() {
    let f = Fixture::new();
    let (reviewed, head) = f.reviewed_then(2);
    let calls = (0..8).map(|_| f.count("github", &reviewed, &head));
    let counts = futures::future::join_all(calls).await;
    assert!(counts.iter().all(|c| *c == COUNTED_2), "{counts:?}");
    assert_eq!(f.fetches(), 1);
}

/// Merging `main` into the pull request adds one commit, not all of `main`'s.
#[tokio::test]
async fn a_merge_counts_as_one_commit() {
    let f = Fixture::new();
    let (reviewed, _) = f.reviewed_then(0);
    f.author(&["checkout", "main"]);
    f.author(&["checkout", "-b", "upstream", "HEAD~1"]);
    for i in 0..5 {
        f.commit(&format!("upstream {i}"));
    }
    f.author(&["checkout", "main"]);
    f.commit("mine");
    f.author(&["merge", "--no-ff", "-m", "merge", "upstream"]);
    let head = f.author(&["rev-parse", "HEAD"]);
    f.push("refs/pull/7/head");
    assert_eq!(f.count("github", &reviewed, &head).await, COUNTED_2);
}

#[tokio::test]
async fn a_force_push_or_a_lost_commit_is_not_countable() {
    let f = Fixture::new();
    let (reviewed, _) = f.reviewed_then(0);
    f.author(&["reset", "--hard", "origin/main"]);
    let head = f.commit("rewritten");
    f.push("refs/pull/7/head");
    let not_countable = NewCommits::NotCountable;
    assert_eq!(f.count("github", &reviewed, &head).await, not_countable);
    let gone = "1".repeat(40);
    assert_eq!(f.count("github", &gone, &head).await, not_countable);
}

/// A head that can't be fetched is unknown, and is not asked for on every
/// poll. A newer head is asked for at once.
#[tokio::test]
async fn a_failed_fetch_is_unknown_and_remembered() {
    let mut f = Fixture::new();
    let (reviewed, _) = f.reviewed_then(0);
    let late = f.commit("not pushed yet");
    assert_eq!(
        f.count("github", &reviewed, &late).await,
        NewCommits::Unknown
    );
    f.push("refs/pull/7/head");
    assert_eq!(
        f.count("github", &reviewed, &late).await,
        NewCommits::Unknown
    );
    assert_eq!(f.fetches(), 1);

    f.now += RETRY_AFTER;
    let counted = NewCommits::Counted { count: 1 };
    assert_eq!(f.count("github", &reviewed, &late).await, counted);
    let later = f.commit("later");
    f.push("refs/pull/7/head");
    assert_eq!(f.count("github", &reviewed, &later).await, COUNTED_2);
    assert_eq!(f.fetches(), 3);

    // Each failure doubles the wait, up to a day.
    let never = "2".repeat(40);
    let mut waits = Vec::new();
    for _ in 0..12 {
        f.count("github", &reviewed, &never).await;
        let tried = f.fetches();
        let mut waited = Duration::ZERO;
        while f.fetches() == tried {
            f.now += RETRY_AFTER;
            waited += RETRY_AFTER;
            f.count("github", &reviewed, &never).await;
        }
        waits.push(waited.as_secs() / 600);
    }
    assert_eq!(waits[..4], [1, 2, 4, 8]);
    assert_eq!(waits.last(), Some(&144));

    // No remote, or no repository at all.
    f.repo.id = "r2".into();
    f.repo.path = f.dir.path().join("gone").to_string_lossy().into_owned();
    assert_eq!(
        f.count("github", &reviewed, &later).await,
        NewCommits::Unknown
    );
}

/// Counting must not get in the way of a review being started, which fetches
/// to `refs/claudette`, nor of anything the user has checked out.
#[tokio::test]
async fn counting_writes_no_ref_and_touches_no_worktree() {
    let f = Fixture::new();
    let (reviewed, head) = f.reviewed_then(2);
    let clone = f.clone_dir();
    std::fs::write(clone.join("mine.txt"), "x").unwrap();
    git_out(&clone, &["add", "mine.txt"]);
    let state = || {
        [
            git_out(&clone, &["for-each-ref"]),
            git_out(&clone, &["rev-parse", "HEAD"]),
            git_out(&clone, &["status", "--porcelain=v2", "--branch"]),
            git_out(&clone, &["worktree", "list"]),
            std::fs::read_to_string(clone.join(".git/FETCH_HEAD")).unwrap(),
        ]
    };
    let before = state();
    let index = std::fs::read(clone.join(".git/index")).unwrap();
    assert_eq!(f.count("github", &reviewed, &head).await, COUNTED_2);
    assert_eq!(std::fs::read(clone.join(".git/index")).unwrap(), index);
    assert_eq!(state(), before);
}

fn listed(number: u64, head_sha: Option<&str>) -> ListedPr {
    ListedPr {
        number,
        head_sha: head_sha.map(str::to_string),
    }
}

/// Which rows are counted at all.
#[test]
fn only_finished_reviews_of_another_commit_are_counted() {
    let (old, new) = ("a".repeat(40), "b".repeat(40));
    let db = Database::open_in_memory().unwrap();
    for repo in ["r1", "r2"] {
        db.insert_repository(&make_repo(repo, &format!("/tmp/{repo}"), repo))
            .unwrap();
    }
    let review = |id: &str, repo: &str, number: i64, reviewed: Option<&str>| {
        let link = NewReviewLink {
            number,
            url: "u",
            title: "t",
            head_sha: &old,
        };
        db.insert_review_workspace(&make_workspace(id, repo, id), link)
            .unwrap();
        if let Some(sha) = reviewed {
            db.mark_reviewed(id, sha).unwrap();
        }
    };
    review("changed", "r1", 1, Some(&old));
    review("current", "r1", 2, Some(&new));
    review("unfinished", "r1", 3, None);
    review("no-head", "r1", 4, Some(&old));
    review("bad-head", "r1", 5, Some(&old));
    review("not-listed", "r1", 6, Some(&old));
    review("bad-reviewed", "r1", 8, Some("--upload-pack=x"));
    review("other-repo", "r2", 1, Some(&old));
    let ids = |repo: &str| {
        let upper = new.to_ascii_uppercase();
        let prs = [
            listed(1, Some(&new)),
            // The same commit, however it is written.
            listed(2, Some(&upper)),
            listed(3, Some(&new)),
            // A plugin that doesn't report heads.
            listed(4, None),
            listed(5, Some("--upload-pack=x")),
            listed(8, Some(&new)),
        ];
        let changes = changed_since_review(&db, repo, &prs).unwrap();
        changes
            .into_iter()
            .map(|c| c.workspace_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids("r1"), ["changed"]);
    // A paired machine's repository is not in this database.
    assert!(ids("elsewhere").is_empty());
}

/// "You reviewed this Dec 18" is read from an archived workspace's link.
#[tokio::test]
async fn a_finished_review_survives_the_archive_of_its_workspace() {
    let f = Fixture::new();
    let (old, new) = ("a".repeat(40), "b".repeat(40));
    let mut db = Database::open_in_memory().unwrap();
    db.insert_repository(&f.repo).unwrap();
    let link = NewReviewLink {
        number: 7,
        url: "u",
        title: "t",
        head_sha: &old,
    };
    db.insert_review_workspace(&make_workspace("w", "r1", "review-7"), link)
        .unwrap();
    let reviewed = db.mark_reviewed("w", &old).unwrap().unwrap();
    let params = crate::ops::workspace::ArchiveParams {
        workspace_id: "w",
        delete_branch: false,
    };
    crate::ops::workspace::archive(&mut db, &crate::ops::NoopHooks, params)
        .await
        .unwrap();
    assert!(db.active_review_workspace("r1", 7).unwrap().is_none());

    // The initial load sends these rows, whatever the workspace's status.
    let links = db.load_all_workspace_scm_links().unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].reviewed_sha.as_deref(), Some(old.as_str()));
    assert!(links[0].reviewed_at.is_some());
    assert_eq!(links[0].reviewed_at, reviewed.reviewed_at);
    let changes = changed_since_review(&db, "r1", &[listed(7, Some(&new))]).unwrap();
    assert_eq!(changes.len(), 1);
}

/// What the TypeScript types in `types/reviewState.ts` read.
#[test]
fn the_wire_form() {
    let json = |commits: NewCommits| {
        let mut change = change("a", "b");
        change.commits = commits;
        serde_json::to_value(change).unwrap()
    };
    assert_eq!(
        json(COUNTED_2),
        serde_json::json!({
            "workspace_id": "w", "number": 7, "reviewed_sha": "a", "head_sha": "b",
            "status": "counted", "count": 2,
        })
    );
    assert_eq!(json(NewCommits::NotCountable)["status"], "not_countable");
    assert_eq!(json(NewCommits::Unknown)["status"], "unknown");
    let old: ListedPr = serde_json::from_value(serde_json::json!({ "number": 7 })).unwrap();
    assert_eq!(old.head_sha, None);
}
