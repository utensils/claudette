//! Committing everything in a worktree, for a step of a workflow.
//!
//! The person's own commit: their name, hooks and signing, in the environment
//! they work in. So any of these commands can hang, on a hook or on a
//! passphrase nobody can type. Each has a time limit, gets no terminal and no
//! input, and is ended with everything it started.
//!
//! **Exactly one commit.** [`Attempt`] says what is about to be committed on
//! top of what. The caller keeps it before [`make`], and after an interrupted
//! one [`made`] tells whether that commit is there.

use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::env_provider::ResolvedEnv;
use crate::process_tree::start_id;

/// How long one git command may take, hooks and signing included.
pub const LIMIT: Duration = Duration::from_secs(10 * 60);
/// How long a git that was asked to end may clean up after itself.
const GRACE: Duration = Duration::from_secs(5);
/// How much of a command's output is kept, from its end.
const MAX_OUTPUT_BYTES: usize = 4 * 1024;
/// How often to try while another git has the index, as the one that shows the
/// workspace's changes does for a moment.
const LOCK_TRIES: u32 = 10;

/// A worktree, and what its git commands run with.
pub struct Worktree<'a> {
    pub path: &'a str,
    pub env: &'a ResolvedEnv,
    pub limit: Duration,
}

/// Why nothing was committed. The changes are still there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitError {
    /// The caller no longer wants it.
    Withdrawn,
    Failed(String),
}

impl From<String> for CommitError {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

/// Everything in the worktree, staged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub head: String,
    /// `None` when that is what `head` has already.
    pub tree: Option<String>,
}

/// One commit on its way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub base: String,
    pub tree: String,
    pub subject: String,
    /// The git that makes it, once it runs.
    pub process: Option<GitProcess>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitProcess {
    pub pid: u32,
    /// [`start_id`], because another process can get the pid later.
    pub started: String,
}

impl GitProcess {
    fn of(pid: u32) -> Option<Self> {
        Some(Self {
            pid,
            started: start_id(pid)?,
        })
    }

    fn runs(&self) -> bool {
        start_id(self.pid).as_ref() == Some(&self.started)
    }
}

impl Worktree<'_> {
    /// Stage every change git does not ignore.
    pub async fn stage(&self) -> Result<Staged, CommitError> {
        let head = self.head().await?;
        if self.git(&["symbolic-ref", "-q", "HEAD"]).await.is_err() {
            let why = "the worktree is not on a branch; a rebase or bisect may be unfinished";
            return Err(CommitError::Failed(why.into()));
        }
        // `add` would take the conflict markers for the solution.
        if !self.git(&["ls-files", "--unmerged"]).await?.is_empty() {
            let why = "the worktree has merge conflicts that are not resolved";
            return Err(CommitError::Failed(why.into()));
        }
        let mut tries = 0..LOCK_TRIES;
        while let Err(why) = self.git(&["add", "--all"]).await {
            wait_for_lock(why, &mut tries).await?;
        }
        let tree = self.git(&["write-tree"]).await?;
        let now = self.git(&["rev-parse", "HEAD^{tree}"]).await?;
        Ok(Staged {
            head,
            tree: (tree != now).then_some(tree),
        })
    }

    pub async fn head(&self) -> Result<String, CommitError> {
        self.git(&["rev-parse", "--verify", "HEAD^{commit}"]).await
    }

    /// Commit what is staged, and return the new head. `running` is told the
    /// process, and `withdrawn` ends it.
    pub async fn make(
        &self,
        attempt: &Attempt,
        body: &str,
        running: impl Fn(GitProcess),
        withdrawn: impl Future<Output = ()>,
    ) -> Result<String, CommitError> {
        let mut withdrawn = std::pin::pin!(withdrawn);
        let mut args = vec!["commit", "-m", attempt.subject.as_str()];
        if !body.is_empty() {
            args.extend(["-m", body]);
        }
        let mut tries = 0..LOCK_TRIES;
        while let Err(why) = self.run(&args, &running, withdrawn.as_mut()).await {
            // Its last hook can fail, or hang, after the commit was made.
            if let Ok(Some(head)) = self.made(attempt).await {
                return Ok(head);
            }
            wait_for_lock(why, &mut tries).await?;
        }
        self.head().await
    }

    /// The head, if it is `attempt`'s commit: on the same base, with the same
    /// files or the same subject. A hook can change either of the two.
    pub async fn made(&self, attempt: &Attempt) -> Result<Option<String>, CommitError> {
        let format = "--format=%H%n%P%n%T%n%s";
        let head = ["log", "-1", "--no-show-signature", format];
        let head = self.git(&head).await?;
        let mut lines = head.lines();
        let mut next = || lines.next().unwrap_or_default();
        let (commit, parents, tree, subject) = (next(), next(), next(), next());
        let is_it = parents.split(' ').next() == Some(attempt.base.as_str())
            && (tree == attempt.tree || subject == attempt.subject);
        Ok(is_it.then(|| commit.to_string()))
    }

    async fn git(&self, args: &[&str]) -> Result<String, CommitError> {
        self.run(args, |_| {}, std::future::pending()).await
    }

    /// Run git to its end, or end it.
    async fn run(
        &self,
        args: &[&str],
        running: impl FnOnce(GitProcess),
        withdrawn: impl Future<Output = ()>,
    ) -> Result<String, CommitError> {
        let name = args[0];
        let failed = |e: std::io::Error| CommitError::Failed(format!("git {name}: {e}"));
        let mut cmd = super::git_in(self.path)
            .await
            .map_err(|e| CommitError::Failed(e.to_string()))?;
        self.env.apply(&mut cmd);
        cmd.args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.spawn().map_err(failed)?;
        let pid = child.id();
        if let Some(process) = pid.and_then(GitProcess::of) {
            running(process);
        }
        let out = Tail::of(child.stdout.take());
        let err = Tail::of(child.stderr.take());
        let ended = tokio::select! {
            ended = child.wait() => Some(ended.map_err(failed)?),
            () = tokio::time::sleep(self.limit) => None,
            () = withdrawn => {
                end(&mut child).await;
                return Err(CommitError::Withdrawn);
            }
        };
        if ended.is_none() {
            end(&mut child).await;
        }
        let (out, err) = (out.read().await, err.read().await);
        if ended.is_some_and(|status: ExitStatus| status.success()) {
            return Ok(out);
        }
        // Git sends what a hook prints to stderr.
        let said = [err, out].map(|s| s.trim().to_string());
        let said = said.into_iter().filter(|s| !s.is_empty());
        let said = said.collect::<Vec<_>>().join("\n");
        let why = match ended {
            Some(status) if said.is_empty() => format!("git {name} failed: {status}"),
            Some(_) => format!("git {name} failed:\n{said}"),
            None => {
                let seconds = self.limit.as_secs();
                let limit = match seconds / 60 {
                    0 => format!("{seconds} seconds"),
                    minutes => format!("{minutes} minutes"),
                };
                format!(
                    "git {name} was ended after {limit}. A hook may hang, or git waits for a \
                     passphrase, which it cannot ask for here.\n{said}"
                )
            }
        };
        Err(CommitError::Failed(why.trim_end().into()))
    }
}

/// Wait for the index to come free, if that is `why` and `tries` are left.
async fn wait_for_lock(
    why: CommitError,
    tries: &mut std::ops::Range<u32>,
) -> Result<(), CommitError> {
    let locked = matches!(&why, CommitError::Failed(why) if why.contains("index.lock"));
    if !locked || tries.next().is_none() {
        return Err(why);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(())
}

/// Wait for a git an earlier start of the app left running, and end it after
/// `limit`: whether its commit is made must be known before another one.
pub async fn wait_for(process: &GitProcess, limit: Duration) {
    let gone = async {
        while process.runs() {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    if tokio::time::timeout(limit, gone).await.is_ok() {
        return;
    }
    signal(process.pid, false).await;
    tokio::time::sleep(GRACE).await;
    if process.runs() {
        signal(process.pid, true).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Ask git to end, so that it removes its lock files, and then make it.
async fn end(child: &mut tokio::process::Child) {
    let Some(pid) = child.id() else { return };
    signal(pid, false).await;
    let _ = tokio::time::timeout(GRACE, child.wait()).await;
    // Also when git is gone: a hook it started may not be.
    signal(pid, true).await;
    let _ = child.kill().await;
}

/// End `pid` and what it started. Both run in the group git leads.
#[cfg(unix)]
async fn signal(pid: u32, force: bool) {
    let Ok(group) = libc::pid_t::try_from(pid) else {
        return;
    };
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: `kill` takes no pointers. The group is the one `run` made for
    // this git; if it is empty by now, the call fails and does nothing.
    unsafe { libc::kill(-group, signal) };
}

/// End `pid` and what it started.
#[cfg(not(unix))]
async fn signal(pid: u32, _force: bool) {
    let _ = crate::process::command("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .output()
        .await;
}

/// The end of what a process prints.
struct Tail {
    text: Arc<Mutex<Vec<u8>>>,
    reading: tokio::task::JoinHandle<()>,
}

impl Tail {
    fn of(from: Option<impl AsyncRead + Unpin + Send + 'static>) -> Self {
        let text = Arc::new(Mutex::new(Vec::new()));
        let kept = text.clone();
        let reading = tokio::spawn(async move {
            let Some(mut from) = from else { return };
            let mut read = [0; 4096];
            while let Ok(n @ 1..) = from.read(&mut read).await {
                let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                kept.extend_from_slice(&read[..n]);
                let extra = kept.len().saturating_sub(MAX_OUTPUT_BYTES);
                kept.drain(..extra);
            }
        });
        Self { text, reading }
    }

    /// What there is. A process a hook left behind can keep the pipe open, so
    /// this does not wait for its end for long.
    async fn read(mut self) -> String {
        let wait = tokio::time::timeout(Duration::from_secs(1), &mut self.reading);
        if wait.await.is_err() {
            self.reading.abort();
        }
        let text = self.text.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&text).trim().to_string()
    }
}

#[cfg(all(test, unix))]
mod tests;
