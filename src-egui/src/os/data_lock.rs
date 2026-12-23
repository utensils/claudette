//! The exclusive data-dir lock: one desktop instance per data directory runs
//! background automation (scheduler, factory supervisor, SCM polling, remote
//! auto-connect, startup sweeps).
//!
//! The lock is `<data_dir>/.claudette-desktop.lock`, taken non-blocking for
//! the life of the process (`flock(LOCK_EX | LOCK_NB)` on Unix, an exclusive
//! `LockFileEx` through `File::try_lock` on Windows). The OS drops it when the
//! process exits, crash included, so a stale file never blocks a launch. The
//! file is opened close-on-exec (Rust's default), so agent processes this
//! shell spawns never inherit it.
//!
//! A second instance on the same data dir does not take over: it runs with
//! background automation off (`os::background`) and shows a banner.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const LOCK_FILENAME: &str = ".claudette-desktop.lock";
static PEER_DISCOVERY_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// A held lock. Dropping it releases the lock.
#[derive(Debug)]
pub struct DataDirLock {
    _file: File,
    path: PathBuf,
}

impl DataDirLock {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Why the lock was not taken.
#[derive(Debug)]
pub enum LockError {
    /// Another live process holds it.
    Held,
    /// The lock file could not be opened or locked.
    Io(io::Error),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Held => f.write_str("another Claudette instance is using this data directory"),
            Self::Io(e) => write!(f, "could not lock the data directory: {e}"),
        }
    }
}

pub fn lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join(LOCK_FILENAME)
}

/// Try to take the lock without blocking.
pub fn acquire(data_dir: &Path) -> Result<DataDirLock, LockError> {
    let path = lock_path(data_dir);
    let file = open(&path).map_err(LockError::Io)?;
    try_lock(&file)?;
    // Diagnostics only: who holds it. Written after the lock is ours.
    write_pid(&file);
    Ok(DataDirLock { _file: file, path })
}

fn open(path: &Path) -> io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW: never lock (or write a pid into) a symlink's target.
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if let Ok(meta) = std::fs::symlink_metadata(path)
            && (meta.file_type().is_symlink()
                || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing to lock symlink or reparse point",
            ));
        }
    }
    let file = o.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "lock path is not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing to lock hard-linked file",
            ));
        }
    }
    Ok(file)
}

#[cfg(unix)]
fn try_lock(file: &File) -> Result<(), LockError> {
    use std::os::fd::AsRawFd;
    loop {
        // SAFETY: `file` owns a valid open descriptor for this call.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(c) if c == libc::EWOULDBLOCK || c == libc::EAGAIN => {
                return Err(LockError::Held);
            }
            _ => return Err(LockError::Io(e)),
        }
    }
}

#[cfg(not(unix))]
fn try_lock(file: &File) -> Result<(), LockError> {
    match file.try_lock() {
        Ok(()) => Ok(()),
        Err(std::fs::TryLockError::WouldBlock) => Err(LockError::Held),
        Err(std::fs::TryLockError::Error(e)) => Err(LockError::Io(e)),
    }
}

fn write_pid(file: &File) {
    use std::io::{Seek, Write};
    // Double-check the opened file is an unlinked-only regular file before truncating.
    let Ok(meta) = file.metadata() else {
        return;
    };
    if !meta.is_file() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return;
        }
    }
    let mut f = file;
    let _ = f.set_len(0);
    let _ = f.seek(io::SeekFrom::Start(0));
    let _ = writeln!(f, "{}", std::process::id());
}

/// Ensure the peer discovery directory exists, is not a symlink, is owned by
/// the current user on Unix, and has mode `0o700`.
fn ensure_private_discovery_dir(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // SAFETY: `getuid` has no preconditions and cannot fail.
        if meta.uid() != unsafe { libc::geteuid() } {
            return false;
        }
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    true
}

/// Whole or not at all, and readable only by the user. It says nothing once
/// the process is gone, so nobody waits for the disk.
fn write_record(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let part = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let write = |mut file: File| std::io::Write::write_all(&mut file, bytes);
    let written = options
        .open(&part)
        .and_then(write)
        .and_then(|()| std::fs::rename(&part, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written
}

/// Write a discovery record into `${TMPDIR}/claudette-dev/` matching the format
/// `live_peer_instances` in earlier releases scans (`pid`, `cwd`,
/// `claudette_data_dir`), so an older release launched afterwards sees this
/// live peer on the same data directory and skips its orphaned-workflow sweep.
pub fn advertise_peer_discovery(data_dir: &Path) {
    let dir = std::env::temp_dir().join("claudette-dev");
    if !ensure_private_discovery_dir(&dir) {
        return;
    }
    let pid = std::process::id();
    let path = dir.join(format!("egui-{pid}.json"));
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let payload = serde_json::json!({
        "pid": pid,
        "cwd": cwd,
        "claudette_data_dir": data_dir.to_string_lossy(),
        "app": "claudette-egui",
    });
    if let Ok(bytes) = serde_json::to_vec(&payload)
        && write_record(&path, &bytes).is_ok()
        && let Ok(mut guard) = PEER_DISCOVERY_PATH.lock()
    {
        *guard = Some(path);
    }
}

/// Remove the peer discovery file written by [`advertise_peer_discovery`].
pub fn cleanup_peer_discovery() {
    if let Ok(mut guard) = PEER_DISCOVERY_PATH.lock()
        && let Some(path) = guard.take()
    {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_acquire_is_refused_while_held_and_allowed_after_drop() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire(dir.path()).expect("first lock");
        assert_eq!(first.path(), lock_path(dir.path()));
        assert!(matches!(acquire(dir.path()), Err(LockError::Held)));
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: `first` owns the descriptor.
            let flags = unsafe { libc::fcntl(first._file.as_raw_fd(), libc::F_GETFD) };
            assert_ne!(flags & libc::FD_CLOEXEC, 0, "no child keeps it");
        }
        drop(first);
        // A child that another test starts right now has the file too, until
        // it runs its own program.
        let again = (0..500).find_map(|_| match acquire(dir.path()) {
            Err(LockError::Held) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
                None
            }
            other => Some(other),
        });
        let again = again.expect("released on drop").unwrap();
        let lock_path = again.path().to_path_buf();
        drop(again);
        let pid = std::fs::read_to_string(&lock_path).unwrap();
        assert_eq!(pid.trim(), std::process::id().to_string());
    }

    #[test]
    fn separate_data_dirs_lock_independently() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let _la = acquire(a.path()).unwrap();
        let _lb = acquire(b.path()).unwrap();
    }

    #[test]
    fn missing_data_dir_is_an_io_error() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("nope");
        assert!(matches!(acquire(&gone), Err(LockError::Io(_))));
    }

    /// An older release that finds no record sweeps up live work, so `main`
    /// writes it itself, before it makes the app that starts the backend.
    #[test]
    fn the_record_is_written_before_the_app_starts() {
        let main = include_str!("../main.rs");
        let at = |code: &str| {
            let line = |l: &&str| l.trim() == code;
            assert_eq!(main.lines().filter(line).count(), 1, "{code}");
            main.lines().position(|l| l.trim() == code).unwrap()
        };
        let record = at("os::data_lock::advertise_peer_discovery(&data_dir);");
        assert!(at("let _ = LOCK.set(lock);") < record);
        assert!(record < at("eframe::run_native("));
        assert!(at("eframe::run_native(") < at("Ok(Box::new(app::ClaudetteApp::new("));
    }

    #[test]
    fn a_record_replaces_an_older_one_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("egui-1.json");
        std::fs::write(&path, "of an older process with this id").unwrap();
        write_record(&path, b"{}").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"{}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_record_that_fails_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("egui-1.json");
        std::fs::create_dir(&path).unwrap();
        assert!(write_record(&path, b"{}").is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn lock_file_is_private_and_never_follows_a_symlink() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let l = acquire(dir.path()).unwrap();
        let mode = std::fs::metadata(l.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        drop(l);

        let other = tempfile::tempdir().unwrap();
        let target = other.path().join("victim");
        std::fs::write(&target, "keep").unwrap();
        let link_dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(&target, lock_path(link_dir.path())).unwrap();
        assert!(matches!(acquire(link_dir.path()), Err(LockError::Io(_))));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");

        // Hard link must also be refused so `set_len(0)` can never truncate an unrelated file.
        let hard_dir = tempfile::tempdir().unwrap();
        std::fs::hard_link(&target, lock_path(hard_dir.path())).unwrap();
        assert!(matches!(acquire(hard_dir.path()), Err(LockError::Io(_))));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
    }
}
