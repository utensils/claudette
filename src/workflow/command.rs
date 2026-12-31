//! Runs one command to its end. Knows nothing of workflow runs.
//!
//! - **No shell.** The program gets its arguments as they are. It is found on
//!   the PATH of the workspace, not the app's.
//! - **The environment of an agent** in that workspace, no input, and on Unix a
//!   session of its own, so that nothing can ask a question on a terminal.
//! - **Nothing is left behind.** Whatever the command started and is still
//!   there when it ends, or when it is stopped, is asked to quit and then
//!   killed. That also happens when a [`RunningCommand`] is dropped.
//! - **Only an exit code is a result.** Everything else is a [`NoResult`].
//!
//! Between [`start`] and [`RunningCommand::wait`] the caller saves the
//! [`StartedCommand`]. After a restart, [`stop_leftover`] recognises the process
//! by it.
//!
//! Output and environment are never logged, and no `Debug` here shows them.

use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::process::Child;

use self::output::OutputReader;
pub use self::output::{CommandOutput, MAX_OUTPUT_BYTES};
use self::tree::Tree;
use crate::agent::environment::{build_agent_command, path_for_command};
use crate::env::WorkspaceEnv;
use crate::env_provider::{ResolvedEnv, nix_develop_command_wrap};
use crate::process_tree;

mod output;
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
    pub workspace_env: Option<&'a WorkspaceEnv>,
    pub limits: Limits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Counted from the start.
    pub timeout: Duration,
    pub grace: Duration,
    /// How long to wait for the end of the output once the command and all it
    /// started are gone. Only something that got away can hold it open.
    pub output_end: Duration,
}

impl Limits {
    /// For a step's `timeout_minutes`.
    pub fn for_step(timeout_minutes: Option<u32>) -> Self {
        let minutes = timeout_minutes.unwrap_or(DEFAULT_TIMEOUT_MINUTES);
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
    /// could ask: there is nothing to recognise then.
    pub start_id: Option<String>,
    /// The file the program's name led to.
    pub program: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResult {
    pub outcome: Outcome,
    pub output: CommandOutput,
    /// Until the command itself ended or was told to.
    pub duration_ms: u64,
    /// Something it started could not be stopped, so the workspace is not free.
    pub still_running: bool,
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
    /// Nothing was started, for another reason.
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
}

/// What became of a process that an earlier run of the app started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leftover {
    /// It does not run any more. Its pid may be another process's by now.
    NotRunning,
    Stopped,
    /// It, or something it started, could not be stopped, or that cannot be
    /// told.
    StillRunning,
}

/// A command that runs. Dropping it stops the command.
pub struct RunningCommand {
    started: StartedCommand,
    child: Child,
    /// `None` once it is being stopped.
    tree: Option<Tree>,
    output: Option<OutputReader>,
    at: Instant,
    limits: Limits,
}

/// Start the command. On `Err` nothing runs.
pub async fn start(spec: CommandSpec<'_>) -> Result<RunningCommand, NoResult> {
    if !spec.dir.is_dir() {
        return Err(could_not_start(format!(
            "The folder {} is missing",
            spec.dir.display()
        )));
    }
    let program = find_program(&spec).await?;
    let to_run = match found_by_nix(&spec) {
        true => OsStr::new(spec.program),
        false => program.as_os_str(),
    };
    let built = build_agent_command(to_run, spec.args, spec.dir, spec.resolved_env);
    let mut cmd = built.await.command;
    crate::process::sanitize_claude_subprocess_env(&mut cmd);
    crate::process::sanitize_codex_subprocess_env(&mut cmd);
    crate::agent::environment::apply_hook_bridge_env(&mut cmd, None);
    if let Some(env) = spec.workspace_env {
        env.apply(&mut cmd);
    }
    crate::child_run::apply_agent_identity(&mut cmd, None);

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

    // As late as possible: nothing is awaited from here to the start.
    if crate::code_trust::for_spawn(spec.dir, spec.resolved_env).is_untrusted() {
        return Err(NoResult::NotTrusted);
    }
    let child = cmd.spawn().map_err(could_not_start)?;
    // It holds the end of the pipe that was given to the command.
    drop(cmd);
    // Not waited for yet, so it has a pid.
    let pid = child.id().unwrap_or_default();
    let start_id = process_tree::start_id(pid);
    Ok(RunningCommand {
        tree: Some(Tree::new(pid, start_id.clone())),
        started: StartedCommand {
            pid,
            start_id,
            program,
        },
        child,
        output: Some(output),
        at: Instant::now(),
        limits: spec.limits,
    })
}

fn could_not_start(error: impl std::fmt::Display) -> NoResult {
    NoResult::CouldNotStart {
        error: error.to_string(),
    }
}

/// The file to run, by the PATH the command will have.
async fn find_program(spec: &CommandSpec<'_>) -> Result<PathBuf, NoResult> {
    let path = path_for_command(spec.resolved_env).await;
    // A relative entry means the folder the command runs in, not the app's.
    let dirs = std::env::split_paths(&path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| spec.dir.join(dir));
    let path: Option<OsString> = std::env::join_paths(dirs).ok();
    which::which_in(spec.program, path, spec.dir).map_err(|_| NoResult::ProgramNotFound {
        program: spec.program.to_string(),
    })
}

/// Whether an agent there, and so the command, is started by `nix develop`. It
/// looks up a bare name itself, in the devshell. That is the same file, unless
/// the env provider failed to read the PATH in there.
fn found_by_nix(spec: &CommandSpec<'_>) -> bool {
    let is_name = Path::new(spec.program).components().count() == 1;
    is_name
        && spec.resolved_env.is_some_and(|env| {
            nix_develop_command_wrap(spec.dir, env, OsStr::new(spec.program), &[]).is_some()
        })
}

impl RunningCommand {
    /// Save this before [`Self::wait`].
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
        // It is gone, so this only takes its exit status, unless it cannot be
        // killed.
        let _ = tokio::time::timeout(self.limits.grace, self.child.wait()).await;
        let output = match self.output.take() {
            Some(output) => output.finish(self.limits.output_end).await,
            None => CommandOutput::default(),
        };
        CommandResult {
            outcome,
            output,
            duration_ms,
            still_running: !stopped,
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

/// Stop a command that an earlier run of the app left behind, with everything
/// it started. A process that only has its pid is left alone. So is what the
/// command started when the command itself is gone: nothing then proves whose it
/// is.
pub async fn stop_leftover(started: &StartedCommand, grace: Duration) -> Leftover {
    let Some(start_id) = &started.start_id else {
        return Leftover::NotRunning;
    };
    let Ok(all) = process_tree::running() else {
        return Leftover::StillRunning;
    };
    let runs = all.iter().any(|p| p.pid == started.pid);
    if !runs || process_tree::start_id(started.pid).as_ref() != Some(start_id) {
        return Leftover::NotRunning;
    }
    let tree = Tree::new(started.pid, Some(start_id.clone()));
    match tree.stop_in_background(grace).await {
        Ok(true) => Leftover::Stopped,
        _ => Leftover::StillRunning,
    }
}
