use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::*;
use crate::ops::NoopHooks;

/// A bare "GitHub" with a pull request ref, a clone of it registered as a
/// repository, and a database on disk so several connections can share it.
struct Fixture {
    dir: tempfile::TempDir,
    repo: Repository,
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = crate::process::std_command("git")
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

fn identity(dir: &Path) {
    git_out(dir, &["config", "user.email", "test@test.com"]);
    git_out(dir, &["config", "user.name", "Test"]);
    git_out(dir, &["config", "commit.gpgsign", "false"]);
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_out(root, &["init", "--bare", "-b", "main", "origin.git"]);
        git_out(root, &["init", "-b", "main", "author"]);
        let author = root.join("author");
        identity(&author);
        git_out(&author, &["remote", "add", "origin", "../origin.git"]);
        std::fs::write(author.join("README.md"), "base").unwrap();
        git_out(&author, &["add", "-A"]);
        git_out(&author, &["commit", "-m", "base"]);
        git_out(&author, &["push", "origin", "main"]);
        git_out(root, &["clone", "origin.git", "clone"]);
        identity(&root.join("clone"));
        // A common setup: every pull request as a remote-tracking branch.
        let every_pr = "+refs/pull/*/head:refs/remotes/origin/pr/*";
        git_out(
            &root.join("clone"),
            &["config", "--add", "remote.origin.fetch", every_pr],
        );

        let mut repo =
            crate::db::test_support::make_repo("r1", &root.join("clone").to_string_lossy(), "repo");
        repo.path_slug = "repo".into();
        let fixture = Self { dir, repo };
        fixture.db().insert_repository(&fixture.repo).unwrap();
        fixture
    }

    fn db(&self) -> Database {
        Database::open(&self.dir.path().join("claudette.db")).unwrap()
    }

    fn clone_dir(&self) -> std::path::PathBuf {
        self.dir.path().join("clone")
    }

    fn worktrees(&self) -> std::path::PathBuf {
        self.dir.path().join("worktrees")
    }

    /// Commit on the author's branch and point `ref_name` at it, as the host
    /// does when a pull request is pushed to. Returns the commit.
    fn push_ref(&self, ref_name: &str, content: &str) -> String {
        let author = self.dir.path().join("author");
        std::fs::write(author.join("change.txt"), content).unwrap();
        git_out(&author, &["add", "-A"]);
        git_out(&author, &["commit", "-m", content]);
        git_out(
            &author,
            &["push", "--force", "origin", &format!("HEAD:{ref_name}")],
        );
        git_out(&author, &["rev-parse", "HEAD"])
    }

    fn push_pr(&self, number: u64, content: &str) -> String {
        self.push_ref(&format!("refs/pull/{number}/head"), content)
    }

    fn params(&self, number: u64) -> ReviewWorkspaceParams<'_> {
        ReviewWorkspaceParams {
            repo_id: &self.repo.id,
            number,
            provider: "github",
            branch_prefix: "me/",
            input_values: None,
        }
    }

    async fn create(&self, host: &Host, number: u64) -> Result<ReviewWorkspaceOutput, OpsError> {
        create_review_workspace(
            &mut self.db(),
            &NoopHooks,
            host,
            &self.worktrees(),
            self.params(number),
        )
        .await
    }

    /// Nothing was fetched, checked out or recorded.
    fn assert_untouched(&self) {
        assert!(self.db().list_workspaces().unwrap().is_empty());
        assert_eq!(
            git_out(&self.clone_dir(), &["for-each-ref", "refs/claudette"]),
            ""
        );
        assert_eq!(git_out(&self.clone_dir(), &["branch"]), "* main");
    }
}

/// A provider that gives its answers in order, repeating the last one.
#[derive(Default)]
struct Host {
    answers: Mutex<VecDeque<serde_json::Value>>,
    lookups: AtomicUsize,
    busy: AtomicBool,
    stops: AtomicUsize,
}

fn answer(number: u64, sha: &str) -> serde_json::Value {
    // The branch name is hostile on purpose: nothing may use it.
    json!({
        "number": number, "title": "Add $(touch pwned)", "url": "https://h.test/pull/7",
        "state": "open", "author": "a", "branch": "main; touch pwned", "base": "main",
        "draft": false, "head_sha": sha, "is_fork": false, "head_owner": "o",
    })
}

impl Host {
    fn with(answers: impl IntoIterator<Item = serde_json::Value>) -> Self {
        Self {
            answers: Mutex::new(answers.into_iter().collect()),
            ..Default::default()
        }
    }
}

#[async_trait]
impl StopSessions for Host {
    async fn stop_sessions(&self, _workspace_id: &str) -> Result<(), String> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[async_trait]
impl ReviewHost for Host {
    async fn get_pull_request(&self, _number: u64) -> Result<serde_json::Value, String> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        let mut answers = self.answers.lock().unwrap();
        if answers.len() > 1 {
            return Ok(answers.pop_front().unwrap());
        }
        answers.front().cloned().ok_or("lookup failed".to_string())
    }

    async fn is_busy(&self, _workspace_id: &str) -> bool {
        self.busy.load(Ordering::SeqCst)
    }
}

#[tokio::test]
async fn creates_a_workspace_on_exactly_the_head_commit() {
    let f = Fixture::new();
    let sha = f.push_pr(7, "one");
    let out = f.create(&Host::with([answer(7, &sha)]), 7).await.unwrap();

    assert_eq!(out.outcome, ReviewOutcome::Created);
    assert_eq!(
        (out.is_fork, out.head_sha.as_deref()),
        (Some(false), Some(&*sha))
    );
    assert_eq!(out.workspace.name, "review-7");
    assert_eq!(out.workspace.branch_name, "me/review-7");
    let worktree = Path::new(&out.worktree_path);
    assert_eq!(git_out(worktree, &["rev-parse", "HEAD"]), sha);
    assert_eq!(
        git_out(worktree, &["branch", "--show-current"]),
        "me/review-7"
    );
    // No upstream: a stray `git push` must not reach the pull request.
    assert_eq!(
        git_out(
            worktree,
            &[
                "for-each-ref",
                "--format=%(upstream)",
                "refs/heads/me/review-7"
            ]
        ),
        ""
    );
    assert_eq!(out.link.purpose, "review");
    assert_eq!((out.link.kind.as_str(), out.link.number), ("pr", 7));
    // Creating is not reviewing.
    assert_eq!(out.link.reviewed_sha, None);
    let info =
        crate::factory::orchestration::session_info(&f.db(), &out.default_session_id).unwrap();
    assert_eq!(info.effective_level(Some("full")), "review");
}

#[tokio::test]
async fn gitlab_merge_requests_use_their_own_refs() {
    let f = Fixture::new();
    let sha = f.push_ref("refs/merge-requests/7/head", "one");
    let params = ReviewWorkspaceParams {
        provider: "gitlab",
        ..f.params(7)
    };
    let host = Host::with([answer(7, &sha)]);
    let out = create_review_workspace(&mut f.db(), &NoopHooks, &host, &f.worktrees(), params)
        .await
        .unwrap();
    assert_eq!(out.head_sha, Some(sha.clone()));
    assert_eq!(
        git_out(&f.clone_dir(), &["rev-parse", "refs/claudette/mr/7"]),
        sha
    );
}

/// The race on the whole op, with no in-process lock: every caller has its own
/// connection, and all of them get past the first "does one exist" check.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_calls_create_one_workspace_and_leave_nothing_behind() {
    const CALLERS: usize = 4;
    struct Together {
        sha: String,
        barrier: tokio::sync::Barrier,
    }
    #[async_trait]
    impl StopSessions for Together {
        async fn stop_sessions(&self, _workspace_id: &str) -> Result<(), String> {
            Ok(())
        }
    }

    #[async_trait]
    impl ReviewHost for Together {
        async fn get_pull_request(&self, number: u64) -> Result<serde_json::Value, String> {
            self.barrier.wait().await;
            Ok(answer(number, &self.sha))
        }
        async fn is_busy(&self, _: &str) -> bool {
            false
        }
    }
    let f = Arc::new(Fixture::new());
    let host = Arc::new(Together {
        sha: f.push_pr(7, "one"),
        barrier: tokio::sync::Barrier::new(CALLERS),
    });
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..CALLERS {
        let (f, host) = (f.clone(), host.clone());
        tasks.spawn(async move {
            create_review_workspace(
                &mut f.db(),
                &NoopHooks,
                host.as_ref(),
                &f.worktrees(),
                f.params(7),
            )
            .await
        });
    }
    let mut created = Vec::new();
    while let Some(result) = tasks.join_next().await {
        // A caller may also fail on git's own ref lock; it must not create.
        if let Ok(out) = result.unwrap() {
            match out.outcome {
                ReviewOutcome::Created => created.push(out.workspace.id),
                ReviewOutcome::AlreadyRunning => {}
                ReviewOutcome::Refreshed => panic!("nothing to refresh yet"),
            }
        }
    }
    assert_eq!(created.len(), 1);
    let workspaces = f.db().list_workspaces().unwrap();
    assert_eq!(workspaces.len(), 1);
    // The losers' worktrees and branches are gone.
    let branches = git_out(&f.clone_dir(), &["branch", "--list", "me/*"]);
    assert_eq!(branches.lines().count(), 1, "{branches}");
    assert_eq!(
        std::fs::read_dir(f.worktrees().join("repo"))
            .unwrap()
            .count(),
        1
    );
}

#[tokio::test]
async fn different_pull_requests_get_their_own_workspaces() {
    let f = Fixture::new();
    let (seven, eight) = (f.push_pr(7, "one"), f.push_pr(8, "two"));
    let a = f.create(&Host::with([answer(7, &seven)]), 7).await.unwrap();
    let b = f.create(&Host::with([answer(8, &eight)]), 8).await.unwrap();
    assert_ne!(a.workspace.id, b.workspace.id);
    assert_eq!(b.workspace.name, "review-8");
}

/// `answer` with another `is_fork`; `None` leaves the field out, as plugins
/// that predate it do.
fn from_fork(number: u64, sha: &str, is_fork: Option<serde_json::Value>) -> serde_json::Value {
    let mut pr = answer(number, sha);
    match is_fork {
        Some(value) => pr["is_fork"] = value,
        None => drop(pr.as_object_mut().unwrap().remove("is_fork")),
    }
    pr
}

/// What is stored, not what the op returned.
fn stored_trust(f: &Fixture, id: &str) -> CodeTrust {
    f.db().workspace_code_trust(id).unwrap().unwrap().0
}

/// Only a clear "not a fork" is stored as trusted, and marked so on disk.
#[tokio::test]
async fn the_workspace_of_a_fork_or_unknown_origin_is_stored_untrusted() {
    for (is_fork, trust) in [
        (Some(json!(true)), CodeTrust::Untrusted),
        (Some(json!(null)), CodeTrust::Untrusted),
        (None, CodeTrust::Untrusted),
        (Some(json!(false)), CodeTrust::Trusted),
    ] {
        let f = Fixture::new();
        let sha = f.push_pr(7, "one");
        let host = Host::with([from_fork(7, &sha, is_fork.clone())]);
        let out = f.create(&host, 7).await.unwrap();
        assert_eq!(stored_trust(&f, &out.workspace.id), trust, "{is_fork:?}");
        assert_eq!(out.workspace.code_trust, trust);
        assert_eq!(out.is_fork, Some(trust.is_untrusted()));
        let on_disk = crate::code_trust::trust_at(Path::new(&out.worktree_path));
        assert_eq!(on_disk, trust);
    }
}

/// The origin belongs to the lookup whose commit was fetched.
#[tokio::test]
async fn a_retried_lookup_decides_the_trust_again() {
    let f = Fixture::new();
    let old = f.push_pr(7, "one");
    let new = f.push_pr(7, "two");
    let host = Host::with([answer(7, &old), from_fork(7, &new, Some(json!(true)))]);
    let out = f.create(&host, 7).await.unwrap();
    assert_eq!(host.lookups.load(Ordering::SeqCst), 2);
    assert_eq!(stored_trust(&f, &out.workspace.id), CodeTrust::Untrusted);
}

#[tokio::test]
async fn a_new_fork_head_stops_sessions_and_drops_the_users_allow() {
    let f = Fixture::new();
    let fork = |sha: &str| Host::with([from_fork(7, sha, Some(json!(true)))]);
    let one = f.push_pr(7, "one");
    let out = f.create(&fork(&one), 7).await.unwrap();
    let id = out.workspace.id.as_str();
    crate::ops::code_trust::allow(&mut f.db(), &NoopHooks, id, &one)
        .await
        .unwrap();

    // The same head: the user's answer stands and nothing is stopped.
    let host = fork(&one);
    let again = f.create(&host, 7).await.unwrap();
    assert_eq!(again.outcome, ReviewOutcome::Refreshed);
    assert_eq!(again.workspace.code_trust, CodeTrust::Trusted);
    assert_eq!(host.stops.load(Ordering::SeqCst), 0);

    let two = f.push_pr(7, "two");
    let host = fork(&two);
    let moved = f.create(&host, 7).await.unwrap();
    assert!(host.stops.load(Ordering::SeqCst) > 0);
    assert_eq!(stored_trust(&f, id), CodeTrust::Untrusted);
    assert_eq!((moved.is_fork, moved.head_sha), (Some(true), Some(two)));

    // The provider now says "no fork": still only the user allows it.
    let three = f.push_pr(7, "three");
    f.create(&Host::with([answer(7, &three)]), 7).await.unwrap();
    assert_eq!(stored_trust(&f, id), CodeTrust::Untrusted);
}

/// Commits pulled in by hand since the last review are not what was allowed.
#[tokio::test]
async fn a_head_the_user_pulled_in_is_new_code_too() {
    let f = Fixture::new();
    let fork = |sha: &str| Host::with([from_fork(7, sha, Some(json!(true)))]);
    let one = f.push_pr(7, "one");
    let out = f.create(&fork(&one), 7).await.unwrap();
    let id = out.workspace.id.as_str();
    crate::ops::code_trust::allow(&mut f.db(), &NoopHooks, id, &one)
        .await
        .unwrap();
    let two = f.push_pr(7, "two");
    let worktree = Path::new(&out.worktree_path);
    git_out(worktree, &["fetch", "origin", "refs/pull/7/head"]);
    git_out(worktree, &["reset", "--hard", &two]);
    f.create(&fork(&two), 7).await.unwrap();
    assert_eq!(stored_trust(&f, id), CodeTrust::Untrusted);
}

#[tokio::test]
async fn a_move_that_fails_leaves_the_fork_untrusted() {
    let f = Fixture::new();
    let one = f.push_pr(7, "one");
    let out = f.create(&Host::with([answer(7, &one)]), 7).await.unwrap();
    assert_eq!(out.workspace.code_trust, CodeTrust::Trusted);
    let worktree = Path::new(&out.worktree_path);
    std::fs::write(worktree.join("change.txt"), "the user's edit").unwrap();
    let pr = from_fork(7, &f.push_pr(7, "two"), Some(json!(true)));
    assert!(f.create(&Host::with([pr]), 7).await.is_err());
    assert_eq!(git_out(worktree, &["rev-parse", "HEAD"]), one);
    assert_eq!(stored_trust(&f, &out.workspace.id), CodeTrust::Untrusted);
}

#[tokio::test]
async fn unusable_lookups_are_refused() {
    let f = Fixture::new();
    let sha = f.push_pr(7, "one");
    let mut no_sha = answer(7, &sha);
    no_sha.as_object_mut().unwrap().remove("head_sha");
    for pr in [
        no_sha,
        answer(7, "--upload-pack=x"),
        answer(7, "abc123"),
        answer(8, &sha),
        json!(null),
    ] {
        assert!(
            f.create(&Host::with([pr.clone()]), 7).await.is_err(),
            "{pr}"
        );
        f.assert_untouched();
    }
    assert!(f.create(&Host::default(), 7).await.is_err());
    assert!(f.create(&Host::with([answer(0, &sha)]), 0).await.is_err());
}

#[tokio::test]
async fn a_push_between_lookup_and_fetch_is_retried_once() {
    let f = Fixture::new();
    let old = f.push_pr(7, "one");
    let new = f.push_pr(7, "two");
    let host = Host::with([answer(7, &old), answer(7, &new)]);
    let out = f.create(&host, 7).await.unwrap();
    assert_eq!(out.head_sha, Some(new));
    assert_eq!(host.lookups.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_commit_that_never_matches_fails() {
    let f = Fixture::new();
    let old = f.push_pr(7, "one");
    f.push_pr(7, "two");
    let host = Host::with([answer(7, &old)]);
    let err = f.create(&host, 7).await.unwrap_err();
    assert!(err.to_string().contains("changed while"), "{err}");
    assert_eq!(host.lookups.load(Ordering::SeqCst), 2);
    assert!(f.db().list_workspaces().unwrap().is_empty());
}

#[tokio::test]
async fn a_missing_ref_surfaces_gits_error() {
    let f = Fixture::new();
    let err = f
        .create(&Host::with([answer(9, &"a".repeat(40))]), 9)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("git fetch from 'origin' failed"),
        "{err}"
    );
}

#[tokio::test]
async fn taken_names_get_a_suffix() {
    let f = Fixture::new();
    let sha = f.push_pr(7, "one");
    git_out(&f.clone_dir(), &["branch", "me/review-7"]);
    let out = f.create(&Host::with([answer(7, &sha)]), 7).await.unwrap();
    assert_eq!(out.workspace.name, "review-7-2");
    assert_eq!(out.workspace.branch_name, "me/review-7-2");
}

#[tokio::test]
async fn re_review_moves_the_worktree_to_a_force_pushed_head() {
    let f = Fixture::new();
    let one = f.push_pr(7, "one");
    let first = f.create(&Host::with([answer(7, &one)]), 7).await.unwrap();
    let author = f.dir.path().join("author");
    git_out(&author, &["reset", "--hard", "HEAD~1"]);
    let two = f.push_pr(7, "two");
    // Detached, as `gh pr checkout --detach` leaves it.
    let worktree = Path::new(&first.worktree_path);
    git_out(worktree, &["checkout", "--detach"]);

    let again = f.create(&Host::with([answer(7, &two)]), 7).await.unwrap();
    assert_eq!(again.outcome, ReviewOutcome::Refreshed);
    assert_eq!(again.workspace.id, first.workspace.id);
    assert_eq!(git_out(worktree, &["rev-parse", "HEAD"]), two);
    assert_eq!(
        git_out(worktree, &["branch", "--show-current"]),
        "me/review-7"
    );
    // Moving is not reviewing.
    assert_eq!(again.link.reviewed_sha, None);
    assert_eq!(f.db().list_workspaces().unwrap().len(), 1);
}

#[tokio::test]
async fn re_review_refuses_to_drop_local_work() {
    let f = Fixture::new();
    let one = f.push_pr(7, "one");
    let out = f.create(&Host::with([answer(7, &one)]), 7).await.unwrap();
    let worktree = Path::new(&out.worktree_path);
    let two = f.push_pr(7, "two");

    // An uncommitted edit to a file the new head changes.
    std::fs::write(worktree.join("change.txt"), "mine").unwrap();
    assert!(f.create(&Host::with([answer(7, &two)]), 7).await.is_err());
    assert_eq!(
        std::fs::read_to_string(worktree.join("change.txt")).unwrap(),
        "mine"
    );

    // A commit that is not in the pull request.
    git_out(worktree, &["commit", "-am", "mine"]);
    let mine = git_out(worktree, &["rev-parse", "HEAD"]);
    let err = f
        .create(&Host::with([answer(7, &two)]), 7)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not in the pull request"), "{err}");
    assert_eq!(git_out(worktree, &["rev-parse", "HEAD"]), mine);

    // Also when it is only on the branch, with HEAD somewhere else.
    git_out(worktree, &["checkout", "--detach", &one]);
    assert!(f.create(&Host::with([answer(7, &two)]), 7).await.is_err());
    assert_eq!(git_out(worktree, &["rev-parse", "me/review-7"]), mine);
}

/// The workspace row follows a branch switch, so it can name a branch that is
/// the user's.
#[tokio::test]
async fn re_review_never_moves_a_branch_it_did_not_make() {
    let f = Fixture::new();
    let one = f.push_pr(7, "one");
    let out = f.create(&Host::with([answer(7, &one)]), 7).await.unwrap();
    let worktree = Path::new(&out.worktree_path);
    git_out(worktree, &["checkout", "-b", "feature"]);
    f.db()
        .update_workspace_branch_name(&out.workspace.id, "feature")
        .unwrap();
    let two = f.push_pr(7, "two");
    f.create(&Host::with([answer(7, &two)]), 7).await.unwrap();
    assert_eq!(git_out(worktree, &["rev-parse", "HEAD"]), two);
    assert_eq!(git_out(worktree, &["rev-parse", "feature"]), one);
}

/// `git checkout` overwrites an ignored file that the new head tracks unless
/// told not to. A `.env` the user made in the worktree must survive.
#[tokio::test]
async fn re_review_refuses_to_overwrite_an_ignored_file() {
    let f = Fixture::new();
    let author = f.dir.path().join("author");
    std::fs::write(author.join(".gitignore"), ".env\n").unwrap();
    let one = f.push_pr(7, "one");
    let out = f.create(&Host::with([answer(7, &one)]), 7).await.unwrap();
    let worktree = Path::new(&out.worktree_path);
    std::fs::write(worktree.join(".env"), "SECRET=mine").unwrap();
    assert_eq!(git_out(worktree, &["status", "--porcelain"]), "");

    std::fs::write(author.join(".env"), "theirs").unwrap();
    git_out(&author, &["add", "-f", ".env"]);
    let two = f.push_pr(7, "two");
    let err = f
        .create(&Host::with([answer(7, &two)]), 7)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("overwrite") && err.contains(".env"), "{err}");
    assert_eq!(
        std::fs::read_to_string(worktree.join(".env")).unwrap(),
        "SECRET=mine"
    );
    assert_eq!(git_out(worktree, &["rev-parse", "HEAD"]), one);

    // Once it is out of the way the review goes on.
    std::fs::remove_file(worktree.join(".env")).unwrap();
    let again = f.create(&Host::with([answer(7, &two)]), 7).await.unwrap();
    assert_eq!(again.outcome, ReviewOutcome::Refreshed);
    assert_eq!(git_out(worktree, &["rev-parse", "HEAD"]), two);
}

/// Archive, review again, restore: the first workspace stays archived, whole.
#[tokio::test]
async fn a_second_review_of_the_same_pull_request_cannot_be_restored() {
    let f = Fixture::new();
    let sha = f.push_pr(7, "one");
    let host = Host::with([answer(7, &sha)]);
    let first = f.create(&host, 7).await.unwrap();
    let archive = |id: String| {
        let f = &f;
        async move {
            crate::ops::workspace::archive(
                &mut f.db(),
                &NoopHooks,
                crate::ops::workspace::ArchiveParams {
                    workspace_id: &id,
                    delete_branch: false,
                },
            )
            .await
            .unwrap();
        }
    };
    archive(first.workspace.id.clone()).await;
    let second = f.create(&host, 7).await.unwrap();
    assert_ne!(second.workspace.id, first.workspace.id);
    let restore = || async {
        let params = crate::ops::workspace::RestoreParams {
            workspace_id: &first.workspace.id,
        };
        crate::ops::workspace::restore(&mut f.db(), &NoopHooks, &f.worktrees(), params).await
    };
    let err = restore().await.unwrap_err().to_string();
    assert!(err.contains(&second.workspace.name), "{err}");
    let db = f.db();
    // The claim itself refuses too, for callers that skip the message.
    assert!(
        !db.try_claim_archived_for_restore(&first.workspace.id)
            .unwrap()
    );
    let tips = git_out(
        &f.clone_dir(),
        &["branch", "--list", &first.workspace.branch_name],
    );
    assert!(!tips.is_empty(), "the branch is kept");

    archive(second.workspace.id.clone()).await;
    restore().await.unwrap();
}

/// Two fetches that write the same ref fail on its lock, so this one writes
/// only its own, also when the user's remote maps pull requests to branches.
#[tokio::test]
async fn a_review_writes_no_remote_tracking_branch_for_the_pull_request() {
    let f = Fixture::new();
    let sha = f.push_pr(7, "one");
    let refs = f.clone_dir().join(".git/refs/remotes/origin/pr");
    std::fs::create_dir_all(&refs).unwrap();
    std::fs::write(refs.join("7.lock"), "").unwrap();
    f.create(&Host::with([answer(7, &sha)]), 7).await.unwrap();
    assert_eq!(
        git_out(&f.clone_dir(), &["for-each-ref", "refs/remotes/origin/pr"]),
        ""
    );
}

#[test]
fn review_branches_are_recognised() {
    for branch in ["review-7", "me/review-7", "me/review-7-2"] {
        assert!(is_review_branch(branch, 7), "{branch}");
    }
    for branch in [
        "main",
        "review-77",
        "me/review-7-x",
        "review-7-",
        "review-8",
        "7",
    ] {
        assert!(!is_review_branch(branch, 7), "{branch}");
    }
}

#[tokio::test]
async fn a_busy_workspace_is_returned_untouched() {
    let f = Fixture::new();
    let one = f.push_pr(7, "one");
    let out = f.create(&Host::with([answer(7, &one)]), 7).await.unwrap();
    let host = Host::with([answer(7, &f.push_pr(7, "two"))]);
    host.busy.store(true, Ordering::SeqCst);
    let again = f.create(&host, 7).await.unwrap();
    assert_eq!(again.outcome, ReviewOutcome::AlreadyRunning);
    assert_eq!(again.workspace.id, out.workspace.id);
    assert_eq!(host.lookups.load(Ordering::SeqCst), 0);
    assert_eq!(
        git_out(Path::new(&out.worktree_path), &["rev-parse", "HEAD"]),
        one
    );
}

#[test]
fn acp_harnesses_are_refused() {
    use AgentBackendRuntimeHarness as H;
    for harness in [H::Acp, H::AntigravityAcp] {
        assert!(check_review_harness(harness).is_err(), "{harness:?}");
    }
    for harness in [H::ClaudeCode, H::CodexAppServer] {
        assert!(check_review_harness(harness).is_ok(), "{harness:?}");
    }
}

/// Every variable comes from the provider's answer to this call. The hostile
/// text in it stays one inert value.
#[tokio::test]
async fn the_prompt_uses_the_values_looked_up_for_this_call() {
    let f = Fixture::new();
    let sha = f.push_pr(7, "one");
    let host = Host::with([answer(7, &sha)]);
    let out = f.create(&host, 7).await.unwrap();
    assert_eq!(
        out.prompt(
            "{number}|{title}|{url}|{author}|{branch}|{base}|{x}",
            Some("Mind {title}")
        ),
        Some(
            "7|Add $(touch pwned)|https://h.test/pull/7|a|main; touch pwned|main|{x}\n\n\
             The diff against the base branch: \
             `git diff origin/main...HEAD`\n\n\
             Mind {title}"
                .to_string()
        )
    );

    // A renamed pull request is described by its new title, not the stored one.
    let mut renamed = answer(7, &sha);
    renamed["title"] = json!("New title");
    renamed["author"] = json!(null);
    renamed.as_object_mut().unwrap().remove("base");
    let out = f.create(&Host::with([renamed]), 7).await.unwrap();
    assert_eq!(
        out.prompt("{title}|{author}|{base}", None).unwrap(),
        "New title||"
    );
}

#[tokio::test]
async fn nothing_to_start_has_no_prompt() {
    let f = Fixture::new();
    let sha = f.push_pr(7, "one");
    let host = Host::with([answer(7, &sha)]);
    f.create(&host, 7).await.unwrap();
    host.busy.store(true, Ordering::SeqCst);
    let out = f.create(&host, 7).await.unwrap();
    assert_eq!(out.outcome, ReviewOutcome::AlreadyRunning);
    assert_eq!(out.prompt("R", None), None);
}

/// Only commits on top of a finished review narrow the next one.
#[tokio::test]
async fn a_re_review_asks_only_about_commits_on_top_of_the_reviewed_one() {
    const WHOLE: &str = "R\n\nThe diff against the base branch: \
                         `git diff origin/main...HEAD`";
    let f = Fixture::new();
    let one = f.push_pr(7, "one");
    let review = async |sha: &str| {
        let out = f.create(&Host::with([answer(7, sha)]), 7).await.unwrap();
        (out.prompt("R", None).unwrap(), out.workspace.id)
    };
    let (first, ws) = review(&one).await;
    assert_eq!(first, WHOLE);

    // Pushed to, but the first review never finished.
    let two = f.push_pr(7, "two");
    assert_eq!(review(&two).await.0, WHOLE);

    f.db().mark_reviewed(&ws, &two).unwrap();
    // Nothing new: the whole pull request again.
    assert_eq!(review(&two).await.0, WHOLE);

    let three = f.push_pr(7, "three");
    let (again, _) = review(&three).await;
    assert!(again.starts_with("R\n\n"), "{again}");
    assert!(again.contains(&format!("only the new commits, {two}..{three}.")));

    // Force-pushed: `three` is reviewed and no longer in the pull request.
    f.db().mark_reviewed(&ws, &three).unwrap();
    git_out(&f.dir.path().join("author"), &["reset", "--hard", "HEAD~2"]);
    let four = f.push_pr(7, "four");
    assert_eq!(review(&four).await.0, WHOLE);

    // Reviewed at a commit this repository no longer has.
    f.db().mark_reviewed(&ws, &"1".repeat(40)).unwrap();
    let five = f.push_pr(7, "five");
    assert_eq!(review(&five).await.0, WHOLE);
}

/// The commits and lines the diff command of `out` is about.
fn seen(out: &ReviewWorkspaceOutput) -> (String, String) {
    let command = &out.base_diff.as_ref().expect("a diff command").command;
    let args: Vec<&str> = command.split(' ').skip(1).collect();
    let dir = Path::new(&out.worktree_path);
    let range = args[1].replace("...", "..");
    (
        git_out(dir, &["log", "--format=%s", &range]),
        git_out(dir, &args),
    )
}

/// `answer` for a pull request into `base`.
fn answer_into(number: u64, sha: &str, base: &str) -> serde_json::Value {
    let mut pr = answer(number, sha);
    pr["base"] = json!(base);
    pr
}

/// Commits others merged since the last fetch are not part of the review, the
/// first time or again. The user's own `main` stays where it is.
#[tokio::test]
async fn an_old_base_branch_is_updated_first() {
    let f = Fixture::new();
    let local = git_out(&f.clone_dir(), &["rev-parse", "refs/heads/main"]);
    for round in ["one", "two"] {
        let other = f.push_ref("refs/heads/main", &format!("other {round}"));
        let sha = f.push_pr(7, round);
        let out = f.create(&Host::with([answer(7, &sha)]), 7).await.unwrap();
        assert!(!out.base_diff.as_ref().unwrap().stale);
        let (commits, diff) = seen(&out);
        assert_eq!(commits, round);
        assert!(diff.contains(&format!("-other {round}")), "{diff}");
        let tracking = git_out(&f.clone_dir(), &["rev-parse", "refs/remotes/origin/main"]);
        assert_eq!(tracking, other);
    }
    let now = git_out(&f.clone_dir(), &["rev-parse", "refs/heads/main"]);
    assert_eq!(now, local);
}

/// A fork's pull request too: its base is a branch of this repository.
#[tokio::test]
async fn a_base_branch_never_fetched_before_is_fetched() {
    let f = Fixture::new();
    f.push_ref("refs/heads/feat/mobile", "mobile");
    let sha = f.push_pr(7, "one");
    let mut pr = answer_into(7, &sha, "feat/mobile");
    pr["is_fork"] = json!(true);
    let out = f.create(&Host::with([pr]), 7).await.unwrap();
    assert_eq!(out.is_fork, Some(true));
    assert_eq!(seen(&out).0, "one");
    assert!(
        out.prompt("R", None)
            .unwrap()
            .ends_with("The diff against the base branch: `git diff origin/feat/mobile...HEAD`")
    );
    assert_eq!(git_out(&f.clone_dir(), &["branch", "--list", "feat/*"]), "");
}

#[tokio::test]
async fn a_failed_base_fetch_still_starts_the_review() {
    let f = Fixture::new();
    let sha = f.push_pr(7, "one");
    // Known here, gone from the remote.
    git_out(
        &f.clone_dir(),
        &["update-ref", "refs/remotes/origin/old", "main"],
    );
    let out = f
        .create(&Host::with([answer_into(7, &sha, "old")]), 7)
        .await
        .unwrap();
    assert_eq!(out.outcome, ReviewOutcome::Created);
    assert!(out.base_diff.as_ref().unwrap().stale);
    let prompt = out.prompt("R", None).unwrap();
    assert!(prompt.contains("could not be updated"), "{prompt}");

    // Never here either: no command that can't run.
    let out = f
        .create(&Host::with([answer_into(7, &sha, "gone")]), 7)
        .await
        .unwrap();
    assert_eq!(out.outcome, ReviewOutcome::Refreshed);
    assert_eq!(out.prompt("R", None).unwrap(), "R");
}

#[tokio::test]
async fn a_hostile_base_name_fetches_nothing() {
    let f = Fixture::new();
    let sha = f.push_pr(7, "one");
    f.push_ref("refs/heads/main", "moved");
    let refs = || {
        git_out(
            &f.clone_dir(),
            &["for-each-ref", "refs/heads/main", "refs/remotes"],
        )
    };
    let before = refs();
    for base in [
        "main:refs/heads/main",
        "HEAD",
        "head",
        "--upload-pack=touch",
        "main --stat",
        "main;id",
        "../../heads/main",
        "*",
        "",
    ] {
        let host = Host::with([answer_into(7, &sha, base)]);
        let out = f.create(&host, 7).await.unwrap();
        assert_eq!(out.base_diff, None, "{base:?}");
        assert_eq!(refs(), before, "{base:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_reviews_with_one_base_start_together() {
    let f = Fixture::new();
    for round in 0..3 {
        f.push_ref("refs/heads/main", &format!("other {round}"));
        let shas: Vec<String> = (7..10)
            .map(|n| f.push_pr(n, &format!("{round} for {n}")))
            .collect();
        let hosts: Vec<Host> = (7..10)
            .zip(&shas)
            .map(|(n, sha)| Host::with([answer(n, sha)]))
            .collect();
        let outs = tokio::join!(
            f.create(&hosts[0], 7),
            f.create(&hosts[1], 8),
            f.create(&hosts[2], 9),
        );
        for (out, sha) in [outs.0, outs.1, outs.2].into_iter().zip(&shas) {
            let out = out.unwrap();
            assert_eq!(out.head_sha.as_ref(), Some(sha));
            assert!(!out.base_diff.as_ref().unwrap().stale, "round {round}");
            assert!(!seen(&out).0.contains("other"));
        }
    }
}

/// The author updated the pull request from its base branch, with a conflict,
/// between two reviews. Others' commits are not part of the second one.
#[tokio::test]
async fn a_re_review_leaves_out_what_a_merge_of_the_base_brought_in() {
    let f = Fixture::new();
    let author = f.dir.path().join("author");
    let commit = |file: &str, text: &str| {
        std::fs::write(author.join(file), text).unwrap();
        git_out(&author, &["add", "-A"]);
        git_out(&author, &["commit", "-m", text]);
    };
    let push = || {
        git_out(&author, &["push", "origin", "HEAD:refs/pull/7/head"]);
        git_out(&author, &["rev-parse", "HEAD"])
    };
    git_out(&author, &["checkout", "-b", "pr"]);
    commit("shared.txt", "pr1");
    let reviewed = push();
    let out = f
        .create(&Host::with([answer(7, &reviewed)]), 7)
        .await
        .unwrap();
    f.db().mark_reviewed(&out.workspace.id, &reviewed).unwrap();

    git_out(&author, &["checkout", "main"]);
    commit("shared.txt", "other");
    commit("other.txt", "other2");
    git_out(&author, &["push", "origin", "main"]);
    git_out(&author, &["checkout", "pr"]);
    let conflict = crate::process::std_command("git")
        .args(["merge", "main"])
        .current_dir(&author)
        .output()
        .unwrap();
    assert!(!conflict.status.success());
    commit("shared.txt", "resolved");
    let merge = git_out(&author, &["rev-parse", "HEAD"]);
    commit("pr2.txt", "pr2");
    let head = push();

    let out = f.create(&Host::with([answer(7, &head)]), 7).await.unwrap();
    let run = |command: &str| {
        assert!(
            crate::permissions::is_review_read_command(command),
            "{command}"
        );
        let args: Vec<&str> = command.split(' ').skip(1).collect();
        git_out(Path::new(&out.worktree_path), &args)
    };
    let prompt = out.prompt("R", None).unwrap();
    let shown = run(prompt.split('`').nth(1).expect("a command"));
    assert!(shown.contains("+pr2"), "{shown}");
    for not_new in ["other", "resolved", "+pr1"] {
        assert!(!shown.contains(not_new), "{not_new}: {shown}");
    }

    // What the rules say about the merge itself.
    let range = format!("{reviewed}..{head}");
    let merges = run(&format!(
        "git log --oneline --first-parent --merges {range}"
    ));
    assert_eq!(merges.lines().count(), 1, "{merges}");
    let resolved = run(&format!("git show {merge}"));
    assert!(resolved.contains("++resolved") && !resolved.contains("other2"));
    let brought = run(&format!("git log -p --no-merges {merge}~1..{merge}"));
    assert!(brought.contains("+other2") && !brought.contains("+pr1"));
}

/// Another window is at work on the same review: this one waits, and then does
/// not take the files back to the commit it had looked up before.
#[tokio::test]
async fn a_refresh_to_the_same_head_waits_for_another_window_and_sees_its_change() {
    let f = Fixture::new();
    let one = f.push_pr(7, "one");
    let host = Host::with([answer(7, &one)]);
    let out = f.create(&host, 7).await.unwrap();
    let worktree = Path::new(&out.worktree_path);
    let two = f.push_ref("refs/heads/two", "two");
    git_out(worktree, &["fetch", "origin", "refs/heads/two"]);

    let db_path = f.dir.path().join("claudette.db");
    let other = crate::code_trust::in_use::replacing(&db_path, worktree)
        .await
        .unwrap();
    let mut refresh = Box::pin(f.create(&host, 7));
    let early = std::time::Duration::from_secs(3);
    assert!(tokio::time::timeout(early, &mut refresh).await.is_err());
    git_out(worktree, &["reset", "--hard", &two]);
    drop(other);
    let error = refresh.await.unwrap_err().to_string();
    assert!(error.contains("changed in the meantime"), "{error}");
    assert_eq!(git_out(worktree, &["rev-parse", "HEAD"]), two);
}

/// Restoring a checkpoint there never asks for a permission.
#[tokio::test]
async fn a_review_of_the_repositorys_own_code_is_known_to_need_no_permission() {
    let f = Fixture::new();
    for (number, is_fork, recorded) in [(7, false, true), (8, true, false)] {
        let sha = f.push_pr(number, &number.to_string());
        let host = Host::with([from_fork(number, &sha, Some(json!(is_fork)))]);
        let out = f.create(&host, number).await.unwrap();
        let key = format!("code_allowed_at:{}", out.workspace.id);
        let stored = f.db().get_app_setting(&key).unwrap();
        assert_eq!(stored, recorded.then(String::new));
    }
}
