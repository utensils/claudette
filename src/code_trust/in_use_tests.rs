use super::*;

fn blocked<T>(got: &Result<T, String>) -> bool {
    got.is_err()
}

fn try_replace(db: &Path, worktree: &Path) -> Result<File, String> {
    let file = open(db, worktree)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(e) => Err(e.to_string()),
    }
}

/// A process another test starts has a copy of every open file for a moment,
/// between its fork and its exec.
fn replaced_soon(db: &Path, worktree: &Path) -> File {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        match try_replace(db, worktree) {
            Ok(file) => return file,
            Err(e) => assert!(Instant::now() < end, "{e}"),
        }
        std::thread::sleep(POLL);
    }
}

#[tokio::test]
async fn files_are_replaced_only_when_nothing_uses_them() {
    let dir = tempfile::tempdir().unwrap();
    let (db, a, b) = (
        dir.path().join("app.db"),
        dir.path().join("a"),
        dir.path().join("b"),
    );
    let first = in_use(&db, &a).await.unwrap();
    let second = in_use_blocking(&db, &a).unwrap();
    assert!(blocked(&try_replace(&db, &a)));
    assert!(try_replace(&db, &b).is_ok(), "another worktree is free");
    drop(first);
    assert!(blocked(&try_replace(&db, &a)));
    drop(second);

    let replacing = replaced_soon(&db, &a);
    let mut wait = Box::pin(in_use(&db, &a));
    let early = tokio::time::timeout(Duration::from_millis(80), &mut wait).await;
    assert!(early.is_err(), "started during a checkout");
    drop(replacing);
    wait.await.unwrap();
}

#[cfg(unix)]
#[test]
fn a_symlinked_path_is_the_same_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.db");
    std::fs::create_dir(dir.path().join("real")).unwrap();
    std::os::unix::fs::symlink("real", dir.path().join("link")).unwrap();
    let _held = in_use_blocking(&db, &dir.path().join("link")).unwrap();
    assert!(blocked(&try_replace(&db, &dir.path().join("real"))));
}

#[cfg(unix)]
#[test]
fn a_forgotten_process_keeps_the_worktree_until_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let (db, wt) = (dir.path().join("app.db"), dir.path().join("wt"));
    let mut child = crate::process::std_command("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let held = Arc::new(in_use_blocking(&db, &wt).unwrap());
    drop(UntilExit::new(held, child.id()));
    assert!(blocked(&try_replace(&db, &wt)));
    child.kill().unwrap();
    // Dead is enough: nobody has reaped it yet.
    replaced_soon(&db, &wt);
    child.wait().unwrap();
}

/// Another process, as a second window is one. This test runs itself again as
/// that process.
#[cfg(unix)]
#[tokio::test]
async fn another_processs_session_blocks_the_checkout_until_it_dies() {
    use std::io::{BufRead, BufReader};
    const HOLD: &str = "CLAUDETTE_TEST_HOLD_WORKTREE";
    if let Some(root) = std::env::var_os(HOLD) {
        let root = std::path::PathBuf::from(root);
        let _held = in_use_blocking(&root.join("app.db"), &root.join("wt")).unwrap();
        println!("\nholding");
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut other = crate::process::std_command(std::env::current_exe().unwrap())
        .args(["--exact", "--nocapture"])
        .arg(
            "code_trust::in_use::tests::another_processs_session_blocks_the_checkout_until_it_dies",
        )
        .env(HOLD, dir.path())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(other.stdout.take().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap() == "holding"));
    let (db, wt) = (dir.path().join("app.db"), dir.path().join("wt"));
    assert!(blocked(&try_replace(&db, &wt)));
    other.kill().unwrap();
    other.wait().unwrap();
    replaced_soon(&db, &wt);
}

/// Only a checkout may be refused for want of locks.
#[cfg(unix)]
#[test]
fn without_locks_everything_but_a_checkout_goes_on() {
    for errno in [libc::ENOLCK, libc::ENOTSUP, libc::ENOSYS] {
        let error = io::Error::from_raw_os_error(errno);
        assert!(granted(Err(TryLockError::Error(error))), "{errno}");
    }
    assert!(granted(Ok(())) && !granted(Err(TryLockError::WouldBlock)));
}
