//! Live view of the processes a chat's agent has spawned.
//!
//! While a chat has a running turn or a running background task, a sampler
//! reads [`crate::process_tree::descendants`] of the agent process every few
//! seconds and publishes a [`ChildProcessSnapshot`] whenever the process list
//! changes. Nothing here is persisted.
//!
//! [`ChildProcessWatch`] keeps at most one sampler per chat session:
//! starting a sampler for a session aborts the one it already has (a new
//! turn or a respawned agent process). A sampler stops by itself when the
//! session goes idle or its agent process exits, and publishes one final
//! empty snapshot when it had shown anything.
//!
//! argv can carry secrets (DSN overrides, tokens passed as flags), so
//! [`ChildProcess::argv_summary`] is truncated, never includes env, must not
//! be logged, and is stripped by [`redact_for_remote`] before a snapshot
//! leaves this machine.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::task::AbortHandle;

use crate::agent::AgentEvent;
use crate::process_tree::{AgentCli, ProcessInfo, classify_agent};

/// How often a running chat's process tree is sampled.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(3);
/// Longest [`ChildProcess::argv_summary`], in characters, ellipsis included.
pub const ARGV_SUMMARY_MAX_CHARS: usize = 160;
/// Event name a snapshot is published under.
pub const EVENT_NAME: &str = "chat-child-processes";

/// One descendant of a chat's agent process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildProcess {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    /// Space-joined argv, single line, at most [`ARGV_SUMMARY_MAX_CHARS`].
    /// Never sent to paired remote clients.
    #[serde(default)]
    pub argv_summary: String,
    pub agent_cli: Option<AgentCli>,
    pub started_at_ms: Option<u64>,
}

impl ChildProcess {
    pub fn from_info(info: &ProcessInfo) -> Self {
        Self {
            pid: info.pid,
            ppid: info.ppid,
            name: info.name.clone(),
            argv_summary: summarize_argv(&redact_argv(&info.argv)),
            agent_cli: classify_agent(info),
            started_at_ms: info.started_at_ms,
        }
    }
}

/// The processes running under one chat's agent at `sampled_at`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildProcessSnapshot {
    pub chat_session_id: String,
    /// Milliseconds since the Unix epoch.
    pub sampled_at: u64,
    pub processes: Vec<ChildProcess>,
}

impl ChildProcessSnapshot {
    pub fn empty(chat_session_id: &str) -> Self {
        Self {
            chat_session_id: chat_session_id.to_string(),
            sampled_at: now_ms(),
            processes: Vec::new(),
        }
    }
}

/// Codex config overrides whose values are handed to the agent's shell
/// commands (Claudette passes its child credential this way).
const SHELL_ENV_SET_PREFIX: &str = "shell_environment_policy.set.";
/// Env var carrying a chat's child-run credential.
const CHILD_AUTH_VAR: &str = "CLAUDETTE_CHILD_AUTH";
const REDACTED: &str = "…";

/// Hide credentials Claudette itself puts on agent command lines:
/// - the value of a `-c` / `--config` override whose key starts with
///   `shell_environment_policy.set.` (`-c k=v`, `-ck=v`, `--config k=v`,
///   `--config=k=v`) becomes `k=…`;
/// - any other argument mentioning `shell_environment_policy.set.` (for
///   example a whole `sh -c "codex -c …"` script) or `CLAUDETTE_CHILD_AUTH`
///   becomes `…`.
///
/// Wrappers (npm `codex.js`, `nix develop --command`, bash scripts) repeat
/// the same argv, so this applies to every process, not only agents.
pub fn redact_argv(argv: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(argv.len());
    let mut after_config_flag = false;
    for arg in argv {
        let redacted = if arg.contains(CHILD_AUTH_VAR) {
            REDACTED.to_string()
        } else if let Some(kv) = arg.strip_prefix("--config=") {
            format!("--config={}", redact_override(kv))
        } else if after_config_flag {
            redact_override(arg)
        } else if let Some(kv) = arg
            .strip_prefix("-c")
            .filter(|kv| kv.starts_with(SHELL_ENV_SET_PREFIX))
        {
            format!("-c{}", redact_override(kv))
        } else if arg.contains(SHELL_ENV_SET_PREFIX) {
            REDACTED.to_string()
        } else {
            arg.clone()
        };
        after_config_flag = arg == "-c" || arg == "--config";
        out.push(redacted);
    }
    out
}

/// `key=value` with a shell-env key keeps the key and drops the value;
/// anything else still mentioning the prefix is dropped whole.
fn redact_override(kv: &str) -> String {
    match kv.split_once('=') {
        Some((key, _)) if key.trim().starts_with(SHELL_ENV_SET_PREFIX) => {
            format!("{key}={REDACTED}")
        }
        _ if kv.contains(SHELL_ENV_SET_PREFIX) => REDACTED.to_string(),
        _ => kv.to_string(),
    }
}

/// argv as one display line: joined by spaces, control characters (newlines
/// in `sh -c` scripts) collapsed to a space, truncated by characters (never
/// splitting UTF-8) to [`ARGV_SUMMARY_MAX_CHARS`] including the ellipsis.
pub fn summarize_argv(argv: &[String]) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut last_space = true;
    let mut truncated = false;
    'outer: for (i, arg) in argv.iter().enumerate() {
        let sep = if i == 0 { None } else { Some(' ') };
        for ch in sep.into_iter().chain(arg.chars()) {
            let ch = if ch.is_control() || ch.is_whitespace() {
                ' '
            } else {
                ch
            };
            if ch == ' ' && last_space {
                continue;
            }
            if count == ARGV_SUMMARY_MAX_CHARS {
                truncated = true;
                break 'outer;
            }
            out.push(ch);
            count += 1;
            last_space = ch == ' ';
        }
    }
    if truncated {
        // Make room for the ellipsis within the limit.
        out.pop();
        let trimmed = out.trim_end().len();
        out.truncate(trimmed);
        out.push('…');
    }
    out.trim_end().to_string()
}

/// Strip argv from a serialized [`ChildProcessSnapshot`] (or anything with a
/// `processes` array) so only name, pid tree, agent label and start time
/// reach a paired remote client.
pub fn redact_for_remote(payload: &mut serde_json::Value) {
    if let Some(list) = payload.get_mut("processes").and_then(|v| v.as_array_mut()) {
        for process in list {
            if let Some(obj) = process.as_object_mut() {
                obj.remove("argv_summary");
            }
        }
    }
}

/// Which agent pid to watch for a chat, or `None` when nothing is running.
///
/// The persistent process is preferred because `active_pid` is cleared at
/// the end of each turn while background tasks may still be running.
pub fn watch_root(
    persistent_pid: Option<u32>,
    active_pid: Option<u32>,
    has_running_background_tasks: bool,
) -> Option<u32> {
    if active_pid.is_none() && !has_running_background_tasks {
        return None;
    }
    persistent_pid.or(active_pid)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

struct Entry {
    token: u64,
    abort: Option<AbortHandle>,
    snapshot: ChildProcessSnapshot,
}

/// Registry of per-chat samplers and their latest snapshots.
#[derive(Clone, Default)]
pub struct ChildProcessWatch {
    entries: Arc<Mutex<HashMap<String, Entry>>>,
    next_token: Arc<AtomicU64>,
}

impl ChildProcessWatch {
    /// The current snapshot for a chat; empty when nothing is being watched.
    ///
    /// `sampled_at` is the read time: the stored list was confirmed by every
    /// sample since it last changed, and clients compute ages from it.
    pub fn snapshot(&self, chat_session_id: &str) -> ChildProcessSnapshot {
        let mut snapshot = self
            .lock()
            .get(chat_session_id)
            .map(|e| e.snapshot.clone())
            .unwrap_or_else(|| ChildProcessSnapshot::empty(chat_session_id));
        snapshot.sampled_at = now_ms();
        snapshot
    }

    /// Number of chats with a live sampler.
    pub fn sampler_count(&self) -> usize {
        self.lock()
            .values()
            .filter(|e| e.abort.as_ref().is_some_and(|a| !a.is_finished()))
            .count()
    }

    /// Start sampling `root_pid` for `chat_session_id`, replacing (aborting)
    /// any sampler the chat already has. Must be called inside a tokio
    /// runtime.
    ///
    /// The sampler stops when `is_active` returns false, or when `exited`
    /// yields [`AgentEvent::ProcessExited`] or closes. `sample` runs on the
    /// blocking pool. `emit` is called only when the process list changed,
    /// plus once with an empty list when a non-empty sampler stops.
    #[allow(clippy::too_many_arguments)]
    pub fn start<S, A, F, E>(
        &self,
        chat_session_id: &str,
        root_pid: u32,
        exited: Option<broadcast::Receiver<AgentEvent>>,
        interval: Duration,
        sample: S,
        is_active: A,
        emit: E,
    ) where
        S: Fn(u32) -> std::io::Result<Vec<ProcessInfo>> + Send + Sync + 'static,
        A: Fn() -> F + Send + 'static,
        F: Future<Output = bool> + Send + 'static,
        E: Fn(&ChildProcessSnapshot) + Send + Sync + 'static,
    {
        let token = self.next_token.fetch_add(1, Ordering::Relaxed);
        let id = chat_session_id.to_string();
        let mut entries = self.lock();
        let entry = entries.entry(id.clone()).or_insert_with(|| Entry {
            token,
            abort: None,
            snapshot: ChildProcessSnapshot::empty(&id),
        });
        if let Some(previous) = entry.abort.take() {
            previous.abort();
        }
        entry.token = token;
        // The previous sampler's snapshot stays as the baseline, so the new
        // one emits only if the list differs from what the UI already shows.
        let watch = self.clone();
        let task = tokio::spawn(watch.run(
            id,
            token,
            root_pid,
            exited,
            interval,
            Arc::new(sample),
            is_active,
            emit,
        ));
        entry.abort = Some(task.abort_handle());
    }

    #[allow(clippy::too_many_arguments)]
    async fn run<S, A, F, E>(
        self,
        id: String,
        token: u64,
        root_pid: u32,
        mut exited: Option<broadcast::Receiver<AgentEvent>>,
        interval: Duration,
        sample: Arc<S>,
        is_active: A,
        emit: E,
    ) where
        S: Fn(u32) -> std::io::Result<Vec<ProcessInfo>> + Send + Sync + 'static,
        A: Fn() -> F + Send + 'static,
        F: Future<Output = bool> + Send + 'static,
        E: Fn(&ChildProcessSnapshot) + Send + Sync + 'static,
    {
        loop {
            if !is_active().await {
                break;
            }
            let sampler = Arc::clone(&sample);
            let sampled = tokio::task::spawn_blocking(move || sampler(root_pid)).await;
            // A failed read (process table unreadable) keeps the last list.
            if let Ok(Ok(infos)) = sampled {
                let processes: Vec<ChildProcess> =
                    infos.iter().map(ChildProcess::from_info).collect();
                if let Some(changed) = self.update(&id, token, processes) {
                    emit(&changed);
                }
            }
            if wait_or_exit(&mut exited, interval).await {
                break;
            }
        }
        if let Some(cleared) = self.finish(&id, token) {
            emit(&cleared);
        }
    }

    /// Store `processes` if this sampler still owns the entry and the list
    /// changed; returns the snapshot to publish.
    fn update(
        &self,
        id: &str,
        token: u64,
        processes: Vec<ChildProcess>,
    ) -> Option<ChildProcessSnapshot> {
        let mut entries = self.lock();
        let entry = entries.get_mut(id).filter(|e| e.token == token)?;
        if entry.snapshot.processes == processes {
            return None;
        }
        entry.snapshot = ChildProcessSnapshot {
            chat_session_id: id.to_string(),
            sampled_at: now_ms(),
            processes,
        };
        Some(entry.snapshot.clone())
    }

    /// Drop this sampler's entry; returns an empty snapshot to publish when
    /// it had shown processes.
    fn finish(&self, id: &str, token: u64) -> Option<ChildProcessSnapshot> {
        let mut entries = self.lock();
        if entries.get(id).is_none_or(|e| e.token != token) {
            return None;
        }
        let entry = entries.remove(id)?;
        (!entry.snapshot.processes.is_empty()).then(|| ChildProcessSnapshot::empty(id))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Sleep for `interval`; true when the agent process exited meanwhile.
async fn wait_or_exit(
    exited: &mut Option<broadcast::Receiver<AgentEvent>>,
    interval: Duration,
) -> bool {
    let Some(rx) = exited.as_mut() else {
        tokio::time::sleep(interval).await;
        return false;
    };
    let sleep = tokio::time::sleep(interval);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => return false,
            event = rx.recv() => match event {
                Ok(AgentEvent::ProcessExited(_)) | Err(RecvError::Closed) => return true,
                Ok(_) | Err(RecvError::Lagged(_)) => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn info(pid: u32, ppid: u32, name: &str, argv: &[&str]) -> ProcessInfo {
        ProcessInfo {
            pid,
            ppid,
            name: name.into(),
            argv: argv.iter().map(|s| s.to_string()).collect(),
            started_at_ms: Some(1_000 + u64::from(pid)),
        }
    }

    #[test]
    fn summary_joins_and_collapses_control_chars() {
        let argv = vec!["sh".into(), "-c".into(), "make\n  review\t--all".into()];
        assert_eq!(summarize_argv(&argv), "sh -c make review --all");
        assert_eq!(summarize_argv(&[]), "");
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn child_credential_never_reaches_summary() {
        const SECRET: &str = "s3cr3t-child-token";
        let fixtures = [
            // Codex app-server as Claudette launches it.
            args(&[
                "codex",
                "app-server",
                "-c",
                &format!("shell_environment_policy.set.CLAUDETTE_CHILD_AUTH='{SECRET}'"),
                "-c",
                &format!("shell_environment_policy.set.CLAUDETTE_CHAT_SESSION_ID={SECRET}"),
                "--config",
                &format!("shell_environment_policy.set.OTHER=\"{SECRET}\""),
                &format!("--config=shell_environment_policy.set.X={SECRET}"),
                &format!("-cshell_environment_policy.set.Y={SECRET}"),
            ]),
            // npm wrapper repeating the argv.
            args(&[
                "node",
                "/usr/lib/node_modules/@openai/codex/bin/codex.js",
                "app-server",
                "-c",
                &format!("shell_environment_policy.set.Z={SECRET}"),
            ]),
            // Shell wrapper holding the whole command as one string.
            args(&[
                "bash",
                "-c",
                &format!("exec codex app-server -c shell_environment_policy.set.Z='{SECRET}'"),
            ]),
            args(&[
                "zsh",
                "-lc",
                &format!("codex -c shell_environment_policy.set.Z={SECRET}"),
            ]),
            args(&[
                "nix",
                "develop",
                "--command",
                "env",
                &format!("CLAUDETTE_CHILD_AUTH={SECRET}"),
            ]),
        ];
        for argv in fixtures {
            let summary = summarize_argv(&redact_argv(&argv));
            assert!(!summary.contains(SECRET), "leaked: {summary}");
            let child = ChildProcess::from_info(&ProcessInfo {
                pid: 2,
                ppid: 1,
                name: argv[0].clone(),
                argv: argv.clone(),
                started_at_ms: None,
            });
            assert!(!child.argv_summary.contains(SECRET));
        }
    }

    #[test]
    fn redaction_keeps_keys_and_unrelated_args() {
        let out = redact_argv(&args(&[
            "codex",
            "-c",
            "shell_environment_policy.set.FOO=bar",
            "-c",
            "model=\"o3\"",
            "--config=shell_environment_policy.inherit=core",
            "exec",
            "fix the -c flag",
        ]));
        assert_eq!(
            out,
            args(&[
                "codex",
                "-c",
                "shell_environment_policy.set.FOO=…",
                "-c",
                "model=\"o3\"",
                "--config=shell_environment_policy.inherit=core",
                "exec",
                "fix the -c flag",
            ])
        );
    }

    #[test]
    fn summary_truncates_by_chars_within_limit() {
        let long = "é".repeat(500);
        let s = summarize_argv(&["claude".into(), long]);
        assert_eq!(s.chars().count(), ARGV_SUMMARY_MAX_CHARS);
        assert!(s.ends_with('…'));
        let exact = "a".repeat(ARGV_SUMMARY_MAX_CHARS);
        assert_eq!(summarize_argv(std::slice::from_ref(&exact)), exact);
    }

    #[test]
    fn child_process_labels_agents() {
        let p = ChildProcess::from_info(&info(7, 1, "codex", &["codex", "exec", "hi"]));
        assert_eq!(p.agent_cli, Some(AgentCli::Codex));
        assert_eq!(p.argv_summary, "codex exec hi");
        let p = ChildProcess::from_info(&info(8, 1, "sleep", &["sleep", "5"]));
        assert_eq!(p.agent_cli, None);
    }

    #[test]
    fn redaction_removes_argv_only() {
        let snap = ChildProcessSnapshot {
            chat_session_id: "c".into(),
            sampled_at: 1,
            processes: vec![ChildProcess::from_info(&info(
                7,
                1,
                "claude",
                &["claude", "-p", "--token=secret"],
            ))],
        };
        let mut value = serde_json::to_value(&snap).unwrap();
        redact_for_remote(&mut value);
        let text = value.to_string();
        assert!(!text.contains("secret"));
        assert!(!text.contains("argv_summary"));
        assert_eq!(value["processes"][0]["agent_cli"], "claude");
        assert_eq!(value["processes"][0]["name"], "claude");
    }

    #[test]
    fn watch_root_rules() {
        assert_eq!(watch_root(Some(10), None, false), None);
        assert_eq!(watch_root(Some(10), Some(10), false), Some(10));
        assert_eq!(watch_root(Some(10), None, true), Some(10));
        assert_eq!(watch_root(None, Some(11), false), Some(11));
        assert_eq!(watch_root(None, None, true), None);
    }

    type Emitted = Arc<Mutex<Vec<ChildProcessSnapshot>>>;

    fn recorder() -> (
        Emitted,
        impl Fn(&ChildProcessSnapshot) + Send + Sync + 'static,
    ) {
        let log: Emitted = Arc::default();
        let sink = Arc::clone(&log);
        (log, move |s: &ChildProcessSnapshot| {
            sink.lock().unwrap().push(s.clone())
        })
    }

    const TICK: Duration = Duration::from_millis(10);

    /// Poll until `cond` holds; generous timeout for loaded CI machines.
    async fn until(what: &str, cond: impl Fn() -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !cond() {
            assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
            tokio::time::sleep(TICK).await;
        }
    }

    fn counting(
        calls: &Arc<AtomicU64>,
        pid: u32,
        name: &'static str,
    ) -> impl Fn(u32) -> std::io::Result<Vec<ProcessInfo>> + Send + Sync + 'static {
        let counter = Arc::clone(calls);
        move |root| {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(vec![info(pid, root, name, &[name])])
        }
    }

    fn count(calls: &Arc<AtomicU64>) -> u64 {
        calls.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn emits_only_on_change_and_clears_when_idle() {
        let watch = ChildProcessWatch::default();
        let active = Arc::new(AtomicBool::new(true));
        let calls = Arc::new(AtomicU64::new(0));
        let (log, emit) = recorder();
        let flag = Arc::clone(&active);
        watch.start(
            "chat",
            100,
            None,
            TICK,
            counting(&calls, 101, "sleep"),
            move || {
                let flag = Arc::clone(&flag);
                async move { flag.load(Ordering::SeqCst) }
            },
            emit,
        );
        until("three samples", || count(&calls) >= 3).await;
        assert_eq!(log.lock().unwrap().len(), 1, "same list is not re-emitted");
        assert_eq!(watch.snapshot("chat").processes.len(), 1);
        assert_eq!(watch.sampler_count(), 1);

        active.store(false, Ordering::SeqCst);
        until("sampler stops", || watch.sampler_count() == 0).await;
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(log[1].processes.is_empty(), "final empty snapshot");
        assert!(watch.snapshot("chat").processes.is_empty());
    }

    #[tokio::test]
    async fn snapshot_reports_read_time_not_last_change() {
        let watch = ChildProcessWatch::default();
        let calls = Arc::new(AtomicU64::new(0));
        let (log, emit) = recorder();
        watch.start(
            "chat",
            100,
            None,
            TICK,
            counting(&calls, 101, "sleep"),
            || async { true },
            emit,
        );
        until("first emit", || !log.lock().unwrap().is_empty()).await;
        let changed_at = log.lock().unwrap()[0].sampled_at;
        tokio::time::sleep(Duration::from_millis(30)).await;
        let read = watch.snapshot("chat");
        assert_eq!(read.processes.len(), 1);
        assert!(
            read.sampled_at >= changed_at + 20,
            "a re-fetch must not age processes from the last change"
        );
    }

    #[tokio::test]
    async fn restart_replaces_sampler_instead_of_leaking() {
        let watch = ChildProcessWatch::default();
        let old_calls = Arc::new(AtomicU64::new(0));
        let (log, emit) = recorder();
        watch.start(
            "chat",
            100,
            None,
            TICK,
            counting(&old_calls, 101, "sleep"),
            || async { true },
            emit,
        );
        until("old sampler runs", || count(&old_calls) >= 1).await;

        // Chat restart: new agent pid, same chat session.
        let new_calls = Arc::new(AtomicU64::new(0));
        watch.start(
            "chat",
            200,
            None,
            TICK,
            counting(&new_calls, 201, "codex"),
            || async { true },
            |_: &ChildProcessSnapshot| {},
        );
        until("new sampler runs", || count(&new_calls) >= 1).await;
        let frozen = count(&old_calls);
        let seen = count(&new_calls);
        until("new sampler keeps sampling", || {
            count(&new_calls) >= seen + 3
        })
        .await;
        assert_eq!(count(&old_calls), frozen, "old sampler stopped");
        assert_eq!(watch.sampler_count(), 1, "one sampler per chat");
        assert_eq!(watch.snapshot("chat").processes[0].pid, 201);
        // The aborted sampler never emits its clearing snapshot.
        assert!(log.lock().unwrap().iter().all(|s| !s.processes.is_empty()));

        // A second chat gets its own sampler.
        let other_calls = Arc::new(AtomicU64::new(0));
        watch.start(
            "other",
            300,
            None,
            TICK,
            counting(&other_calls, 301, "sleep"),
            || async { true },
            |_: &ChildProcessSnapshot| {},
        );
        until("second chat samples", || count(&other_calls) >= 1).await;
        assert_eq!(watch.sampler_count(), 2);
    }

    #[tokio::test]
    async fn stops_on_process_exit_event() {
        let watch = ChildProcessWatch::default();
        let (tx, rx) = broadcast::channel(8);
        let (log, emit) = recorder();
        watch.start(
            "chat",
            100,
            Some(rx),
            Duration::from_secs(600),
            |root| Ok(vec![info(101, root, "sleep", &["sleep", "9"])]),
            || async { true },
            emit,
        );
        until("first emit", || log.lock().unwrap().len() == 1).await;
        assert_eq!(watch.sampler_count(), 1);
        tx.send(AgentEvent::ProcessExited(Some(0))).unwrap();
        until("sampler stops", || watch.sampler_count() == 0).await;
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(log[1].processes.is_empty());
    }

    #[tokio::test]
    async fn read_errors_keep_last_list() {
        let watch = ChildProcessWatch::default();
        let calls = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&calls);
        let (log, emit) = recorder();
        watch.start(
            "chat",
            100,
            None,
            TICK,
            move |root| {
                if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                    Ok(vec![info(101, root, "sleep", &["sleep", "9"])])
                } else {
                    Err(std::io::Error::other("unreadable"))
                }
            },
            || async { true },
            emit,
        );
        until("failed reads", || count(&calls) >= 4).await;
        assert_eq!(log.lock().unwrap().len(), 1);
        assert_eq!(watch.snapshot("chat").processes.len(), 1);
    }
}
