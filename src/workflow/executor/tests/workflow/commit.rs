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

// ----- what a crash leaves -----

/// Wait until `done`, but not for ever.
#[cfg(unix)]
async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..600 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{what} never happened");
}

#[cfg(unix)]
impl Fixture {
    /// The builder reported, and the app is gone while git runs `script` as
    /// its hook. The hook writes `.git/runs` first. Everything about the
    /// attempt is what the executor itself saved.
    async fn gone_during_the_commit(script: &str) -> (Self, String, Attempt) {
        let (f, run) = Self::reported().await;
        hook(
            &f,
            "pre-commit",
            &format!("echo ran >> .git/runs\n{script}"),
        );
        let session = session(&f.agent(&run)).to_string();
        f.host.set_idle(&session);
        let runs = f.worktree().join(".git/runs");
        tokio::select! {
            () = f.executor.drive(Some(&run)) => panic!("the commit ended"),
            () = until("the hook", || runs.exists()) => {}
        }
        let action = f.agent(&run).action_id;
        let saved = f.db().noted_workflow_commit(&run, &action).unwrap();
        let saved = saved.expect("the attempt is saved before git runs");
        (f, run, serde_json::from_value(saved).unwrap())
    }

    fn runs(&self) -> String {
        std::fs::read_to_string(self.worktree().join(".git/runs")).unwrap()
    }
}

#[cfg(unix)]
fn is_running(process: &GitProcess) -> bool {
    crate::process_tree::start_id(process.pid).as_ref() == Some(&process.started)
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_the_executor_saved_makes_it_one_commit() {
    let script = "while [ ! -e .git/go ]; do sleep 0.1; done";
    let (mut f, run, saved) = Fixture::gone_during_the_commit(script).await;
    assert_eq!(saved.base, f.head_sha());
    assert_eq!(saved.tree, f.git(&["write-tree"]));
    assert_eq!(saved.subject, "Build: Add a dark mode");
    let process = saved.process.expect("and its process while it runs");
    assert!(is_running(&process));

    let go = f.worktree().join(".git/go");
    let frees = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        std::fs::write(go, "").unwrap();
    };
    futures::join!(f.reopen(&run), frees);
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(commits(&f), 1);
    assert_eq!(f.runs(), "ran\n", "no second git was started");
    assert_eq!(f.agent(&run).result_commit, Some(f.head_sha()));
}

/// The owner went on working before the app came back.
#[tokio::test]
async fn a_commit_below_the_owners_is_found_and_their_edit_is_left_alone() {
    let (mut f, run) = Fixture::reported().await;
    let attempt = f.attempt();
    note(&f, &attempt);
    git(&f.worktree(), &["commit", "-m", &attempt.subject]);
    f.write_file("own.txt", "own\n");
    git(&f.worktree(), &["add", "own.txt"]);
    git(&f.worktree(), &["commit", "-m", "the owner's"]);
    let head = f.head_sha();
    f.write_file("app.txt", "half an edit\n");
    f.reopen(&run).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(f.head_sha(), head, "no second commit");
    assert_eq!(status(&f), "M app.txt", "and nothing is staged");
    let agent = f.agent(&run);
    assert_eq!(
        agent.result_commit,
        Some(head),
        "it is about the branch now"
    );
}

/// The run is stopped while the new app waits for the old one's git.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_ends_a_git_that_is_waited_for() {
    let (mut f, run, saved) = Fixture::gone_during_the_commit("sleep 30").await;
    let process = saved.process.unwrap();
    f.restart();
    f.executor.startup().await.unwrap();
    f.executor.tick(Utc::now()).await.unwrap();
    f.write_file("later.txt", "later\n");
    let action = f.agent(&run).action_id;
    let commits_it = f.executor.drive(Some(&run));
    let stops = async {
        until("the wait", || {
            f.executor.runtime.is_committing(&run, &action)
        })
        .await;
        // Past the environment, and into the wait.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let began = std::time::Instant::now();
        f.executor.stop_run(&run).await.unwrap();
        assert!(began.elapsed() < Duration::from_secs(8));
        assert!(!is_running(&process), "it ended with the run");
    };
    futures::join!(commits_it, stops);
    assert_eq!(f.status(&run), R::Stopped);
    assert_eq!(commits(&f), 0);
    assert_eq!(status(&f), "M  app.txt\n?? later.txt", "nothing was staged");
}

/// The run is stopped before the new app came to the commit at all.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_ends_a_git_nobody_waits_for() {
    let (mut f, run, saved) = Fixture::gone_during_the_commit("sleep 30").await;
    let process = saved.process.unwrap();
    f.restart();
    f.executor.startup().await.unwrap();
    f.executor.tick(Utc::now()).await.unwrap();
    assert!(is_running(&process));
    f.executor.stop_run(&run).await.unwrap();
    assert!(!is_running(&process));
    assert_eq!(f.status(&run), R::Stopped);
    assert_eq!(commits(&f), 0);
}

/// A stop comes back only when git has let go of the worktree, also when it
/// was still staging.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_waits_until_git_let_go_of_the_changes() {
    let (f, run) = Fixture::reported().await;
    let slow = "touch .git/began; sleep 30; cat";
    git(&f.worktree(), &["config", "filter.slow.clean", slow]);
    std::fs::write(
        f.worktree().join(".git/info/attributes"),
        "*.txt filter=slow\n",
    )
    .unwrap();
    let session = session(&f.agent(&run)).to_string();
    f.host.set_idle(&session);
    let lock = f.worktree().join(".git/index.lock");
    let began = f.worktree().join(".git/began");
    let stops = async {
        until("staging", || began.exists()).await;
        assert!(lock.exists());
        f.executor.stop_run(&run).await.unwrap();
        assert!(!lock.exists(), "git still has the index");
    };
    futures::join!(f.executor.drive(Some(&run)), stops);
    assert_eq!(f.status(&run), R::Stopped);
    git(&f.worktree(), &["config", "filter.slow.clean", "cat"]);
    assert_eq!(status(&f), "M app.txt");
}

/// Making the environment can take minutes. A run stopped in them is not even
/// looked at with git.
#[tokio::test]
async fn nothing_is_staged_after_a_stop() {
    let (f, run) = Fixture::reported().await;
    f.host.set_idle(session(&f.agent(&run)));
    let trace = f.dir.path().join("trace");
    let traced = Some(trace.to_str().unwrap().to_string());
    let mut env = f.env.command_env.lock().unwrap().clone();
    env.vars.insert("GIT_TRACE".into(), traced);
    *f.env.command_env.lock().unwrap() = env;
    let (executor, stopped) = (f.executor.clone(), run.clone());
    let stops = move || executor.stop_run_later(&stopped).unwrap();
    *f.env.on_command_env.lock().unwrap() = Some(Box::new(stops));
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.status(&run), R::Stopped);
    assert!(!trace.exists(), "git ran after the stop");
    assert_eq!(status(&f), "M app.txt");
}

/// Its process id may belong to somebody else by now.
#[cfg(unix)]
#[tokio::test]
async fn a_process_that_is_not_the_one_noted_is_left_alone() {
    use std::os::unix::process::CommandExt;
    let mut other = crate::process::std_command("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let noted = GitProcess {
        pid: other.id(),
        started: "another".into(),
    };
    crate::git::commit::end_leftover(&noted).await;
    crate::git::commit::wait_for(&noted, Duration::ZERO).await;
    assert_eq!(other.try_wait().unwrap(), None);
    other.kill().unwrap();
    other.wait().unwrap();
}

// ----- notes that cannot be read -----

#[tokio::test]
async fn an_agent_whose_notes_are_damaged_asks_the_owner() {
    for damaged in ["'{\"reported\": '", "'[]'", "x'00ff'"] {
        for at_turn_end in [false, true] {
            let f = Fixture::with_git();
            let (run, session) = building(&f).await;
            f.write_file("app.txt", "two\n");
            f.db()
                .execute_batch(&format!(
                    "UPDATE workflow_run_agents SET extra_json = {damaged}"
                ))
                .unwrap();
            if at_turn_end {
                f.turn_ends(&session).await;
            } else {
                f.executor.tick(Utc::now()).await.unwrap();
                f.executor.drive(None).await;
                assert_eq!(f.stops(), [session], "its bot does not go on");
            }
            assert_eq!(f.status(&run), R::NeedsOwner, "{damaged}");
            let Why::CommitFailed { reason } = f.why(&run) else {
                panic!("another problem");
            };
            assert!(reason.starts_with("damaged_notes: "), "{reason}");
            assert_eq!(f.agent(&run).status, A::Failed);
            assert_eq!(f.sends().len(), 1, "no bot ran again by itself");
            assert_eq!(status(&f), "M app.txt");
        }
    }
}

/// The owner can stop it as well.
#[tokio::test]
async fn a_stop_in_the_chat_works_with_damaged_notes() {
    let f = Fixture::with_git();
    let (run, session) = building(&f).await;
    f.db()
        .execute_batch("UPDATE workflow_run_agents SET extra_json = '{'")
        .unwrap();
    f.executor.on_user_stop(&session).await;
    assert_eq!(f.status(&run), R::Stopped);
}

/// In a run of bots it is a try that failed, like any other.
#[tokio::test]
async fn damaged_notes_of_a_called_bot_end_its_try() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    f.db()
        .execute_batch("UPDATE workflow_run_agents SET extra_json = '{'")
        .unwrap();
    f.turn_ends(session(&agents[0])).await;
    let first = &f.agents(&run)[0];
    assert_eq!(first.status, A::Failed);
    let error = first.error.as_deref().unwrap();
    assert!(error.starts_with("damaged_notes: "), "{error}");
}

// ----- repositories in the worktree -----

fn nested(f: &Fixture) {
    let inner = f.worktree().join("vendor/inner");
    std::fs::create_dir_all(&inner).unwrap();
    git(&inner, &["init", "-b", "main"]);
    std::fs::write(inner.join("a"), "a\n").unwrap();
    git(&inner, &["add", "."]);
    let who = ["-c", "user.name=O", "-c", "user.email=o@example.com"];
    let commit = ["-c", "commit.gpgsign=false", "commit", "-m", "inner"];
    git(&inner, &[&who[..], &commit[..]].concat());
}

#[tokio::test]
async fn a_repository_in_the_worktree_is_not_committed_as_a_link() {
    for staged_by_the_bot in [false, true] {
        let f = Fixture::with_git();
        let (run, session) = building(&f).await;
        f.write_file("app.txt", "two\n");
        nested(&f);
        if staged_by_the_bot {
            git(&f.worktree(), &["add", "--all"]);
        }
        report(&f, &session).await;
        f.turn_ends(&session).await;
        let Why::CommitFailed { reason } = f.why(&run) else {
            panic!("another problem");
        };
        assert!(reason.contains("vendor/inner is a git"), "{reason}");
        assert_eq!(commits(&f), 0);
        if !staged_by_the_bot {
            assert_eq!(status(&f), "M app.txt\n?? vendor/", "nothing is staged");
        }

        // Ignored, it is no longer in the way.
        f.write_file(".gitignore", "ignored\nvendor/\n");
        if staged_by_the_bot {
            git(&f.worktree(), &["rm", "-qf", "--cached", "vendor/inner"]);
        }
        f.owner_says(&run, "retry", None).await;
        assert_eq!(f.status(&run), R::Done);
        assert_eq!(commits(&f), 1);
    }
}

#[tokio::test]
async fn a_new_submodule_is_committed() {
    let f = Fixture::with_git();
    let (run, session) = building(&f).await;
    nested(&f);
    f.write_file(
        ".gitmodules",
        "[submodule \"inner\"]\n\tpath = vendor/inner\n\turl = ./vendor/inner\n",
    );
    git(&f.worktree(), &["add", "--all"]);
    report(&f, &session).await;
    f.turn_ends(&session).await;
    assert_eq!(f.status(&run), R::Done);
    let inner = f.git(&["ls-tree", "HEAD", "vendor/inner"]);
    assert!(inner.starts_with("160000 commit"), "{inner}");
}

// ----- a kept report -----

impl Fixture {
    /// The commit failed, the owner said `retry`, and the new agent is claimed
    /// but not begun.
    async fn retry_claimed(&self) -> (store::LoadedRun, WorkflowRunAgent) {
        let (run, session) = building(self).await;
        self.write_file("app.txt", "two\n");
        self.db()
            .execute_batch("UPDATE workspaces SET code_trust = 'untrusted'")
            .unwrap();
        report(self, &session).await;
        self.turn_ends(&session).await;
        let question = self.question(&run).action_id;
        self.executor
            .answer_run_question_with(&run, &question, "retry", None)
            .unwrap();
        let db = self.db();
        let open = store::open_actions(&db).unwrap();
        let open = open.iter().find(|a| !a.claimed).unwrap();
        let me = self.executor.runtime.owner();
        store::claim_action(&db, &run, &open.action_id, me)
            .unwrap()
            .unwrap();
        let row = db.get_workflow_run_agent(&run, &open.action_id);
        (store::load(&db, &run).unwrap(), row.unwrap().unwrap())
    }
}

/// Another pass kept it meanwhile: the bot is not to run for it.
#[tokio::test]
async fn a_report_that_is_adopted_already_starts_no_bot() {
    let f = Fixture::with_git();
    let (run, row) = f.retry_claimed().await;
    assert!(f.executor.keep_report(&row, &worked(DONE), None).unwrap());
    assert!(f.executor.adopt_report(&run, &row).unwrap());
}

/// A plugin may choose another bot for the retry, which did not do the work.
#[tokio::test]
async fn a_report_is_not_adopted_by_another_bot() {
    let f = Fixture::with_git();
    let (run, row) = f.retry_claimed().await;
    let other = WorkflowRunAgent {
        bot: "other".into(),
        ..row.clone()
    };
    assert!(!f.executor.adopt_report(&run, &other).unwrap());
    let kept = f.executor.kept_report(&row.run_id, &row.action_id);
    assert_eq!(kept.unwrap(), None);
    let same = WorkflowRunAgent {
        bot: row.bot.to_uppercase(),
        ..row
    };
    assert!(f.executor.adopt_report(&run, &same).unwrap());
}

/// No bot runs for the retry, so the next one is told what the owner wrote.
#[cfg(unix)]
#[tokio::test]
async fn a_comment_on_a_retried_commit_reaches_the_next_bot() {
    let f = Fixture::with_git();
    hook(&f, "pre-commit", "exit 1");
    let run = f.start(&workflow("build", steps()), &cast()).await;
    f.write_file("app.txt", "two\n");
    f.reports(&run, "builder", &worked(DONE)).await;
    f.owner_says(&run, "retry", Some("The hook is mended."))
        .await;
    assert!(matches!(f.why(&run), Why::CommitFailed { .. }));
    hook(&f, "pre-commit", "exit 0");
    f.owner_says(&run, "retry", Some("Now it is.")).await;
    assert_eq!((commits(&f), f.sends().len()), (1, 1));
    f.command_ends(&run, "failed", &ended(1, "")).await;
    let prompt = f.last_send().1;
    for said in ["The hook is mended.", "Now it is."] {
        assert!(prompt.contains(said), "{prompt}");
    }
    // That one was a bot, and dealt with it.
    f.reports(&run, "builder", &worked(DONE)).await;
    f.command_ends(&run, "failed", &ended(1, "")).await;
    assert!(!f.last_send().1.contains("Now it is."));
}
