//! Claude Code sign-in and the Codex /
//! Antigravity CLI logins (`agent_backends::launch_{codex,antigravity}_login`).
//!
//! - Status: `claude auth status --json` (1.5 s bound), optionally verified
//!   with a one-token `claude -p` capped at $0.01.
//! - Sign-in: `claude auth login` runs its own localhost callback and opens
//!   the browser; output lines are scanned for the manual URL, and a pasted
//!   browser code is written to its stdin. One flow at a time, cancellable.
//! - Codex / Antigravity: `codex login` / `agy acp --login`, then (on a
//!   clean exit) the persistent sessions of that harness are dropped so the
//!   next turn starts with the fresh tokens.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::code_trust::in_use::{InUse, in_use};
use claudette::env_provider::ResolvedEnv;
use claudette::process::sanitize_claude_subprocess_env;
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::time::timeout;

use crate::backend::Worker;

const STATUS_TIMEOUT: Duration = Duration::from_millis(1_500);
const VALIDATE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthState {
    SignedIn,
    SignedOut,
    Unknown,
}

/// `ClaudeAuthStatus`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeAuthStatus {
    pub state: AuthState,
    pub logged_in: bool,
    pub verified: bool,
    pub auth_method: Option<String>,
    pub message: Option<String>,
    pub email: Option<String>,
}

impl ClaudeAuthStatus {
    fn unknown(message: &str) -> Self {
        Self {
            state: AuthState::Unknown,
            logged_in: false,
            verified: false,
            auth_method: None,
            message: Some(message.to_string()),
            email: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusJson {
    logged_in: bool,
    auth_method: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

/// `parse_auth_status`.
pub fn parse_auth_status(stdout: &str) -> Result<ClaudeAuthStatus, String> {
    let p: StatusJson = serde_json::from_str(stdout.trim())
        .map_err(|e| format!("Failed to parse `claude auth status --json` output: {e}"))?;
    Ok(ClaudeAuthStatus {
        state: if p.logged_in {
            AuthState::SignedIn
        } else {
            AuthState::SignedOut
        },
        logged_in: p.logged_in,
        verified: false,
        auth_method: p.auth_method,
        message: None,
        email: p.email,
    })
}

/// `auth_status_from_failed_output`.
pub fn status_from_failed_output(stdout: &str, stderr: &str) -> ClaudeAuthStatus {
    if let Ok(s) = parse_auth_status(stdout) {
        return s;
    }
    let message = [stderr.trim(), stdout.trim()]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("Unable to determine Claude Code authentication status.")
        .to_string();
    let lower = message.to_lowercase();
    let signed_out = ["not logged", "not authenticated", "login", "credentials"]
        .iter()
        .any(|n| lower.contains(n));
    ClaudeAuthStatus {
        state: if signed_out {
            AuthState::SignedOut
        } else {
            AuthState::Unknown
        },
        message: Some(message),
        ..ClaudeAuthStatus::unknown("")
    }
}

/// `looks_like_auth_failure`.
pub fn looks_like_auth_failure(message: &str) -> bool {
    let lower = message.to_lowercase();
    [
        "api error: 401",
        "401 invalid authentication credentials",
        "invalid authentication credentials",
        "failed to authenticate",
        "token refresh failed",
        "not logged in",
        "please run /login",
        "run /login",
        "credentials not found",
        "expired or been revoked",
    ]
    .iter()
    .any(|n| lower.contains(n))
}

/// `validation_reached_authenticated_model`: hitting the $0.01 cap means
/// the request authenticated.
pub fn validation_reached_model(stdout: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(stdout)
        .ok()
        .and_then(|v| v.get("subtype").and_then(|s| s.as_str()).map(str::to_owned))
        .is_some_and(|s| s == "error_max_budget_usd")
}

/// The first `http(s)://…` run in a line (`AUTH_URL_PATTERN`).
pub fn find_auth_url(line: &str) -> Option<String> {
    let start = line.find("https://").or_else(|| line.find("http://"))?;
    let url: String = line[start..]
        .chars()
        .take_while(|c| !c.is_whitespace())
        .collect();
    Some(url)
}

/// `cleanClaudeAuthError`.
pub fn clean_error(error: &str) -> String {
    let mut s = error.trim();
    for prefix in ["Error:", "ENV_AUTH:"] {
        if s.get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            s = s[prefix.len()..].trim_start();
        }
    }
    // ASCII lower-casing keeps byte offsets, so `i` indexes `s` too.
    let lower = s.to_ascii_lowercase();
    if let Some(i) = lower.rfind("please run /login") {
        let head = s[..i].trim_end().trim_end_matches(['·', '-']).trim();
        if !head.is_empty() {
            return head.to_string();
        }
        return crate::i18n::t("modals", "auth_not_signed_in").to_string();
    }
    s.to_string()
}

async fn claude_command(account_id: Option<&str>) -> Result<tokio::process::Command, String> {
    let path = claudette::agent::resolve_claude_path().await;
    let mut c = claudette::process::command(&path);
    claudette::env::enriched_env().apply(&mut c);
    c.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    sanitize_claude_subprocess_env(&mut c);
    if let Some(id) = account_id {
        claudette::claude_accounts::apply_account_to_command(&mut c, id)?;
    }
    Ok(c)
}

fn spawn_err(e: &std::io::Error, what: &str) -> String {
    claudette::missing_cli::map_spawn_err(e, "claude", || format!("Failed to run {what}: {e}"))
}

/// `get_claude_auth_status`.
pub async fn status(account_id: Option<&str>, validate: bool) -> Result<ClaudeAuthStatus, String> {
    let mut c = claude_command(account_id).await?;
    c.args(["auth", "status", "--json"]).stdin(Stdio::null());
    let local = match timeout(STATUS_TIMEOUT, c.output()).await {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if out.status.success() {
                parse_auth_status(&stdout)?
            } else {
                status_from_failed_output(&stdout, &String::from_utf8_lossy(&out.stderr))
            }
        }
        Ok(Err(e)) => return Err(spawn_err(&e, "`claude auth status`")),
        Err(_) => ClaudeAuthStatus::unknown("Claude Code auth status check timed out."),
    };
    if !validate {
        return Ok(local);
    }
    let mut c = claude_command(account_id).await?;
    c.args([
        "-p",
        "Reply with exactly: OK",
        "--output-format",
        "json",
        "--no-session-persistence",
        "--disable-slash-commands",
        "--strict-mcp-config",
        "--mcp-config",
        r#"{"mcpServers":{}}"#,
        "--tools",
        "",
        "--model",
        "haiku",
        "--max-budget-usd",
        "0.01",
    ])
    .stdin(Stdio::null());
    let out = match timeout(VALIDATE_TIMEOUT, c.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return Err(spawn_err(&e, "Claude Code auth validation")),
        Err(_) => {
            return Ok(ClaudeAuthStatus {
                state: AuthState::Unknown,
                verified: false,
                message: Some("Claude Code auth validation timed out.".into()),
                ..local
            });
        }
    };
    if out.status.success() || validation_reached_model(&out.stdout) {
        return Ok(ClaudeAuthStatus {
            state: AuthState::SignedIn,
            logged_in: true,
            verified: true,
            message: None,
            ..local
        });
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let message = [stderr.trim(), stdout.trim()]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("Claude Code auth validation failed.")
        .to_string();
    Ok(ClaudeAuthStatus {
        state: if looks_like_auth_failure(&message) {
            AuthState::SignedOut
        } else {
            AuthState::Unknown
        },
        verified: false,
        message: Some(message),
        ..local
    })
}

/// The in-flight `claude auth login` (`auth_login_cancel` / `_stdin`).
struct Flow {
    cancel: tokio::sync::oneshot::Sender<()>,
    stdin: Option<ChildStdin>,
}

static FLOW: Mutex<Option<Flow>> = Mutex::new(None);

/// What a running sign-in reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginEvent {
    /// The browser URL the CLI printed (the "didn't open?" link).
    ManualUrl(String),
    /// The flow ended. `Ok` carries the verified status.
    Done(Result<ClaudeAuthStatus, String>),
}

/// `claude_auth_login`. `report` is called for each [`LoginEvent`].
pub async fn login(
    account_id: Option<String>,
    report: impl Fn(LoginEvent) + Send + Sync + 'static,
) -> Result<(), String> {
    if FLOW.lock().map_err(|e| e.to_string())?.is_some() {
        return Err("A sign-in flow is already in progress.".into());
    }
    let mut c = claude_command(account_id.as_deref()).await?;
    c.args(["auth", "login"]).stdin(Stdio::piped());
    let mut child = c
        .spawn()
        .map_err(|e| spawn_err(&e, "`claude auth login`"))?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    {
        let mut slot = FLOW.lock().map_err(|e| e.to_string())?;
        if slot.is_some() {
            let _ = child.start_kill();
            return Err("A sign-in flow is already in progress.".into());
        }
        *slot = Some(Flow { cancel: tx, stdin });
    }
    let report = std::sync::Arc::new(report);
    let seen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    macro_rules! scan {
        ($pipe:expr) => {
            if let Some(pipe) = $pipe {
                let report = report.clone();
                let seen = seen.clone();
                crate::backend::spawn_detached(async move {
                    let mut lines = BufReader::new(pipe).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        if let Some(url) = find_auth_url(&line)
                            && !seen.swap(true, std::sync::atomic::Ordering::SeqCst)
                        {
                            report(LoginEvent::ManualUrl(url));
                        }
                    }
                });
            }
        };
    }
    scan!(stdout);
    scan!(stderr);
    crate::backend::spawn_detached(async move {
        let exit: Result<(), String> = tokio::select! {
            r = child.wait() => exit_result(r, "`claude auth login`"),
            _ = rx => match child.try_wait() {
                Ok(Some(st)) => exit_result(Ok(st), "`claude auth login`"),
                _ => {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    Err("Sign-in cancelled.".into())
                }
            },
        };
        if let Ok(mut slot) = FLOW.lock() {
            *slot = None;
        }
        let done = match exit {
            Ok(()) => match status(account_id.as_deref(), true).await {
                Ok(s) if s.state == AuthState::SignedIn && s.verified => Ok(s),
                Ok(s) => Err(s
                    .message
                    .unwrap_or_else(|| crate::i18n::t("modals", "auth_verify_failed").to_string())),
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        };
        report(LoginEvent::Done(done));
    });
    Ok(())
}

fn exit_result(r: std::io::Result<std::process::ExitStatus>, what: &str) -> Result<(), String> {
    match r {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{what} exited with {s}")),
        Err(e) => Err(format!("Failed to wait on {what}: {e}")),
    }
}

/// `cancel_claude_auth_login` (no-op when nothing runs).
pub fn cancel() {
    if let Ok(mut slot) = FLOW.lock()
        && let Some(flow) = slot.take()
    {
        let _ = flow.cancel.send(());
    }
}

/// `submit_claude_auth_code`.
pub async fn submit_code(code: &str) -> Result<(), String> {
    let code = code.trim();
    if code.is_empty() {
        return Err("Auth code cannot be empty.".into());
    }
    let mut stdin = FLOW
        .lock()
        .map_err(|e| e.to_string())?
        .as_mut()
        .and_then(|f| f.stdin.take())
        .ok_or("No Claude Code sign-in flow is waiting for a code.")?;
    let r = async {
        stdin.write_all(format!("{code}\n").as_bytes()).await?;
        stdin.flush().await
    }
    .await
    .map_err(|e| format!("Failed to submit Claude Code auth code: {e}"));
    if let Ok(mut slot) = FLOW.lock()
        && let Some(f) = slot.as_mut()
        && f.stdin.is_none()
    {
        f.stdin = Some(stdin);
    }
    r
}

/// Which CLI login a backend card launches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliLogin {
    Codex,
    Antigravity,
}

impl CliLogin {
    fn harness(self) -> AgentBackendRuntimeHarness {
        match self {
            Self::Codex => AgentBackendRuntimeHarness::CodexAppServer,
            Self::Antigravity => AgentBackendRuntimeHarness::AntigravityAcp,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Codex => "`codex login`",
            Self::Antigravity => "`agy acp --login`",
        }
    }
}

/// `launch_codex_login` / `launch_antigravity_login`. Codex signs in under
/// the environment of the workspace that asked; Settings names none.
/// Resolves once the CLI exits.
pub async fn cli_login(w: &Worker, which: CliLogin, workspace: Option<&str>) -> Result<(), String> {
    let mut _in_use = None;
    let mut cmd = match which {
        CliLogin::Codex => {
            let resolved = match workspace {
                Some(id) => login_env(w, id).await?,
                None => None,
            };
            let env;
            (env, _in_use) = resolved.unzip();
            let codex = claudette::agent::resolve_codex_path().await;
            codex_login(codex.as_os_str(), env.as_ref())
        }
        CliLogin::Antigravity => {
            let mut c =
                super::discovery::agy_cli_command(claudette::agent::resolve_agy_path().await);
            c.args(["acp", "--login"]);
            c
        }
    };
    let mut child = cmd.spawn().map_err(|e| match which {
        CliLogin::Codex => format!("Failed to launch `codex login`: {e}"),
        CliLogin::Antigravity => claudette::missing_cli::map_spawn_err(&e, "agy", || {
            format!("Failed to launch `agy acp --login`: {e}")
        }),
    })?;
    exit_result(child.wait().await, which.label())?;
    if which == CliLogin::Antigravity {
        claudette::usage::antigravity_account::clear_sign_in_hold();
    }
    drop_sessions(w, which.harness()).await;
    Ok(())
}

/// The worktree and resolved environment of a local workspace, whose files stay
/// as they are for the login.
async fn login_env(
    w: &Worker,
    id: &str,
) -> Result<Option<((PathBuf, ResolvedEnv), InUse)>, String> {
    let id = id.to_owned();
    let info = crate::backend::with_db(w, move |db| {
        let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
        let Some(ws) = workspaces.into_iter().find(|ws| ws.id == id) else {
            return Ok(None);
        };
        let Some(worktree) = ws.worktree_path.clone() else {
            return Ok(None);
        };
        let repo = db
            .get_repository(&ws.repository_id)
            .map_err(|e| e.to_string())?
            .ok_or("Repository not found")?;
        Ok(Some(crate::backend::workspace_env::info(
            &ws, &repo, worktree,
        )))
    })
    .await?;
    let Some(info) = info else {
        return Ok(None);
    };
    let path = PathBuf::from(&info.worktree_path);
    let in_use = in_use(&w.db_path, &path).await?;
    // Codex reads a project's config from where it runs. Signing in needs
    // nothing of a fork's.
    if info.effective_code_trust().is_untrusted() {
        return Ok(None);
    }
    let resolved = crate::backend::workspace_env::resolve(w, &info, false).await;
    Ok(Some(((path, resolved), in_use)))
}

/// `build_codex_login_command`: inside `nix develop` for a devshell
/// workspace, otherwise with the providers' variables.
fn codex_login(codex: &OsStr, env: Option<&(PathBuf, ResolvedEnv)>) -> Command {
    fn hygienic(program: &OsStr) -> Command {
        let mut command = claudette::process::command(program);
        claudette::process::sanitize_codex_subprocess_env(&mut command);
        command.env("PATH", claudette::env::enriched_path());
        command
    }
    let login = ["login".to_string()];
    if let Some((worktree, resolved)) = env
        && let Some(argv) =
            claudette::env_provider::nix_develop_command_wrap(worktree, resolved, codex, &login)
        && let Some((program, args)) = argv.split_first()
    {
        let mut command = hygienic(program);
        command.args(args).current_dir(worktree);
        return command;
    }
    let mut command = hygienic(codex);
    command.args(login);
    if let Some((worktree, resolved)) = env {
        command.current_dir(worktree);
        resolved.apply(&mut command);
        let path = match resolved.vars.get("PATH") {
            Some(Some(path)) => claudette::env::merge_path_with_enriched(path),
            _ => claudette::env::enriched_path(),
        };
        command.env("PATH", path);
    }
    command
}

/// Drop every persistent session on `harness` (lock released before the
/// processes are stopped), so the next turn respawns with fresh tokens.
pub async fn drop_sessions(w: &Worker, harness: AgentBackendRuntimeHarness) -> usize {
    let stale: Vec<(String, u32)> = {
        let mut sessions = w.runtime.sessions.lock().await;
        let ids: Vec<String> = sessions
            .iter()
            .filter(|(_, l)| l.sig.harness == harness)
            .map(|(id, _)| id.clone())
            .collect();
        ids.into_iter()
            .filter_map(|id| sessions.remove(&id).map(|l| (id, l.session.pid())))
            .collect()
    };
    for (id, pid) in &stale {
        if let Err(e) = claudette::agent::stop_agent_graceful(*pid).await {
            tracing::warn!(target: "claudette::agent", chat_session_id = %id, pid, error = %e,
                "failed to stop a stale session after CLI login");
        }
    }
    stale.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::env_provider::ResolvedSource;
    use std::time::SystemTime;

    fn var<'a>(command: &'a Command, name: &str) -> Option<Option<&'a OsStr>> {
        command
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    }

    #[test]
    fn codex_login_runs_under_the_workspace_environment() {
        let dir = tempfile::tempdir().unwrap();
        let mut resolved = ResolvedEnv::default();
        resolved
            .vars
            .insert("CODEX_HOME".into(), Some("/w/codex".into()));
        resolved.vars.insert("HTTPS_PROXY".into(), None);
        let mut env = (dir.path().to_owned(), resolved);
        let command = codex_login(OsStr::new("codex"), Some(&env));
        assert_eq!(command.as_std().get_program(), "codex");
        assert_eq!(command.as_std().get_current_dir(), Some(dir.path()));
        assert_eq!(var(&command, "CODEX_HOME"), Some(Some("/w/codex".as_ref())));
        assert_eq!(var(&command, "HTTPS_PROXY"), Some(None));

        // A devshell supplies its own environment.
        env.1.sources.push(ResolvedSource {
            plugin_name: "env-nix-devshell".into(),
            detected: true,
            vars_contributed: 0,
            cached: false,
            evaluated_at: SystemTime::now(),
            error: None,
        });
        if claudette::env::which_in_enriched_path("nix").is_ok() {
            let command = codex_login(OsStr::new("codex"), Some(&env));
            let args: Vec<_> = command.as_std().get_args().collect();
            assert_eq!(args, ["develop", "--command", "codex", "login"]);
            assert_eq!(var(&command, "CODEX_HOME"), None);
        }
    }

    /// Codex takes a project's config from its directory.
    #[tokio::test]
    async fn a_login_from_a_forks_chat_does_not_run_in_its_files() {
        let f = crate::backend::turn::test_live::Fixture::new();
        let worktree = f.dir.path().join("wt");
        std::fs::create_dir_all(worktree.join(".git")).unwrap();
        let mut ws = crate::state::tests_support::workspace("w");
        ws.repository_id = "r".into();
        ws.worktree_path = Some(worktree.to_string_lossy().into_owned());
        f.db().insert_workspace(&ws).unwrap();
        let ((path, _), _) = login_env(&f.w, "w").await.unwrap().unwrap();
        assert_eq!(path, worktree);
        claudette::code_trust::write_marker(&worktree).unwrap();
        assert!(login_env(&f.w, "w").await.unwrap().is_none());
    }
}
