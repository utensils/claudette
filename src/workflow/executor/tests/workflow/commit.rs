//! What a step that writes leaves is committed before its result counts. Every
//! case in a real repository.

use super::*;
use crate::agent_host::SessionLiveness;
use crate::git::commit::Attempt;
#[cfg(unix)]
use crate::git::commit::GitProcess;

const DONE: &str = "completed";

/// The builder at work, alone in its workflow.
async fn building(f: &Fixture) -> (String, String) {
    let run = f.start(&only_build(), &cast()).await;
    let session = session(&f.agent(&run)).to_string();
    (run, session)
}

/// The builder's report, while its turn still runs.
async fn report(f: &Fixture, session: &str) {
    let taken = f.executor.submit_report(session, &worked(DONE)).await;
    assert_eq!(taken, Ok(()));
}

#[cfg(unix)]
fn hook(f: &Fixture, name: &str, script: &str) {
    let path = f.worktree().join(".git/hooks").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn commits(f: &Fixture) -> usize {
    f.git(&["rev-list", "--count", "main..HEAD"])
        .parse()
        .unwrap()
}

fn status(f: &Fixture) -> String {
    f.git(&["status", "--porcelain"])
}

/// What the agent's row keeps beside its columns.
fn note(f: &Fixture, attempt: &Attempt) {
    let attempt = serde_json::to_string(attempt).unwrap();
    let agent = &f.db().list_workflow_runs("w1").unwrap()[0].id;
    let action = f.agent(agent).action_id;
    assert!(
        f.db()
            .note_workflow_commit(agent, &action, &attempt)
            .unwrap()
    );
}

#[tokio::test]
async fn everything_not_ignored_goes_into_one_commit() {
    let f = Fixture::with_git();
    let (run, session) = building(&f).await;
    f.write_file("app.txt", "two\n");
    f.write_file("new.txt", "new\n");
    f.write_file("ignored", "secret\n");
    report(&f, &session).await;

    // Its turn still runs: nothing is committed, and nobody else may begin.
    f.executor.drive(Some(&run)).await;
    assert_eq!(commits(&f), 0);
    assert_eq!(f.agent(&run).status, A::Running);
    let waits = f.db().get_workflow_run(&run).unwrap().unwrap().waiting_for;
    assert_eq!(waits, None, "it still has the turn");
    let begun = f.executor.turns();
    let refused = begun.begin(&f.path, &f.chat, f.host.live_sessions()).await;
    assert!(refused.is_err());

    f.turn_ends(&session).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 1);
    let agent = f.agent(&run);
    assert_eq!(
        agent.result_commit,
        Some(f.head_sha()),
        "the result names it"
    );
    assert_eq!(agent.outcome.as_deref(), Some(DONE));
    assert_eq!(agent.report, Some(worked(DONE)));
    assert_eq!(
        f.git(&["show", "--format=%an <%ae>%n%B", "--name-only", "HEAD"]),
        "Owner <owner@example.com>\nBuild: Add a dark mode\n\n\
         Step build of the workflow Ship it.\n\n\napp.txt\nnew.txt"
    );
    assert_eq!(status(&f), "", "only what is ignored is left");
    assert_eq!(f.sends().len(), 1, "no reminder, no second bot");
    // The turn is free again.
    let begun = f.executor.turns();
    let begun = begun.begin(&f.path, &f.chat, f.host.live_sessions()).await;
    assert!(begun.is_ok());
}

#[tokio::test]
async fn a_step_without_changes_makes_no_commit() {
    let f = Fixture::with_git();
    let before = f.head_sha();
    let (run, session) = building(&f).await;
    f.write_file("ignored", "secret\n");
    report(&f, &session).await;
    f.turn_ends(&session).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(f.head_sha(), before);
    assert_eq!(f.agent(&run).result_commit, Some(before));
}

#[tokio::test]
async fn a_bots_own_commits_stand_and_the_rest_is_committed() {
    for leftover in [false, true] {
        let f = Fixture::with_git();
        let (run, session) = building(&f).await;
        f.write_file("app.txt", "two\n");
        git(&f.worktree(), &["commit", "-am", "the bot's own"]);
        let own = f.head_sha();
        if leftover {
            f.write_file("new.txt", "new\n");
        }
        report(&f, &session).await;
        f.turn_ends(&session).await;
        assert_eq!(f.status(&run), R::Done);
        assert_eq!(commits(&f), 1 + usize::from(leftover));
        assert_eq!(f.agent(&run).result_commit, Some(f.head_sha()));
        let parent = if leftover { "HEAD^" } else { "HEAD" };
        assert_eq!(f.git(&["rev-parse", parent]), own);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_hook_that_fails_asks_the_owner_and_a_retry_runs_no_bot() {
    let f = Fixture::with_git();
    hook(&f, "pre-commit", "echo 'line 3 is too long' >&2; exit 1");
    let (run, session) = building(&f).await;
    f.write_file("app.txt", "two\n");
    f.write_file("new.txt", "new\n");
    report(&f, &session).await;
    f.turn_ends(&session).await;

    assert_eq!(f.status(&run), R::NeedsOwner);
    let Why::CommitFailed { reason } = f.why(&run) else {
        panic!("another problem");
    };
    assert!(reason.starts_with("commit_failed: "), "{reason}");
    assert!(reason.contains("line 3 is too long"), "{reason}");
    assert_eq!(commits(&f), 0);
    assert_eq!(status(&f), "M  app.txt\nA  new.txt", "the changes stay");
    let agent = f.agent(&run);
    assert_eq!((agent.status, agent.outcome), (A::Failed, None));

    // It fails again, and is still only a commit.
    f.owner_says(&run, "retry", None).await;
    assert_eq!(f.status(&run), R::NeedsOwner);
    assert_eq!(f.agents(&run).len(), 2);

    // The owner mended the hook's complaint.
    hook(&f, "pre-commit", "exit 0");
    f.write_file("app.txt", "three\n");
    f.owner_says(&run, "retry", None).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 1);
    assert_eq!(f.git(&["show", "HEAD:app.txt"]), "three");
    let agent = f.latest(&run, "builder");
    assert_eq!(agent.report, Some(worked(DONE)));
    assert_eq!(agent.result_commit, Some(f.head_sha()));
    assert_eq!(
        agent.chat_session_id,
        Some(session),
        "a later step finds it"
    );
    assert_eq!(f.sends().len(), 1, "the bot ran once");
    assert_eq!(f.created(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn a_retry_commits_when_the_bots_chat_is_closed() {
    let f = Fixture::with_git();
    hook(&f, "pre-commit", "exit 1");
    let (run, session) = building(&f).await;
    f.write_file("app.txt", "two\n");
    report(&f, &session).await;
    f.turn_ends(&session).await;
    f.host.archive_session(&session).await.unwrap();
    hook(&f, "pre-commit", "exit 0");
    f.owner_says(&run, "retry", None).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 1);
    assert_eq!(f.latest(&run, "builder").chat_session_id, None);
    assert_eq!((f.sends().len(), f.created()), (1, 1));
}

/// Signing goes on as usual, and a failure is the owner's to see.
#[cfg(unix)]
#[tokio::test]
async fn a_signature_that_fails_asks_the_owner() {
    let f = Fixture::with_git();
    git(&f.worktree(), &["config", "commit.gpgsign", "true"]);
    git(&f.worktree(), &["config", "gpg.format", "openpgp"]);
    git(&f.worktree(), &["config", "gpg.program", "false"]);
    let (run, session) = building(&f).await;
    f.write_file("app.txt", "two\n");
    report(&f, &session).await;
    f.turn_ends(&session).await;
    assert!(matches!(f.why(&run), Why::CommitFailed { .. }));
    assert_eq!(commits(&f), 0);
    assert_eq!(status(&f), "M  app.txt");
}

/// The branch's own files are its hooks, and nobody trusted them.
#[tokio::test]
async fn an_untrusted_workspace_is_not_committed_to() {
    let f = Fixture::with_git();
    let (run, session) = building(&f).await;
    f.write_file("app.txt", "two\n");
    report(&f, &session).await;
    f.db()
        .execute_batch("UPDATE workspaces SET code_trust = 'untrusted'")
        .unwrap();
    f.turn_ends(&session).await;
    let Why::CommitFailed { reason } = f.why(&run) else {
        panic!("another problem");
    };
    assert!(reason.contains("not trusted"), "{reason}");
    assert_eq!(commits(&f), 0);
}

#[tokio::test]
async fn a_conflict_is_not_committed() {
    let f = Fixture::with_git();
    let (run, session) = building(&f).await;
    f.write_file("app.txt", "two\n");
    git(&f.worktree(), &["commit", "-am", "two"]);
    git(&f.worktree(), &["checkout", "-b", "other", "main"]);
    f.write_file("app.txt", "three\n");
    git(&f.worktree(), &["commit", "-am", "three"]);
    git(&f.worktree(), &["checkout", "claudette/ws"]);
    let merge = crate::process::std_command("git")
        .args(["merge", "other"])
        .current_dir(f.worktree())
        .output()
        .unwrap();
    assert!(!merge.status.success());
    report(&f, &session).await;
    f.turn_ends(&session).await;
    let Why::CommitFailed { reason } = f.why(&run) else {
        panic!("another problem");
    };
    assert!(reason.contains("merge conflicts"), "{reason}");
    assert_eq!(status(&f), "UU app.txt");
}

// ----- a crash -----

impl Fixture {
    async fn reopen(&mut self, run: &str) {
        self.restart();
        self.executor.startup().await.unwrap();
        self.executor.tick(Utc::now()).await.unwrap();
        self.executor.drive(Some(run)).await;
    }

    /// The builder reported with one change, and the app is gone before it was
    /// committed.
    async fn reported() -> (Self, String) {
        let f = Self::with_git();
        let (run, session) = building(&f).await;
        f.write_file("app.txt", "two\n");
        report(&f, &session).await;
        (f, run)
    }

    fn attempt(&self) -> Attempt {
        git(&self.worktree(), &["add", "--all"]);
        Attempt {
            base: self.head_sha(),
            tree: self.git(&["write-tree"]),
            subject: "Build: Add a dark mode".into(),
            process: None,
        }
    }
}

#[tokio::test]
async fn a_crash_after_the_report_commits_and_runs_no_bot() {
    let (mut f, run) = Fixture::reported().await;
    f.reopen(&run).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 1);
    assert_eq!(f.agent(&run).result_commit, Some(f.head_sha()));
    assert_eq!(f.sends(), [], "the new app sent nothing");
}

/// The commit is there and its result is not. What came into the worktree
/// since, or a hook left, is no reason for a second one.
#[tokio::test]
async fn a_crash_after_the_commit_finds_it_and_makes_no_second() {
    let (mut f, run) = Fixture::reported().await;
    let attempt = f.attempt();
    note(&f, &attempt);
    git(&f.worktree(), &["commit", "-m", &attempt.subject]);
    let made = f.head_sha();
    f.write_file("report.html", "a hook left this\n");
    f.reopen(&run).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(f.head_sha(), made);
    assert_eq!(f.agent(&run).result_commit, Some(made));
    assert_eq!(status(&f), "?? report.html");
}

#[tokio::test]
async fn a_crash_before_the_commit_loses_no_change() {
    let (mut f, run) = Fixture::reported().await;
    note(&f, &f.attempt());
    f.reopen(&run).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 1);
    assert_eq!(f.git(&["show", "HEAD:app.txt"]), "two");
}

/// The owner's own commit on the same base is not taken for ours.
#[tokio::test]
async fn somebody_elses_commit_does_not_hide_what_is_left() {
    let (mut f, run) = Fixture::reported().await;
    note(&f, &f.attempt());
    git(&f.worktree(), &["reset"]);
    f.write_file("own.txt", "own\n");
    git(&f.worktree(), &["add", "own.txt"]);
    git(&f.worktree(), &["commit", "-m", "the owner's"]);
    f.reopen(&run).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 2);
    assert_eq!(f.git(&["show", "HEAD:app.txt"]), "two");
}

/// The app is gone, and the git it started still runs.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_git_that_outlived_the_app_is_waited_for() {
    let (mut f, run) = Fixture::reported().await;
    let mut attempt = f.attempt();
    hook(&f, "pre-commit", "echo ran >> .git/runs; sleep 2");
    let mut left = crate::process::std_command("git")
        .args(["commit", "-q", "-m", &attempt.subject])
        .current_dir(f.worktree())
        .spawn()
        .unwrap();
    attempt.process = Some(GitProcess {
        pid: left.id(),
        started: crate::process_tree::start_id(left.id()).unwrap(),
    });
    note(&f, &attempt);
    // Nobody waits for a process whose parent is gone, but somebody reaps it.
    let reaped = std::thread::spawn(move || left.wait().unwrap());
    f.reopen(&run).await;
    assert!(reaped.join().unwrap().success());
    let runs = std::fs::read_to_string(f.worktree().join(".git/runs")).unwrap();
    assert_eq!(runs, "ran\n", "no second git was started beside it");
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 1);
    assert_eq!(f.agent(&run).result_commit, Some(f.head_sha()));
}

// ----- not in the way -----

#[tokio::test]
async fn a_run_of_bots_never_commits() {
    let f = Fixture::with_git();
    add_writer(&f.db(), "coder");
    let before = f.head_sha();
    let (run, agents) = f.running(&["coder"]).await;
    f.write_file("app.txt", "two\n");
    let s = session(&agents[0]);
    f.executor.submit_report(s, &answer()).await.unwrap();
    assert_eq!(f.status(&run), R::Done, "at once, as before");
    f.turn_ends(s).await;
    f.executor.drive(None).await;
    assert_eq!(f.head_sha(), before);
    assert_eq!(status(&f), "M app.txt");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_the_run_ends_git_and_keeps_the_changes() {
    let f = Fixture::with_git();
    hook(&f, "pre-commit", "touch .git/began; sleep 60");
    let (run, session) = building(&f).await;
    f.write_file("app.txt", "two\n");
    report(&f, &session).await;
    f.host.set_idle(&session);
    let began = std::time::Instant::now();
    let commits_it = f.executor.on_turn_end(&session, OK);
    let stops = async {
        while !f.worktree().join(".git/began").exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // A chat has to wait while git works.
        let live = f.host.live_sessions();
        let begun = f.executor.turns().begin(&f.path, &f.chat, live).await;
        assert!(begun.is_err());
        f.executor.stop_run(&run).await.unwrap();
        assert!(!f.worktree().join(".git/index.lock").exists());
    };
    futures::join!(commits_it, stops);
    assert!(began.elapsed() < Duration::from_secs(30));
    assert_eq!(f.status(&run), R::Stopped);
    assert_eq!(commits(&f), 0);
    assert_eq!(status(&f), "M  app.txt");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_passes_at_once_commit_once() {
    let f = Fixture::with_git();
    let (run, session) = building(&f).await;
    f.write_file("app.txt", "two\n");
    report(&f, &session).await;
    f.host.set_idle(&session);
    let passes = (0..8).map(|_| f.executor.drive(Some(&run)));
    futures::future::join_all(passes).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 1);
}

/// What the bot left running would keep the step from ending.
#[tokio::test]
async fn background_work_is_ended_before_the_commit() {
    let f = Fixture::with_git();
    let (run, session) = building(&f).await;
    f.write_file("app.txt", "two\n");
    report(&f, &session).await;
    f.host.set_live(
        &session,
        SessionLiveness {
            background: true,
            ..Default::default()
        },
    );
    f.executor.on_turn_end(&session, OK).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 1);
    let stopped = |c: &Call| matches!(c, Call::StopBackground { .. });
    assert!(f.host.calls().iter().any(stopped));
}

/// The report is in: neither a stop of the chat, the time limit nor a second
/// report takes the result away.
#[tokio::test]
async fn nothing_that_follows_the_report_costs_the_result() {
    let f = Fixture::with_git();
    let (run, session) = building(&f).await;
    f.write_file("app.txt", "two\n");
    report(&f, &session).await;
    let again = f.executor.submit_report(&session, &worked(DONE)).await;
    assert_eq!(again, Err(ReportError::NotWorking));
    f.executor.on_user_stop(&session).await;
    let late = Utc::now() + chrono::Duration::days(2);
    f.executor.tick(late).await.unwrap();
    assert_eq!(f.agent(&run).status, A::Running);
    f.host.set_idle(&session);
    let stopped = TurnEnd {
        completed_ok: false,
        stopped_by_user: true,
        ..OK
    };
    f.executor.on_turn_end(&session, stopped).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 1);
    assert_eq!(f.sends().len(), 1);
}

/// Quitting ends git, and that says nothing about the changes.
#[cfg(unix)]
#[tokio::test]
async fn a_quit_during_the_commit_leaves_it_to_the_next_launch() {
    let (mut f, run) = Fixture::reported().await;
    let session = session(&f.agent(&run)).to_string();
    hook(&f, "pre-commit", "exit 1");
    f.host.set_idle(&session);
    let env = f.env.clone();
    // The run is told as updated just before git runs.
    let closes = move || env.closing.store(true, Ordering::SeqCst);
    *f.env.on_update.lock().unwrap() = Some(Box::new(closes));
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.agent(&run).status, A::Running);
    hook(&f, "pre-commit", "exit 0");
    f.reopen(&run).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 1);
}
