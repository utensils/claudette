//! Starting and ending server processes.
//!
//! Every server is in [`RUNNING`] from before its first instruction until it
//! is reaped, so whoever takes a worktree away ([`stop_at`]) finds it. The
//! gate is read under the same lock: a workspace that becomes untrusted, goes
//! to sleep or is archived either stops the start or finds the process. So the
//! gate only reads: whatever repairs the trust ends servers, under this lock.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::Child;

use super::client::{Reader, Writer};
use super::detect::Found;
use super::slots::Permit;
use crate::code_trust;
use crate::code_trust::in_use::{InUse, UntilExit};
use crate::db::Database;
use crate::env_provider::ResolvedEnv;
use crate::model::{Workspace, WorkspaceStatus};
use crate::process_tree::ProcessId;
#[cfg(unix)]
use crate::process_tree::{all_descendants, session_of};

pub(super) struct Entry {
    key: u64,
    /// The [`super::Handle`] it belongs to.
    owner: u64,
    tree: Tree,
    /// The worktree, and the project folder, which can be another worktree's.
    places: [PathBuf; 2],
    /// Set when it was ended on purpose.
    ended: Arc<AtomicBool>,
}

static RUNNING: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A number nothing else in this process has.
pub fn fresh() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(super) fn running() -> MutexGuard<'static, Vec<Entry>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The worktree's code may not run.
    Untrusted,
    /// Archived, asleep or deleted.
    Inactive,
    Spawn(String),
}

/// Whether a server may start for this workspace, in `root`. A server runs
/// project code (build scripts, macros, plugins), so this is the
/// untrusted-code gate; any doubt means no. The project folder counts as well
/// as the worktree: it can be in the worktree of another workspace, inside
/// this one or behind a link. Changes nothing, see [`self`].
pub fn may_start(
    db: &Path,
    workspace: &str,
    (worktree, root): (&Path, &Path),
    env: Option<&ResolvedEnv>,
) -> Result<(), Refused> {
    let db = Database::open(db).map_err(|_| Refused::Untrusted)?;
    let all = db.list_workspaces().map_err(|_| Refused::Untrusted)?;
    let active = |w: &Workspace| w.status == WorkspaceStatus::Active && !w.sleeping;
    let own = all.iter().find(|w| w.id == workspace && active(w));
    let own = own.ok_or(Refused::Inactive)?;
    let (worktree, root) = (real(worktree), real(root));
    let mut trusted = !own.code_trust.is_untrusted();
    let entered = code_trust::entered_workspace(&db, &root);
    if let Some(ws) = entered.map_err(|_| Refused::Untrusted)? {
        let elsewhere = ws.worktree_path.as_ref();
        if elsewhere.is_some_and(|tree| real(tree.as_ref()) != worktree) && !active(&ws) {
            return Err(Refused::Inactive);
        }
        trusted &= !ws.code_trust.is_untrusted();
    }
    for place in [&worktree, &root] {
        trusted &= !code_trust::for_spawn(place, env).is_untrusted();
    }
    trusted.then_some(()).ok_or(Refused::Untrusted)
}

/// The worktrees whose files a server uses that starts in `root`.
pub fn worktrees(db: &Path, (worktree, root): (&Path, &Path)) -> Vec<PathBuf> {
    let mut all = vec![real(worktree)];
    if let Ok(db) = Database::open(db) {
        let (entered, _) = code_trust::entered(&db, &real(root));
        if entered != all[0] {
            all.push(entered);
        }
    }
    all
}

/// A server and everything it started.
#[derive(Clone)]
struct Tree {
    id: ProcessId,
    #[cfg(windows)]
    job: Arc<crate::process::JobObject>,
}

impl Tree {
    /// Everything `pid` starts from now on belongs to it. On Windows it is
    /// suspended until then, so there is nothing it could have started before.
    fn of(pid: u32) -> Result<Self, String> {
        #[cfg(windows)]
        let job = {
            use crate::process::JobObject;
            let job = JobObject::with_process(pid).ok_or("no job object for it")?;
            if !crate::process::resume(pid) {
                return Err("it could not be resumed".into());
            }
            Arc::new(job)
        };
        Ok(Self {
            id: ProcessId::of(pid),
            #[cfg(windows)]
            job,
        })
    }

    /// What it started, for example `cargo check`, which leads a process
    /// group of its own. In its session they are found after it has gone too.
    fn helpers(&self) -> Vec<ProcessId> {
        #[cfg(unix)]
        {
            let below = all_descendants(self.id.pid).unwrap_or_default();
            let below = below.iter().map(|p| ProcessId::of(p.pid));
            below
                .chain(session_of(self.id).unwrap_or_default())
                .collect()
        }
        #[cfg(not(unix))]
        Vec::new()
    }

    /// End all of it, now.
    fn end(&self) {
        let pid = self.id.pid;
        if pid <= 1 || self.id.is_reused() {
            return;
        }
        #[cfg(unix)]
        {
            let helpers = self.helpers();
            // SAFETY: the server leads its own group (`setsid`).
            unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
            kill_all(helpers);
        }
        #[cfg(windows)]
        self.job.terminate();
    }
}

pub struct Process {
    key: u64,
    tree: Tree,
    /// Reaped when dropped, after [`Drop`] here has ended it.
    child: Child,
    ended: Arc<AtomicBool>,
    /// The end of what it printed to stderr.
    said: Arc<Mutex<Vec<String>>>,
    /// The project's files are not replaced under it.
    _in_use: Vec<UntilExit>,
    /// Given back when it is gone.
    permit: Option<Permit>,
}

/// Lines of stderr to keep.
const SAID: usize = 12;

/// A line of a stack trace, which says nothing to a user.
fn trace(line: &str) -> bool {
    let rest = line.trim_start();
    let number = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    let frame = number.len() < rest.len() && number.starts_with(": ");
    let place = line != rest && rest.starts_with("at ");
    frame || place || rest.to_lowercase().starts_with("stack backtrace:")
}

/// The error if one is named, else the last lines.
fn summary(said: &[String]) -> String {
    let lines = said.iter().map(|l| l.trim()).filter(|l| !l.is_empty());
    let lines: Vec<&str> = lines.collect();
    let error = lines.iter().position(|l| {
        let l = l.to_lowercase();
        l.starts_with("error") || l.contains("panicked at")
    });
    let from = error.unwrap_or(lines.len().saturating_sub(3));
    lines[from..]
        .iter()
        .take(3)
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
}

/// Read what a server prints and keep the last lines of it. A line can be
/// endless; only its beginning is held.
async fn keep_last(err: impl AsyncRead + Unpin, said: Arc<Mutex<Vec<String>>>) {
    let mut err = BufReader::new(err);
    let mut starts = true;
    let mut chunk = Vec::new();
    loop {
        chunk.clear();
        let read = (&mut err).take(4096).read_until(b'\n', &mut chunk).await;
        if !read.is_ok_and(|n| n > 0) {
            return;
        }
        let first = std::mem::replace(&mut starts, chunk.ends_with(b"\n"));
        let line = String::from_utf8_lossy(&chunk[..chunk.len().min(500)]);
        if !first || trace(&line) {
            continue;
        }
        let mut said = said.lock().unwrap_or_else(|e| e.into_inner());
        if said.len() == SAID {
            said.remove(0);
        }
        said.push(line.trim_end().to_owned());
    }
}

impl Process {
    /// Start `found` in `root` if `gate` lets it. `gate` must only read.
    pub fn start(
        owner: u64,
        found: &Found,
        (worktree, root): (&Path, &Path),
        (in_use, permit): (Vec<Arc<InUse>>, Permit),
        env: &ResolvedEnv,
        gate: impl FnOnce() -> Result<(), Refused>,
    ) -> Result<(Self, Reader, Writer), Refused> {
        let mut cmd = crate::process::command(&found.program);
        env.apply(&mut cmd);
        cmd.args(&found.args)
            .current_dir(root)
            .env("PATH", path_of(env))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        // SAFETY: `setsid` may be called between fork and exec. It makes a
        // group as well, so the app's signals do not reach the server.
        unsafe {
            cmd.pre_exec(|| match libc::setsid() {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        #[cfg(windows)]
        cmd.creation_flags(crate::process::SUSPENDED);
        let mut all = running();
        gate()?;
        let mut child = cmd.spawn().map_err(|e| Refused::Spawn(e.to_string()))?;
        let pid = child.id().unwrap_or_default();
        let tree = Tree::of(pid).map_err(|why| {
            let _ = child.start_kill();
            Refused::Spawn(why)
        })?;
        permit.started(pid);
        let key = fresh();
        let ended = Arc::new(AtomicBool::new(false));
        all.push(Entry {
            key,
            owner,
            tree: tree.clone(),
            places: [real(worktree), real(root)],
            ended: ended.clone(),
        });
        drop(all);
        let said = Arc::<Mutex<Vec<String>>>::default();
        if let Some(err) = child.stderr.take() {
            tokio::spawn(keep_last(err, said.clone()));
        }
        let pipes = child.stdout.take().zip(child.stdin.take());
        let process = Self {
            key,
            tree,
            child,
            ended,
            said,
            _in_use: in_use.into_iter().map(|u| UntilExit::new(u, pid)).collect(),
            permit: Some(permit),
        };
        let (out, input) = pipes.ok_or_else(|| Refused::Spawn("no pipes".into()))?;
        Ok((process, Box::new(out), Box::new(input)))
    }

    /// Returns when it has ended. Its pipes can stay open: what it started has
    /// them too.
    pub async fn ended(&mut self) {
        let _ = self.child.wait().await;
    }

    /// Someone ended it on purpose: no crash.
    pub fn was_ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    pub fn last_words(&self) -> String {
        summary(&self.said.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// What it started. Ask before it leaves: they are found through it.
    pub async fn helpers(&self) -> Vec<ProcessId> {
        let tree = self.tree.clone();
        let found = tokio::task::spawn_blocking(move || tree.helpers());
        found.await.unwrap_or_default()
    }

    /// Give a server that was asked to leave a moment, then end what is left
    /// of it and its helpers. Returns when it is gone.
    pub async fn leave(mut self, helpers: Vec<ProcessId>, limit: std::time::Duration) {
        self.ended.store(true, Ordering::Release);
        let id = self.tree.id;
        let gone = async || {
            while id.is_running() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        let _ = tokio::time::timeout(limit, gone()).await;
        let permit = self.permit.take();
        drop(self);
        kill_all(helpers);
        let _ = tokio::time::timeout(limit, gone()).await;
        drop(permit);
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let mut all = running();
        if let Some(i) = all.iter().position(|e| e.key == self.key) {
            all.remove(i);
            self.tree.end();
        }
    }
}

/// The `PATH` a server and the search for it use.
pub fn path_of(env: &ResolvedEnv) -> std::ffi::OsString {
    match env.vars.get("PATH") {
        Some(Some(path)) => crate::env::merge_path_with_enriched(path),
        _ => crate::env::enriched_path(),
    }
}

fn kill_all(helpers: Vec<ProcessId>) {
    #[cfg(unix)]
    for p in helpers.into_iter().filter(|p| p.pid > 1) {
        // The pid can be someone else's by now.
        if p.is_running() {
            // SAFETY: a plain signal send. A pid that is gone only fails.
            unsafe { libc::kill(p.pid as libc::pid_t, libc::SIGKILL) };
        }
    }
    #[cfg(not(unix))]
    let _ = helpers; // The job has ended them.
}

fn real(worktree: &Path) -> PathBuf {
    worktree.canonicalize().unwrap_or_else(|_| worktree.into())
}

/// End every server that works in `worktree`, now. Call it when the code
/// there may no longer run, or before the folder goes away. Safe to call for
/// any path, on any thread.
pub fn stop_at(worktree: &Path) {
    let real = real(worktree);
    let all = running();
    let there = |e: &&Entry| e.places.iter().any(|p| p.starts_with(&real));
    for e in all.iter().filter(there) {
        e.ended.store(true, Ordering::Release);
        e.tree.end();
    }
}

/// End every server of one [`super::Handle`]. For the app's exit.
pub fn stop_all(owner: u64) {
    for e in running().iter().filter(|e| e.owner == owner) {
        e.ended.store(true, Ordering::Release);
        e.tree.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_endless_line_is_cut() {
        let said = Arc::<Mutex<Vec<String>>>::default();
        let endless = tokio::io::repeat(b'x').take(1 << 22);
        keep_last(endless, said.clone()).await;
        keep_last(&b"error: no\nlast"[..], said.clone()).await;
        let said = said.lock().unwrap();
        let lengths: Vec<usize> = said.iter().map(String::len).collect();
        assert_eq!(lengths, [500, 9, 4]);
    }

    #[test]
    fn the_error_is_found_among_what_a_server_printed() {
        let kept = |text: &str| {
            let lines = text.lines().filter(|l| !trace(l)).map(str::to_owned);
            summary(&lines.collect::<Vec<_>>())
        };
        let rustup = "info: hello\nerror: no toolchain\nhelp: run rustup\n\nStack backtrace:\n   0: main\n  12: __libc_start_main\n             at ./x.c:3";
        assert_eq!(kept(rustup), "error: no toolchain\nhelp: run rustup");
        assert_eq!(kept("a\nb\nc\nd\n"), "b\nc\nd");
        assert_eq!(kept(""), "");
        let node = "Error: Cannot find module 'x'\n    at Function.load (a.js:1)\n12:30 later";
        assert_eq!(kept(node), "Error: Cannot find module 'x'\n12:30 later");
    }
}
