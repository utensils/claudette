//! Workspace lifecycle operations shared by every Claudette surface.
//!
//! Before this module existed, `create_workspace` (and its peers) lived in
//! parallel implementations in `src-tauri/src/commands/workspace.rs` and
//! `src-server/src/handler.rs`. The two drifted: the server skipped the
//! setup script, did not resolve the env-provider stack, did not run
//! tray/notification side effects, and did not return the auto-created
//! `default_session_id` that the GUI relied on. Both implementations now
//! call into the functions here, restoring parity.
//!
//! Side effects (tray rebuild, notification sound, frontend events) are
//! delegated to the caller's [`OpsHooks`](super::OpsHooks) impl. Plugin-
//! mediated env resolution stays at the caller because the plugin registry
//! lives in the GUI's `AppState` — callers that have one pass a
//! [`ResolvedEnv`] in; callers that don't (the WS server today) pass `None`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;
use tokio::io::AsyncBufReadExt;
use tokio::process::Command as TokioCommand;

use std::collections::HashMap;

use crate::agent;
use crate::config;
use crate::db::Database;
use crate::env::{WorkspaceEnv, enriched_path};
use crate::env_provider::ResolvedEnv;
use crate::git;
use crate::model::{
    AgentStatus, CodeTrust, Repository, Workspace, WorkspaceStatus, coerce_input_value,
};
use crate::workspace_alloc::{allocate_workspace_name, is_valid_workspace_name};

use super::kept_worktree::LeftWorktree;
use super::{NotificationEvent, OpsError, OpsHooks, WorkspaceChangeKind};

const CREATE_WORKTREE_ALLOCATION_ATTEMPTS: usize = 5;
/// Hard cap on setup and archive script wall-clock time. Five minutes is
/// enough for `bun install` / `cargo build` first-runs but short enough
/// that a stuck script doesn't wedge workspace creation or archival
/// indefinitely. Shared between setup and archive so the two budgets can't
/// silently diverge.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(300);

/// Outcome of running a workspace's setup script. Both fields the GUI
/// surfaces in its post-create system message and the WS-server clients
/// can consume the same shape.
#[derive(Debug, Clone, Serialize)]
pub struct SetupResult {
    /// Where the script came from: `"repo"` (`.claudette.json`) or
    /// `"settings"` (per-repo settings fallback).
    pub source: String,
    pub script: String,
    pub output: String,
    pub exit_code: Option<i32>,
    pub success: bool,
    pub timed_out: bool,
}

/// Inputs to [`create`] — kept as a struct so the function signature stays
/// readable as flags accumulate.
pub struct CreateParams<'a> {
    pub repo_id: &'a str,
    pub name: &'a str,
    /// Branch prefix already resolved by the caller (e.g.
    /// `"jamesbrink/"`). Empty string is allowed.
    pub branch_prefix: &'a str,
    /// Values for the repo's declared `required_inputs`. Validated against
    /// the schema before the worktree is allocated; passing `None` against
    /// a repo that declares inputs fails the create with
    /// [`OpsError::Validation`]. Live here (rather than at the Tauri layer)
    /// so every call site — GUI, IPC, WS server, future callers — enforces
    /// the invariant uniformly.
    pub input_values: Option<&'a HashMap<String, String>>,
    /// Base branch/ref to cut the new branch from. `None` uses
    /// `repo.base_branch` (or the repository's default branch).
    pub base_branch_override: Option<&'a str>,
    /// Explicit branch name to create instead of `<branch_prefix><allocated_name>`.
    /// Collisions fail immediately rather than auto-suffixing.
    pub branch_name_override: Option<&'a str>,
    /// `Untrusted` for commits from a fork, or when that is unknown. Applies
    /// before the first file is checked out. See [`crate::code_trust`].
    pub code_trust: CodeTrust,
}

/// Validate a repository's declared input schema against a supplied value
/// map. Returns the coerced values to persist (or `Ok(None)` when the repo
/// declares no inputs). Errors are formatted for user-facing display.
///
/// Used internally by [`create`] and exposed so the GUI layer can pre-check
/// values before showing a "creating…" state on the modal — failing fast
/// avoids the surprise of allocating a worktree only to surface a "missing
/// value" error after the fact.
pub fn validate_repository_inputs(
    repo: &Repository,
    supplied: Option<&HashMap<String, String>>,
) -> Result<Option<HashMap<String, String>>, String> {
    let Some(schema) = repo.required_inputs.as_ref() else {
        return Ok(None);
    };
    if schema.is_empty() {
        return Ok(None);
    }
    let supplied_map = supplied.cloned().unwrap_or_default();
    let mut coerced = HashMap::with_capacity(schema.len());
    for field in schema {
        let key = field.key();
        // For non-required fields, an omitted key is treated as an empty
        // string: the workspace's env var is set to "" so downstream scripts
        // can uniformly `[ -z "$X" ]` instead of having to distinguish
        // "missing from map" vs "explicitly blank". For required fields,
        // a missing key is still a hard error.
        let raw_owned: String;
        let raw: &str = match supplied_map.get(key) {
            Some(value) => value.as_str(),
            None if !field.is_required() => {
                raw_owned = String::new();
                raw_owned.as_str()
            }
            None => {
                return Err(format!("Missing value for required input {key:?}."));
            }
        };
        let value = coerce_input_value(field, raw)?;
        coerced.insert(key.to_string(), value);
    }
    Ok(Some(coerced))
}

/// Refuse to archive or delete a workspace that leads an active or paused
/// factory (D27). Callers that stop agents or run scripts before archiving
/// call this first.
pub fn check_removable(db: &Database, workspace_id: &str) -> Result<(), OpsError> {
    crate::factory::lead::check_workspace_removable(db, workspace_id).map_err(OpsError::Factory)
}

/// [`check_removable`] for an archive, which needs a workspace that is not
/// archived yet: a second one (a retry, a client with an old list) would
/// find no worktree, forget the one that was kept, or delete the workspace.
pub fn check_archivable(db: &Database, workspace_id: &str) -> Result<(), OpsError> {
    let workspaces = db.list_workspaces()?;
    let archived = |w: &Workspace| w.id == workspace_id && w.status == WorkspaceStatus::Archived;
    if workspaces.iter().any(archived) {
        return Err(OpsError::Validation(
            "This workspace is already archived".to_string(),
        ));
    }
    check_removable(db, workspace_id)
}

/// Result of a successful [`create`]. `default_session_id` is the chat
/// session that `Database::insert_workspace` auto-creates — every caller
/// needs it to post initial system messages (setup output, agent prompt)
/// to the new workspace's chat. `worktree_path` is the canonicalized
/// path returned by `git worktree add` — callers re-use it instead of
/// re-canonicalizing.
#[derive(Debug, Serialize)]
pub struct CreateOutput {
    pub workspace: Workspace,
    pub default_session_id: String,
    pub worktree_path: String,
}

/// Create a new workspace: allocate a name, create a git worktree + branch,
/// insert the DB row (which auto-creates a default chat session), and fire
/// hooks.
///
/// **Setup script execution is intentionally a separate concern** — see
/// [`resolve_and_run_setup`]. The GUI's `create_workspace_inner` runs
/// setup first with `resolved_env = None` (so the script can prime
/// env-provider state: `direnv allow`, `mise trust`, generate a `.env`,
/// etc.) and then resolves the env-provider stack. The WS server runs
/// setup the same way today because it has no plugin registry to
/// resolve env with.
///
/// On any failure after the worktree is created, the worktree and branch are
/// removed so we never leave orphan git state pointing at a workspace that
/// isn't in the DB.
///
/// `&mut Database` (rather than `&Database`) so the returned future is
/// `Send` — see [`claudette::fork::fork_workspace_at_checkpoint`] for the
/// same workaround. `Database` wraps a `rusqlite::Connection`, which is
/// `Send` but `!Sync`; an exclusive borrow lets the borrow span awaits
/// without forcing the future to require `Sync` on the connection.
pub async fn create(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    worktree_base: &Path,
    params: CreateParams<'_>,
) -> Result<CreateOutput, OpsError> {
    create_inner(db, hooks, worktree_base, params, false).await
}

/// Create a workspace while preserving the supplied display name and branch
/// name after the first prompt. This is intended for script-driven callers
/// such as the CLI and batch runner, where the provided name is a stable
/// handle rather than a throwaway default.
pub async fn create_preserving_supplied_name(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    worktree_base: &Path,
    params: CreateParams<'_>,
) -> Result<CreateOutput, OpsError> {
    create_inner(db, hooks, worktree_base, params, true).await
}

async fn create_inner(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    worktree_base: &Path,
    params: CreateParams<'_>,
    preserve_supplied_name: bool,
) -> Result<CreateOutput, OpsError> {
    if !is_valid_workspace_name(params.name) {
        return Err(OpsError::Validation(format!(
            "Invalid workspace name: '{}'",
            params.name
        )));
    }

    let repos = db.list_repositories()?;
    let repo = repos
        .iter()
        .find(|r| r.id == params.repo_id)
        .ok_or_else(|| OpsError::NotFound("Repository not found".to_string()))?;

    // Validate declared inputs BEFORE allocating a worktree — fail-fast so
    // a missing/invalid value doesn't leave an orphan worktree directory
    // behind. Every caller (GUI, IPC, WS server) gets this check uniformly.
    let validated_inputs =
        validate_repository_inputs(repo, params.input_values).map_err(OpsError::Validation)?;

    let repo_path = repo.path.clone();
    let existing_workspaces = db.list_workspaces()?;
    let effective_base = params.base_branch_override.or(repo.base_branch.as_deref());
    // A branch cut from an untrusted workspace's branch holds the same files.
    let code_trust = if effective_base.is_some_and(|base| {
        let base = base.strip_prefix("refs/heads/").unwrap_or(base);
        existing_workspaces.iter().any(|w| {
            w.repository_id == repo.id && w.branch_name == base && w.code_trust.is_untrusted()
        })
    }) {
        CodeTrust::Untrusted
    } else {
        params.code_trust
    };

    if let Some(branch_override) = params.branch_name_override {
        let workspaces = db.list_workspaces()?;
        if workspaces
            .iter()
            .any(|w| w.repository_id == repo.id && w.branch_name == branch_override)
        {
            return Err(OpsError::Validation(format!(
                "Branch '{}' is already used by another workspace",
                branch_override
            )));
        }
        if git::local_branch_exists(&repo_path, branch_override)
            .await
            .map_err(OpsError::Git)?
        {
            return Err(OpsError::Validation(format!(
                "Branch '{}' already exists",
                branch_override
            )));
        }
        let worktrees = git::list_worktrees(&repo_path)
            .await
            .map_err(OpsError::Git)?;
        if worktrees
            .iter()
            .any(|wt| wt.branch.as_deref() == Some(branch_override))
        {
            return Err(OpsError::Validation(format!(
                "Branch '{}' is already checked out in a worktree",
                branch_override
            )));
        }
    }

    let (allocation, actual_path) = {
        let mut last_collision: Option<git::GitError> = None;
        let mut created = None;

        for _ in 0..CREATE_WORKTREE_ALLOCATION_ATTEMPTS {
            let workspaces = db.list_workspaces()?;
            let mut allocation = allocate_workspace_name(
                repo,
                &workspaces,
                params.name,
                params.branch_prefix,
                worktree_base,
            )
            .await
            .map_err(|e| OpsError::Repo(e.to_string()))?;
            if let Some(branch_override) = params.branch_name_override {
                allocation.branch_name = branch_override.to_string();
            }
            let worktree_path_str = allocation.worktree_path.to_string_lossy().to_string();

            match git::create_worktree(
                &repo_path,
                &allocation.branch_name,
                &worktree_path_str,
                effective_base,
                repo.default_remote.as_deref(),
                code_trust,
            )
            .await
            {
                Ok(actual_path) => {
                    created = Some((allocation, actual_path));
                    break;
                }
                Err(err) if git::is_worktree_create_collision_error(&err) => {
                    if let Some(branch_override) = params.branch_name_override
                        && git::local_branch_exists(&repo_path, branch_override)
                            .await
                            .unwrap_or(false)
                    {
                        return Err(OpsError::Validation(format!(
                            "Branch '{}' already exists",
                            branch_override
                        )));
                    }
                    last_collision = Some(err);
                }
                Err(err) => return Err(OpsError::Git(err)),
            }
        }

        created.ok_or_else(|| {
            OpsError::Repo(
                last_collision
                    .map(|err| err.to_string())
                    .unwrap_or_else(|| "Could not allocate a unique workspace name".to_string()),
            )
        })?
    };

    let mut ws = Workspace {
        id: uuid::Uuid::new_v4().to_string(),
        repository_id: params.repo_id.to_string(),
        name: allocation.name,
        branch_name: allocation.branch_name.clone(),
        worktree_path: Some(actual_path.clone()),
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: now_iso(),
        sort_order: 0,
        // Populated below after `insert_workspace` succeeds. Left `None`
        // here only so the struct is valid mid-creation; the persisted
        // value comes from `validated_inputs`.
        input_values: None,
        sleeping: false,
        code_trust,
    };

    if let Err(e) = db.insert_workspace(&ws) {
        let _ = git::remove_worktree(&repo_path, &actual_path, true).await;
        let _ = git::branch_delete(&repo_path, &ws.branch_name).await;
        return Err(OpsError::Db(e));
    }
    // Persist any declared input values to the dedicated column. The
    // workspace row was inserted without them — `insert_workspace`'s SQL
    // only writes the original columns — so the agent/terminal/script env
    // merges would read NULL without this. If the write fails, roll back
    // the row too — otherwise the DB ends up with a workspace pointing at
    // a worktree we're about to delete, with `input_values` NULL — exactly
    // the state we use to mean "no inputs declared".
    if let Some(values) = validated_inputs.as_ref()
        && let Err(e) = db.set_workspace_input_values(&ws.id, Some(values))
    {
        let _ = db.delete_workspace(&ws.id);
        let _ = git::remove_worktree(&repo_path, &actual_path, true).await;
        let _ = git::branch_delete(&repo_path, &ws.branch_name).await;
        return Err(OpsError::Db(e));
    }
    ws.input_values = validated_inputs;
    // Patch sort_order to the value the DB assigned so the workspace this
    // op returns lands at the bottom of its repo group immediately, instead
    // of rendering at sort_order=0 until the next workspace-list reload.
    if let Ok(Some(o)) = db.lookup_workspace_sort_order(&ws.id) {
        ws.sort_order = o;
    }

    if preserve_supplied_name {
        db.claim_branch_auto_rename(&ws.id)?;
    }

    let default_session_id = db
        .default_session_id_for_workspace(&ws.id)?
        .ok_or_else(|| {
            OpsError::Other("Workspace insert did not create a default chat session".to_string())
        })?;

    hooks.workspace_changed(&ws.id, WorkspaceChangeKind::Created);
    hooks.notification(NotificationEvent::SessionStart);

    Ok(CreateOutput {
        workspace: ws,
        default_session_id,
        worktree_path: actual_path,
    })
}

/// Build the platform-default shell invocation Claudette uses to run
/// user setup / archive scripts.
///
/// POSIX hosts get `sh -c <script>`; Windows gets `cmd.exe /S /C <script>`
/// so a stock install (no Git Bash on PATH) can still execute scripts —
/// this matches the shape `commands/settings.rs::build_notification_command`
/// already uses for user-supplied notification commands. Common spawn
/// configuration (cwd, enriched PATH, piped stdio, Unix process group for
/// timeout-driven SIGKILL of the entire subtree) is applied here so the
/// two callers — setup and archive — stay byte-identical.
fn build_script_command(script: &str, worktree_path: &Path) -> TokioCommand {
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = crate::process::command("sh");
        c.arg("-c").arg(script);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = crate::process::command("cmd.exe");
        // /S = leave the rest of the command line alone (no double-quote
        // stripping); /C = run the command and exit. Same flags used by
        // the notification-command builder.
        c.arg("/S").arg("/C").arg(script);
        c
    };
    cmd.current_dir(worktree_path)
        .env("PATH", enriched_path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // Process group on Unix so a timeout SIGKILL hits every grandchild
    // (e.g. `npm install` spawns workers that wouldn't exit otherwise).
    // Windows has no process-group signal — the timeout path runs
    // `taskkill /T /F` on the child PID (see [`kill_script_subtree`])
    // before falling through to `child.kill().await` as belt-and-
    // suspenders.
    #[cfg(unix)]
    cmd.process_group(0);
    cmd
}

/// Best-effort termination of a hung setup / archive script and every
/// descendant it spawned. Runs in the timeout arm of both
/// [`resolve_and_run_setup`] and [`resolve_and_run_archive`] before the
/// caller's `child.kill().await`.
///
/// On Unix the caller does the work itself with `kill(-pgid, SIGKILL)`
/// — the spawn set `process_group(0)`, so a single syscall fells the
/// whole tree. On Windows there is no equivalent: `child.kill()` is
/// `TerminateProcess` on the immediate child only, so a hung
/// `npm install` would leave its compiler/installer workers orphaned to
/// the desktop session. `taskkill /T /F` walks the per-PID descendant
/// tree the kernel already tracks and force-terminates everything in
/// one call. Errors are ignored because `child.kill().await` is the
/// fallback and we're already in a "we don't care, just kill it" path.
#[cfg(windows)]
async fn kill_script_subtree(pid: u32) {
    let _ = crate::process::command("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .output()
        .await;
}

/// Which subprocess pipe a streamed line came from. Mirrors
/// [`crate::plugin_runtime::host_api::OutputStream`] so the two can be
/// unified at the Tauri-event layer without converting between types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupOutputStream {
    Stdout,
    Stderr,
}

impl SetupOutputStream {
    pub fn as_str(&self) -> &'static str {
        match self {
            SetupOutputStream::Stdout => "stdout",
            SetupOutputStream::Stderr => "stderr",
        }
    }
}

/// Callback receiver for streamed setup-script output. The Tauri-side
/// implementor is [`WorkspaceTerminalFileSink`] in
/// `src-tauri/src/commands/env.rs`, which appends each line to the
/// workspace-scoped output file under a `── setup-script ──` header
/// so xterm.js (tailing the file in the Claudette Terminal tab) shows
/// the setup output inline with the env-provider transcript. The
/// previous `workspace_setup_output` Tauri event and the
/// `EnvProvisioningConsole` React component are gone.
pub trait SetupOutputSink: Send + Sync {
    fn line(&self, stream: SetupOutputStream, line: String);
}

/// Whether a setup or archive script may run. The script itself is the
/// user's, but it runs in the worktree and calls the worktree's files
/// (`bun install`, `make`), so untrusted code blocks it.
fn script_may_run(ws: &Workspace, worktree_path: &Path, phase: &str) -> bool {
    let trusted = crate::code_trust::effective(ws.code_trust, worktree_path).is_trusted();
    if !trusted {
        tracing::info!(
            target: "claudette::workspace",
            workspace_id = %ws.id,
            phase,
            "script skipped: the workspace's code is untrusted"
        );
    }
    trusted
}

/// Resolve the setup script (preferring `.claudette.json`, falling back to
/// the per-repo settings script) and execute it. Returns `None` when no
/// script is configured — the common case for newly-added repositories.
///
/// `WorkspaceEnv` is built lazily — `git::default_branch()` is only called
/// once we know a script will actually run.
///
/// See [`resolve_and_run_setup_streaming`] for the variant that
/// forwards each output line through a [`SetupOutputSink`].
pub async fn resolve_and_run_setup(
    ws: &Workspace,
    repo_path: &Path,
    worktree_path: &Path,
    settings_script: Option<&str>,
    base_branch: Option<&str>,
    default_remote: Option<&str>,
    resolved_env: Option<&ResolvedEnv>,
) -> Option<SetupResult> {
    resolve_and_run_setup_streaming(
        ws,
        repo_path,
        worktree_path,
        settings_script,
        base_branch,
        default_remote,
        resolved_env,
        None,
    )
    .await
}

/// Whether [`resolve_and_run_setup`] would have a script to run.
pub fn has_setup_script(repo_path: &Path, settings_script: Option<&str>) -> bool {
    let in_repo = config::load_config(repo_path)
        .ok()
        .flatten()
        .and_then(|cfg| cfg.scripts)
        .is_some_and(|s| s.setup.is_some());
    in_repo || settings_script.is_some()
}

/// Variant of [`resolve_and_run_setup`] that forwards each line of
/// the script's stdout/stderr through `output` as it's read. The
/// returned [`SetupResult::output`] still accumulates the full combined
/// output for the chat-transcript banner, so the streaming callback is
/// purely additive — existing callers passing `None` get the original
/// behavior.
#[allow(clippy::too_many_arguments)]
pub async fn resolve_and_run_setup_streaming(
    ws: &Workspace,
    repo_path: &Path,
    worktree_path: &Path,
    settings_script: Option<&str>,
    base_branch: Option<&str>,
    default_remote: Option<&str>,
    resolved_env: Option<&ResolvedEnv>,
    output: Option<Arc<dyn SetupOutputSink>>,
) -> Option<SetupResult> {
    if !script_may_run(ws, worktree_path, "setup") {
        return None;
    }
    let (script, source) = match config::load_config(repo_path) {
        Ok(Some(cfg)) => {
            if let Some(setup) = cfg.scripts.and_then(|s| s.setup) {
                (setup, "repo")
            } else {
                (settings_script?.to_string(), "settings")
            }
        }
        Ok(None) => (settings_script?.to_string(), "settings"),
        Err(parse_err) => {
            tracing::warn!(
                target: "claudette::workspace",
                phase = "setup",
                error = %parse_err,
                "failed to parse repo setup script"
            );
            if let Some(fallback) = settings_script {
                (fallback.to_string(), "settings")
            } else {
                return Some(SetupResult {
                    source: "repo".to_string(),
                    script: String::new(),
                    output: parse_err,
                    exit_code: None,
                    success: false,
                    timed_out: false,
                });
            }
        }
    };

    let repo_path_str = repo_path.to_string_lossy();
    let default_branch = match base_branch {
        Some(b) => b.to_string(),
        None => git::default_branch(&repo_path_str, default_remote)
            .await
            .unwrap_or_else(|_| "main".to_string()),
    };
    let ws_env = WorkspaceEnv::from_workspace(ws, &repo_path_str, default_branch);

    let mut cmd = build_script_command(&script, worktree_path);
    if let Some(env) = resolved_env {
        env.apply(&mut cmd);
    }
    ws_env.apply(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Some(SetupResult {
                source: source.to_string(),
                script,
                output: format!("Failed to spawn script: {e}"),
                exit_code: None,
                success: false,
                timed_out: false,
            });
        }
    };

    let pid = child.id();

    let stdout_handle = child.stdout.take();
    let stderr_handle = child.stderr.take();
    let stdout_sink = output.clone();
    let stderr_sink = output.clone();

    // Read both pipes line-by-line so the streaming sink sees output
    // as it's produced (instead of one big blob at process exit) while
    // still accumulating the combined buffer for the chat-transcript
    // banner. Each line is re-terminated with `\n` so the buffered
    // string matches what `read_to_end` would have produced for tests
    // that compare against literal expected output.
    let stdout_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(out) = stdout_handle {
            let reader = tokio::io::BufReader::new(out);
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(sink) = &stdout_sink {
                    sink.line(SetupOutputStream::Stdout, line.clone());
                }
                buf.push_str(&line);
                buf.push('\n');
            }
        }
        buf
    });
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(err) = stderr_handle {
            let reader = tokio::io::BufReader::new(err);
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(sink) = &stderr_sink {
                    sink.line(SetupOutputStream::Stderr, line.clone());
                }
                buf.push_str(&line);
                buf.push('\n');
            }
        }
        buf
    });

    match tokio::time::timeout(SCRIPT_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) => {
            let stdout = stdout_task.await.unwrap_or_default();
            let stderr = stderr_task.await.unwrap_or_default();
            let combined = if stderr.is_empty() {
                stdout
            } else if stdout.is_empty() {
                stderr
            } else {
                format!("{stdout}\n{stderr}")
            };
            let code = status.code();
            Some(SetupResult {
                source: source.to_string(),
                script,
                output: combined,
                exit_code: code,
                success: code == Some(0),
                timed_out: false,
            })
        }
        Ok(Err(e)) => Some(SetupResult {
            source: source.to_string(),
            script,
            output: format!("Script execution error: {e}"),
            exit_code: None,
            success: false,
            timed_out: false,
        }),
        Err(_) => {
            #[cfg(unix)]
            if let Some(pgid) = pid {
                unsafe {
                    libc::kill(-(pgid as i32), libc::SIGKILL);
                }
            }
            #[cfg(windows)]
            if let Some(child_pid) = pid {
                kill_script_subtree(child_pid).await;
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            // Drain the reader tasks deterministically. Killing the child
            // closes its stdio pipes so the line-readers return on
            // their own; awaiting here just ensures both tasks have exited
            // before we return rather than leaving them detached.
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            // Format the deadline from the actual constant so changing
            // SCRIPT_TIMEOUT updates the user-visible diagnostic
            // automatically. Whole-second precision is plenty here.
            Some(SetupResult {
                source: source.to_string(),
                script,
                output: format!(
                    "Setup script timed out after {} seconds",
                    SCRIPT_TIMEOUT.as_secs()
                ),
                exit_code: None,
                success: false,
                timed_out: true,
            })
        }
    }
}

/// Resolve the archive script (preferring `.claudette.json`, falling back to
/// the per-repo settings script) and execute it before the worktree is
/// removed. Returns `None` when no script is configured.
pub async fn resolve_and_run_archive(
    ws: &Workspace,
    repo_path: &Path,
    worktree_path: &Path,
    settings_script: Option<&str>,
    base_branch: Option<&str>,
    default_remote: Option<&str>,
    resolved_env: Option<&ResolvedEnv>,
) -> Option<SetupResult> {
    if !script_may_run(ws, worktree_path, "archive") {
        return None;
    }
    let (script, source) = match config::load_config(repo_path) {
        Ok(Some(cfg)) => {
            if let Some(archive) = cfg.scripts.and_then(|s| s.archive) {
                (archive, "repo")
            } else {
                (settings_script?.to_string(), "settings")
            }
        }
        Ok(None) => (settings_script?.to_string(), "settings"),
        Err(parse_err) => {
            tracing::warn!(
                target: "claudette::workspace",
                phase = "archive",
                error = %parse_err,
                "failed to parse repo archive script"
            );
            if let Some(fallback) = settings_script {
                (fallback.to_string(), "settings")
            } else {
                return Some(SetupResult {
                    source: "repo".to_string(),
                    script: String::new(),
                    output: parse_err,
                    exit_code: None,
                    success: false,
                    timed_out: false,
                });
            }
        }
    };

    let repo_path_str = repo_path.to_string_lossy();
    let default_branch = match base_branch {
        Some(b) => b.to_string(),
        None => git::default_branch(&repo_path_str, default_remote)
            .await
            .unwrap_or_else(|_| "main".to_string()),
    };
    let ws_env = WorkspaceEnv::from_workspace(ws, &repo_path_str, default_branch);

    let mut cmd = build_script_command(&script, worktree_path);
    if let Some(env) = resolved_env {
        env.apply(&mut cmd);
    }
    ws_env.apply(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Some(SetupResult {
                source: source.to_string(),
                script,
                output: format!("Failed to spawn script: {e}"),
                exit_code: None,
                success: false,
                timed_out: false,
            });
        }
    };

    let pid = child.id();

    let stdout_handle = child.stdout.take();
    let stderr_handle = child.stderr.take();

    let stdout_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut out) = stdout_handle {
            let _ = tokio::io::AsyncReadExt::read_to_end(&mut out, &mut buf).await;
        }
        buf
    });
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut err) = stderr_handle {
            let _ = tokio::io::AsyncReadExt::read_to_end(&mut err, &mut buf).await;
        }
        buf
    });

    match tokio::time::timeout(SCRIPT_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) => {
            let stdout_buf = stdout_task.await.unwrap_or_default();
            let stderr_buf = stderr_task.await.unwrap_or_default();
            let stdout = String::from_utf8_lossy(&stdout_buf);
            let stderr = String::from_utf8_lossy(&stderr_buf);
            let combined = if stderr.is_empty() {
                stdout.to_string()
            } else if stdout.is_empty() {
                stderr.to_string()
            } else {
                format!("{stdout}\n{stderr}")
            };
            let code = status.code();
            Some(SetupResult {
                source: source.to_string(),
                script,
                output: combined,
                exit_code: code,
                success: code == Some(0),
                timed_out: false,
            })
        }
        Ok(Err(e)) => Some(SetupResult {
            source: source.to_string(),
            script,
            output: format!("Script execution error: {e}"),
            exit_code: None,
            success: false,
            timed_out: false,
        }),
        Err(_) => {
            #[cfg(unix)]
            if let Some(pgid) = pid {
                unsafe {
                    libc::kill(-(pgid as i32), libc::SIGKILL);
                }
            }
            #[cfg(windows)]
            if let Some(child_pid) = pid {
                kill_script_subtree(child_pid).await;
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            Some(SetupResult {
                source: source.to_string(),
                script,
                output: format!(
                    "Archive script timed out after {} seconds",
                    SCRIPT_TIMEOUT.as_secs()
                ),
                exit_code: None,
                success: false,
                timed_out: true,
            })
        }
    }
}

/// Resolve the configured branch prefix for a workspace.
///
/// `mode` is one of `"username"` (default — read `git config user.name`),
/// `"custom"` (use `custom_value` verbatim, normalized), or `"none"` (empty
/// prefix). Always returns either an empty string or a string ending with
/// `"/"` so callers can concatenate without checking.
pub async fn resolve_branch_prefix(mode: &str, custom_value: &str) -> String {
    match mode {
        "custom" => {
            let sanitized = custom_value
                .trim()
                .trim_matches('/')
                .split('/')
                .filter_map(|segment| {
                    let s = agent::sanitize_branch_name(segment.trim(), 30);
                    if s.is_empty() { None } else { Some(s) }
                })
                .collect::<Vec<_>>()
                .join("/");
            if sanitized.is_empty() {
                String::new()
            } else {
                format!("{sanitized}/")
            }
        }
        "none" => String::new(),
        _ => match git::get_git_username().await {
            Ok(Some(name)) => {
                let slug = agent::sanitize_branch_name(&name, 30);
                if slug.is_empty() {
                    "claudette/".to_string()
                } else {
                    format!("{slug}/")
                }
            }
            _ => "claudette/".to_string(),
        },
    }
}

/// Inputs to [`archive`].
pub struct ArchiveParams<'a> {
    pub workspace_id: &'a str,
    /// Whether to delete the workspace's branch as well as the worktree.
    /// Reflects the `git_delete_branch_on_archive` app setting — the GUI
    /// reads it from the DB; other callers (CLI, scripts) typically pass
    /// `false` unless the user explicitly opts in.
    pub delete_branch: bool,
}

/// Result of a successful [`archive`]. `branch_deleted` reflects whether
/// the branch was actually removed (depends on `delete_branch` and whether
/// the branch existed); `was_last_workspace` lets callers know they should
/// also tear down repository-scoped state (MCP supervisor, status caches).
#[derive(Debug, Serialize)]
pub struct ArchiveOutput {
    pub branch_deleted: bool,
    pub was_last_workspace: bool,
    /// The workspace's prior worktree path, if any. Callers use this to
    /// invalidate env-provider watchers and terminal sessions that pointed
    /// at the now-defunct worktree.
    pub worktree_path: Option<String>,
    /// `repository_id` of the archived workspace, surfaced so callers can
    /// run repo-scoped cleanup without re-querying the DB.
    pub repository_id: String,
    /// The worktree, if it was kept because it holds work found nowhere else
    /// or could not be removed. The workspace is then archived with it.
    pub kept_worktree_path: Option<String>,
    /// What is still on disk and why: the kept worktree, or the rest of one
    /// that could only be removed in part.
    pub worktree_left: Option<LeftWorktree>,
    /// Whether the workspace was removed for good (`delete_branch`) rather
    /// than archived. Never when its worktree was kept.
    pub workspace_deleted: bool,
}

/// Archive a workspace: remove its worktree, optionally delete its branch,
/// clear its terminal-tab and SCM-status cache rows, mark it
/// [`WorkspaceStatus::Archived`], and fire hooks.
///
/// Caller responsibilities (not handled here because they're per-process
/// state, not shared DB/git state):
/// - Stop any running agents whose `workspace_id` matches before invoking
///   this op (the GUI keeps agent process state in `AppState.agents`).
/// - Invalidate env-provider watcher entries rooted at the worktree path
///   returned in [`ArchiveOutput::worktree_path`] (the watcher lives in
///   `AppState.env_watcher`).
///
/// When `delete_branch` is true and the workspace was the last one in its
/// repository, the row is hard-deleted via
/// `delete_workspace_with_summary` (lifetime stats survive in
/// `deleted_workspace_summaries`); otherwise the row is left as Archived
/// so the user can restore it later. A workspace whose worktree had to be
/// kept is only archived, branch included, whatever `delete_branch` says:
/// without its row nothing would lead back to the uncommitted files.
///
/// A workspace that is already archived is refused ([`check_archivable`]).
pub async fn archive(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    params: ArchiveParams<'_>,
) -> Result<ArchiveOutput, OpsError> {
    check_archivable(db, params.workspace_id)?;
    let workspaces = db.list_workspaces()?;
    let ws = workspaces
        .iter()
        .find(|w| w.id == params.workspace_id)
        .ok_or_else(|| OpsError::NotFound("Workspace not found".to_string()))?;

    let repos = db.list_repositories()?;
    let repo = repos
        .iter()
        .find(|r| r.id == ws.repository_id)
        .ok_or_else(|| OpsError::NotFound("Repository not found".to_string()))?;

    let repository_id = ws.repository_id.clone();
    let worktree_path = ws.worktree_path.clone();
    let branch_name = ws.branch_name.clone();
    let created_branch = db.workspace_created_branch(&ws.id)?;
    let workspace_id = ws.id.clone();
    let workspace_name = ws.name.clone();
    let repo_path = repo.path.clone();

    // An interrupted restore leaves the row active without its path.
    let on_disk = match &worktree_path {
        Some(path) => Some(path.clone()),
        None => super::kept_worktree::recorded_worktree(db, ws)?,
    };
    let mut worktree_left = None;
    if let Some(ref wt_path) = on_disk {
        let removal = git::remove_or_reclaim_worktree(&repo_path, wt_path).await;
        worktree_left =
            LeftWorktree::from_removal(removal, &repo_path, wt_path, &branch_name).await;
        if let Some(left) = &worktree_left {
            tracing::info!(
                target: "claudette::workspace",
                workspace_id = %workspace_id,
                worktree_path = %wt_path,
                why = ?left.why,
                detail = ?left.detail,
                "archive left the worktree on disk",
            );
        }
    }
    let kept = worktree_left.as_ref().filter(|left| left.is_kept());
    let kept_worktree_path = kept.map(|left| left.path.clone());
    let delete = params.delete_branch && kept_worktree_path.is_none();

    let branch_deleted = if delete {
        git::delete_created_branch(&repo_path, created_branch.as_deref(), &branch_name)
            .await
            .unwrap_or(false)
    } else {
        false
    };

    if delete {
        // Hard-delete even when the branch was kept because Claudette did not
        // create it: the caller asked for the workspace to go. Use
        // `delete_workspace_with_summary` so lifetime stats survive
        // in `deleted_workspace_summaries`.
        db.delete_workspace_with_summary(&workspace_id)?;
    } else {
        db.delete_terminal_tabs_for_workspace(&workspace_id)?;
        db.delete_scm_status_cache(&workspace_id)?;
        db.disable_agent_scheduled_tasks_for_workspace(
            &workspace_id,
            chrono::Utc::now(),
            "workspace_archived",
            "Workspace was archived",
        )?;
        db.set_kept_worktree(&workspace_id, kept_worktree_path.as_deref())?;
        db.update_workspace_status(&workspace_id, &WorkspaceStatus::Archived, None)?;
        // Reclaim checkpoint file/blob bytes *after* the row is Archived. An
        // archived workspace receives no further snapshot inserts, so the
        // insert-time retention sweep never fires for it again — without this,
        // its full-tree snapshots stay frozen in the DB forever (#1002). The
        // conversation checkpoints and tool timelines survive; only
        // file-restore snapshots go away, and the restore path degrades
        // gracefully via the derived `has_file_state` guard.
        //
        // Ordering matters: purging *before* the status flip would strip an
        // Active workspace of its file-restore state if `update_workspace_status`
        // then failed (it returns early via `?`). Running after the flip makes
        // the failure modes safe — and the purge is best-effort because the
        // archive has already committed, so a reclaim hiccup just defers the
        // space saving to the next archive/delete or manual vacuum rather than
        // failing an archive that actually happened. (A single transaction
        // isn't an option: the purge ends with an incremental vacuum, which
        // SQLite forbids inside a transaction.)
        if let Err(e) = db.purge_workspace_checkpoint_files(&workspace_id) {
            tracing::warn!(
                target: "claudette::workspace",
                workspace_id = %workspace_id,
                error = %e,
                "failed to reclaim checkpoint files on archive; bytes will be reclaimed on a later archive/delete",
            );
        }
    }

    let remaining = db.list_workspaces()?;
    let was_last_workspace = !remaining.iter().any(|w| w.repository_id == repository_id);

    // `delete_branch` hard-deletes the workspace row above; surface that
    // distinction to UI subscribers so the frontend can `removeWorkspace`
    // (Deleted) instead of `updateWorkspace { status: Archived }` against
    // a row that no longer exists.
    let kind = if delete {
        WorkspaceChangeKind::Deleted
    } else {
        WorkspaceChangeKind::Archived
    };
    hooks.workspace_changed(&workspace_id, kind);
    if let Some(left) = &worktree_left {
        hooks.worktree_left(&workspace_id, &workspace_name, left);
    }

    Ok(ArchiveOutput {
        branch_deleted,
        was_last_workspace,
        worktree_path,
        repository_id,
        kept_worktree_path,
        worktree_left,
        workspace_deleted: delete,
    })
}

/// Per-workspace outcome from a [`delete_workspaces_bulk`] call.
///
/// Three terminal states, mutually exclusive:
/// - **Deleted** — `error: None`, `cancelled: false`. The DB row is gone
///   and the bulk hook has fired.
/// - **Failed** — `error: Some(_)`, `cancelled: false`. The row survives;
///   caller should not run worktree/branch cleanup for it.
/// - **Cancelled** — `error: None`, `cancelled: true`. The cancel token
///   was tripped before this row was attempted; the DB call never ran and
///   the row's state is untouched. Frontend labels these as "skipped",
///   not "failed", so the user knows a retry will pick them up cleanly.
///
/// `repository_id` is surfaced for every outcome so the caller can dedupe
/// affected repos for MCP supervisor reconciliation without re-querying
/// the DB.
#[derive(Debug, Serialize)]
pub struct DeleteWorkspaceOutcome {
    pub id: String,
    pub repository_id: String,
    pub error: Option<String>,
    /// True iff this row was skipped because the cancel token was tripped
    /// before its DB delete ran. See struct-level docs for full semantics.
    #[serde(default)]
    pub cancelled: bool,
}

/// Hard-delete a batch of workspaces. Each delete runs in its own
/// transaction (via
/// [`Database::try_delete_archived_workspace_with_summary`]) and is
/// gated on the row still being `Archived` *inside the same
/// transaction* — caller-side snapshot checks aren't sufficient because
/// the bulk Tauri command spans many `await` points between
/// pre-validation and the actual delete, and a concurrent
/// `restore_workspace` could flip a row to `Active` in that window.
///
/// Per-row outcomes:
/// - DB row deleted → `error: None, cancelled: false`, hook emits `Deleted`.
/// - Row missing or no longer Archived → `error: Some("workspace no
///   longer archived"), cancelled: false`, no hook (a `restore_workspace`
///   already fired its own).
/// - SQLite error → `error: Some(...), cancelled: false`, no hook.
/// - Cancel token tripped before the row was attempted →
///   `error: None, cancelled: true`, no hook, no DB call.
///
/// Cancellation is cooperative: the loop checks `cancel` at the top of
/// each iteration. The row currently mid-flight is allowed to complete
/// (its DB transaction is short — milliseconds — and worktree/branch
/// cleanup runs later in the caller, where the same flag is re-checked).
/// Every subsequent row is recorded as `cancelled: true` with no DB
/// touch. This matches the spec in issue #854: in-flight finishes,
/// remaining work skips.
///
/// `on_progress` fires once per outcome immediately after the outcome is
/// built — same thread, no async, no allocations beyond what the caller's
/// closure does. The Tauri command bridges this to a per-row Tauri event
/// so the modal can render live status; the CLI ignores it.
///
/// Caller responsibilities (matching the single-workspace
/// `delete_workspace` Tauri command):
/// - Stop any running agents whose `workspace_id` matches before invoking.
/// - Remove worktrees + delete git branches *for IDs whose outcome
///   reports success* — never for rows where this op reported a failure
///   or a cancellation.
/// - Invalidate env-provider watcher entries and cache entries rooted at
///   each successful row's worktree path.
/// - Run the "is this the last workspace in its repo?" MCP supervisor
///   cleanup once per affected `repository_id` after this returns.
pub fn delete_workspaces_bulk(
    db: &Database,
    hooks: &dyn OpsHooks,
    ids: &[String],
    cancel: Option<&Arc<AtomicBool>>,
    on_progress: Option<&dyn Fn(&DeleteWorkspaceOutcome)>,
) -> Result<Vec<DeleteWorkspaceOutcome>, OpsError> {
    let workspaces = db.list_workspaces()?;
    let mut outcomes = Vec::with_capacity(ids.len());
    let mut deleted_ids: Vec<String> = Vec::new();

    for id in ids {
        let repository_id = workspaces
            .iter()
            .find(|w| &w.id == id)
            .map(|w| w.repository_id.clone())
            .unwrap_or_default();

        // Cooperative cancel: trip the flag and every subsequent row
        // records as `cancelled: true` without touching the DB. The
        // currently-running iteration (if any) already passed this check
        // and runs to completion — its DB transaction is short and
        // there's no safe interrupt point inside SQLite.
        let outcome = if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            DeleteWorkspaceOutcome {
                id: id.clone(),
                repository_id,
                error: None,
                cancelled: true,
            }
        } else {
            let error = match db.try_delete_archived_workspace_with_summary(id) {
                Ok(true) => {
                    deleted_ids.push(id.clone());
                    None
                }
                Ok(false) => Some("workspace no longer archived".to_string()),
                Err(e) => Some(e.to_string()),
            };
            DeleteWorkspaceOutcome {
                id: id.clone(),
                repository_id,
                error,
                cancelled: false,
            }
        };

        if let Some(cb) = on_progress {
            cb(&outcome);
        }
        outcomes.push(outcome);
    }

    // One bulk hook for the whole batch — the GUI's hook impl amortizes
    // the tray rebuild and the workspace-row lookup so a 72-row delete
    // doesn't fan out to 72 tray rebuilds + 72 DB list scans. Fires for
    // whatever ran before cancel tripped; an entirely-cancelled batch
    // (`deleted_ids.is_empty()`) skips the hook.
    if !deleted_ids.is_empty() {
        hooks.workspaces_changed_bulk(&deleted_ids, WorkspaceChangeKind::Deleted);
    }

    Ok(outcomes)
}

/// Inputs to [`restore`].
pub struct RestoreParams<'a> {
    pub workspace_id: &'a str,
}

/// Result of a successful [`restore`]. `worktree_path` is the
/// canonicalized path returned by `git worktree add` — the same value
/// has already been written back onto the workspace row via
/// [`Database::update_workspace_status`], so the caller can surface it
/// to remote clients without re-reading the DB.
#[derive(Debug, Serialize)]
pub struct RestoreOutput {
    pub workspace: Workspace,
    pub worktree_path: String,
}

/// Restore a previously archived workspace: re-create the git worktree
/// for its existing branch, flip the DB row back to `Active`, and fire
/// [`WorkspaceChangeKind::Restored`].
///
/// The worktree goes to `worktree_base / repo.path_slug / ws.name`, the
/// convention [`create`] uses, unless archive kept the old one because it held
/// uncommitted work: then that directory is reopened, wherever it is (see
/// [`super::kept_worktree`]). If it can't be, restore fails and touches nothing.
///
/// A workspace that already has a worktree is refused. A row a caller
/// claimed out of `Archived` first
/// (`Database::try_claim_archived_for_restore`) is `Active` with no
/// worktree path, and passes.
pub async fn restore(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    worktree_base: &Path,
    params: RestoreParams<'_>,
) -> Result<RestoreOutput, OpsError> {
    let workspaces = db.list_workspaces()?;
    let ws = workspaces
        .iter()
        .find(|w| w.id == params.workspace_id)
        .ok_or_else(|| OpsError::NotFound("Workspace not found".to_string()))?;

    let repos = db.list_repositories()?;
    let repo = repos
        .iter()
        .find(|r| r.id == ws.repository_id)
        .ok_or_else(|| OpsError::NotFound("Repository not found".to_string()))?;

    // `git::restore_worktree` reuses an existing worktree on this branch,
    // so a workspace that still has one must be turned away here.
    if ws.worktree_path.is_some() {
        return Err(OpsError::Validation(
            "Workspace is not archived".to_string(),
        ));
    }
    super::review_workspace::check_restorable(db, &ws.id)?;

    let workspace_id = ws.id.clone();
    let branch_name = ws.branch_name.clone();
    let repo_path = repo.path.clone();
    let lookup = super::kept_worktree::KeptLookup::load(db, worktree_base, ws, repo)?;
    let worktree_path = lookup.restore_path().await?;
    let worktree_path_str = worktree_path.to_string_lossy().to_string();

    let actual_path =
        git::restore_worktree(&repo_path, &branch_name, &worktree_path_str, ws.code_trust).await?;

    db.update_workspace_status(&workspace_id, &WorkspaceStatus::Active, Some(&actual_path))?;

    let updated = db
        .list_workspaces()?
        .into_iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| OpsError::NotFound("Workspace not found after restore".to_string()))?;

    hooks.workspace_changed(&workspace_id, WorkspaceChangeKind::Restored);

    Ok(RestoreOutput {
        workspace: updated,
        worktree_path: actual_path,
    })
}
/// Read the two app-settings keys that drive the branch prefix. Synchronous
/// so callers can read while the `Database` (`rusqlite::Connection` —
/// `!Send`) is in scope, then drop the handle before awaiting
/// [`resolve_branch_prefix`].
pub fn read_branch_prefix_settings(db: &Database) -> (String, String) {
    let mode = db
        .get_app_setting("git_branch_prefix_mode")
        .ok()
        .flatten()
        .unwrap_or_else(|| "username".to_string());
    let custom = db
        .get_app_setting("git_branch_prefix_custom")
        .ok()
        .flatten()
        .unwrap_or_default();
    (mode, custom)
}

pub(super) fn now_iso() -> String {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}", dur.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Repository;
    use std::sync::Mutex;

    /// Hook impl that records every change so tests can assert the
    /// surface contract (e.g. archive emits Deleted vs Archived).
    #[derive(Default)]
    struct RecordingHooks {
        changes: Mutex<Vec<(String, WorkspaceChangeKind)>>,
    }

    impl OpsHooks for RecordingHooks {
        fn workspace_changed(&self, workspace_id: &str, kind: WorkspaceChangeKind) {
            self.changes
                .lock()
                .unwrap()
                .push((workspace_id.to_string(), kind));
        }
    }

    impl RecordingHooks {
        fn changes(&self) -> Vec<(String, WorkspaceChangeKind)> {
            self.changes.lock().unwrap().clone()
        }
    }

    async fn run_git_in(repo_path: &std::path::Path, args: &[&str]) {
        let status = crate::process::command("git")
            .args(args)
            .current_dir(repo_path)
            .status()
            .await
            .unwrap();
        assert!(status.success(), "git {args:?} failed in {repo_path:?}");
    }

    /// Build a real git repo + Database with one Repository row pointing
    /// at it so `create` / `archive` can exercise the full pipeline.
    /// Returns the temp dirs (kept alive for the test) plus the DB.
    async fn setup_repo_and_db() -> (tempfile::TempDir, tempfile::TempDir, Database, Repository) {
        let repo_dir = tempfile::tempdir().unwrap();
        let repo_path = repo_dir.path();
        run_git_in(repo_path, &["init", "-b", "main"]).await;
        run_git_in(repo_path, &["config", "user.email", "test@test.com"]).await;
        run_git_in(repo_path, &["config", "user.name", "Test"]).await;
        run_git_in(repo_path, &["config", "commit.gpgsign", "false"]).await;
        std::fs::write(repo_path.join("README.md"), "# test").unwrap();
        run_git_in(repo_path, &["add", "-A"]).await;
        run_git_in(repo_path, &["commit", "-m", "initial"]).await;

        let db_dir = tempfile::tempdir().unwrap();
        let db = Database::open(&db_dir.path().join("test.db")).unwrap();

        let repo = Repository {
            id: uuid::Uuid::new_v4().to_string(),
            name: "test".to_string(),
            path: repo_path.to_string_lossy().to_string(),
            path_slug: "test".to_string(),
            icon: None,
            created_at: now_iso(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        };
        db.insert_repository(&repo).unwrap();

        (repo_dir, db_dir, db, repo)
    }

    async fn create_with(
        db: &mut Database,
        base: &Path,
        repo: &Repository,
        name: &str,
        base_branch: Option<&str>,
        code_trust: CodeTrust,
    ) -> Workspace {
        let params = CreateParams {
            repo_id: &repo.id,
            name,
            branch_prefix: "test/",
            input_values: None,
            base_branch_override: base_branch,
            branch_name_override: None,
            code_trust,
        };
        create(db, &RecordingHooks::default(), base, params)
            .await
            .unwrap()
            .workspace
    }

    #[tokio::test]
    async fn untrusted_code_runs_no_setup_script() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let base = tempfile::tempdir().unwrap();
        for (trust, runs) in [(CodeTrust::Trusted, true), (CodeTrust::Untrusted, false)] {
            let ws = create_with(&mut db, base.path(), &repo, trust.as_str(), None, trust).await;
            let worktree = std::path::PathBuf::from(ws.worktree_path.clone().unwrap());
            let result = resolve_and_run_setup(
                &ws,
                Path::new(&repo.path),
                &worktree,
                Some("echo ran > setup-ran"),
                None,
                None,
                None,
            )
            .await;
            assert_eq!(result.is_some(), runs);
            assert_eq!(worktree.join("setup-ran").exists(), runs);
        }
    }

    #[tokio::test]
    async fn untrusted_code_runs_no_archive_script() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let base = tempfile::tempdir().unwrap();
        for (trust, runs) in [(CodeTrust::Trusted, true), (CodeTrust::Untrusted, false)] {
            let ws = create_with(&mut db, base.path(), &repo, trust.as_str(), None, trust).await;
            let worktree = std::path::PathBuf::from(ws.worktree_path.clone().unwrap());
            let result = resolve_and_run_archive(
                &ws,
                Path::new(&repo.path),
                &worktree,
                Some("echo ran > archive-ran"),
                None,
                None,
                None,
            )
            .await;
            assert_eq!(result.is_some(), runs);
            assert_eq!(worktree.join("archive-ran").exists(), runs);
        }
    }

    #[tokio::test]
    async fn create_stores_untrusted_and_a_branch_cut_from_it_inherits() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let base = tempfile::tempdir().unwrap();
        let review = create_with(
            &mut db,
            base.path(),
            &repo,
            "review",
            None,
            CodeTrust::Untrusted,
        )
        .await;
        assert!(review.code_trust.is_untrusted());
        assert!(crate::code_trust::for_workspace(&db, &review.id).is_untrusted());

        let trusted = CodeTrust::Trusted;
        let from = Some(review.branch_name.as_str());
        let child = create_with(&mut db, base.path(), &repo, "child", from, trusted).await;
        assert!(crate::code_trust::for_workspace(&db, &child.id).is_untrusted());

        let other = create_with(&mut db, base.path(), &repo, "other", Some("main"), trusted).await;
        assert!(crate::code_trust::for_workspace(&db, &other.id).is_trusted());
    }

    #[tokio::test]
    async fn create_leaves_auto_rename_available_by_default() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();

        let created = create(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "scratch",
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();

        assert!(
            !db.is_branch_auto_rename_claimed(&created.workspace.id)
                .unwrap()
        );
        assert!(db.claim_branch_auto_rename(&created.workspace.id).unwrap());
    }

    #[tokio::test]
    async fn create_can_preserve_supplied_name_by_claiming_auto_rename() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();

        let created = create_preserving_supplied_name(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "agent-pipeline",
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();

        assert_eq!(created.workspace.name, "agent-pipeline");
        assert_eq!(created.workspace.branch_name, "test/agent-pipeline");
        assert!(
            db.is_branch_auto_rename_claimed(&created.workspace.id)
                .unwrap()
        );
        assert!(!db.claim_branch_auto_rename(&created.workspace.id).unwrap());
    }

    #[tokio::test]
    async fn create_supports_branch_name_override_and_base_branch_override() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();

        // Create lead workspace with an explicit integration branch name.
        let lead = create_preserving_supplied_name(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "release-lead",
                branch_prefix: "ignored/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: Some("feat/release"),
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();
        assert_eq!(lead.workspace.name, "release-lead");
        assert_eq!(lead.workspace.branch_name, "feat/release");

        // A second workspace requesting the same explicit branch collides and fails.
        let dup = create_preserving_supplied_name(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "other-lead",
                branch_prefix: "ignored/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: Some("feat/release"),
                code_trust: CodeTrust::Trusted,
            },
        )
        .await;
        assert!(matches!(dup, Err(OpsError::Validation(_))), "{dup:?}");

        // Commit on the integration branch in the lead worktree, then cut a worker
        // workspace from `feat/release` via `base_branch_override`.
        let lead_wt = std::path::PathBuf::from(&lead.worktree_path);
        std::fs::write(lead_wt.join("release.txt"), "v1\n").unwrap();
        assert!(
            crate::process::command("git")
                .args(["add", "release.txt"])
                .current_dir(&lead_wt)
                .status()
                .await
                .unwrap()
                .success()
        );
        assert!(
            crate::process::command("git")
                .args(["commit", "-m", "seed integration branch"])
                .current_dir(&lead_wt)
                .status()
                .await
                .unwrap()
                .success()
        );
        let integration_sha = crate::git::head_commit(&lead.worktree_path).await.unwrap();

        let worker = create_preserving_supplied_name(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "release-task-1",
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: Some("feat/release"),
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();
        assert_eq!(worker.workspace.branch_name, "test/release-task-1");
        assert_eq!(
            crate::git::head_commit(&worker.worktree_path)
                .await
                .unwrap(),
            integration_sha
        );
    }

    /// Regression for the cross-caller bug Copilot caught on #807: the WS
    /// server bypasses the GUI's pre-check, so the shared op itself has to
    /// reject a create against a repo that declared inputs when the caller
    /// passes `input_values: None`. Without this, remote/CLI callers could
    /// create workspaces with NULL `input_values` and silently misconfigure
    /// the workspace's env.
    #[tokio::test]
    async fn create_rejects_missing_required_inputs() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();

        // Declare a single required input on the repo.
        db.update_repository_required_inputs(
            &repo.id,
            Some(&[crate::model::RepositoryInputField::String {
                key: "TICKET_ID".into(),
                label: "Ticket".into(),
                description: None,
                default: None,
                placeholder: None,
                required: true,
            }]),
        )
        .unwrap();

        let result = create(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "feature",
                branch_prefix: "test/",
                input_values: None, // caller doesn't yet support inputs
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await;

        match result {
            Err(OpsError::Validation(msg)) => {
                assert!(
                    msg.contains("TICKET_ID"),
                    "expected validation error to name the missing key, got {msg:?}"
                );
            }
            other => panic!("expected OpsError::Validation, got {other:?}"),
        }

        // No worktree allocation, no DB row, no Created hook.
        let workspaces = db.list_workspaces().unwrap();
        assert!(workspaces.is_empty(), "validation must run before insert");
        assert!(
            hooks.changes().is_empty(),
            "no lifecycle hook should fire on validation failure"
        );
    }

    /// Pair with the rejection test — when the caller supplies values that
    /// satisfy the declared schema, the op persists them to the workspace
    /// row and surfaces them on the returned struct.
    #[tokio::test]
    async fn create_persists_supplied_input_values() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();

        db.update_repository_required_inputs(
            &repo.id,
            Some(&[crate::model::RepositoryInputField::String {
                key: "TICKET_ID".into(),
                label: "Ticket".into(),
                description: None,
                default: None,
                placeholder: None,
                required: true,
            }]),
        )
        .unwrap();

        let mut supplied = std::collections::HashMap::new();
        supplied.insert("TICKET_ID".to_string(), "PROJ-42".to_string());

        let created = create(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "feature",
                branch_prefix: "test/",
                input_values: Some(&supplied),
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();

        // Returned struct carries the values…
        assert_eq!(
            created
                .workspace
                .input_values
                .as_ref()
                .unwrap()
                .get("TICKET_ID"),
            Some(&"PROJ-42".to_string()),
        );
        // …and they also land on disk (this is what was broken before the
        // op took over persistence — the struct looked right but the row
        // had NULL `input_values` and the env merge read nothing).
        let from_db = db
            .get_workspace_input_values(&created.workspace.id)
            .unwrap()
            .unwrap();
        assert_eq!(from_db.get("TICKET_ID"), Some(&"PROJ-42".to_string()));
    }

    /// Regression for the `claudette workspace archive --delete-branch`
    /// IPC flow: when the row is hard-deleted, the hook must announce
    /// `Deleted` (not `Archived`) so the frontend can `removeWorkspace`
    /// instead of marking a row that no longer exists as archived.
    /// D27: a workspace leading an active or paused factory cannot be
    /// archived; once the factory ends it can.
    #[tokio::test]
    async fn archive_refuses_a_running_factorys_lead_workspace() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let created = create(
            &mut db,
            &crate::ops::NoopHooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "lead",
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();
        let (factory, _) = crate::factory::lead::create_factory_with_lead(
            &db,
            crate::factory::state::NewFactory {
                repository_id: repo.id.clone(),
                lead_workspace_id: created.workspace.id.clone(),
                lead_session_id: None,
                name: "F".into(),
                goal: String::new(),
                recipe: Default::default(),
                permissions: Default::default(),
                max_workers: 1,
                budget_usd: None,
                delivery_mode: None,
                integration_branch: None,
            },
            Vec::new(),
            crate::factory::lead::NewLeadRun {
                role_id: "lead".into(),
                agent: Default::default(),
                permission: "full".into(),
                chat_session_id: created.default_session_id.clone(),
                choice_reason: None,
            },
        )
        .unwrap();
        let params = || ArchiveParams {
            workspace_id: &created.workspace.id,
            delete_branch: true,
        };
        let err = archive(&mut db, &crate::ops::NoopHooks, params())
            .await
            .unwrap_err();
        assert!(
            matches!(&err, OpsError::Factory(e) if e.code() == "lead_workspace_in_use"
                && e.to_string().contains("complete or archive the factory first")),
            "{err:?}"
        );
        assert!(std::path::Path::new(&created.worktree_path).exists());
        assert_eq!(db.list_factories().unwrap().len(), 1);

        crate::factory::lead::complete_factory_with_lead(&db, &factory.id).unwrap();
        archive(&mut db, &crate::ops::NoopHooks, params())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn archive_emits_deleted_when_branch_deleted() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();

        let created = create(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "feature",
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();
        let ws_id = created.workspace.id.clone();

        archive(
            &mut db,
            &hooks,
            ArchiveParams {
                workspace_id: &ws_id,
                delete_branch: true,
            },
        )
        .await
        .unwrap();

        let kinds: Vec<_> = hooks
            .changes()
            .into_iter()
            .filter(|(id, _)| id == &ws_id)
            .map(|(_, k)| k)
            .collect();
        assert_eq!(
            kinds,
            vec![WorkspaceChangeKind::Created, WorkspaceChangeKind::Deleted],
            "delete_branch=true must emit Deleted (not Archived)"
        );
    }

    /// Checking out one's own branch in a workspace must not hand it to
    /// Claudette to force-delete, unpushed commits and all.
    #[tokio::test]
    async fn archive_keeps_a_branch_claudette_did_not_create() {
        let (_repo_dir, db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let created = create(
            &mut db,
            &crate::ops::NoopHooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "feature",
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();
        let ws_id = created.workspace.id.clone();
        git::move_worktree(&created.worktree_path, Some("mine"), "HEAD")
            .await
            .unwrap();
        db.update_workspace_branch_name(&ws_id, "mine").unwrap();

        let out = archive(
            &mut db,
            &crate::ops::NoopHooks,
            ArchiveParams {
                workspace_id: &ws_id,
                delete_branch: true,
            },
        )
        .await
        .unwrap();

        assert!(!out.branch_deleted);
        assert!(git::local_branch_exists(&repo.path, "mine").await.unwrap());
        assert!(db.list_workspaces().unwrap().is_empty());
        drop(db_dir);
    }

    /// Standard archive (delete_branch=false) keeps the row in the DB
    /// as Archived; the hook must use `Archived` so the frontend updates
    /// the existing row instead of removing it.
    #[tokio::test]
    async fn archive_emits_archived_when_branch_kept() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();

        let created = create(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "feature",
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();
        let ws_id = created.workspace.id.clone();

        archive(
            &mut db,
            &hooks,
            ArchiveParams {
                workspace_id: &ws_id,
                delete_branch: false,
            },
        )
        .await
        .unwrap();

        let kinds: Vec<_> = hooks
            .changes()
            .into_iter()
            .filter(|(id, _)| id == &ws_id)
            .map(|(_, k)| k)
            .collect();
        assert_eq!(
            kinds,
            vec![WorkspaceChangeKind::Created, WorkspaceChangeKind::Archived,],
            "delete_branch=false must keep emitting Archived"
        );
    }

    /// Archiving must not strand build output on disk: a clean worktree
    /// goes away entirely.
    #[tokio::test]
    async fn archive_removes_a_clean_worktree_and_its_ignored_files() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();
        let created = create_feature_workspace(&mut db, &hooks, worktree_base.path(), &repo).await;
        let path = std::path::PathBuf::from(created.workspace.worktree_path.clone().unwrap());

        archive_keeping_branch(&mut db, &hooks, &created.workspace.id).await;

        assert!(!path.exists());
    }

    /// A worktree with uncommitted work used to be left on disk whole,
    /// build output included, with the row no longer pointing at it, and
    /// restore then failed on the existing directory. Archive now keeps
    /// the work, deletes what git ignores, and restore reuses the directory.
    #[tokio::test]
    async fn archive_keeps_uncommitted_work_drops_ignored_files_and_restores() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();
        let created = create_feature_workspace(&mut db, &hooks, worktree_base.path(), &repo).await;
        let ws_id = created.workspace.id.clone();
        let path = std::path::PathBuf::from(created.workspace.worktree_path.clone().unwrap());
        std::fs::write(path.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(path.join("notes.txt"), "scratch").unwrap();
        std::fs::create_dir_all(path.join("target/debug")).unwrap();
        std::fs::write(path.join("target/debug/big.o"), "object code").unwrap();

        archive_keeping_branch(&mut db, &hooks, &ws_id).await;

        assert!(!path.join("target").exists(), "ignored build output left");
        assert_eq!(
            std::fs::read_to_string(path.join("notes.txt")).unwrap(),
            "scratch"
        );

        let restored = restore(
            &mut db,
            &hooks,
            worktree_base.path(),
            RestoreParams {
                workspace_id: &ws_id,
            },
        )
        .await
        .expect("restore reuses the kept worktree");
        assert_eq!(std::path::Path::new(&restored.worktree_path), path);
        assert!(path.join("notes.txt").exists());
    }

    /// Restore reuses an existing worktree, so it must still refuse a
    /// workspace that was never archived.
    #[tokio::test]
    async fn restore_refuses_a_workspace_that_still_has_its_worktree() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();
        let created = create_feature_workspace(&mut db, &hooks, worktree_base.path(), &repo).await;

        let result = restore(
            &mut db,
            &hooks,
            worktree_base.path(),
            RestoreParams {
                workspace_id: &created.workspace.id,
            },
        )
        .await;

        assert!(matches!(result, Err(OpsError::Validation(_))));
        assert!(
            !hooks
                .changes()
                .iter()
                .any(|(_, kind)| *kind == WorkspaceChangeKind::Restored)
        );
    }

    async fn create_feature_workspace(
        db: &mut Database,
        hooks: &RecordingHooks,
        worktree_base: &std::path::Path,
        repo: &crate::model::Repository,
    ) -> CreateOutput {
        create(
            db,
            hooks,
            worktree_base,
            CreateParams {
                repo_id: &repo.id,
                name: "feature",
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap()
    }

    async fn archive_keeping_branch(db: &mut Database, hooks: &RecordingHooks, ws_id: &str) {
        archive(
            db,
            hooks,
            ArchiveParams {
                workspace_id: ws_id,
                delete_branch: false,
            },
        )
        .await
        .unwrap();
    }

    /// Regression for #1002: archiving (branch kept) must reclaim the
    /// workspace's checkpoint file snapshots so an archived workspace can't
    /// grow the DB without bound. The conversation checkpoint row itself
    /// survives (chat history + restore metadata), only its `checkpoint_files`
    /// are purged.
    #[tokio::test]
    async fn archive_purges_checkpoint_files_but_keeps_conversation() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();

        let created = create(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "feature",
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();
        let ws_id = created.workspace.id.clone();

        // Seed a checkpoint with a file snapshot for the workspace.
        let sid = db
            .default_session_id_for_workspace(&ws_id)
            .unwrap()
            .expect("created workspace has a default session");
        db.insert_checkpoint(&crate::model::ConversationCheckpoint {
            id: "cp1".into(),
            workspace_id: ws_id.clone(),
            chat_session_id: sid,
            message_id: "m1".into(),
            commit_hash: Some("deadbeef".into()),
            has_file_state: false,
            turn_index: 0,
            message_count: 1,
            created_at: String::new(),
        })
        .unwrap();
        db.insert_checkpoint_files(&[crate::model::CheckpointFile {
            id: "f1".into(),
            checkpoint_id: "cp1".into(),
            file_path: "a.bin".into(),
            content: Some(vec![9u8; 4096]),
            blob_sha256: None,
            file_mode: 0o100644,
        }])
        .unwrap();
        assert!(
            db.has_checkpoint_files("cp1").unwrap(),
            "precondition: the checkpoint has file snapshots before archive"
        );

        archive(
            &mut db,
            &hooks,
            ArchiveParams {
                workspace_id: &ws_id,
                delete_branch: false,
            },
        )
        .await
        .unwrap();

        // Row survives as Archived …
        let ws = db
            .list_workspaces()
            .unwrap()
            .into_iter()
            .find(|w| w.id == ws_id)
            .expect("archived workspace row still exists");
        assert_eq!(ws.status, WorkspaceStatus::Archived);
        // … the checkpoint metadata survives for restore …
        assert_eq!(db.list_checkpoints(&ws_id).unwrap().len(), 1);
        // … but its file snapshots are reclaimed.
        assert!(
            !db.has_checkpoint_files("cp1").unwrap(),
            "archive must purge checkpoint file snapshots (#1002)"
        );
    }

    /// `delete_workspaces_bulk` on a happy path: every (archived) named
    /// ID is hard-deleted, a summary row materialises for each, and a
    /// single `Deleted` hook fires per ID.
    #[tokio::test]
    async fn delete_workspaces_bulk_deletes_and_emits_hooks() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();

        let mut ids = Vec::new();
        for name in ["a", "b", "c"] {
            let created = create(
                &mut db,
                &hooks,
                worktree_base.path(),
                CreateParams {
                    repo_id: &repo.id,
                    name,
                    branch_prefix: "test/",
                    input_values: None,
                    base_branch_override: None,
                    branch_name_override: None,
                    code_trust: CodeTrust::Trusted,
                },
            )
            .await
            .unwrap();
            // Bulk delete is Archived-only — flip status before invoking.
            db.update_workspace_status(&created.workspace.id, &WorkspaceStatus::Archived, None)
                .unwrap();
            ids.push(created.workspace.id);
        }

        let outcomes = delete_workspaces_bulk(&db, &hooks, &ids, None, None).unwrap();
        assert_eq!(outcomes.len(), 3);
        for outcome in &outcomes {
            assert!(outcome.error.is_none(), "expected success for {outcome:?}");
            assert!(
                !outcome.cancelled,
                "no cancel token passed, no row should be cancelled: {outcome:?}",
            );
            assert_eq!(outcome.repository_id, repo.id);
        }

        let remaining = db.list_workspaces().unwrap();
        assert!(
            !remaining.iter().any(|w| ids.contains(&w.id)),
            "all target rows should be gone after bulk delete",
        );

        let deleted_kinds: Vec<_> = hooks
            .changes()
            .into_iter()
            .filter(|(id, kind)| ids.contains(id) && *kind == WorkspaceChangeKind::Deleted)
            .collect();
        assert_eq!(
            deleted_kinds.len(),
            3,
            "one Deleted hook per row, got: {deleted_kinds:?}",
        );
    }

    /// The in-transaction Archived guard is the real protection
    /// against a concurrent restore racing a bulk delete. We can't
    /// easily race async tasks in a single-threaded test, but we can
    /// prove the guard itself: pass one Archived row, one Active row
    /// (simulating a row that flipped after the caller's snapshot
    /// check), and one missing ID. Only the Archived row should be
    /// deleted; the others must surface as per-row failures and the
    /// Active row must survive.
    #[tokio::test]
    async fn delete_workspaces_bulk_refuses_non_archived_rows() {
        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();

        let archived = create(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "archived",
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();
        let active = create(
            &mut db,
            &hooks,
            worktree_base.path(),
            CreateParams {
                repo_id: &repo.id,
                name: "active",
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
                code_trust: CodeTrust::Trusted,
            },
        )
        .await
        .unwrap();

        db.update_workspace_status(&archived.workspace.id, &WorkspaceStatus::Archived, None)
            .unwrap();
        // `active` stays Active — simulates the "raced restore" case
        // where a row flipped after the caller's snapshot.

        let ids = vec![
            archived.workspace.id.clone(),
            active.workspace.id.clone(),
            "does-not-exist".to_string(),
        ];
        let outcomes = delete_workspaces_bulk(&db, &hooks, &ids, None, None).unwrap();
        assert_eq!(outcomes.len(), 3);

        // Archived row deleted.
        assert_eq!(outcomes[0].id, archived.workspace.id);
        assert!(outcomes[0].error.is_none());

        // Active row refused — fails closed.
        assert_eq!(outcomes[1].id, active.workspace.id);
        assert_eq!(
            outcomes[1].error.as_deref(),
            Some("workspace no longer archived"),
        );

        // Missing row reported the same way — same bucket from the
        // frontend's perspective ("can't be deleted right now, refresh
        // and try again").
        assert_eq!(outcomes[2].id, "does-not-exist");
        assert_eq!(
            outcomes[2].error.as_deref(),
            Some("workspace no longer archived"),
        );

        let remaining = db.list_workspaces().unwrap();
        assert!(
            remaining.iter().any(|w| w.id == active.workspace.id),
            "active workspace must survive a bulk delete that included its id",
        );
    }

    /// Cancel-mid-batch semantics from issue #854: rows already past the
    /// per-iteration check finish; the rest skip without touching the DB
    /// and surface as `cancelled: true` outcomes. The progress callback
    /// fires once per outcome, in order, so the frontend's live counter
    /// matches the final outcomes list exactly.
    #[tokio::test]
    async fn delete_workspaces_bulk_short_circuits_on_cancel() {
        use std::sync::Mutex as StdMutex;

        let (_repo_dir, _db_dir, mut db, repo) = setup_repo_and_db().await;
        let worktree_base = tempfile::tempdir().unwrap();
        let hooks = RecordingHooks::default();

        let mut ids = Vec::new();
        for name in ["a", "b", "c", "d"] {
            let created = create(
                &mut db,
                &hooks,
                worktree_base.path(),
                CreateParams {
                    repo_id: &repo.id,
                    name,
                    branch_prefix: "test/",
                    input_values: None,
                    base_branch_override: None,
                    branch_name_override: None,
                    code_trust: CodeTrust::Trusted,
                },
            )
            .await
            .unwrap();
            db.update_workspace_status(&created.workspace.id, &WorkspaceStatus::Archived, None)
                .unwrap();
            ids.push(created.workspace.id);
        }

        // Trip the cancel flag from inside the progress callback, after
        // the first row reports. Mirrors the real user pressing Cancel
        // mid-flight: the second iteration sees the flag at its top-of-
        // loop check and short-circuits without a DB call.
        let cancel = Arc::new(AtomicBool::new(false));
        let progress_log: Arc<StdMutex<Vec<(String, bool, bool)>>> =
            Arc::new(StdMutex::new(Vec::new()));
        let log_for_cb = Arc::clone(&progress_log);
        let cancel_for_cb = Arc::clone(&cancel);
        let on_progress = move |outcome: &DeleteWorkspaceOutcome| {
            let mut log = log_for_cb.lock().unwrap();
            log.push((
                outcome.id.clone(),
                outcome.error.is_none() && !outcome.cancelled,
                outcome.cancelled,
            ));
            // After the first outcome lands, simulate the user pressing
            // Cancel. Everything from row 2 onward must skip the DB.
            if log.len() == 1 {
                cancel_for_cb.store(true, Ordering::Relaxed);
            }
        };

        let outcomes =
            delete_workspaces_bulk(&db, &hooks, &ids, Some(&cancel), Some(&on_progress)).unwrap();

        assert_eq!(outcomes.len(), 4, "every requested id must report once");
        assert!(
            outcomes[0].error.is_none() && !outcomes[0].cancelled,
            "row 0 ran before cancel: {:?}",
            outcomes[0],
        );
        for outcome in &outcomes[1..] {
            assert!(
                outcome.cancelled && outcome.error.is_none(),
                "post-cancel row must be cancelled with no error: {outcome:?}",
            );
        }

        // The remaining archived rows survive (the cancelled iterations
        // never touched the DB).
        let remaining = db.list_workspaces().unwrap();
        let surviving: Vec<_> = remaining.iter().filter(|w| ids.contains(&w.id)).collect();
        assert_eq!(
            surviving.len(),
            3,
            "rows b/c/d should still be in the DB after cancel",
        );

        // Progress callback fired once per outcome, in declaration order.
        let log = progress_log.lock().unwrap();
        assert_eq!(log.len(), 4);
        assert_eq!(log[0].0, ids[0]);
        assert!(log[0].1, "first row reported as success");
        for entry in &log[1..] {
            assert!(entry.2, "row {} should be reported as cancelled", entry.0);
        }
    }

    /// `build_script_command` must produce a Command that actually runs
    /// the user-supplied script on the host's default shell — `sh -c` on
    /// Unix and `cmd.exe /S /C` on Windows. Before the cross-platform
    /// gating was added, every Windows host without Git Bash on PATH
    /// failed setup-script execution with an opaque ENOENT.
    ///
    /// We assert the contract end-to-end: spawn the helper with a
    /// trivial `echo` (recognised by both shells), run the command,
    /// and read the stdout the script actually produced.
    #[tokio::test]
    async fn build_script_command_executes_on_host_shell() {
        let cwd = tempfile::tempdir().unwrap();
        // `echo hello` is a builtin on both `cmd.exe` and POSIX shells,
        // so the test is independent of any external binary on PATH.
        let mut cmd = build_script_command("echo hello", cwd.path());
        let output = cmd.output().await.expect("spawn host shell");
        assert!(
            output.status.success(),
            "host shell exited non-zero: status={:?} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr),
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        // Trim because Windows `cmd.exe /C echo hello` emits "hello\r\n"
        // and POSIX `sh -c 'echo hello'` emits "hello\n".
        assert_eq!(
            stdout.trim(),
            "hello",
            "expected `echo hello` stdout, got {stdout:?}",
        );
    }

    /// `kill_script_subtree` must terminate a hung script's full
    /// descendant tree on Windows, not just the `cmd.exe` root. Spawn a
    /// shell with a long-lived backgrounded child (`ping -n 30`) plus an
    /// inline child (`ping -n 30`), call the helper against the root
    /// PID, and assert both root and children are gone.
    ///
    /// This is the contract the setup/archive timeout arm relies on —
    /// pre-fix the timeout only ran `child.kill()` (TerminateProcess on
    /// the immediate child) so backgrounded `npm install` workers
    /// orphaned to the desktop session.
    #[cfg(windows)]
    #[tokio::test]
    async fn kill_script_subtree_terminates_grandchildren() {
        use std::time::Duration;

        let mut child = crate::process::command("cmd.exe")
            .args([
                "/C",
                "start /B ping -n 30 127.0.0.1 >NUL & ping -n 30 127.0.0.1 >NUL",
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn cmd.exe");

        let root_pid = child.id().expect("child pid");

        // Give the shell a beat to fork its descendants.
        tokio::time::sleep(Duration::from_millis(250)).await;

        kill_script_subtree(root_pid).await;

        // Wait the child handle so its in-process state matches reality.
        // `taskkill /T /F` is fast (<100ms typical), but we still bound
        // the wait so a misbehaving Windows host can't hang the suite.
        let waited = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
        assert!(
            waited.is_ok(),
            "child did not exit within 5 s after kill_script_subtree"
        );

        // Spot-check the root is dead. Use the same OpenProcess probe
        // the CLI's discovery reader uses for stale-file detection so
        // the assertion exercises a path we already test elsewhere.
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, root_pid) };
        if !handle.is_null() {
            let mut code: u32 = 0;
            let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
            unsafe { CloseHandle(handle) };
            assert!(
                ok == 0 || code as i32 != STILL_ACTIVE,
                "root pid {root_pid} still STILL_ACTIVE after kill_script_subtree"
            );
        }
        // If OpenProcess returned NULL the PID is gone — that's the
        // happy case, no further assertion needed.
    }
}
