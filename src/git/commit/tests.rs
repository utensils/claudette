//! Git that hangs, in real repositories. The executor's tests have the rest.

use super::*;
use crate::process::std_command;

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let done = std_command("git").args(args).current_dir(dir).output();
    let done = done.unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8_lossy(&done.stdout).trim().into()
}

/// A repository with one commit and one change, and `hook` as its hook.
fn repository(name: &str, hook: &str) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    git(path, &["init", "-b", "main"]);
    for (key, value) in [
        ("user.name", "Owner"),
        ("user.email", "owner@example.com"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", ".git/hooks"),
    ] {
        git(path, &["config", key, value]);
    }
    std::fs::write(path.join("a"), "one\n").unwrap();
    git(path, &["add", "."]);
    git(path, &["commit", "-m", "base"]);
    std::fs::write(path.join("a"), "two\n").unwrap();
    let file = path.join(".git/hooks").join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, format!("#!/bin/sh\n{hook}\n")).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

async fn commit(dir: &tempfile::TempDir, limit: Duration) -> Result<String, CommitError> {
    let env = ResolvedEnv::default();
    let worktree = Worktree {
        path: dir.path().to_str().unwrap(),
        env: &env,
        limit: Duration::from_secs(30),
    };
    let staged = worktree.stage(std::future::pending()).await?;
    let attempt = Attempt {
        base: staged.head,
        tree: staged.tree.unwrap(),
        subject: "Build: it".into(),
        process: None,
    };
    let worktree = Worktree { limit, ..worktree };
    worktree
        .make(&attempt, "", |_| {}, std::future::pending())
        .await
}

/// The commit, whose time is up as soon as its hook made `file` in `.git`.
async fn out_of_time(dir: &tempfile::TempDir, file: &str) -> Result<String, CommitError> {
    let file = dir.path().join(".git").join(file);
    let passes = async {
        while !file.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::pause();
        tokio::time::advance(LIMIT).await;
        tokio::time::resume();
    };
    let ends = tokio::time::timeout(LIMIT + Duration::from_secs(30), commit(dir, LIMIT));
    futures::join!(ends, passes)
        .0
        .expect("it ends at its limit")
}

/// As a passphrase nobody can type does: the wait ends with a reason, and with
/// it everything git started.
#[tokio::test]
async fn a_commit_that_hangs_ends_with_a_reason() {
    let dir = repository(
        "pre-commit",
        "sleep 300 & echo asking; echo $! > .git/new; mv .git/new .git/pid; wait",
    );
    let why = out_of_time(&dir, "pid").await.unwrap_err();
    let CommitError::Failed(why) = why else {
        panic!("{why:?}");
    };
    assert!(why.contains("after 10 minutes"), "{why}");
    assert!(
        why.contains("passphrase") && why.contains("asking"),
        "{why}"
    );
    let pid = std::fs::read_to_string(dir.path().join(".git/pid")).unwrap();
    let pid: u32 = pid.trim().parse().unwrap();
    for _ in 0..50 {
        if !crate::child_run::liveness::pid_is_alive(pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!crate::child_run::liveness::pid_is_alive(pid));
    assert!(!dir.path().join(".git/index.lock").exists());
    assert_eq!(git(dir.path(), &["status", "--porcelain"]), "M  a");
}

/// Git has no input and no terminal to ask at, so a question ends at once.
#[tokio::test]
async fn a_hook_that_reads_gets_nothing() {
    let dir = repository("pre-commit", "read answer || { echo no input; exit 1; }");
    let why = commit(&dir, Duration::from_secs(30)).await.unwrap_err();
    assert!(matches!(&why, CommitError::Failed(why) if why.contains("no input")));
}

/// The commit is made before its last hook runs.
#[tokio::test]
async fn a_last_hook_that_hangs_does_not_hide_the_commit() {
    let dir = repository("post-commit", "touch .git/made; sleep 300");
    let head = out_of_time(&dir, "made").await.unwrap();
    assert_eq!(head, git(dir.path(), &["rev-parse", "HEAD"]));
    assert_eq!(git(dir.path(), &["log", "-1", "--format=%s"]), "Build: it");
}

/// Another git has the index for a moment.
#[tokio::test]
async fn a_lock_that_goes_away_is_waited_for() {
    let dir = repository("pre-commit", "exit 0");
    let lock = dir.path().join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    let frees = async {
        tokio::time::sleep(Duration::from_millis(700)).await;
        std::fs::remove_file(&lock).unwrap();
    };
    let (made, ()) = futures::join!(commit(&dir, Duration::from_secs(30)), frees);
    made.unwrap();
}

/// What is left of a credential does not look like one any more.
#[test]
fn what_git_says_is_not_cut_inside_a_word() {
    let long = format!(
        "https://bob:{}@example.com/x is gone",
        "s".repeat(MAX_SAID_BYTES)
    );
    assert_eq!(end_of(&long), " is gone");
    assert_eq!(end_of("a short one"), "a short one");
    assert_eq!(end_of(&"s".repeat(MAX_SAID_BYTES + 1)), "");
}
