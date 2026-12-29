use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use super::*;
use crate::db::test_support::{make_repo, make_workspace};
use crate::scm::types::CiCheckStatus;

// --- Throwaway git repos -------------------------------------------------

fn git(dir: &Path, args: &[&str]) -> String {
    let out = crate::process::std_command("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Tester",
            "-c",
            "user.email=t@example.test",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn write(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
}

/// `main` with one commit, then a `feature` branch (checked out) that
/// adds three lines in one commit and changes one line plus a binary file
/// in the next, while `main` moves on.
fn repo_with_feature_branch(dir: &Path) -> String {
    git(dir, &["init", "-q", "-b", "main"]);
    write(dir, "a.txt", "one\n");
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "base"]);
    let base = git(dir, &["rev-parse", "HEAD"]);
    git(dir, &["checkout", "-q", "-b", "feature"]);
    write(dir, "b.txt", "1\n2\n3\n");
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "add b"]);
    write(dir, "b.txt", "1\nTWO\n3\n");
    std::fs::write(dir.join("img.bin"), [0u8, 159, 146, 150, 0, 1]).unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "change b; add image"]);
    // Base moves on: its commits are not the workspace's.
    git(dir, &["checkout", "-q", "main"]);
    write(dir, "c.txt", "main only\n");
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "main moves on"]);
    git(dir, &["checkout", "-q", "feature"]);
    base
}

fn db_with_workspace(repo_dir: &Path) -> Database {
    let db = Database::open_in_memory().unwrap();
    let path = repo_dir.to_string_lossy().into_owned();
    let mut repo = make_repo("r1", &path, "repo");
    repo.base_branch = Some("main".into());
    db.insert_repository(&repo).unwrap();
    let mut ws = make_workspace("w1", "r1", "feature");
    ws.worktree_path = Some(path);
    db.insert_workspace(&ws).unwrap();
    db
}

#[tokio::test]
async fn commits_are_listed_against_the_base_with_their_churn() {
    let dir = tempfile::tempdir().unwrap();
    let base = repo_with_feature_branch(dir.path());
    let db = db_with_workspace(dir.path());

    let out = workspace_commits(&db, "w1", DEFAULT_COMMIT_LIMIT)
        .await
        .unwrap();

    assert_eq!(out.merge_base, base);
    assert!(!out.truncated);
    let summary: Vec<(&str, u64, u64, u32)> = out
        .commits
        .iter()
        .map(|c| {
            (
                c.subject.as_str(),
                c.additions,
                c.deletions,
                c.files_changed,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [("change b; add image", 1, 1, 2), ("add b", 3, 0, 1)],
        "newest first, base's own commits excluded"
    );
    let newest = &out.commits[0];
    assert_eq!(newest.author, "Tester");
    assert_eq!(newest.hash, git(dir.path(), &["rev-parse", "HEAD"]));
    assert!(newest.hash.starts_with(&newest.short_hash));
    assert!(newest.date.contains('T'), "RFC 3339: {}", newest.date);
}

#[tokio::test]
async fn the_commit_list_is_capped_by_limit_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    repo_with_feature_branch(dir.path());
    let db = db_with_workspace(dir.path());

    let out = workspace_commits(&db, "w1", 1).await.unwrap();

    assert_eq!(out.commits.len(), 1);
    assert_eq!(out.commits[0].subject, "change b; add image");
    assert!(out.truncated);
}

#[tokio::test]
async fn an_unknown_workspace_has_no_commits_to_list() {
    let db = Database::open_in_memory().unwrap();
    let err = workspace_commits(&db, "nope", 10).await.unwrap_err();
    assert!(matches!(err, OpsError::NotFound(_)), "{err:?}");
}

#[test]
fn commit_limit_defaults_and_is_bounded() {
    assert_eq!(commit_limit(&json!({})).unwrap(), DEFAULT_COMMIT_LIMIT);
    assert_eq!(commit_limit(&json!({"limit": 5})).unwrap(), 5);
    for bad in [json!(0), json!(501), json!(-1), json!("10"), json!(1.5)] {
        assert!(commit_limit(&json!({"limit": bad})).is_err(), "{bad}");
    }
}

// --- Churn -----------------------------------------------------------------

#[test]
fn churn_for_many_workspaces_comes_back_in_order_from_their_commits() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("db.sqlite");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&make_repo("r1", "/tmp/r1", "repo"))
        .unwrap();
    for ws in ["wa", "wb"] {
        db.insert_workspace(&make_workspace(ws, "r1", ws)).unwrap();
    }
    let commit = |hash: &str, add: i64, del: i64| crate::model::AgentCommit {
        commit_hash: hash.into(),
        workspace_id: None,
        repository_id: "r1".into(),
        session_id: None,
        additions: add,
        deletions: del,
        files_changed: 1,
        committed_at: "2026-12-09T00:00:00Z".into(),
    };
    db.insert_agent_commits_batch("wa", "r1", None, &[commit("a1", 10, 2), commit("a2", 5, 1)])
        .unwrap();
    db.insert_agent_commits_batch("wb", "r1", None, &[commit("b1", 7, 7)])
        .unwrap();

    let ids =
        churn_workspace_ids(&json!({"workspace_ids": ["wb", "wa", "wb", "missing"]})).unwrap();
    let rows = workspace_churn(&db_path, &ids).unwrap();

    let row = |id: &str, additions, deletions, commits| WorkspaceChurn {
        workspace_id: id.into(),
        additions,
        deletions,
        commits,
    };
    assert_eq!(
        rows,
        [
            row("wb", 7, 7, 1),
            row("wa", 15, 3, 2),
            row("missing", 0, 0, 0)
        ]
    );
    // Only churn fields go over the wire (no token totals).
    let wire = serde_json::to_value(&rows[0]).unwrap();
    let mut keys: Vec<&str> = wire
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["additions", "commits", "deletions", "workspace_id"]);
}

#[test]
fn churn_needs_a_bounded_list_of_ids() {
    let too_many: Vec<String> = (0..=MAX_CHURN_WORKSPACES).map(|i| i.to_string()).collect();
    for bad in [
        json!({}),
        json!({"workspace_ids": []}),
        json!({"workspace_ids": "wa"}),
        json!({"workspace_ids": [1]}),
        json!({"workspace_ids": [""]}),
        json!({"workspace_ids": too_many}),
    ] {
        assert!(churn_workspace_ids(&bad).is_err(), "{bad}");
    }
}

// --- PR status ---------------------------------------------------------------

fn pr(number: u64, state: PrState) -> PullRequest {
    PullRequest {
        number,
        title: "t".into(),
        state,
        url: format!("https://example.test/pull/{number}"),
        author: "a".into(),
        branch: "claudette/feature".into(),
        base: "main".into(),
        draft: false,
        ci_status: None,
        ..Default::default()
    }
}

fn check(name: &str, status: CiCheckStatus) -> CiCheck {
    CiCheck {
        name: name.into(),
        status,
        url: None,
        started_at: None,
    }
}

#[test]
fn pr_status_carries_an_overall_check_status() {
    let failing = PrStatus::new(
        "w1".into(),
        Some("scm-github".into()),
        Some(pr(4, PrState::Open)),
        vec![
            check("lint", CiCheckStatus::Success),
            check("test", CiCheckStatus::Failure),
        ],
        None,
    );
    assert_eq!(failing.ci_status, Some(CiOverallStatus::Failure));
    let wire = serde_json::to_value(&failing).unwrap();
    assert_eq!(wire["pull_request"]["number"], 4);
    assert_eq!(wire["pull_request"]["state"], "open");
    assert_eq!(wire["ci_status"], "failure");
    assert_eq!(wire["checks"][1]["status"], "failure");

    let mut rolled_up = pr(5, PrState::Open);
    rolled_up.ci_status = Some(CiOverallStatus::Pending);
    let no_checks = PrStatus::new("w1".into(), None, Some(rolled_up), vec![], None);
    assert_eq!(no_checks.ci_status, Some(CiOverallStatus::Pending));

    let nothing = PrStatus::new("w1".into(), None, None, vec![], None);
    assert_eq!(nothing.ci_status, None);
}

// --- Creating a pull request ------------------------------------------------

#[test]
fn every_pull_request_field_is_required_and_checked() {
    let ok = json!({"title": " Add x ", "body": "", "base": "main", "draft": false});
    assert_eq!(
        new_pull_request(&ok).unwrap(),
        NewPullRequest {
            title: "Add x".into(),
            body: String::new(),
            base: "main".into(),
            draft: false,
        }
    );
    for key in ["title", "body", "base", "draft"] {
        let mut missing = ok.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(new_pull_request(&missing).is_err(), "{key} missing");
    }
    for (key, bad) in [
        ("title", json!("   ")),
        ("title", json!("x".repeat(257))),
        ("body", json!("x".repeat(65_537))),
        ("base", json!("--force")),
        ("base", json!("main branch")),
        ("base", json!("")),
        ("base", json!("main\u{7}")),
        ("base", json!("main\u{0}x")),
        ("base", json!("b".repeat(256))),
        ("draft", json!("true")),
    ] {
        let mut v = ok.clone();
        v[key] = bad;
        assert!(new_pull_request(&v).is_err(), "{key} accepted: {}", v[key]);
    }
}

#[test]
fn a_lookup_error_means_could_not_tell_unless_an_open_pr_is_known() {
    assert_eq!(
        pr_lookup(Some(pr(1, PrState::Draft)), Some("boom".into()))
            .unwrap()
            .map(|p| p.number),
        Some(1)
    );
    assert!(pr_lookup(None, Some("boom".into())).is_err());
    assert!(pr_lookup(Some(pr(1, PrState::Merged)), Some("boom".into())).is_err());
    assert!(pr_lookup(None, None).unwrap().is_none());
    assert_eq!(
        pr_lookup(Some(pr(2, PrState::Closed)), None)
            .unwrap()
            .map(|p| p.number),
        Some(2)
    );
}

/// A workspace as [`active_workspace`] would vouch for it.
fn active(id: &str) -> ActiveWorkspace {
    ActiveWorkspace { id: id.into() }
}

fn request() -> NewPullRequest {
    NewPullRequest {
        title: "Add x".into(),
        body: "Why".into(),
        base: "main".into(),
        draft: true,
    }
}

/// A host whose provider holds at most one pull request for the branch.
struct FakeHost {
    existing: Mutex<Option<PullRequest>>,
    /// The listing never shows what was created (a lagging provider).
    lagging: bool,
    lookup_fails: bool,
    opened: Mutex<Vec<(String, NewPullRequest)>>,
    lookups: AtomicUsize,
}

impl FakeHost {
    fn new(existing: Option<PullRequest>) -> Self {
        Self {
            existing: Mutex::new(existing),
            lagging: false,
            lookup_fails: false,
            opened: Mutex::new(Vec::new()),
            lookups: AtomicUsize::new(0),
        }
    }

    fn opened(&self) -> Vec<(String, NewPullRequest)> {
        self.opened.lock().unwrap().clone()
    }
}

impl PullRequestHost for FakeHost {
    fn current_pull_request(
        &self,
        _workspace_id: &str,
    ) -> impl Future<Output = Result<Option<PullRequest>, String>> + Send {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        let out = if self.lookup_fails {
            Err("gh: network unreachable".to_string())
        } else {
            Ok(self.existing.lock().unwrap().clone())
        };
        async move {
            tokio::task::yield_now().await;
            out
        }
    }

    fn open_pull_request(
        &self,
        workspace_id: &str,
        request: &NewPullRequest,
    ) -> impl Future<Output = Result<PullRequest, String>> + Send {
        let workspace_id = workspace_id.to_string();
        let request = request.clone();
        async move {
            // Let a racing call reach its lookup while this one is open.
            tokio::time::sleep(Duration::from_millis(20)).await;
            let mut opened = self.opened.lock().unwrap();
            opened.push((workspace_id, request));
            let created = pr(100 + opened.len() as u64, PrState::Draft);
            if !self.lagging {
                *self.existing.lock().unwrap() = Some(created.clone());
            }
            Ok(created)
        }
    }
}

#[tokio::test]
async fn creating_calls_the_host_once_with_the_request() {
    let host = FakeHost::new(None);
    let out = create_pull_request_once(
        &host,
        &PullRequestGates::default(),
        &active("w1"),
        &request(),
    )
    .await
    .unwrap();
    assert!(out.created);
    assert_eq!(out.pull_request.number, 101);
    assert_eq!(host.opened(), [("w1".to_string(), request())]);
}

#[tokio::test]
async fn an_open_pull_request_is_returned_instead_of_opening_another() {
    let host = FakeHost::new(Some(pr(7, PrState::Open)));
    let out = create_pull_request_once(
        &host,
        &PullRequestGates::default(),
        &active("w1"),
        &request(),
    )
    .await
    .unwrap();
    assert!(!out.created);
    assert_eq!(out.pull_request.number, 7);
    assert!(host.opened().is_empty());
}

#[tokio::test]
async fn a_merged_or_closed_pull_request_does_not_block_a_new_one() {
    for state in [PrState::Merged, PrState::Closed] {
        let host = FakeHost::new(Some(pr(7, state)));
        let out = create_pull_request_once(
            &host,
            &PullRequestGates::default(),
            &active("w1"),
            &request(),
        )
        .await
        .unwrap();
        assert!(out.created);
        assert_eq!(host.opened().len(), 1);
    }
}

#[tokio::test]
async fn nothing_is_opened_when_the_lookup_fails() {
    let mut host = FakeHost::new(None);
    host.lookup_fails = true;
    let err = create_pull_request_once(
        &host,
        &PullRequestGates::default(),
        &active("w1"),
        &request(),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("none was opened"), "{err}");
    assert!(host.opened().is_empty());
}

/// A phone that retries after a reconnect, while the first call is still
/// running: the provider is asked to open exactly one pull request.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_creates_for_one_workspace_open_exactly_one() {
    let host = FakeHost::new(None);
    let gates = PullRequestGates::default();
    let req = request();
    let w1 = active("w1");
    let (a, b) = tokio::join!(
        create_pull_request_once(&host, &gates, &w1, &req),
        create_pull_request_once(&host, &gates, &w1, &req),
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(host.opened().len(), 1);
    assert_eq!(a.pull_request.number, b.pull_request.number);
    assert_eq!(
        [a.created, b.created].iter().filter(|c| **c).count(),
        1,
        "one call opened it, the other found it"
    );
}

#[tokio::test]
async fn a_retry_finds_what_was_opened_even_if_the_listing_lags() {
    let mut host = FakeHost::new(None);
    host.lagging = true;
    let gates = PullRequestGates::default();
    let first = create_pull_request_once(&host, &gates, &active("w1"), &request())
        .await
        .unwrap();
    let retry = create_pull_request_once(&host, &gates, &active("w1"), &request())
        .await
        .unwrap();
    assert!(first.created && !retry.created);
    assert_eq!(retry.pull_request.number, first.pull_request.number);
    assert_eq!(host.opened().len(), 1);

    // Once the listing shows that pull request closed, a new one may open.
    *host.existing.lock().unwrap() = Some(pr(first.pull_request.number, PrState::Closed));
    let again = create_pull_request_once(&host, &gates, &active("w1"), &request())
        .await
        .unwrap();
    assert!(again.created);
    assert_eq!(host.opened().len(), 2);
}

#[tokio::test]
async fn gates_are_per_workspace() {
    let host = FakeHost::new(None);
    let gates = PullRequestGates::default();
    let held = gates.gate("w1");
    let _w1 = held.lock().await;
    // w2 is not held up by w1's gate.
    tokio::time::timeout(
        Duration::from_secs(5),
        create_pull_request_once(&host, &gates, &active("w2"), &request()),
    )
    .await
    .expect("w2 not blocked by w1")
    .unwrap();
}

#[tokio::test]
async fn the_remembered_pull_request_is_forgotten_after_the_window() {
    let mut host = FakeHost::new(None);
    host.lagging = true;
    let gates = PullRequestGates::default();
    create_pull_request_once(&host, &gates, &active("w1"), &request())
        .await
        .unwrap();
    // Age the memory past the window.
    {
        let gate = gates.gate("w1");
        let mut last = gate.lock().await;
        last.as_mut().unwrap().at = Instant::now() - REMEMBER_CREATED - Duration::from_secs(1);
    }
    let again = create_pull_request_once(&host, &gates, &active("w1"), &request())
        .await
        .unwrap();
    assert!(
        again.created,
        "an old memory no longer stands in for the listing"
    );
    assert_eq!(host.opened().len(), 2);
}

/// An archived workspace has no worktree; the desktop's flow would run the
/// provider in the repository's main checkout, on another branch.
#[test]
fn only_an_active_workspace_with_a_worktree_may_get_a_pull_request() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_in_memory().unwrap();
    db.insert_repository(&make_repo("r1", "/tmp/r1", "repo"))
        .unwrap();
    let mut live = make_workspace("live", "r1", "live");
    live.worktree_path = Some(dir.path().to_string_lossy().into_owned());
    db.insert_workspace(&live).unwrap();
    let mut archived = make_workspace("archived", "r1", "archived");
    archived.status = crate::model::WorkspaceStatus::Archived;
    // Even with a directory on disk, an archived workspace is refused.
    archived.worktree_path = live.worktree_path.clone();
    db.insert_workspace(&archived).unwrap();
    let mut gone = make_workspace("gone", "r1", "gone");
    gone.worktree_path = Some(dir.path().join("deleted").to_string_lossy().into_owned());
    db.insert_workspace(&gone).unwrap();
    // Active, but its worktree column was cleared.
    db.insert_workspace(&make_workspace("bare", "r1", "bare"))
        .unwrap();

    assert_eq!(active_workspace(&db, "live").unwrap().id(), "live");
    for id in ["archived", "gone", "bare"] {
        assert!(
            matches!(active_workspace(&db, id), Err(OpsError::Validation(_))),
            "{id}"
        );
    }
    assert!(matches!(
        active_workspace(&db, "nope"),
        Err(OpsError::NotFound(_))
    ));
}

// --- Who may call ------------------------------------------------------------

mod access {
    use std::sync::Arc;

    use super::*;
    use crate::remote_access::scope::{Scope, ScopeEnv, filter_result};
    use crate::remote_access::{AccessDenied, CallerContext, Role, authorize, authorize_scoped};

    const METHODS: [&str; 4] = [
        "list_workspace_commits",
        "get_workspace_churn",
        "get_pr_status",
        "create_pull_request",
    ];

    fn paired(role: Role) -> CallerContext {
        CallerContext::paired_session("s", "phone", role)
    }

    fn guest_of(workspace: &str) -> CallerContext {
        let scope = Scope::Granted {
            workspaces: BTreeSet::from([workspace.to_string()]),
            repositories: BTreeSet::new(),
        };
        CallerContext::relay_session("s", "Kim", Role::Owner, Arc::new(scope), "dev", "acct")
    }

    fn two_workspaces() -> Database {
        let db = Database::open_in_memory().unwrap();
        for (ws, repo) in [("wa", "ra"), ("wb", "rb")] {
            db.insert_repository(&make_repo(repo, &format!("/tmp/{repo}"), repo))
                .unwrap();
            db.insert_workspace(&make_workspace(ws, repo, ws)).unwrap();
        }
        db
    }

    fn no_pty(_: u64) -> bool {
        false
    }

    #[test]
    fn opening_a_pull_request_needs_operator() {
        for role in [Role::Viewer, Role::Collaborator, Role::Approver] {
            let err = authorize(&paired(role), "create_pull_request", json!({})).unwrap_err();
            assert!(
                matches!(
                    err,
                    AccessDenied::RoleTooLow {
                        required: Role::Operator,
                        ..
                    }
                ),
                "{role:?}: {err:?}"
            );
        }
        assert!(authorize(&paired(Role::Operator), "create_pull_request", json!({})).is_ok());
    }

    #[test]
    fn a_viewer_may_read_commits_churn_and_pr_status() {
        for m in &METHODS[..3] {
            assert!(
                authorize(&paired(Role::Viewer), m, json!({})).is_ok(),
                "{m}"
            );
        }
    }

    #[test]
    fn a_guest_cannot_read_or_open_a_pr_for_another_workspace() {
        let db = two_workspaces();
        let env = ScopeEnv {
            db: &db,
            owns_pty: &no_pty,
        };
        for m in [
            "list_workspace_commits",
            "get_pr_status",
            "create_pull_request",
        ] {
            for params in [
                json!({"workspace_id": "wb"}),
                json!({"workspace_id": "does-not-exist"}),
                // A second spelling cannot smuggle B past a check of A.
                json!({"workspace_id": "wa", "workspaceId": "wb"}),
                json!({}),
            ] {
                let err = authorize_scoped(&guest_of("wa"), m, params.clone(), &env);
                assert!(
                    matches!(err, Err(AccessDenied::NotGranted { .. })),
                    "{m} {params}: {err:?}"
                );
            }
            assert!(
                authorize_scoped(&guest_of("wa"), m, json!({"workspace_id": "wa"}), &env).is_ok(),
                "{m}"
            );
        }
    }

    #[test]
    fn a_guest_sees_churn_only_for_its_workspaces() {
        let db = two_workspaces();
        let rows = json!([
            {"workspace_id": "wa", "additions": 1, "deletions": 0, "commits": 1},
            {"workspace_id": "wb", "additions": 9, "deletions": 9, "commits": 9},
        ]);
        let guest = guest_of("wa");
        let filtered = filter_result(&guest.scope, &db, "get_workspace_churn", rows.clone());
        assert_eq!(filtered, json!([rows[0]]));
        assert_eq!(
            filter_result(&Scope::Machine, &db, "get_workspace_churn", rows.clone()),
            rows
        );
    }
}
