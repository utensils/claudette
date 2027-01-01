//! What to start for a command: the file, found the way the workspace finds
//! it, and the environment.

use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::path::PathBuf;
use std::time::Instant;

use tempfile::TempPath;
use tokio::process::Command;

use super::{
    CommandSpec, Limits, NoResult, NotStarted, Outcome, StartedCommand, could_not_start, launch,
};
use crate::agent::environment::{build_agent_command, path_for_command};
use crate::env::WorkspaceEnv;
use crate::env_provider::nix_develop_command_wrap;

pub(super) struct Prepared {
    pub(super) cmd: Command,
    pub(super) program: PathBuf,
    /// See [`super::RunningCommand`].
    pub(super) began: Option<TempPath>,
}

/// Prints the PATH in a devshell after a word to find it by: a shell hook may
/// print too.
const PRINT_PATH: &str = r#"printf '\n%s%s\n' "$0" "$PATH""#;
const PATH_WORD: &str = "claudette-path:";

/// Says in a file that Nix did its part, and becomes the program, which gets
/// its arguments as they are. When the program cannot be started it takes that
/// back: Bash goes on after a failed `exec` if told to, other shells end and run
/// the trap.
const BEGIN: &str = r#"shopt -s execfail 2>/dev/null
trap ': > "$0"' EXIT
printf 1 > "$0" && exec "$@"
: > "$0"; exit 126"#;

/// Most that is kept of what Nix says went wrong.
const MAX_NIX_ERROR_CHARS: usize = 2000;

pub(super) fn check_trust(spec: &CommandSpec<'_>) -> Result<(), NoResult> {
    match crate::code_trust::for_spawn(spec.dir, spec.resolved_env).is_trusted() {
        true => Ok(()),
        false => Err(NoResult::NotTrusted),
    }
}

/// `at` is when the time of the command began. For the others see
/// [`super::start`].
pub(super) async fn prepare(
    spec: &CommandSpec<'_>,
    at: Instant,
    cancel: impl Future<Output = ()>,
    started: &mut impl FnMut(&StartedCommand) -> bool,
) -> Result<Prepared, NotStarted> {
    if !spec.dir.is_dir() {
        return Err(
            could_not_start(format!("The folder {} is missing", spec.dir.display())).into(),
        );
    }
    // Entering a devshell already runs code of the folder.
    check_trust(spec)?;
    if !uses_nix(spec) {
        let path = path_for_command(spec.resolved_env).await;
        let program = find_program(spec, &path)?;
        let cmd = command(spec, program.as_os_str(), spec.args).await;
        return Ok(Prepared {
            cmd,
            program,
            began: None,
        });
    }

    // Nix answers with an exit code of its own when it fails, which is not the
    // program's. So ask it first what it can find, and have it say when it
    // starts the program.
    let program = match is_name(spec.program) {
        true => find_program(spec, &devshell_path(spec, at, cancel, started).await?)?,
        false => find_program(spec, OsStr::new(""))?,
    };
    let began = tempfile::NamedTempFile::new().map_err(could_not_start)?;
    let began = began.into_temp_path();
    let mut args = vec!["-c".to_string(), BEGIN.to_string()];
    for path in [&*began, program.as_path()] {
        let path = path.to_str();
        args.push(
            path.ok_or_else(|| could_not_start("a path is not UTF-8"))?
                .into(),
        );
    }
    args.extend(spec.args.iter().cloned());
    Ok(Prepared {
        cmd: command(spec, OsStr::new("sh"), &args).await,
        program,
        began: Some(began),
    })
}

/// Whether an agent there, and so the command, is started by `nix develop`.
fn uses_nix(spec: &CommandSpec<'_>) -> bool {
    spec.resolved_env
        .is_some_and(|env| nix_develop_command_wrap(spec.dir, env, OsStr::new("sh"), &[]).is_some())
}

fn is_name(program: &str) -> bool {
    !program.contains(std::path::is_separator)
}

/// The file to run, by the PATH the command will have.
fn find_program(spec: &CommandSpec<'_>, path: &OsStr) -> Result<PathBuf, NoResult> {
    // A relative entry means the folder the command runs in, not the app's.
    let dirs = std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| spec.dir.join(dir));
    let path: Option<OsString> = std::env::join_paths(dirs).ok();
    which::which_in(spec.program, path, spec.dir).map_err(|_| NoResult::ProgramNotFound {
        program: spec.program.to_string(),
    })
}

/// Ask for the PATH in the devshell. The one the env provider reports can be
/// the host's, when it could not read it.
async fn devshell_path(
    spec: &CommandSpec<'_>,
    at: Instant,
    cancel: impl Future<Output = ()>,
    started: &mut impl FnMut(&StartedCommand) -> bool,
) -> Result<OsString, NotStarted> {
    let args = ["-c", PRINT_PATH, PATH_WORD].map(String::from);
    let ask = Prepared {
        cmd: command(spec, OsStr::new("sh"), &args).await,
        program: "nix".into(),
        began: None,
    };
    let limits = Limits {
        timeout: spec.limits.timeout.saturating_sub(at.elapsed()),
        ..spec.limits
    };
    let asked = launch(ask, &CommandSpec { limits, ..*spec }, Instant::now())?;
    let answer = match started(asked.started()) {
        true => asked.wait(cancel).await,
        false => asked.wait(std::future::ready(())).await,
    };
    let reason = match answer.outcome {
        Outcome::Passed if !answer.still_running => None,
        // What the hook started goes on, and the command would run beside it.
        Outcome::Passed => Some(could_not_start(
            "something that the devshell started could not be stopped",
        )),
        Outcome::NoResult {
            reason: NoResult::TimedOut { .. },
        } => Some(NoResult::TimedOut {
            after_seconds: spec.limits.timeout.as_secs(),
        }),
        Outcome::NoResult {
            reason: NoResult::Stopped,
        } => Some(NoResult::Stopped),
        _ => Some(could_not_start(nix_error(&answer.output.text))),
    };
    if let Some(reason) = reason {
        return Err(NotStarted {
            reason,
            still_running: answer.still_running,
        });
    }
    let mut lines = answer.output.text.lines().rev();
    let path = lines.find_map(|line| line.strip_prefix(PATH_WORD));
    path.map(OsString::from)
        .ok_or_else(|| could_not_start("`nix develop` did not run a command").into())
}

/// Without what a shell hook printed.
fn nix_error(output: &str) -> String {
    let said = output.find("error:").map(|at| &output[at..]);
    let said: String = said
        .unwrap_or("")
        .chars()
        .take(MAX_NIX_ERROR_CHARS)
        .collect();
    format!("`nix develop` failed: {}", said.trim_end())
        .trim_end_matches(": ")
        .to_string()
}

/// As an agent in the workspace is started, without what makes it that agent.
async fn command(spec: &CommandSpec<'_>, program: &OsStr, args: &[String]) -> Command {
    let built = build_agent_command(program, args, spec.dir, spec.resolved_env);
    let mut cmd = built.await.command;
    if let Some(env) = spec.workspace_env {
        let of_the_workspace = WorkspaceEnv {
            session_vars: Vec::new(),
            ..env.clone()
        };
        of_the_workspace.apply(&mut cmd);
    }
    crate::process::sanitize_claude_subprocess_env(&mut cmd);
    crate::process::sanitize_codex_subprocess_env(&mut cmd);
    remove_agent_variables(&mut cmd);
    cmd
}

/// How the names of the variables begin that tell a process which chat, agent
/// or factory it works for, and that let it act for one. They are set by
/// `agent_mcp::server`, `child_run`, the desktop app's factories and
/// `claudette agent run`.
const OF_AN_AGENT: [&str; 7] = [
    "CLAUDETTE_AGENT_",
    "CLAUDETTE_CHAT_",
    "CLAUDETTE_CHILD_",
    "CLAUDETTE_FACTORY_",
    "CLAUDETTE_HOOK_",
    "CLAUDETTE_MCP_",
    "CLAUDETTE_SESSION_",
];

/// Whether they were set for the command or are the app's own, which has them
/// when it was itself started by an agent.
fn remove_agent_variables(cmd: &mut Command) {
    let set = cmd.as_std().get_envs().map(|(name, _)| name.to_os_string());
    let names: Vec<OsString> = set
        .chain(std::env::vars_os().map(|(name, _)| name))
        .collect();
    for name in names {
        // Windows reads names without regard to case.
        let upper = name.to_string_lossy().to_ascii_uppercase();
        if OF_AN_AGENT.iter().any(|start| upper.starts_with(start)) {
            cmd.env_remove(name);
        }
    }
}
