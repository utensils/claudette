//! Preparing a setup script is separate from running it so a GUI can
//! show a review dialog without reading a different script on approval.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead};

#[cfg(windows)]
use super::kill_script_subtree;
use super::{
    SCRIPT_TIMEOUT, SetupOutputSink, SetupOutputStream, SetupResult, build_script_command,
    script_may_run,
};
use crate::env::WorkspaceEnv;
use crate::env_provider::ResolvedEnv;
use crate::model::Workspace;
use crate::{config, git};

/// Exactly the command and source presented for review. This contains
/// no process, open database, or live reference to mutable configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedSetup {
    script: String,
    source: &'static str,
}

impl PreparedSetup {
    /// Preserve repository precedence and fallback for every caller,
    /// including a parse failure with no settings fallback.
    pub fn resolve(
        repo_path: &Path,
        settings_script: Option<&str>,
    ) -> Result<Option<Self>, SetupResult> {
        let configured = match config::load_config(repo_path) {
            Ok(cfg) => cfg.and_then(|cfg| cfg.scripts?.setup),
            Err(parse_err) => {
                tracing::warn!(
                    target: "claudette::workspace",
                    phase = "setup",
                    error = %parse_err,
                    "failed to parse repo setup script"
                );
                if settings_script.is_none() {
                    return Err(SetupResult {
                        source: "repo".to_string(),
                        script: String::new(),
                        output: parse_err,
                        exit_code: None,
                        success: false,
                        timed_out: false,
                    });
                }
                None
            }
        };
        Ok(match configured {
            Some(script) => Some(Self {
                script,
                source: "repo",
            }),
            None => settings_script.map(|s| Self {
                script: s.to_owned(),
                source: "settings",
            }),
        })
    }

    pub fn script(&self) -> &str {
        &self.script
    }
    pub fn source(&self) -> &'static str {
        self.source
    }

    /// Run the reviewed bytes without consulting the current script setting
    /// or reading the repository config again. `None` when the workspace's
    /// code is untrusted: nothing ran, whoever approved the script.
    #[allow(clippy::too_many_arguments)]
    pub async fn run(
        self,
        ws: &Workspace,
        repo_path: &Path,
        worktree_path: &Path,
        base_branch: Option<&str>,
        default_remote: Option<&str>,
        resolved_env: Option<&ResolvedEnv>,
        output: Option<Arc<dyn SetupOutputSink>>,
    ) -> Option<SetupResult> {
        if !script_may_run(ws, worktree_path, "setup") {
            return None;
        }
        Some(
            self.run_trusted(
                ws,
                repo_path,
                worktree_path,
                base_branch,
                default_remote,
                resolved_env,
                output,
            )
            .await,
        )
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_trusted(
        self,
        ws: &Workspace,
        repo_path: &Path,
        worktree_path: &Path,
        base_branch: Option<&str>,
        default_remote: Option<&str>,
        resolved_env: Option<&ResolvedEnv>,
        output: Option<Arc<dyn SetupOutputSink>>,
    ) -> SetupResult {
        let Self { script, source } = self;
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
                return SetupResult {
                    source: source.to_string(),
                    script,
                    output: format!("Failed to spawn script: {e}"),
                    exit_code: None,
                    success: false,
                    timed_out: false,
                };
            }
        };

        let pid = child.id();

        let stdout_handle = child.stdout.take();
        let stderr_handle = child.stderr.take();
        let stdout = Reader::new(stdout_handle, SetupOutputStream::Stdout, output.clone());
        let stderr = Reader::new(stderr_handle, SetupOutputStream::Stderr, output);

        match tokio::time::timeout(SCRIPT_TIMEOUT, child.wait()).await {
            Ok(Ok(status)) => {
                let (stdout, stderr) = tokio::join!(stdout.finish(), stderr.finish());
                let combined = if stderr.is_empty() {
                    stdout
                } else if stdout.is_empty() {
                    stderr
                } else {
                    format!("{stdout}\n{stderr}")
                };
                let code = status.code();
                SetupResult {
                    source: source.to_string(),
                    script,
                    output: combined,
                    exit_code: code,
                    success: code == Some(0),
                    timed_out: false,
                }
            }
            Ok(Err(e)) => SetupResult {
                source: source.to_string(),
                script,
                output: format!("Script execution error: {e}"),
                exit_code: None,
                success: false,
                timed_out: false,
            },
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
                // Killing the child closes its pipes, so the last lines are
                // with the sink before we return.
                tokio::join!(stdout.finish(), stderr.finish());
                // Format the deadline from the actual constant so changing
                // SCRIPT_TIMEOUT updates the user-visible diagnostic
                // automatically. Whole-second precision is plenty here.
                SetupResult {
                    source: source.to_string(),
                    script,
                    output: format!(
                        "Setup script timed out after {} seconds",
                        SCRIPT_TIMEOUT.as_secs()
                    ),
                    exit_code: None,
                    success: false,
                    timed_out: true,
                }
            }
        }
    }
}

/// How long a script's output may stay open after the script has ended.
const OUTPUT_GRACE: Duration = Duration::from_secs(1);

/// Reads one pipe line by line, so the sink sees output as it is produced,
/// and collects it for the result. Each line ends in `\n` there.
struct Reader {
    /// `None` once the result has it.
    text: Arc<Mutex<Option<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Reader {
    fn new(
        pipe: Option<impl AsyncRead + Unpin + Send + 'static>,
        stream: SetupOutputStream,
        sink: Option<Arc<dyn SetupOutputSink>>,
    ) -> Self {
        let text = Arc::new(Mutex::new(Some(String::new())));
        let collected = text.clone();
        let task = tokio::spawn(async move {
            let Some(pipe) = pipe else { return };
            let mut lines = tokio::io::BufReader::new(pipe).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(text) = collected.lock().unwrap().as_mut() {
                    text.push_str(&line);
                    text.push('\n');
                }
                if let Some(sink) = &sink {
                    sink.line(stream, line);
                }
            }
        });
        Self { text, task }
    }

    /// What the ended script wrote. A server it left running (`npm run dev &`)
    /// keeps the pipe open. Nothing waits for that, but the reading goes on:
    /// its output still shows, and a closed pipe would end it.
    async fn finish(self) -> String {
        let _ = tokio::time::timeout(OUTPUT_GRACE, self.task).await;
        self.text.lock().unwrap().take().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_script_and_unreadable_config_keep_their_distinct_outcomes() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(PreparedSetup::resolve(dir.path(), None).unwrap(), None);
        std::fs::write(dir.path().join(".claudette.json"), "{").unwrap();
        let err = PreparedSetup::resolve(dir.path(), None).unwrap_err();
        assert!(!err.success);
        assert!(err.output.contains(".claudette.json"));
        let fallback = PreparedSetup::resolve(dir.path(), Some("echo fallback"))
            .unwrap()
            .unwrap();
        assert_eq!(fallback.source(), "settings");
        assert_eq!(fallback.script(), "echo fallback");
    }
}
