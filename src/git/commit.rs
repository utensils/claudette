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
const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// How much of it goes into a reason, from its end.
const MAX_SAID_BYTES: usize = 4 * 1024;
/// How often to try while another git has the index, as the one that shows the
/// workspace's changes does for a moment.
const LOCK_TRIES: u32 = 10;

/// A worktree, and what its git commands run with.
pub struct Worktree<'a> {
    pub path: &'a str,
    pub env: &'a ResolvedEnv,
    pub limit: Duration,
}

/// Why git did not do it. What was not committed or pushed is still there.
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
    /// Stage every change git does not ignore. `withdrawn` ends it.
    pub async fn stage(&self, withdrawn: impl Future<Output = ()>) -> Result<Staged, CommitError> {
        let mut withdrawn = std::pin::pin!(withdrawn);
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
        if let Some(path) = self.nested_repository().await? {
            return Err(CommitError::Failed(format!(
                "{path} is a git repository of its own, and a commit would only hold a link to \
                 it. Move it away, ignore it, or make it a submodule."
            )));
        }
        let add = ["add", "--all"];
        let mut tries = 0..LOCK_TRIES;
        while let Err(why) = self.run(&add, |_| {}, withdrawn.as_mut()).await {
            wait_for_lock(why, &mut tries).await?;
        }
        let tree = self.git(&["write-tree"]).await?;
        let now = self.git(&["rev-parse", "HEAD^{tree}"]).await?;
        Ok(Staged {
            head,
            tree: (tree != now).then_some(tree),
        })
    }

    /// A repository or worktree inside this one that `add` records, or somebody
    /// staged, as a bare link. Not a submodule, which `.gitmodules` names.
    async fn nested_repository(&self) -> Result<Option<String>, CommitError> {
        // Git lists files, and a directory only if it is a repository.
        let untracked = ["ls-files", "--others", "--exclude-standard", "-z"];
        let untracked = self.git(&untracked).await?;
        if let Some(path) = untracked.split('\0').find(|path| path.ends_with('/')) {
            return Ok(Some(path.trim_end_matches('/').into()));
        }
        // `:<old mode> <new mode> <old id> <new id> <status>`, then the path.
        let staged = [
            "diff",
            "--cached",
            "--raw",
            "--no-renames",
            "--ignore-submodules=none",
            "-z",
            "HEAD",
            "--",
        ];
        let staged = self.git(&staged).await?;
        let mut staged = staged.split('\0');
        let mut links = Vec::new();
        while let (Some(change), Some(path)) = (staged.next(), staged.next()) {
            let mut modes = change.trim_start_matches(':').split(' ');
            if modes.next() != Some("160000") && modes.next() == Some("160000") {
                links.push(path);
            }
        }
        if links.is_empty() {
            return Ok(None);
        }
        let named = ["config", "--file", ".gitmodules", "-z", "--get-regexp"];
        let named = [&named[..], &[r"^submodule\..*\.path$"]].concat();
        // It fails when there is none.
        let named = self.git(&named).await.unwrap_or_default();
        let named: Vec<&str> = (named.split('\0'))
            .filter_map(|entry| Some(entry.split_once('\n')?.1))
            .collect();
        let link = links.into_iter().find(|link| !named.contains(link));
        Ok(link.map(str::to_string))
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

    /// The head, if `attempt`'s commit is in the branch: with the same files or
    /// the same subject, as a hook can change either of the two. Others may
    /// have committed on top of it since.
    pub async fn made(&self, attempt: &Attempt) -> Result<Option<String>, CommitError> {
        let since = format!("{}..HEAD", attempt.base);
        let log = ["log", "--first-parent", "--no-show-signature"];
        let log = [&log[..], &["--format=%T %s", &since, "--"]].concat();
        let log = self.git(&log).await?;
        let mut commits = log.lines().filter_map(|line| line.split_once(' '));
        let there =
            commits.any(|(tree, subject)| tree == attempt.tree || subject == attempt.subject);
        match there {
            true => self.head().await.map(Some),
            false => Ok(None),
        }
    }

    pub(super) async fn git(&self, args: &[&str]) -> Result<String, CommitError> {
        self.run(args, |_| {}, std::future::pending()).await
    }

    /// Run git to its end, or end it.
    async fn run(
        &self,
        args: &[&str],
        running: impl FnOnce(GitProcess),
        withdrawn: impl Future<Output = ()>,
    ) -> Result<String, CommitError> {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut cmd = self.command(args).await?;
        #[cfg(unix)]
        cmd.process_group(0);
        self.finish(cmd, args[0], running, withdrawn).await
    }

    /// Git in this worktree and its environment. On Unix the caller has it lead
    /// a group of its own, which is how [`end`] finds what it started.
    pub(super) async fn command(
        &self,
        args: &[&str],
    ) -> Result<tokio::process::Command, CommitError> {
        let mut cmd = super::git_in(self.path)
            .await
            .map_err(|e| CommitError::Failed(e.to_string()))?;
        self.env.apply(&mut cmd);
        cmd.args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Ok(cmd)
    }

    /// Run `cmd`, which is `git <name>`, to its end, or end it.
    pub(super) async fn finish(
        &self,
        mut cmd: tokio::process::Command,
        name: &str,
        running: impl FnOnce(GitProcess),
        withdrawn: impl Future<Output = ()>,
    ) -> Result<String, CommitError> {
        let failed = |e: std::io::Error| CommitError::Failed(format!("git {name}: {e}"));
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
        let said = [err, out].map(|s| end_of(&s).trim().to_string());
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

/// The last of `text`. A word that the limit cuts is left out whole: what is
/// left of a credential could not be told from other text.
fn end_of(text: &str) -> &str {
    let mut from = text.len().saturating_sub(MAX_SAID_BYTES);
    if from == 0 {
        return text;
    }
    while !text.is_char_boundary(from) {
        from += 1;
    }
    let rest = &text[from..];
    rest.find(char::is_whitespace).map_or("", |at| &rest[at..])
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
    if tokio::time::timeout(limit, gone).await.is_err() {
        end_leftover(process).await;
    }
}

/// End a git an earlier start of the app left running, and what it started.
/// Does nothing if it is gone, also when another process has its pid.
pub async fn end_leftover(process: &GitProcess) {
    for force in [false, true] {
        if !process.runs() {
            return;
        }
        signal(process.pid, force).await;
        let began = std::time::Instant::now();
        while process.runs() && began.elapsed() < GRACE {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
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
    let group = libc::pid_t::try_from(pid).ok();
    // 0 is this process's own group, and -1 everybody.
    let Some(group) = group.filter(|group| *group > 1) else {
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
