//! Who uses a worktree's files, across every process that has the database.
//!
//! What runs from a worktree holds [`InUse`] from before it reads the trust
//! until it has ended: an env provider, a script, a terminal, an agent.
//! [`Replacing`] excludes all of them, so files can't change under something
//! that was allowed to run the earlier ones. A process that dies lets go.

use std::fs::{File, TryLockError};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::process_tree::ProcessId;

const POLL: Duration = Duration::from_millis(25);
/// The longest wait for a checkout to end.
const USE_WAIT: Duration = Duration::from_secs(120);
/// The longest wait for what runs in the worktree, once it was told to stop.
const REPLACE_WAIT: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 10_000 });

const REPLACED: &str = "The files of this workspace are being replaced. Try again in a moment.";
const USED: &str = "This workspace is still in use: something is starting there, or it is open in \
                    another Claudette window or server. Stop its agents and close its terminals \
                    there, then try again.";

/// The worktree's files stay as they are while this lives.
#[derive(Debug)]
pub struct InUse(#[allow(dead_code)] File);

/// Nothing uses the worktree while this lives.
#[derive(Debug)]
pub(crate) struct Replacing(#[allow(dead_code)] File);

/// Wait for the right to run something from `worktree`. Read the trust after.
pub async fn in_use(db_path: &Path, worktree: &Path) -> Result<InUse, String> {
    let file = open(db_path, worktree)?;
    let end = Instant::now() + USE_WAIT;
    while !share(&file) {
        if Instant::now() > end {
            return Err(REPLACED.into());
        }
        tokio::time::sleep(POLL).await;
    }
    Ok(InUse(file))
}

/// [`in_use`] for a thread of its own.
pub fn in_use_blocking(db_path: &Path, worktree: &Path) -> Result<InUse, String> {
    let file = open(db_path, worktree)?;
    let end = Instant::now() + USE_WAIT;
    while !share(&file) {
        if Instant::now() > end {
            return Err(REPLACED.into());
        }
        std::thread::sleep(POLL);
    }
    Ok(InUse(file))
}

/// Wait until nothing uses `worktree`, briefly: the caller has stopped what it
/// knows of.
pub(crate) async fn replacing(db_path: &Path, worktree: &Path) -> Result<Replacing, String> {
    let file = open(db_path, worktree)?;
    let end = Instant::now() + REPLACE_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Replacing(file)),
            Err(TryLockError::WouldBlock) if Instant::now() < end => {
                tokio::time::sleep(POLL).await;
            }
            Err(TryLockError::WouldBlock) => return Err(USED.into()),
            Err(TryLockError::Error(e)) => return Err(unusable(&e)),
        }
    }
}

fn share(file: &File) -> bool {
    granted(file.try_lock_shared())
}

fn granted(lock: Result<(), TryLockError>) -> bool {
    match lock {
        Ok(()) => true,
        Err(TryLockError::WouldBlock) => false,
        // A file system without locks, which each system reports in its own
        // way. [`replacing`] fails on it too, so no files are replaced, and
        // everything else keeps working.
        Err(TryLockError::Error(error)) => {
            tracing::warn!(target: "claudette::code_trust", %error, "no lock on a worktree");
            true
        }
    }
}

fn unusable(error: &io::Error) -> String {
    format!("Could not lock this workspace's files: {error}")
}

/// The worktree's lock file, beside the database. It is never removed: another
/// process may be about to lock it.
fn open(db_path: &Path, worktree: &Path) -> Result<File, String> {
    let real = std::fs::canonicalize(worktree).unwrap_or_else(|_| worktree.to_path_buf());
    let real = real.to_string_lossy();
    let key = Sha256::digest(crate::path::strip_verbatim_prefix(&real).as_bytes());
    let dir = db_path.with_file_name("worktree-locks");
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    std::fs::create_dir_all(&dir)
        .and_then(|()| options.open(dir.join(hex::encode(&key[..16]))))
        .map_err(|e| unusable(&e))
}

/// Keeps a worktree in use until a process has ended, also when its owner lets
/// go of it earlier.
#[derive(Debug)]
pub struct UntilExit {
    in_use: Option<Arc<InUse>>,
    process: ProcessId,
}

impl UntilExit {
    pub fn new(in_use: Arc<InUse>, pid: u32) -> Self {
        Self {
            in_use: Some(in_use),
            process: ProcessId::of(pid),
        }
    }
}

/// Keep `in_use` until the process `pid` has ended, for a caller that does not
/// keep track of it.
pub fn hold_until_exit(in_use: Arc<InUse>, pid: u32) {
    drop(UntilExit::new(in_use, pid));
}

impl Drop for UntilExit {
    fn drop(&mut self) {
        let process = self.process;
        let Some(in_use) = self.in_use.take().filter(|_| process.is_running()) else {
            return;
        };
        let wait = move || {
            while process.is_running() {
                std::thread::sleep(Duration::from_millis(500));
            }
            drop(in_use);
        };
        if let Err(error) = std::thread::Builder::new().spawn(wait) {
            tracing::warn!(target: "claudette::code_trust", %error, "could not wait for a process");
        }
    }
}

#[cfg(test)]
#[path = "in_use_tests.rs"]
mod tests;
