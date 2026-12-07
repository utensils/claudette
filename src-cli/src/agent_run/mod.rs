//! `claudette agent run` and `claudette agent report`.
//!
//! `run` wraps a command as a tracked child run of the chat whose agent
//! started it: it registers the run with the GUI (`child_run.start`), runs
//! the command with `CLAUDETTE_CHILD_RUN_ID` set, passes stdout and stderr
//! through byte for byte while copying them into a capped log, honours a
//! stop request from the GUI, and reports the exit status
//! (`child_run.finish`).
//!
//! Whenever tracking is unavailable (no chat identity in the environment,
//! GUI not running, any `child_run.start` failure such as an older GUI) the
//! launcher degrades to a plain exec with no output of its own: same stdio,
//! same exit code. Claudette being unavailable never fails the command.
//!
//! The run's `pid` is the launcher's own: the GUI marks a run `lost` once
//! its pid dies, and only the launcher can still finish the run after the
//! child exits. The credential is sent to the GUI only; it is never printed,
//! logged or put in a `Debug` value.
//!
//! When the command's stdout is Claude Code stream-json, Codex
//! `exec --json`, or Antigravity `--output-format stream-json`/`json`, the
//! launcher also derives a short progress summary from a copy of it (see
//! `summary`) and sends it as `child_run.update`.

mod platform;
mod resolve;
mod summary;
mod tail_log;
mod text;

#[cfg(test)]
mod tests;

use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use claudette::child_run::{
    ENV_CHAT_SESSION_ID, ENV_CHILD_AUTH, MAX_COMMAND_CHARS, MAX_HARNESS_CHARS, MAX_NAME_CHARS,
    MAX_SUMMARY_CHARS,
};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::discovery::{self, AppInfo};
use crate::ipc;
use summary::{Summarizer, Throttle};
use tail_log::TailLog;

/// Set on the wrapped command: the id of its run, which `agent report`
/// defaults to.
pub const ENV_CHILD_RUN_ID: &str = "CLAUDETTE_CHILD_RUN_ID";

/// Log size cap; the newest output is kept.
const LOG_CAP_BYTES: u64 = 16 * 1024 * 1024;
/// How often the launcher asks the GUI whether to stop.
const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// SIGTERM to SIGKILL, on a stop request.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// Upper bound on any one `child_run.*` call; a hung GUI must not hold up
/// the wrapped command.
const CALL_TIMEOUT: Duration = Duration::from_secs(3);
/// After the child exits, how long a copy thread may sit idle waiting for
/// more output before the launcher stops waiting for it. A grandchild that
/// inherited the pipes can hold them open indefinitely. A thread that is
/// still delivering bytes is always waited for.
const DRAIN_IDLE_GRACE: Duration = Duration::from_secs(1);
/// How often the summary sender looks for a changed summary. The
/// interval between sends is [`summary::MIN_UPDATE_INTERVAL`].
const SUMMARY_CHECK_INTERVAL: Duration = Duration::from_secs(1);
/// How often the drain and the stop path re-check their condition.
const CHECK_INTERVAL: Duration = Duration::from_millis(10);

/// The chat identity an agent process passes to its commands. No `Debug`:
/// it holds the credential.
struct Identity {
    child_auth: String,
}

impl Identity {
    fn from_env() -> Option<Self> {
        let session = std::env::var(ENV_CHAT_SESSION_ID).ok()?;
        let child_auth = std::env::var(ENV_CHILD_AUTH).ok()?;
        if session.trim().is_empty() || child_auth.trim().is_empty() {
            return None;
        }
        Some(Self { child_auth })
    }
}

/// A run the GUI accepted.
struct Started {
    id: String,
    log_path: String,
}

/// `claudette agent run [--name N] -- <argv…>`. Returns the exit code.
pub async fn run(name: Option<String>, argv: Vec<String>) -> i32 {
    if argv.is_empty() {
        eprintln!("claudette: agent run: missing command");
        return 2;
    }
    let Some(identity) = Identity::from_env() else {
        return degrade(&argv).await;
    };
    let Ok(info) = discovery::read_app_info() else {
        return degrade(&argv).await;
    };
    let params = start_params(
        &identity.child_auth,
        name.as_deref(),
        &argv,
        std::process::id(),
    );
    let Some(started) = call(&info, "child_run.start", params)
        .await
        .ok()
        .and_then(|v| parse_started(&v))
    else {
        return degrade(&argv).await;
    };
    tracked(&info, &identity, &started, &argv).await
}

/// `claudette agent report [--id ID] <summary>`. A quiet no-op outside a
/// tracked context (no chat identity, no run id, GUI not running); a call
/// the GUI rejects is noted on stderr. Always exits 0 so a script's
/// reporting never fails the script.
pub async fn report(id: Option<String>, summary: &str) -> i32 {
    let Some(identity) = Identity::from_env() else {
        return 0;
    };
    let Some(id) = id
        .or_else(|| std::env::var(ENV_CHILD_RUN_ID).ok())
        .filter(|id| !id.trim().is_empty())
    else {
        return 0;
    };
    let Ok(info) = discovery::read_app_info() else {
        return 0;
    };
    let params = update_params(&identity.child_auth, &id, summary);
    if let Err(e) = call(&info, "child_run.update", params).await {
        eprintln!("claudette: agent report not recorded: {e}");
    }
    0
}

fn start_params(child_auth: &str, name: Option<&str>, argv: &[String], pid: u32) -> Value {
    let command = text::display_command(argv);
    json!({
        "child_auth": child_auth,
        "name": name.map(|n| text::scrub_and_truncate(n, child_auth, MAX_NAME_CHARS)),
        "command": text::scrub_and_truncate(&command, child_auth, MAX_COMMAND_CHARS),
        "harness": text::harness_for(argv)
            .map(|h| text::truncate_chars(&h, MAX_HARNESS_CHARS).into_owned()),
        "pid": pid,
    })
}

fn update_params(child_auth: &str, id: &str, summary: &str) -> Value {
    json!({
        "child_auth": child_auth,
        "id": id,
        "summary": text::scrub_and_truncate(summary, child_auth, MAX_SUMMARY_CHARS),
    })
}

fn parse_started(v: &Value) -> Option<Started> {
    let id = v.get("id")?.as_str()?.to_owned();
    let log_path = v.get("log_path")?.as_str()?.to_owned();
    if id.is_empty() {
        return None;
    }
    Some(Started { id, log_path })
}

/// One bounded `child_run.*` round trip.
async fn call(info: &AppInfo, method: &str, params: Value) -> Result<Value, String> {
    match tokio::time::timeout(CALL_TIMEOUT, ipc::call(info, method, params)).await {
        Ok(result) => result.map_err(|e| e.to_string()),
        Err(_) => Err(format!("{method} timed out")),
    }
}

/// How a run ended, as `child_run.finish` names it.
fn final_status(stop_requested: bool, code: i32) -> &'static str {
    if stop_requested {
        "stopped"
    } else if code == 0 {
        "completed"
    } else {
        "failed"
    }
}

async fn finish(info: &AppInfo, identity: &Identity, run_id: &str, status: &str, code: i32) {
    let params = json!({
        "child_auth": identity.child_auth,
        "id": run_id,
        "status": status,
        "exit_code": code,
    });
    // Nothing useful to do on failure: the GUI marks the run lost once
    // this process is gone.
    let _ = call(info, "child_run.finish", params).await;
}

async fn stop_requested(info: &AppInfo, identity: &Identity, run_id: &str) -> bool {
    let params = json!({ "child_auth": identity.child_auth, "id": run_id });
    call(info, "child_run.poll", params)
        .await
        .ok()
        .and_then(|v| v.get("stop_requested").and_then(Value::as_bool))
        .unwrap_or(false)
}

fn report_spawn_failure(program: &str, err: &std::io::Error) -> i32 {
    eprintln!("claudette: {program}: {err}");
    platform::spawn_failure_code(err)
}

/// Run `argv` exactly as a shell would, with no tracking.
async fn degrade(argv: &[String]) -> i32 {
    let mut cmd = claudette::process::std_command(resolve::program_for(&argv[0]));
    cmd.args(&argv[1..]);
    #[cfg(unix)]
    {
        // Replace this process: same pid, same stdio, signals and exit
        // status straight from the command.
        let err = platform::exec(&mut cmd);
        report_spawn_failure(&argv[0], &err)
    }
    #[cfg(not(unix))]
    {
        platform::place_child(&mut cmd);
        let mut signals = platform::Signals::install();
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => return report_spawn_failure(&argv[0], &e),
        };
        // Killing the launcher must not orphan the command.
        let contain = platform::Containment::contain(&child);
        let mut wait = tokio::task::spawn_blocking(move || child.wait());
        loop {
            tokio::select! {
                res = &mut wait => {
                    contain.release();
                    return match res {
                        Ok(Ok(status)) => platform::exit_code(status),
                        _ => 1,
                    };
                }
                _ = signals.recv() => {}
            }
        }
    }
}

/// Run `argv` as the registered run `started`.
async fn tracked(info: &AppInfo, identity: &Identity, started: &Started, argv: &[String]) -> i32 {
    // Before spawning, so a signal that lands right after the spawn can't
    // kill the launcher and leave its child unreported.
    let mut signals = platform::Signals::install();

    let mut cmd = claudette::process::std_command(resolve::program_for(&argv[0]));
    cmd.args(&argv[1..])
        .env(ENV_CHILD_RUN_ID, &started.id)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    platform::place_child(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            let code = report_spawn_failure(&argv[0], &e);
            finish(info, identity, &started.id, "failed", code).await;
            return code;
        }
    };
    let child_pid = child.id();
    // Windows: a kill-on-close job, so killing the launcher takes the
    // child's tree with it. Unix: nothing (shared process group).
    let contain = platform::Containment::contain(&child);

    // The log is best effort: passthrough never depends on it.
    let log = Arc::new(Mutex::new(
        TailLog::create(Path::new(&started.log_path), LOG_CAP_BYTES).ok(),
    ));
    let mut copies = Vec::new();
    let summarizer = Arc::new(Mutex::new(Summarizer::new(std::env::current_dir().ok())));
    if let Some(out) = child.stdout.take() {
        copies.push(spawn_copy(
            out,
            std::io::stdout(),
            Arc::clone(&log),
            Some(Arc::clone(&summarizer)),
        ));
    }
    if let Some(err) = child.stderr.take() {
        copies.push(spawn_copy(err, std::io::stderr(), Arc::clone(&log), None));
    }
    let summaries = SummarySender::spawn(
        info.clone(),
        identity.child_auth.clone(),
        started.id.clone(),
        Arc::clone(&summarizer),
    );

    let mut wait = tokio::task::spawn_blocking(move || child.wait());
    // Polling runs on its own task: a GUI that is slow to answer must not
    // hold up signal forwarding or noticing the child's exit.
    let mut stop_watch = tokio::spawn(watch_for_stop(
        info.clone(),
        identity.child_auth.clone(),
        started.id.clone(),
    ));
    // Set once a stop was requested: the stop, and when to escalate to
    // SIGKILL.
    let mut stop: Option<(platform::Stop, Instant)> = None;
    let mut killed = false;

    let status = loop {
        tokio::select! {
            res = &mut wait => break res,
            _ = &mut stop_watch, if stop.is_none() => {
                let contain = contain.clone();
                let begun =
                    tokio::task::spawn_blocking(move || platform::Stop::begin(child_pid, &contain))
                        .await;
                if let Ok(begun) = begun {
                    stop = Some((begun, Instant::now() + STOP_GRACE));
                }
            }
            () = sleep_until(stop.as_ref().map(|(_, at)| *at)), if stop.is_some() && !killed => {
                if let Some((s, _)) = stop.as_mut() {
                    s.kill_survivors(true);
                }
                killed = true;
            }
            sig = signals.recv() => platform::forward(child_pid, sig),
        }
    };
    stop_watch.abort();
    let code = match status {
        Ok(Ok(status)) => platform::exit_code(status),
        _ => 1,
    };
    let stopping = stop.is_some();
    // A stopped tree goes down whole. The child (often a thin wrapper such
    // as `sh -c` or `make`) may exit at once on SIGTERM while the work under
    // it is still cleaning up: give the rest of the tree the same grace,
    // then SIGKILL what is left. (Windows: `taskkill /T /F` took the tree.)
    if let Some((mut s, deadline)) = stop {
        while s.tree_alive() && Instant::now() < deadline {
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
        s.kill_survivors(false);
    } else {
        contain.release();
    }

    drain(copies).await;
    if let Ok(mut guard) = log.lock()
        && let Some(log) = guard.as_mut()
    {
        let _ = log.flush();
    }
    // The final answer usually lands just before exit: send it before
    // `finish`, since the GUI ignores updates to a finished run.
    summaries.finish(&summarizer).await;
    finish(
        info,
        identity,
        &started.id,
        final_status(stopping, code),
        code,
    )
    .await;
    code
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Poll `child_run.poll` every [`POLL_INTERVAL`]; return once the GUI
/// asks for a stop. Failed or slow calls just mean "not yet".
async fn watch_for_stop(info: AppInfo, child_auth: String, run_id: String) {
    let identity = Identity { child_auth };
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        if stop_requested(&info, &identity, &run_id).await {
            return;
        }
    }
}

/// Sends the summary as `child_run.update` while the run goes, at most once
/// per [`summary::MIN_UPDATE_INTERVAL`], on its own task so a slow GUI never
/// holds up the output or the run.
struct SummarySender {
    task: tokio::task::JoinHandle<()>,
    shutdown: tokio::sync::oneshot::Sender<()>,
    shared: Arc<SenderShared>,
}

struct SenderShared {
    info: AppInfo,
    identity: Identity,
    run_id: String,
    throttle: Mutex<Throttle>,
    /// Set once an update failed or timed out: the final update is then
    /// skipped, so a hung GUI costs at most one more bounded call
    /// (`finish`) at exit.
    unresponsive: AtomicBool,
}

impl SenderShared {
    async fn send(&self, summary: String) {
        let params = update_params(&self.identity.child_auth, &self.run_id, &summary);
        if call(&self.info, "child_run.update", params).await.is_err() {
            self.unresponsive.store(true, Ordering::SeqCst);
        }
    }
}

impl SummarySender {
    fn spawn(
        info: AppInfo,
        child_auth: String,
        run_id: String,
        summarizer: Arc<Mutex<Summarizer>>,
    ) -> Self {
        let shared = Arc::new(SenderShared {
            info,
            identity: Identity { child_auth },
            run_id,
            throttle: Mutex::new(Throttle::default()),
            unresponsive: AtomicBool::new(false),
        });
        let (shutdown, mut stop) = tokio::sync::oneshot::channel::<()>();
        let task_shared = Arc::clone(&shared);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut stop => return,
                    () = tokio::time::sleep(SUMMARY_CHECK_INTERVAL) => {}
                }
                let current = summarizer.lock().ok().and_then(|s| s.summary());
                let next = task_shared
                    .throttle
                    .lock()
                    .ok()
                    .and_then(|mut t| t.take(std::time::Instant::now(), current));
                // Not cancellable once started: an update that reached the
                // GUI after the final one would replace it.
                if let Some(summary) = next {
                    task_shared.send(summary).await;
                }
            }
        });
        Self {
            task,
            shutdown,
            shared,
        }
    }

    /// Stop the periodic sender (letting a call in flight complete), then
    /// send the latest summary if it was never sent.
    async fn finish(self, summarizer: &Mutex<Summarizer>) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
        if self.shared.unresponsive.load(Ordering::SeqCst) {
            return;
        }
        let current = summarizer.lock().ok().and_then(|s| s.summary());
        let last = self
            .shared
            .throttle
            .lock()
            .ok()
            .and_then(|mut t| t.take_final(current));
        if let Some(summary) = last {
            self.shared.send(summary).await;
        }
    }
}

/// A running copy thread.
struct Copy {
    handle: std::thread::JoinHandle<()>,
    /// Set from the moment a read returns bytes until they are written out
    /// (and logged).
    delivering: Arc<AtomicBool>,
}

impl Copy {
    /// Finished, or blocked waiting for input with nothing undelivered.
    fn idle(&self) -> bool {
        self.handle.is_finished() || !self.delivering.load(Ordering::SeqCst)
    }
}

/// Wait until every copy thread has finished. Past [`DRAIN_IDLE_GRACE`],
/// stop waiting for threads that are merely idle (a grandchild may hold
/// the pipes open forever), but never abandon bytes already read: a slow
/// reader of the launcher's output gets all of them, exactly as it would
/// from the command directly. Threads still running end with the process.
async fn drain(copies: Vec<Copy>) {
    let idle_from = Instant::now() + DRAIN_IDLE_GRACE;
    // Idle must hold on two checks in a row: a read can return between the
    // syscall and the flag being set, but not for a whole interval.
    let mut idle_once = false;
    loop {
        if copies.iter().all(|c| c.handle.is_finished()) {
            return;
        }
        if Instant::now() >= idle_from {
            let idle = copies.iter().all(Copy::idle);
            if idle && idle_once {
                return;
            }
            idle_once = idle;
        }
        tokio::time::sleep(CHECK_INTERVAL).await;
    }
}

/// Copy `src` to `dst` chunk by chunk, flushing each chunk, and append it
/// to the shared log. On a write error to `dst` (the reader went away) the
/// copy stops and `src` is dropped, so the child sees the same broken pipe
/// it would have seen writing there directly.
///
/// With `summarizer`, each chunk is also fed to it, only after it was
/// written out and flushed: the summary never delays or changes output.
fn spawn_copy<R, W>(
    mut src: R,
    mut dst: W,
    log: Arc<Mutex<Option<TailLog>>>,
    summarizer: Option<Arc<Mutex<Summarizer>>>,
) -> Copy
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    let delivering = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&delivering);
    let handle = std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            flag.store(false, Ordering::SeqCst);
            let n = match src.read(&mut buf) {
                Ok(0) => {
                    if let Some(s) = &summarizer
                        && let Ok(mut s) = s.lock()
                    {
                        s.finish();
                    }
                    return;
                }
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            };
            flag.store(true, Ordering::SeqCst);
            let chunk = &buf[..n];
            if let Ok(mut guard) = log.lock()
                && let Some(file) = guard.as_mut()
                && file.write(chunk).is_err()
            {
                // Stop logging; keep passing output through.
                *guard = None;
            }
            if dst.write_all(chunk).and_then(|()| dst.flush()).is_err() {
                return;
            }
            if let Some(s) = &summarizer
                && let Ok(mut s) = s.lock()
            {
                s.push(chunk);
            }
        }
    });
    Copy { handle, delivering }
}
