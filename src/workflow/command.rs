//! Runs one command to its end. Knows nothing of workflow runs.
//!
//! - **No shell.** The program gets its arguments as they are. It is found on
//!   the PATH of the workspace, not the app's.
//! - **The environment of an agent** in that workspace, without what belongs to
//!   the agent's chat. No input, and on Unix a session of its own, so that
//!   nothing can ask a question on a terminal.
//! - **Nothing is left behind.** Whatever the command started and is still
//!   there when it ends, or when it is stopped, is asked to quit and then
//!   killed. That also happens when a [`RunningCommand`] is dropped.
//! - **Only an exit code is a result.** Everything else is a [`NoResult`].
//!
//! The caller saves the [`StartedCommand`] of every process when [`start`] names
//! it. After a restart, [`stop_leftover`] recognises the process by it.
//!
//! Output and environment are never logged, and no `Debug` here shows them. Only
//! what Nix itself says went wrong is in [`NoResult::CouldNotStart`].
//!
//! [`StartedCommand`] and [`CommandResult`] are saved with a run, and read by
//! later versions: a field added to them, or to what is in them, needs
//! `#[serde(default)]`.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize, Serializer};
use tempfile::TempPath;
use tokio::process::Child;

pub use self::leftover::{Leftover, stop_leftover};
pub(super) use self::leftover::{may_run, stop_own};
use self::output::OutputReader;
pub use self::output::{CommandOutput, MAX_OUTPUT_BYTES};
use self::prepare::{Prepared, check_trust, prepare};
pub(super) use self::spared::Spared;
use self::tree::Tree;
use crate::env::WorkspaceEnv;
use crate::env_provider::ResolvedEnv;
use crate::process_tree;

mod leftover;
mod output;
mod prepare;
mod spared;
#[cfg(all(test, unix))]
mod tests;
mod tree;

/// How long a command may run when its step does not say.
pub const DEFAULT_TIMEOUT_MINUTES: u32 = 30;
/// How long something may take to quit before it is killed.
pub const STOP_GRACE: Duration = Duration::from_secs(5);

/// What to run, and where.
#[derive(Clone, Copy)]
pub struct CommandSpec<'a> {
    /// A name to look up, or a path. A relative one starts at `dir`.
    pub program: &'a str,
    pub args: &'a [String],
    /// The root of the worktree.
    pub dir: &'a Path,
    /// What the env providers say for the workspace, as for an agent.
    pub resolved_env: Option<&'a ResolvedEnv>,
    /// Its `session_vars` are an agent's and are left out.
    pub workspace_env: Option<&'a WorkspaceEnv>,
    pub limits: Limits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Counted from the call of [`start`].
    pub timeout: Duration,
    pub grace: Duration,
    /// How long to wait for the end of the output once the command and all it
    /// started are gone. Only something that got away can hold it open.
    pub output_end: Duration,
}

impl Limits {
    /// For a step's `timeout_minutes`. 0 is no limit anybody can mean, and is
    /// [`DEFAULT_TIMEOUT_MINUTES`] too.
    pub fn for_step(timeout_minutes: Option<u32>) -> Self {
        let minutes = timeout_minutes.filter(|minutes| *minutes > 0);
        let minutes = minutes.unwrap_or(DEFAULT_TIMEOUT_MINUTES);
        Self {
            timeout: Duration::from_secs(u64::from(minutes) * 60),
            grace: STOP_GRACE,
            output_end: Duration::from_secs(2),
        }
    }
}

/// What to save of a command that runs, before its result can matter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedCommand {
    pub pid: u32,
    /// Tells the process from a later one with the same pid
    /// ([`process_tree::start_id`]). `None` when it had ended before anybody
    /// could ask.
    pub start_id: Option<String>,
    /// Which start of the machine it ran in ([`process_tree::boot_id`]).
    pub boot_id: Option<String>,
    /// The file the program's name led to, in a Nix devshell the one in there.
    /// To show; what is not UTF-8 in it is lost when it is saved.
    #[serde(serialize_with = "as_text")]
    pub program: PathBuf,
}

fn as_text<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(&path.display())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResult {
    pub outcome: Outcome,
    pub output: CommandOutput,
    /// Until the command itself ended or was told to.
    pub duration_ms: u64,
    /// Something it started could not be stopped, so the workspace is not free.
    pub still_running: bool,
    /// The files that git tracks and that are not as they were when it began.
    /// This and the next are never from here: the workflow run looks, whatever
    /// the outcome.
    #[serde(default)]
    pub changed_files: Option<ChangedFiles>,
    /// It ended on another branch than it began on.
    #[serde(default)]
    pub changed_branch: Option<ChangedBranch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFiles {
    /// Some of them.
    pub files: Vec<String>,
    /// All of them.
    pub count: usize,
}

/// `None` is no branch: git calls it a detached HEAD.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedBranch {
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Outcome {
    /// Exit code 0.
    Passed,
    Failed {
        exit_code: i32,
    },
    NoResult {
        reason: NoResult,
    },
}

/// Why nothing can be said about what the command checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum NoResult {
    /// Nothing was started: the owner does not trust the code in the folder.
    NotTrusted,
    /// Nothing was started: no such program on the workspace's PATH.
    ProgramNotFound {
        program: String,
    },
    /// The program was not started, for another reason. Also when `nix develop`,
    /// which would have started it, failed.
    CouldNotStart {
        error: String,
    },
    /// Killed by a signal that did not come from here.
    Signal {
        signal: i32,
    },
    TimedOut {
        after_seconds: u64,
    },
    /// The caller stopped it.
    Stopped,
    /// It was started, but its end could not be read.
    Unknown {
        error: String,
    },
    /// It ended by itself, and left [`CommandResult::changed_files`]. Nobody saw
    /// those changes, so nothing may rest on them. This and the next ones are
    /// never from here: the workflow run says so.
    ChangedFiles,
    /// It ended by itself, and left [`CommandResult::changed_branch`].
    ChangedBranch,
    /// The app ended while it ran, or while it was about to.
    Interrupted,
}

impl NoResult {
    /// The name serde gives it.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotTrusted => "not_trusted",
            Self::ProgramNotFound { .. } => "program_not_found",
            Self::CouldNotStart { .. } => "could_not_start",
            Self::Signal { .. } => "signal",
            Self::TimedOut { .. } => "timed_out",
            Self::Stopped => "stopped",
            Self::Unknown { .. } => "unknown",
            Self::ChangedFiles => "changed_files",
            Self::ChangedBranch => "changed_branch",
            Self::Interrupted => "interrupted",
        }
    }
}

impl CommandResult {
    /// Of a command that did not run.
    pub fn not_run(reason: NoResult) -> Self {
        Self {
            outcome: no_result(reason),
            output: CommandOutput::default(),
            duration_ms: 0,
            still_running: false,
            changed_files: None,
            changed_branch: None,
        }
    }
}

/// A command that runs. Dropping it stops the command.
pub struct RunningCommand {
    started: StartedCommand,
    child: Child,
    /// `None` once it is being stopped.
    tree: Option<Tree>,
    output: Option<OutputReader>,
    /// For a command that `nix develop` starts: not empty once it did.
    began: Option<TempPath>,
    /// The call of [`start`].
    at: Instant,
    limits: Limits,
}

/// Why there is no [`RunningCommand`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotStarted {
    pub reason: NoResult,
    /// Something that was started to look up the program could not be stopped.
    pub still_running: bool,
}

impl From<NoResult> for NotStarted {
    fn from(reason: NoResult) -> Self {
        Self {
            reason,
            still_running: false,
        }
    }
}

/// Start the command.
///
/// With Nix, a devshell is entered first to look up the program. That runs code
/// of the folder, can take long and counts for the time limit. It ends when
/// `cancel` is ready; dropping this future only asks it to.
///
/// `began` is told of each process right after its start, to save it. If it
/// answers no, the process is stopped.
pub async fn start(
    spec: CommandSpec<'_>,
    cancel: impl Future<Output = ()>,
    mut began: impl FnMut(&StartedCommand) -> bool,
) -> Result<RunningCommand, NotStarted> {
    let at = Instant::now();
    let prepared = prepare(&spec, at, cancel, &mut began).await?;
    let running = launch(prepared, &spec, at)?;
    if began(&running.started) {
        return Ok(running);
    }
    let result = running.wait(std::future::ready(())).await;
    Err(NotStarted {
        reason: NoResult::Stopped,
        still_running: result.still_running,
    })
}

/// Nothing is awaited here, so what was checked last still holds.
fn launch(
    prepared: Prepared,
    spec: &CommandSpec<'_>,
    at: Instant,
) -> Result<RunningCommand, NoResult> {
    let Prepared {
        mut cmd,
        program,
        began,
    } = prepared;
    let (output, to) = OutputReader::start().map_err(could_not_start)?;
    let to_too = to.try_clone().map_err(could_not_start)?;
    cmd.stdin(Stdio::null()).stdout(to).stderr(to_too);
    #[cfg(unix)]
    // SAFETY: setsid may be called between fork and exec.
    unsafe {
        cmd.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    check_trust(spec)?;
    let mut child = cmd.spawn().map_err(could_not_start)?;
    // It holds the end of the pipe that was given to the command.
    drop(cmd);
    // It has a pid until it was waited for. 0 would mean a group of processes.
    let Some(pid) = child.id().filter(|pid| *pid != 0) else {
        let _ = child.start_kill();
        return Err(could_not_start("the process has no id"));
    };
    let start_id = process_tree::start_id(pid);
    Ok(RunningCommand {
        tree: Some(Tree::new(pid, start_id.clone())),
        started: StartedCommand {
            pid,
            start_id,
            boot_id: process_tree::boot_id(),
            program,
        },
        child,
        output: Some(output),
        began,
        at,
        limits: spec.limits,
    })
}

fn could_not_start(error: impl std::fmt::Display) -> NoResult {
    NoResult::CouldNotStart {
        error: error.to_string(),
    }
}

impl RunningCommand {
    pub fn started(&self) -> &StartedCommand {
        &self.started
    }

    /// Wait for the end, or until `cancel` is ready, which stops the command.
    /// Returns when nothing of it runs any more.
    pub async fn wait(mut self, cancel: impl Future<Output = ()>) -> CommandResult {
        let time_left = self.limits.timeout.saturating_sub(self.at.elapsed());
        // One that ended has its result, whatever else is ready.
        let outcome = tokio::select! {
            biased;
            ended = self.child.wait() => ended.map_or_else(
                |e| no_result(NoResult::Unknown { error: e.to_string() }),
                outcome_of,
            ),
            () = cancel => no_result(NoResult::Stopped),
            () = tokio::time::sleep(time_left) => no_result(NoResult::TimedOut {
                after_seconds: self.limits.timeout.as_secs(),
            }),
        };
        let duration_ms = self.at.elapsed().as_millis() as u64;

        let mut stopped = true;
        if let Some(tree) = self.tree.take() {
            // The thread could not be started: not stopped.
            let answer = tree.stop_in_background(self.limits.grace).await;
            stopped = answer.unwrap_or(false);
        }
        if !stopped {
            let _ = self.child.start_kill();
        }
        // If it is gone, this only takes its exit status.
        let ended = tokio::time::timeout(self.limits.grace, self.child.wait());
        if !matches!(ended.await, Ok(Ok(_))) {
            let _ = self.child.start_kill();
            stopped = false;
        }
        let outcome = match (outcome, &self.began) {
            (Outcome::Passed | Outcome::Failed { .. }, Some(began)) if is_empty(began) => {
                no_result(could_not_start("`nix develop` failed"))
            }
            (outcome, _) => outcome,
        };
        let output = match self.output.take() {
            Some(output) => output.finish(self.limits.output_end).await,
            None => CommandOutput::default(),
        };
        CommandResult {
            outcome,
            output,
            duration_ms,
            still_running: !stopped,
            changed_files: None,
            changed_branch: None,
        }
    }
}

impl Drop for RunningCommand {
    fn drop(&mut self) {
        let Some(mut tree) = self.tree.take() else {
            return;
        };
        if self.started.start_id.is_none() {
            // Not known by its start, but it is still this child.
            let _ = self.child.start_kill();
        }
        // Right here, in case the app quits before the thread gets to it.
        tree.ask_to_quit();
        drop(tree.stop_in_background(self.limits.grace));
    }
}

/// Also when it cannot be read.
fn is_empty(file: &Path) -> bool {
    std::fs::metadata(file).map_or(true, |meta| meta.len() == 0)
}

fn no_result(reason: NoResult) -> Outcome {
    Outcome::NoResult { reason }
}

fn outcome_of(status: ExitStatus) -> Outcome {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return no_result(NoResult::Signal { signal });
    }
    match status.code() {
        Some(0) => Outcome::Passed,
        Some(exit_code) => Outcome::Failed { exit_code },
        None => no_result(NoResult::Unknown {
            error: status.to_string(),
        }),
    }
}
