//! Pure SCM helpers, the poller's decisions, and the SQLite seeds.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use claudette::db::{Database, ScmStatusCacheRow};
use claudette::model::{Workspace, WorkspaceStatus};
use claudette::plugin_runtime::PluginError;
use claudette::scm::auto_archive::ObservedPr;
use claudette::scm::types::{
    CiCheck, CiCheckStatus, CiFailureLog, CiOverallStatus, IssueScope, PrState, PullRequest,
    PullRequestScope,
};

use super::super::scm_poll::{
    archive_verdict, due, load_settings, parse_cooldown, pollable, tier_interval,
};
use super::*;
use crate::state::tests_support::{repository, workspace};
use crate::views::pr_banner::CheckStatus;

fn pr(branch: &str, number: u64, state: PrState) -> PullRequest {
    PullRequest {
        number,
        title: format!("PR {number}"),
        state,
        url: format!("https://example.com/pr/{number}"),
        author: "me".into(),
        branch: branch.into(),
        base: "main".into(),
        draft: false,
        ci_status: None,
        merged_at: None,
        ..Default::default()
    }
}

fn check(name: &str, status: CiCheckStatus) -> CiCheck {
    CiCheck {
        name: name.into(),
        status,
        url: Some(format!("https://ci/{name}")),
        started_at: None,
    }
}

fn entry(pr: Option<PullRequest>, checks: Vec<CiCheck>) -> CacheEntry {
    CacheEntry {
        pull_request: pr,
        ci_checks: checks,
        last_fetched: Instant::now(),
        error: None,
        head_sha: None,
    }
}

fn err() -> PluginError {
    PluginError::Timeout
}

#[test]
fn merge_keeps_prior_pr_and_ci_when_the_pr_list_fails() {
    let prev = entry(
        Some(pr("feat", 7, PrState::Open)),
        vec![check("build", CiCheckStatus::Success)],
    );
    // When PR listing fails, CI fetch is skipped (`None`) — cached CI checks
    // must be preserved rather than overwritten with an empty list.
    let out = merge_results(Err(err()), None, "feat", Some(&prev));
    assert_eq!(out.pull_request.map(|p| p.number), Some(7));
    assert_eq!(out.ci_checks.len(), 1);
    assert!(out.error.is_some());
    assert!(!out.should_persist);
}

#[test]
fn merge_keeps_prior_checks_when_ci_fails_and_skips_double_failures() {
    let prev = entry(
        Some(pr("feat", 7, PrState::Open)),
        vec![check("build", CiCheckStatus::Success)],
    );
    let prs = serde_json::to_value(vec![pr("feat", 7, PrState::Open)]).unwrap();
    let out = merge_results(Ok(prs), Some(Err(err())), "feat", Some(&prev));
    assert_eq!(out.ci_checks.len(), 1);
    let both = merge_results(Err(err()), Some(Err(err())), "feat", Some(&prev));
    assert!(!both.should_persist);
    // No prior entry: nothing to clobber, so the error row is written.
    assert!(merge_results(Err(err()), Some(Err(err())), "feat", None).should_persist);
}

#[test]
fn merge_ignores_prs_for_other_branches_and_clears_on_success() {
    let prev = entry(Some(pr("feat", 7, PrState::Open)), vec![]);
    let prs = serde_json::to_value(vec![pr("other", 9, PrState::Open)]).unwrap();
    let out = merge_results(Ok(prs), None, "feat", Some(&prev));
    assert!(out.pull_request.is_none());
    assert!(out.ci_checks.is_empty());
    assert!(out.error.is_none());
}

#[test]
fn no_pr_entries_use_the_long_ttl_until_head_moves() {
    let mut e = entry(None, vec![]);
    e.last_fetched = Instant::now() - Duration::from_secs(60);
    e.head_sha = Some("abc".into());
    assert!(entry_fresh(&e, POLL_TTL, Some("abc")));
    assert!(!entry_fresh(&e, POLL_TTL, Some("def")));
    let mut with_pr = entry(Some(pr("feat", 1, PrState::Open)), vec![]);
    with_pr.last_fetched = Instant::now() - Duration::from_secs(60);
    assert!(!entry_fresh(&with_pr, POLL_TTL, None));
    assert!(entry_fresh(&with_pr, Duration::from_secs(120), None));
    assert!(!entry_fresh(
        &entry(Some(pr("f", 1, PrState::Open)), vec![]),
        Duration::ZERO,
        None
    ));
}

#[test]
fn summary_maps_state_ci_and_checks() {
    let mut p = pr("feat", 12, PrState::Merged);
    p.ci_status = Some(CiOverallStatus::Failure);
    let s = summary_of(&p, &[check("lint", CiCheckStatus::Skipped)]);
    assert_eq!(s.number, Some(12));
    assert_eq!(s.state.as_deref(), Some("merged"));
    assert_eq!(s.ci_status.as_deref(), Some("failure"));
    assert_eq!(s.checks[0].status, CheckStatus::Skipped);
    assert!(!mergeable(&s));
    let open = summary_of(&pr("feat", 3, PrState::Open), &[]);
    assert!(mergeable(&open));
    let mut draft = open.clone();
    draft.draft = true;
    assert!(!mergeable(&draft));
}

#[test]
fn list_keys_and_args() {
    assert_eq!(
        ListKind::Issues(IssueScope::Assigned).cache_key(),
        "issues:assigned"
    );
    assert_eq!(
        ListKind::Prs(PullRequestScope::ReviewRequested).cache_key(),
        "pull_requests:review_requested"
    );
    let (op, args) = list_args(ListKind::Issues(IssueScope::Open));
    assert_eq!(op, "list_issues");
    assert_eq!(args["state"], "open");
    assert_eq!(args["limit"], 50);
    let (op, args) = list_args(ListKind::Prs(PullRequestScope::Mine));
    assert_eq!(op, "list_pull_requests");
    assert_eq!(args["scope"], "mine");
}

#[tokio::test]
async fn provider_list_output_parses_tolerantly() {
    let raw = serde_json::json!([
        {"number": 4, "title": "Crash on start", "url": "u4", "state": "open", "author": "a",
         "labels": [{"name": "bug", "color": "ff0000"}], "comment_count": 2,
         "created_at": "2026-12-01T00:00:00Z", "updated_at": "2026-12-02T00:00:00Z"},
        {"number": "not a number"},
    ]);
    let lists = RepoScmListsCache::new();
    let key = ("r".to_string(), "issues:open".to_string());
    let e = build_repo_list_entry(Ok(raw), Some("scm-github".into()), 50, &key, &lists).await;
    let p = payload_of(ListKind::Issues(IssueScope::Open), &e, false);
    assert_eq!(p.issues.len(), 1);
    assert_eq!(p.issues[0].labels[0].name, "bug");
    assert_eq!(p.provider.as_deref(), Some("scm-github"));

    let prs = serde_json::to_value(vec![pr("feat", 8, PrState::Open)]).unwrap();
    // As long as the limit: the notice must show.
    let e = build_repo_list_entry(Ok(prs), None, 1, &key, &lists).await;
    let p = payload_of(ListKind::Prs(PullRequestScope::Open), &e, true);
    assert_eq!(p.pull_requests[0].number, 8);
    assert!(p.stale && p.hit_limit);
    assert!(p.fetched_at.is_some());
}

#[tokio::test]
async fn list_entry_distinguishes_unsupported_from_transient_errors() {
    let lists = RepoScmListsCache::new();
    let key = ("r".to_string(), "issues:open".to_string());
    let unsupported = build_repo_list_entry(
        Err(PluginError::OperationNotSupported("list_issues".into())),
        None,
        50,
        &key,
        &lists,
    )
    .await;
    assert!(unsupported.unsupported);
    assert!(unsupported.error.is_none());
    let prev = build_repo_list_entry(Ok(serde_json::json!([1, 2])), None, 50, &key, &lists).await;
    lists.entries.write().await.insert(key.clone(), prev);
    let failed = build_repo_list_entry(Err(err()), None, 50, &key, &lists).await;
    assert_eq!(failed.payload, serde_json::json!([1, 2]));
    assert!(failed.error.is_some());
}

#[test]
fn starter_prompts_and_keys_match_send_to_new_workspace() {
    let mut item = StartItem {
        repo_id: "r".into(),
        kind: ItemKind::Issue,
        number: 42,
        title: "Fix login".into(),
        url: "https://x/42".into(),
        branch: None,
    };
    assert_eq!(
        item.starter_prompt(),
        "Please investigate and address issue #42: Fix login\n\nSource: https://x/42"
    );
    assert_eq!(item.key(), "project-send:r:issue:42:https://x/42");
    item.kind = ItemKind::Pr;
    item.branch = Some("feat/login".into());
    assert_eq!(
        item.starter_prompt(),
        "Please review PR #42 and continue or refactor as needed: Fix login\n\nSource: https://x/42\nBranch: feat/login"
    );
}

#[test]
fn ci_prompt_substitutes_every_variable_and_fences_logs() {
    let checks = [
        check("build", CiCheckStatus::Failure),
        check("lint", CiCheckStatus::Success),
    ];
    let logs = [CiFailureLog {
        check_name: "build".into(),
        log: "a ``` b".into(),
        url: None,
    }];
    let p = pr("feat", 5, PrState::Open);
    let out = format_ci_prompt(
        "{{failed_checks}}|{{all_checks}}|{{failure_logs}}|{{branch}}|{{pr_title}}|{{pr_url}}|{{pr_number}}",
        &checks,
        &logs,
        "feat",
        Some(&p),
    );
    let parts: Vec<&str> = out.split('|').collect();
    assert_eq!(parts[0], "- **build**: failure — https://ci/build");
    assert!(parts[1].contains("**lint**: success"));
    assert!(parts[2].starts_with("### build\n````\n"));
    assert_eq!(
        &parts[3..],
        ["feat", "PR 5", "https://example.com/pr/5", "5"]
    );
    assert!(format_failure_logs(&[]).contains("unavailable"));
    assert!(DEFAULT_CI_AUTO_FIX_PROMPT.contains("{{failed_checks}}"));
}

#[test]
fn ci_auto_fix_fires_only_on_a_transition_outside_the_cooldown() {
    let fail = CiOverallStatus::Failure;
    // First sighting (no previous status) never fires.
    assert!(!ci_should_fire(None, Some(&fail), 300));
    let pending = CiTransition {
        overall_status: Some(CiOverallStatus::Pending),
        last_auto_fix_triggered: None,
        attempts: 0,
    };
    assert!(ci_should_fire(Some(&pending), Some(&fail), 300));
    // Already failing: no re-fire.
    let failing = CiTransition {
        overall_status: Some(fail.clone()),
        last_auto_fix_triggered: None,
        attempts: 0,
    };
    assert!(!ci_should_fire(Some(&failing), Some(&fail), 300));
    // Inside the cooldown.
    let recent = CiTransition {
        overall_status: Some(CiOverallStatus::Success),
        last_auto_fix_triggered: Some(Instant::now()),
        attempts: 0,
    };
    assert!(!ci_should_fire(Some(&recent), Some(&fail), 300));
    // Exhausted attempt budget stops repeated auto-fixes until CI passes.
    let exhausted = CiTransition {
        overall_status: Some(CiOverallStatus::Pending),
        last_auto_fix_triggered: None,
        attempts: MAX_CI_AUTO_FIX_ATTEMPTS,
    };
    assert!(!ci_should_fire(Some(&exhausted), Some(&fail), 300));
    // Status is recorded either way; the stamp & count advance only when handled.
    let now = Instant::now();
    let stamp = now - Duration::from_secs(10);
    let prev_state = CiTransition {
        overall_status: Some(CiOverallStatus::Pending),
        last_auto_fix_triggered: Some(stamp),
        attempts: 1,
    };
    assert_eq!(
        next_ci_state(Some(fail.clone()), Some(&prev_state), false, now),
        CiTransition {
            overall_status: Some(fail.clone()),
            last_auto_fix_triggered: Some(stamp),
            attempts: 1,
        }
    );
    let fired = next_ci_state(Some(fail), Some(&prev_state), true, now);
    assert_eq!(fired.last_auto_fix_triggered, Some(now));
    assert_eq!(fired.attempts, 2);
    // Passing CI resets the attempt budget.
    assert_eq!(
        next_ci_state(Some(CiOverallStatus::Success), Some(&fired), false, now).attempts,
        0
    );
}

#[test]
fn cooldown_is_clamped() {
    assert_eq!(parse_cooldown(None), 300);
    assert_eq!(parse_cooldown(Some("5".into())), 60);
    assert_eq!(parse_cooldown(Some("99999".into())), 3600);
    assert_eq!(parse_cooldown(Some("x".into())), 300);
}

#[test]
fn tiers_and_due_workspaces() {
    let ago = |s: u64| Instant::now() - Duration::from_secs(s);
    let mut act = HashMap::new();
    act.insert("hot".to_string(), ago(60));
    act.insert("warm".to_string(), ago(2 * 3600));
    act.insert("cold".to_string(), ago(2 * 86_400));
    act.insert("old".to_string(), ago(10 * 86_400));
    let secs = |id: &str, f: Option<&str>, r: bool| tier_interval(id, f, r, &act).as_secs();
    assert_eq!(secs("hot", None, false), 30);
    assert_eq!(secs("warm", None, false), 300);
    assert_eq!(secs("cold", None, false), 1800);
    assert_eq!(secs("old", None, false), 3600);
    assert_eq!(secs("unknown", None, false), 3600);
    assert_eq!(secs("old", Some("old"), false), 30);
    assert_eq!(secs("old", None, true), 30);

    let settings = super::super::scm_poll::PollSettings {
        workspaces: vec![("old".into(), "r".into()), ("new".into(), "r".into())],
        ..Default::default()
    };
    let now = Instant::now();
    let mut polled = HashMap::new();
    polled.insert("old".to_string(), now - Duration::from_secs(120));
    // Never-polled is always due; "old" waits out its hour.
    let d = due(&settings, None, &HashSet::new(), &act, &polled, now);
    assert_eq!(d, vec![("new".to_string(), "r".to_string())]);
    let d = due(&settings, Some("old"), &HashSet::new(), &act, &polled, now);
    assert_eq!(d.len(), 2);
}

#[test]
fn sleeping_archived_and_worktreeless_workspaces_are_not_polled() {
    let mut w: Workspace = workspace("a");
    assert!(pollable(&w));
    w.sleeping = true;
    assert!(!pollable(&w));
    let mut w = workspace("b");
    w.status = WorkspaceStatus::Archived;
    assert!(!pollable(&w));
    let mut w = workspace("c");
    w.worktree_path = Some("  ".into());
    assert!(!pollable(&w));
}

fn db_with(workspaces: &[Workspace]) -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("t.db")).unwrap();
    db.insert_repository(&repository("r")).unwrap();
    let mut other = repository("r2");
    other.path = "/tmp/r2".into();
    db.insert_repository(&other).unwrap();
    for w in workspaces {
        db.insert_workspace(w).unwrap();
    }
    (dir, db)
}

#[test]
fn poll_settings_read_global_and_per_repo_keys() {
    let mut a = workspace("a");
    a.branch_name = "a".into();
    let mut b = workspace("b");
    b.repository_id = "r2".into();
    b.branch_name = "b".into();
    let mut asleep = workspace("z");
    asleep.branch_name = "z".into();
    asleep.sleeping = true;
    let (_d, db) = db_with(&[a, b, asleep]);
    db.set_workspace_sleeping("z", true).unwrap();
    db.set_app_setting("archive_on_merge", "true").unwrap();
    db.set_app_setting("repo:r2:archive_on_merge", "false")
        .unwrap();
    db.set_app_setting("repo:r:ci_auto_fix_enabled", "true")
        .unwrap();
    db.set_app_setting("repo:r:ci_auto_fix_prompt", "fix {{branch}}")
        .unwrap();
    db.set_app_setting("ci_auto_fix_cooldown_seconds", "10")
        .unwrap();
    db.set_app_setting("default_model", "sonnet").unwrap();
    db.set_app_setting("default_agent_backend", "codex")
        .unwrap();
    db.set_app_setting("ci_auto_fix_model_provider", "ignored")
        .unwrap();
    let s = load_settings(&db);
    let ids: HashSet<&str> = s.workspaces.iter().map(|(w, _)| w.as_str()).collect();
    assert_eq!(ids, HashSet::from(["a", "b"]));
    assert!(s.archive_on_merge("r"));
    assert!(!s.archive_on_merge("r2"));
    assert!(s.ci_auto_fix("r"));
    assert!(!s.ci_auto_fix("r2"));
    assert_eq!(s.ci_prompt_for("r"), "fix {{branch}}");
    assert_eq!(s.ci_prompt_for("r2"), DEFAULT_CI_AUTO_FIX_PROMPT);
    assert_eq!(s.ci_cooldown, 60);
    // No explicit CI model: the default pair, never the CI provider alone.
    assert_eq!(
        (s.ci_model.as_deref(), s.ci_backend.as_deref()),
        (Some("sonnet"), Some("codex"))
    );
    db.set_app_setting("ci_auto_fix_model", "opus").unwrap();
    let s = load_settings(&db);
    assert_eq!(
        (s.ci_model.as_deref(), s.ci_backend.as_deref()),
        (Some("opus"), Some("ignored"))
    );
}

fn detail_with(pr: Option<PullRequest>) -> Detail {
    Detail {
        workspace_id: "a".into(),
        pull_request: pr,
        ..Detail::default()
    }
}

#[test]
fn archive_only_on_this_workspaces_merge_and_only_when_enabled() {
    let created = "2026-12-10 10:00:00";
    let mut merged = pr("a", 3, PrState::Merged);
    merged.merged_at = Some("2026-12-11T10:00:00Z".into());
    // Setting off: never.
    assert_eq!(
        archive_verdict(false, &detail_with(Some(merged.clone())), created, None),
        None
    );
    // Merged after the workspace existed.
    assert_eq!(
        archive_verdict(true, &detail_with(Some(merged.clone())), created, None),
        Some(3)
    );
    // An open PR never archives.
    assert_eq!(
        archive_verdict(
            true,
            &detail_with(Some(pr("a", 3, PrState::Open))),
            created,
            None
        ),
        None
    );
    // A merge that predates the workspace (adopted branch name): declined…
    let mut old = merged.clone();
    old.merged_at = Some("2026-12-01T00:00:00Z".into());
    assert_eq!(
        archive_verdict(true, &detail_with(Some(old.clone())), created, None),
        None
    );
    // …unless this process watched the same PR go open → merged.
    let seen_open = ObservedPr {
        number: 3,
        state: PrState::Open,
    };
    assert_eq!(
        archive_verdict(true, &detail_with(Some(old)), created, Some(&seen_open)),
        Some(3)
    );
    // No timestamp and no observed transition: unverifiable.
    let mut bare = merged;
    bare.merged_at = None;
    assert_eq!(
        archive_verdict(true, &detail_with(Some(bare)), created, None),
        None
    );
    assert_eq!(
        archive_verdict(true, &detail_with(None), created, None),
        None
    );
}

#[test]
fn archive_is_refused_for_running_factory_workspaces_only() {
    let (_d, db) = db_with(&[workspace("a")]);
    assert!(super::super::scm_poll::archive_allowed(&db, "a"));
    assert!(!super::super::scm_poll::in_running_factory(&db, "a"));
}

#[test]
fn seed_hydrates_the_cache_from_sqlite() {
    let (_d, db) = db_with(&[workspace("a")]);
    let p = pr("main", 9, PrState::Open);
    db.upsert_scm_status_cache(&ScmStatusCacheRow {
        workspace_id: "a".into(),
        repo_id: "r".into(),
        branch_name: "main".into(),
        provider: Some("scm-github".into()),
        pr_json: serde_json::to_string(&Some(p)).ok(),
        ci_json: serde_json::to_string(&[check("build", CiCheckStatus::Pending)]).ok(),
        error: None,
        fetched_at: String::new(),
    })
    .unwrap();
    let sh = Shared::default();
    seed_cache(&db, &sh);
    let cache = sh.cache.lock().unwrap();
    let e = cache.get(&("r".to_string(), "main".to_string())).unwrap();
    assert_eq!(e.pull_request.as_ref().map(|p| p.number), Some(9));
    assert_eq!(e.ci_checks.len(), 1);
    // Anchored stale, so the first poll refetches.
    assert!(!entry_fresh(e, POLL_TTL, None));
}

#[test]
fn fetch_locks_are_shared_per_key_and_pruned() {
    let sh = Shared::default();
    let k = ("r".to_string(), "b".to_string());
    let a = sh.fetch_lock(&k);
    let b = sh.fetch_lock(&k);
    assert!(std::sync::Arc::ptr_eq(&a, &b));
    drop((a, b));
    let _other = sh.fetch_lock(&("r".to_string(), "c".to_string()));
    assert_eq!(sh.fetch_locks.lock().unwrap().len(), 1);
}

#[test]
fn focus_forces_the_next_poll_only_for_the_selected_workspace() {
    let sh = Shared::default();
    let later = Instant::now() + Duration::from_secs(900);
    for id in ["old", "new", "other"] {
        lock(&sh.last_polled).insert(id.into(), later);
    }
    sh.focus_workspace(Some("old"));
    sh.focus_workspace(Some("new"));
    assert_eq!(lock(&sh.focus).as_deref(), Some("new"));
    assert_eq!(lock(&sh.activity).len(), 2);
    assert_eq!(
        *lock(&sh.last_polled),
        HashMap::from([("other".to_string(), later)])
    );
    sh.focus_workspace(None);
    assert_eq!(*lock(&sh.focus), None);
}

#[tokio::test]
async fn branch_probes_follow_git_sleep_and_level_triggered_selection() {
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let cmd = claudette::process::std_command(claudette::git::resolve_git_path_blocking())
            .current_dir(root.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            cmd.status.success(),
            "{}",
            String::from_utf8_lossy(&cmd.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&[
        "-c",
        "user.name=QA",
        "-c",
        "user.email=test@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--allow-empty",
        "-m",
        "start",
    ]);
    let mut row = workspace("w");
    row.worktree_path = Some(root.path().to_string_lossy().into_owned());
    let (dir, db) = db_with(&[row]);
    let (emitter, events) = super::super::Emitter::test_pair();
    let w = Worker {
        db_path: dir.path().join("t.db"),
        emitter,
        running: Default::default(),
        runtime: Default::default(),
    };
    let branch = || db.list_workspaces().unwrap().remove(0).branch_name;
    let batch = || match events.try_recv().unwrap() {
        Event::Scm(update) => match *update {
            ScmUpdate::Branches(Ok(v)) => v,
            v => panic!("unexpected SCM update: {v:?}"),
        },
        _ => panic!("missing branch result"),
    };
    git(&["branch", "-m", "qa/spring"]);
    dispatch(&w, ScmCmd::PollBranches).await;
    assert_eq!(batch(), vec![("w".into(), "qa/spring".into())]);
    assert_eq!(branch(), "qa/spring");
    // The database is already correct, but the view that selected it might not be.
    context(&w, "w").await.unwrap();
    assert!(
        matches!(events.try_recv(),Ok(Event::BranchResolved{branch,..}) if branch=="qa/spring")
    );
    db.set_workspace_sleeping("w", true).unwrap();
    git(&["checkout", "-b", "qa/summer"]);
    dispatch(&w, ScmCmd::PollBranches).await;
    assert!(batch().is_empty());
    assert_eq!(branch(), "qa/spring");
    db.set_workspace_sleeping("w", false).unwrap();
    context(&w, "w").await.unwrap();
    assert!(
        matches!(events.try_recv(),Ok(Event::BranchResolved{branch,..}) if branch=="qa/summer")
    );
    assert_eq!(branch(), "qa/summer");
    let target = Detail {
        workspace_id: "w".into(),
        branch: "qa/summer".into(),
        ..Default::default()
    };
    assert!(super::super::scm_poll::still_on_branch(&w, &target).await);
    git(&["checkout", "--detach"]);
    assert!(!super::super::scm_poll::still_on_branch(&w, &target).await);
    dispatch(&w, ScmCmd::PollBranches).await;
    assert!(batch().is_empty());
    assert_eq!(branch(), "qa/summer");
    db.update_workspace_status("w", &WorkspaceStatus::Archived, None)
        .unwrap();
    assert!(context(&w, "w").await.is_err());
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn provider_overrides_round_trip_and_reset_to_remote_detection() {
    use crate::backend::settings::system::plugins;
    use claudette::plugin_runtime::manifest::PluginKind;
    let (dir, db) = db_with(&[]);
    let root = dir.path().join("scratch");
    std::fs::create_dir(&root).unwrap();
    let mut repo = repository("r");
    repo.path = root.to_string_lossy().into_owned();
    let git = |args: &[&str]| {
        let status = claudette::process::std_command(claudette::git::resolve_git_path_blocking())
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "{}",
            String::from_utf8_lossy(&status.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://example.invalid/project.git",
    ]);
    let path = dir.path().join("plugins");
    std::fs::create_dir(&path).unwrap();
    assert!(plugins::reseed(&path).is_empty());
    let registry = plugins::registry_for(&path, &db);
    let providers: Vec<_> = plugins::list(&registry)
        .into_iter()
        .filter(|p| p.kind == PluginKind::Scm)
        .map(|p| p.name)
        .collect();
    assert_eq!(providers, ["github", "gitlab"]);
    let (emitter, _) = super::super::Emitter::test_pair();
    let w = Worker {
        db_path: dir.path().join("t.db"),
        emitter,
        running: Default::default(),
        runtime: Default::default(),
    };
    for value in ["github", "gitlab", ""] {
        super::super::data::save_setting(&w, "repo:r:scm_provider".into(), value.into()).await;
        let manual = provider_override(&db, "r");
        let expected = (!value.is_empty()).then_some(value);
        assert_eq!(manual.as_deref(), expected);
        assert_eq!(
            resolve_provider(manual.as_deref(), &repo, &registry)
                .await
                .unwrap()
                .as_deref(),
            expected
        );
        assert_eq!(provider_override(&db, "r2"), None);
    }
}

/// A review workspace's status is its pull request's, found by number: no
/// pull request has the workspace's own branch.
#[test]
fn a_review_workspace_finds_its_pull_request_by_number() {
    use super::super::scm_model::{found_by, pr_lookup};
    let (op, args) = pr_lookup(Some(7), "review-7");
    assert_eq!(
        (op, args),
        ("get_pull_request", serde_json::json!({ "number": 7 }))
    );
    let pr = serde_json::json!({
        "number": 7, "branch": "their-branch", "merged_at": "2026-12-22T10:00:00Z",
    });
    let (prs, branch, ci_args) = found_by(Some(7), Ok(pr), "review-7");
    assert_eq!(branch, "their-branch");
    let prs = prs.unwrap();
    // What archive-on-merge reads.
    assert_eq!(prs[0]["merged_at"], "2026-12-22T10:00:00Z");
    assert_eq!(
        ci_args,
        serde_json::json!({ "number": 7, "branch": "their-branch" })
    );
    // A failed lookup is an error, so the last known status is kept.
    let failed = Err(PluginError::OperationNotSupported("x".into()));
    assert!(found_by(Some(8), failed, "review-7").0.is_err());

    // Any other workspace still goes by branch.
    let (op, args) = pr_lookup(None, "mine");
    assert_eq!(
        (op, args),
        (
            "list_pull_requests",
            serde_json::json!({ "branch": "mine" })
        )
    );
    let list = serde_json::json!([{ "number": 1, "branch": "mine" }]);
    let (prs, branch, _) = found_by(None, Ok(list.clone()), "mine");
    assert_eq!((prs.unwrap(), branch.as_str()), (list, "mine"));
}

/// The failure is the pull request author's, and nothing in a review workspace
/// may edit files.
#[test]
fn ci_fixes_never_start_in_a_review_workspace() {
    let (_dir, db) = db_with(&[workspace("own")]);
    let link = claudette::db::NewReviewLink {
        number: 7,
        url: "u",
        title: "t",
        head_sha: "a",
    };
    db.insert_review_workspace(&workspace("review"), link)
        .unwrap();
    assert!(super::super::scm_poll::ci_fix_allowed(&db, "own"));
    assert!(!super::super::scm_poll::ci_fix_allowed(&db, "review"));
    assert_eq!(
        (reviewed_pr(&db, "review"), reviewed_pr(&db, "own")),
        (Some(7), None)
    );
}

/// The Issues list has its own switch; the project page and its pull requests
/// don't.
#[test]
fn only_issue_links_wait_for_the_issues_list() {
    let (_dir, db) = db_with(&[]);
    assert!(link_allowed(&db, "pr") && !link_allowed(&db, "issue"));
    db.set_app_setting(PROJECT_VIEW_KEY, "true").unwrap();
    assert!(link_allowed(&db, "pr") && link_allowed(&db, "issue"));
}

#[tokio::test]
async fn a_new_review_workspace_asks_for_its_status_at_once() {
    let f = crate::backend::turn::test_live::Fixture::new();
    f.workspace("w");
    f.db()
        .set_app_setting("repo:r:scm_provider", "demo")
        .unwrap();
    let registry = std::sync::Arc::new(PluginRegistry::discover(f.dir.path()));
    fetch_once(&f.w, registry, "w").await.unwrap();
    // No poller runs here: only the call above can have asked.
    let asked = f
        .events
        .try_iter()
        .filter(|event| {
            matches!(event, Event::Scm(update)
                if matches!(&**update, ScmUpdate::Detail { workspace_id, .. } if workspace_id == "w"))
        })
        .count();
    assert_eq!(asked, 1);
}

/// Neither fresh nor old rows of the provider the repository had before.
#[tokio::test]
async fn a_changed_provider_never_shows_the_other_ones_rows() {
    let f = crate::backend::turn::test_live::Fixture::new();
    let kind = ListKind::Prs(PullRequestScope::Open);
    let key = ("r".to_string(), kind.cache_key());
    f.db()
        .set_app_setting("repo:r:scm_provider", "gitlab")
        .unwrap();
    for fresh in [true, false] {
        let sh = Shared::default();
        let rows = serde_json::json!([{
            "number": 1, "title": "t", "state": "open", "url": "u", "author": "a",
            "branch": "b", "base": "main", "draft": false,
        }]);
        let github = Some("github".to_string());
        let mut entry = build_repo_list_entry(Ok(rows), github, 50, &key, &sh.lists).await;
        entry.needs_fetch = !fresh;
        sh.lists.entries.write().await.insert(key.clone(), entry);
        // Whatever `glab` answers here, it lists no pull request.
        load_list(&f.w, &sh, "r".into(), kind, false).await;
        let mut lists = 0;
        for event in f.events.try_iter() {
            if let Event::Scm(update) = event
                && let ScmUpdate::List { payload, .. } = *update
            {
                lists += 1;
                assert!(payload.pull_requests.is_empty(), "fresh: {fresh}");
            }
        }
        assert!(lists > 0);
    }
}
