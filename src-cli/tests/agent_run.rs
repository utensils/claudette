//! End-to-end tests for `claudette agent run` / `agent report`, driving the
//! real binary.
//!
//! Tracked-mode tests run a fake GUI: a discovery file (`app.json`) under a
//! temp `HOME`, and a Unix socket server that speaks the framing the CLI's
//! `ipc.rs` uses (one line of JSON `{"token","id","method","params"}` in,
//! one `RpcResponse` line out). Every child process gets a cleared
//! environment, so no test can reach a real Claudette.
//!
//! Unix only: the discovery location can't be redirected on Windows.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use claudette::rpc::RpcResponse;
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_claudette");
const TOKEN: &str = "app-token-for-tests";
const AUTH: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";
const SESSION: &str = "chat-session-1";
const RUN_ID: &str = "run-123";

type Handler = dyn Fn(&str, &Value) -> Result<Value, String> + Send + Sync;

/// A recorded request: method, params, and the app token it carried.
#[derive(Debug, Clone)]
struct Request {
    method: String,
    params: Value,
    token: String,
}

struct Env {
    dir: PathBuf,
    home: PathBuf,
    log_path: PathBuf,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Env {
    fn new(name: &str) -> Self {
        // Short base: macOS caps Unix socket paths at 104 bytes.
        let dir = std::env::temp_dir().join(format!("cl-ar-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let log_path = dir.join("run.log");
        Self {
            dir,
            home,
            log_path,
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Where the CLI looks for `app.json` with this env's `HOME`.
    fn app_json(&self) -> PathBuf {
        let base = if cfg!(target_os = "macos") {
            self.home.join("Library/Application Support")
        } else {
            self.home.join(".local/share")
        };
        base.join("Claudette/app.json")
    }

    /// Start a fake GUI answering with `handler`.
    fn serve(&self, handler: Box<Handler>) {
        let socket = self.dir.join("s.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let app_json = self.app_json();
        std::fs::create_dir_all(app_json.parent().unwrap()).unwrap();
        std::fs::write(
            &app_json,
            json!({
                "pid": std::process::id(),
                "socket": socket.to_string_lossy(),
                "token": TOKEN,
                "app_version": "test",
                "started_at": "0",
            })
            .to_string(),
        )
        .unwrap();
        let requests = Arc::clone(&self.requests);
        let handler: Arc<Handler> = Arc::from(handler);
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { return };
                let requests = Arc::clone(&requests);
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(&conn);
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let req: Value = serde_json::from_str(line.trim()).unwrap();
                    let method = req["method"].as_str().unwrap().to_string();
                    let params = req["params"].clone();
                    requests.lock().unwrap().push(Request {
                        method: method.clone(),
                        params: params.clone(),
                        token: req["token"].as_str().unwrap_or("").to_string(),
                    });
                    let resp = match handler(&method, &params) {
                        Ok(v) => RpcResponse::ok(req["id"].clone(), v),
                        Err(e) => RpcResponse::err(req["id"].clone(), e),
                    };
                    let mut bytes = serde_json::to_vec(&resp).unwrap();
                    bytes.push(b'\n');
                    let _ = (&conn).write_all(&bytes);
                });
            }
        });
    }

    /// A GUI that accepts the run and never asks it to stop.
    fn serve_accepting(&self) {
        self.serve(accepting(self.log_path.clone(), false));
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    fn methods(&self) -> Vec<String> {
        self.requests().into_iter().map(|r| r.method).collect()
    }

    fn request(&self, method: &str) -> Request {
        self.requests()
            .into_iter()
            .find(|r| r.method == method)
            .unwrap_or_else(|| panic!("no {method} request in {:?}", self.methods()))
    }

    /// `claudette <args>` with a cleared environment: only PATH, the temp
    /// HOME, and (when `tracked`) the chat identity.
    fn command(&self, tracked: bool, args: &[&str]) -> std::process::Command {
        let mut cmd = claudette::process::std_command(BIN);
        cmd.args(args)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .stdin(Stdio::null());
        if tracked {
            cmd.env("CLAUDETTE_CHAT_SESSION_ID", SESSION)
                .env("CLAUDETTE_CHILD_AUTH", AUTH);
        }
        cmd
    }

    fn run(&self, tracked: bool, args: &[&str]) -> Output {
        let child = self
            .command(tracked, args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        wait_output(child, Duration::from_secs(30))
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn accepting(log_path: PathBuf, stop: bool) -> Box<Handler> {
    Box::new(move |method, _params| match method {
        "child_run.start" => Ok(json!({"id": RUN_ID, "log_path": log_path.to_string_lossy()})),
        "child_run.poll" => Ok(json!({"stop_requested": stop})),
        "child_run.finish" | "child_run.update" => Ok(json!({})),
        other => Err(format!("unknown method {other}")),
    })
}

/// Collect a child's output, failing (not hanging) past `limit`.
fn wait_output(mut child: Child, limit: Duration) -> Output {
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let out_t = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let err_t = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.read_to_end(&mut v);
        v
    });
    let status = wait_status(&mut child, limit);
    Output {
        status,
        stdout: out_t.join().unwrap(),
        stderr: err_t.join().unwrap(),
    }
}

fn wait_status(child: &mut Child, limit: Duration) -> std::process::ExitStatus {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("launcher did not exit within {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn pid_alive(pid: i32) -> bool {
    // SAFETY: existence probe only.
    unsafe { libc::kill(pid, 0) == 0 }
}

const SCRIPT: &str = r#"printf 'out\000\377\n'; printf 'err line\n' >&2; printf 'more'; exit 5"#;

fn assert_plain_passthrough(out: &Output) {
    assert_eq!(out.stdout, b"out\0\xff\nmore", "stdout changed");
    assert_eq!(out.stderr, b"err line\n", "stderr changed");
    assert_eq!(out.status.code(), Some(5));
}

// ------------------------------------------------------------- degrade

#[test]
fn agent_run_degrades_to_plain_exec_without_identity_env() {
    let env = Env::new("noenv");
    // A GUI is "running" but the command has no chat identity.
    env.serve_accepting();
    let out = env.run(false, &["agent", "run", "--", "sh", "-c", SCRIPT]);
    assert_plain_passthrough(&out);
    assert!(env.requests().is_empty(), "degrade path called the GUI");
}

#[test]
fn agent_run_degrades_when_the_gui_is_not_running() {
    let env = Env::new("nogui");
    let out = env.run(true, &["agent", "run", "--", "sh", "-c", SCRIPT]);
    assert_plain_passthrough(&out);
}

#[test]
fn agent_run_degrades_when_child_run_start_is_rejected() {
    let env = Env::new("reject");
    // An older GUI without child runs, or one over the per-chat cap.
    env.serve(Box::new(|_, _| {
        Err("unknown method: child_run.start".into())
    }));
    let out = env.run(
        true,
        &[
            "agent",
            "run",
            "--",
            "sh",
            "-c",
            r#"printf '%s' "${CLAUDETTE_CHILD_RUN_ID-unset}"; exit 4"#,
        ],
    );
    assert_eq!(out.stdout, b"unset");
    assert_eq!(out.stderr, b"");
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(env.methods(), vec!["child_run.start"]);
}

#[test]
fn agent_run_degrades_when_start_returns_a_malformed_result() {
    let env = Env::new("malformed");
    env.serve(Box::new(|_, _| Ok(json!({}))));
    let out = env.run(true, &["agent", "run", "--", "sh", "-c", SCRIPT]);
    assert_plain_passthrough(&out);
    assert_eq!(env.methods(), vec!["child_run.start"]);
}

#[test]
fn agent_run_degrades_when_the_gui_hangs() {
    let env = Env::new("hang");
    // Accepts the connection, never answers.
    env.serve(Box::new(|_, _| {
        std::thread::sleep(Duration::from_secs(60));
        Err("late".into())
    }));
    let started = Instant::now();
    let out = env.run(true, &["agent", "run", "--", "sh", "-c", SCRIPT]);
    assert_plain_passthrough(&out);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "hung GUI held the command"
    );
}

#[test]
fn agent_run_degraded_missing_command_exits_127_like_a_shell() {
    let env = Env::new("missing");
    let out = env.run(false, &["agent", "run", "--", "no-such-command-xyz"]);
    assert_eq!(out.status.code(), Some(127));
    assert!(out.stdout.is_empty());
}

// ------------------------------------------------------ tracked contract

#[test]
fn agent_run_contract_start_finish_credential_and_log() {
    let env = Env::new("contract");
    env.serve_accepting();
    let child = env
        .command(
            true,
            &[
                "agent",
                "run",
                "--name",
                "probe",
                "--",
                "sh",
                "-c",
                r#"printf '%s|' "$CLAUDETTE_CHILD_RUN_ID"; printf 'out\000\377\n'; printf 'err line\n' >&2; exit 5"#,
            ],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let launcher_pid = child.id();
    let out = wait_output(child, Duration::from_secs(30));

    // Passthrough and exit code.
    assert_eq!(out.stdout, b"run-123|out\0\xff\n");
    assert_eq!(out.stderr, b"err line\n");
    assert_eq!(out.status.code(), Some(5));
    // The launcher never prints the credential.
    for stream in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains(AUTH));
    }

    // Every request carries the app token and the chat credential.
    let requests = env.requests();
    assert!(requests.iter().all(|r| r.token == TOKEN));
    assert!(requests.iter().all(|r| r.params["child_auth"] == AUTH));

    let start = env.request("child_run.start");
    assert_eq!(
        start.params["pid"], launcher_pid,
        "pid must be the launcher's own"
    );
    assert_eq!(start.params["name"], "probe");
    assert_eq!(
        start.params["command"],
        r#"sh -c 'printf '\''%s|'\'' "$CLAUDETTE_CHILD_RUN_ID"; printf '\''out\000\377\n'\''; printf '\''err line\n'\'' >&2; exit 5'"#
    );
    assert!(start.params["harness"].is_null());
    assert!(
        start.params.get("log_path").is_none(),
        "client never picks the log path"
    );

    let finish = env.request("child_run.finish");
    assert_eq!(finish.params["id"], RUN_ID);
    assert_eq!(finish.params["status"], "failed");
    assert_eq!(finish.params["exit_code"], 5);
    assert_eq!(
        env.methods().last().map(String::as_str),
        Some("child_run.finish")
    );

    // Both streams land in the log at the GUI-assigned path.
    let log = std::fs::read(&env.log_path).unwrap();
    assert!(log.starts_with(b"run-123|") || log.starts_with(b"err line\n"));
    let log_text = String::from_utf8_lossy(&log);
    assert!(log_text.contains("err line\n"));
    assert!(log.windows(5).any(|w| w == b"out\0\xff"));
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&env.log_path)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn agent_run_unwritable_log_does_not_affect_passthrough() {
    let env = Env::new("nolog");
    env.serve(accepting(env.dir.join("missing-dir/run.log"), false));
    let out = env.run(true, &["agent", "run", "--", "sh", "-c", SCRIPT]);
    assert_plain_passthrough(&out);
    assert_eq!(env.request("child_run.finish").params["exit_code"], 5);
}

#[test]
fn agent_run_tracked_success_finishes_completed() {
    let env = Env::new("ok");
    env.serve_accepting();
    let out = env.run(true, &["agent", "run", "--", "sh", "-c", "printf hi"]);
    assert_eq!(out.stdout, b"hi");
    assert_eq!(out.status.code(), Some(0));
    let finish = env.request("child_run.finish");
    assert_eq!(finish.params["status"], "completed");
    assert_eq!(finish.params["exit_code"], 0);
}

#[test]
fn agent_run_tracked_detects_harness_and_truncates_fields() {
    let env = Env::new("harness");
    env.serve_accepting();
    // A fake `codex` on PATH, so harness detection sees a known agent CLI.
    let bin = env.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let codex = bin.join("codex");
    std::fs::write(&codex, "#!/bin/sh\nexit 0\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();

    let long_prompt = "é".repeat(3000);
    let long_name = "n".repeat(300);
    let leak = format!("CLAUDETTE_CHILD_AUTH={AUTH}");
    let out = env.run(
        true,
        &[
            "agent",
            "run",
            "--name",
            &long_name,
            "--",
            codex.to_str().unwrap(),
            &leak,
            "exec",
            &long_prompt,
        ],
    );
    assert_eq!(out.status.code(), Some(0));
    let start = env.request("child_run.start");
    assert_eq!(start.params["harness"], "codex");
    let command = start.params["command"].as_str().unwrap();
    assert_eq!(command.chars().count(), 1024);
    assert!(!command.contains(&AUTH[..16]), "credential sent in command");
    assert_eq!(start.params["name"].as_str().unwrap().chars().count(), 128);
}

#[test]
fn agent_run_spawn_failure_after_start_finishes_failed() {
    let env = Env::new("spawnfail");
    env.serve_accepting();
    let out = env.run(true, &["agent", "run", "--", "no-such-command-xyz"]);
    assert_eq!(out.status.code(), Some(127));
    let finish = env.request("child_run.finish");
    assert_eq!(finish.params["status"], "failed");
    assert_eq!(finish.params["exit_code"], 127);
}

#[test]
fn agent_run_tracked_child_killed_by_signal_exits_128_plus_n() {
    let env = Env::new("sig");
    env.serve_accepting();
    let out = env.run(true, &["agent", "run", "--", "sh", "-c", "kill -9 $$"]);
    assert_eq!(out.status.code(), Some(137));
    let finish = env.request("child_run.finish");
    assert_eq!(finish.params["status"], "failed");
    assert_eq!(finish.params["exit_code"], 137);
}

#[test]
fn agent_run_tracked_stdin_passes_through() {
    let env = Env::new("stdin");
    env.serve_accepting();
    let mut child = env
        .command(true, &["agent", "run", "--", "sh", "-c", "cat; exit 2"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"in\0put\n").unwrap();
    }
    let out = wait_output(child, Duration::from_secs(30));
    assert_eq!(out.stdout, b"in\0put\n");
    assert_eq!(out.status.code(), Some(2));
}

// ------------------------------------------------------ pipes and drain

#[test]
fn agent_run_tracked_broken_stdout_reaches_the_child() {
    let env = Env::new("epipe");
    env.serve_accepting();
    // `yes` runs until its stdout breaks. If the launcher kept reading after
    // its own stdout broke, `yes` would never stop.
    let mut child = env
        .command(true, &["agent", "run", "--", "yes"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    {
        let mut stdout = child.stdout.take().unwrap();
        let mut buf = [0u8; 4];
        stdout.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"y\ny\n");
    }
    let status = wait_status(&mut child, Duration::from_secs(20));
    // SIGPIPE killed `yes`, as it would have without the launcher.
    assert_eq!(status.code(), Some(128 + libc::SIGPIPE));
    let finish = env.request("child_run.finish");
    assert_eq!(finish.params["exit_code"], 128 + libc::SIGPIPE);
}

#[test]
fn agent_run_tracked_exit_is_not_held_by_a_grandchild_holding_the_pipes() {
    let env = Env::new("drain");
    env.serve_accepting();
    let started = Instant::now();
    let out = env.run(
        true,
        &[
            "agent",
            "run",
            "--",
            "sh",
            "-c",
            "sleep 30 & echo $!; exit 0",
        ],
    );
    let elapsed = started.elapsed();
    let grandchild: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
    // SAFETY: the test's own grandchild.
    unsafe {
        libc::kill(grandchild, libc::SIGKILL);
    }
    assert_eq!(out.status.code(), Some(0));
    assert!(
        elapsed < Duration::from_secs(10),
        "launcher waited {elapsed:?}"
    );
    assert_eq!(
        env.request("child_run.finish").params["status"],
        "completed"
    );
}

#[test]
fn agent_run_tracked_slow_reader_gets_every_byte_after_the_child_exits() {
    let env = Env::new("slow");
    env.serve_accepting();
    // The child writes everything and exits while the launcher still holds
    // undelivered bytes; a plain exec would have blocked, so must we.
    let mut child = env
        .command(
            true,
            &[
                "agent",
                "run",
                "--",
                "sh",
                "-c",
                "head -c 153600 /dev/zero; exit 0",
            ],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(3));
    let mut stdout = child.stdout.take().unwrap();
    let mut got = Vec::new();
    stdout.read_to_end(&mut got).unwrap();
    let status = wait_status(&mut child, Duration::from_secs(20));
    assert_eq!(got.len(), 153_600, "output lost under backpressure");
    assert_eq!(status.code(), Some(0));
}

// -------------------------------------------------------- signals, stop

#[test]
fn agent_run_forwards_sigterm_to_the_child() {
    let env = Env::new("fwd");
    env.serve_accepting();
    let mut child = env
        .command(
            true,
            &[
                "agent",
                "run",
                "--",
                "sh",
                "-c",
                r#"trap 'echo got; exit 7' TERM; echo ready; while :; do sleep 0.05; done"#,
            ],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(line, "ready\n");
    // SAFETY: signalling the launcher this test started.
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    let status = wait_status(&mut child, Duration::from_secs(20));
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "got\n");
    assert_eq!(
        status.code(),
        Some(7),
        "launcher must outlive and report its child"
    );
    let finish = env.request("child_run.finish");
    assert_eq!(finish.params["status"], "failed");
    assert_eq!(finish.params["exit_code"], 7);
}

#[test]
fn agent_run_stop_request_terminates_the_process_tree() {
    let env = Env::new("stop");
    env.serve(accepting(env.log_path.clone(), true));
    let started = Instant::now();
    let out = env.run(
        true,
        &["agent", "run", "--", "sh", "-c", "sleep 60 & echo $!; wait"],
    );
    let grandchild: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
    assert!(started.elapsed() < Duration::from_secs(15));
    // SIGTERM reached the whole group: the backgrounded sleep is gone too.
    let gone_by = Instant::now() + Duration::from_secs(3);
    while pid_alive(grandchild) && Instant::now() < gone_by {
        std::thread::sleep(Duration::from_millis(50));
    }
    let alive = pid_alive(grandchild);
    if alive {
        // SAFETY: cleaning up the test's own grandchild.
        unsafe {
            libc::kill(grandchild, libc::SIGKILL);
        }
    }
    assert!(!alive, "grandchild survived the stop");
    assert_eq!(out.status.code(), Some(128 + libc::SIGTERM));
    assert!(env.methods().contains(&"child_run.poll".to_string()));
    let finish = env.request("child_run.finish");
    assert_eq!(finish.params["status"], "stopped");
    assert_eq!(finish.params["exit_code"], 128 + libc::SIGTERM);
}

#[test]
fn agent_run_stop_gives_the_whole_tree_the_grace_period() {
    let env = Env::new("stopgrace");
    env.serve(accepting(env.log_path.clone(), true));
    // A thin wrapper (the outer sh) dies on SIGTERM at once; the real work
    // under it needs a moment to clean up and must get it.
    let out = env.run(
        true,
        &[
            "agent",
            "run",
            "--",
            "sh",
            "-c",
            r#"sh -c 'trap "sleep 0.5; echo cleanup; exit 0" TERM; while :; do sleep 0.05; done' & wait"#,
        ],
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "cleanup\n");
    assert_eq!(out.status.code(), Some(128 + libc::SIGTERM));
    assert_eq!(env.request("child_run.finish").params["status"], "stopped");
}

#[test]
fn agent_run_stop_sigkills_descendants_that_survive_the_grace() {
    let env = Env::new("stopsurv");
    env.serve(accepting(env.log_path.clone(), true));
    // The wrapper dies on SIGTERM; the grandchild ignores it and must be
    // SIGKILLed once the grace runs out.
    let out = env.run(
        true,
        &[
            "agent",
            "run",
            "--",
            "sh",
            "-c",
            r#"sh -c 'trap "" TERM; echo $$; while :; do sleep 0.05; done' & wait"#,
        ],
    );
    let grandchild: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
    let gone_by = Instant::now() + Duration::from_secs(3);
    while pid_alive(grandchild) && Instant::now() < gone_by {
        std::thread::sleep(Duration::from_millis(20));
    }
    let alive = pid_alive(grandchild);
    if alive {
        // SAFETY: cleaning up the test's own grandchild.
        unsafe {
            libc::kill(grandchild, libc::SIGKILL);
        }
    }
    assert!(!alive, "TERM-ignoring grandchild survived the stop");
    assert_eq!(env.request("child_run.finish").params["status"], "stopped");
}

#[test]
fn agent_run_stop_escalates_to_sigkill_after_the_grace_period() {
    let env = Env::new("stopkill");
    env.serve(accepting(env.log_path.clone(), true));
    let started = Instant::now();
    // Ignored dispositions survive exec, so `sleep` ignores SIGTERM too.
    let out = env.run(
        true,
        &["agent", "run", "--", "sh", "-c", "trap '' TERM; sleep 60"],
    );
    let elapsed = started.elapsed();
    assert_eq!(out.status.code(), Some(128 + libc::SIGKILL));
    assert!(
        elapsed >= Duration::from_secs(6),
        "killed before the grace: {elapsed:?}"
    );
    assert!(elapsed < Duration::from_secs(20));
    assert_eq!(env.request("child_run.finish").params["status"], "stopped");
}

#[test]
fn agent_run_without_stop_request_keeps_polling_and_runs_to_completion() {
    let env = Env::new("nostop");
    env.serve_accepting();
    let out = env.run(
        true,
        &["agent", "run", "--", "sh", "-c", "sleep 2.5; exit 0"],
    );
    assert_eq!(out.status.code(), Some(0));
    let polls = env
        .methods()
        .iter()
        .filter(|m| *m == "child_run.poll")
        .count();
    assert!(polls >= 1, "never polled");
    let poll = env.request("child_run.poll");
    assert_eq!(poll.params["id"], RUN_ID);
    assert_eq!(poll.params["child_auth"], AUTH);
    assert_eq!(
        env.request("child_run.finish").params["status"],
        "completed"
    );
}

#[test]
fn agent_run_child_shares_the_launchers_process_group() {
    // A supervisor that SIGKILLs the launcher's process group (as a tool
    // timeout may) must take the wrapped command with it.
    let env = Env::new("pgkill");
    env.serve_accepting();
    use std::os::unix::process::CommandExt;
    let mut child = env
        .command(
            true,
            &["agent", "run", "--", "sh", "-c", "echo $$; sleep 60"],
        )
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let wrapped: i32 = line.trim().parse().unwrap();
    // SAFETY: the group this test just created (pgid == launcher pid).
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = wait_status(&mut child, Duration::from_secs(10));
    let gone_by = Instant::now() + Duration::from_secs(3);
    while pid_alive(wrapped) && Instant::now() < gone_by {
        std::thread::sleep(Duration::from_millis(20));
    }
    let alive = pid_alive(wrapped);
    if alive {
        // SAFETY: cleaning up the orphan this test caused.
        unsafe {
            libc::kill(wrapped, libc::SIGKILL);
        }
    }
    assert!(
        !alive,
        "wrapped command outlived a group kill of its launcher"
    );
}

#[test]
fn agent_run_hung_poll_does_not_delay_signal_forwarding() {
    let env = Env::new("hungpoll");
    let log_path = env.log_path.clone();
    env.serve(Box::new(move |method, _| match method {
        "child_run.start" => Ok(json!({"id": RUN_ID, "log_path": log_path.to_string_lossy()})),
        "child_run.poll" => {
            std::thread::sleep(Duration::from_secs(60));
            Ok(json!({"stop_requested": false}))
        }
        _ => Err("finish rejected".into()),
    }));
    let mut child = env
        .command(
            true,
            &[
                "agent",
                "run",
                "--",
                "sh",
                "-c",
                r#"trap 'exit 9' TERM; echo ready; while :; do sleep 0.05; done"#,
            ],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    // The first poll goes out at 2 s and hangs; signal while it is in flight.
    let poll_by = Instant::now() + Duration::from_secs(10);
    while !env.methods().iter().any(|m| m == "child_run.poll") {
        assert!(Instant::now() < poll_by, "never polled");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(200));
    let signalled = Instant::now();
    // SAFETY: signalling the launcher this test started.
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    let status = wait_status(&mut child, Duration::from_secs(20));
    let took = signalled.elapsed();
    // A rejected finish changes nothing about the exit code.
    assert_eq!(status.code(), Some(9));
    assert!(
        took < Duration::from_millis(1500),
        "forwarding waited on the poll: {took:?}"
    );
}

#[test]
fn agent_run_hung_finish_keeps_the_exit_code_and_exits_promptly() {
    let env = Env::new("hungfinish");
    let log_path = env.log_path.clone();
    env.serve(Box::new(move |method, _| match method {
        "child_run.start" => Ok(json!({"id": RUN_ID, "log_path": log_path.to_string_lossy()})),
        "child_run.poll" => Err("poll rejected".into()),
        _ => {
            std::thread::sleep(Duration::from_secs(60));
            Ok(json!({}))
        }
    }));
    let started = Instant::now();
    let out = env.run(
        true,
        &[
            "agent",
            "run",
            "--",
            "sh",
            "-c",
            "sleep 2.5; printf done; exit 6",
        ],
    );
    let took = started.elapsed();
    assert_eq!(out.stdout, b"done");
    assert_eq!(out.stderr, b"");
    assert_eq!(out.status.code(), Some(6));
    // 2.5 s of work plus the bounded (3 s) finish call.
    assert!(
        took < Duration::from_secs(9),
        "launcher waited on finish: {took:?}"
    );
    assert!(env.methods().iter().any(|m| m == "child_run.poll"));
}

// ------------------------------------------------------------ summaries

const CLAUDE_FIXTURE: &str = include_str!("../src/agent_run/fixtures/claude-stream.jsonl");
const CODEX_FIXTURE: &str = include_str!("../src/agent_run/fixtures/codex-exec.jsonl");

/// A GUI that accepts the run and records when each request arrived.
fn serve_timed(env: &Env) -> Arc<Mutex<Vec<(String, Value, Instant)>>> {
    let log_path = env.log_path.clone();
    let seen: Arc<Mutex<Vec<(String, Value, Instant)>>> = Arc::default();
    let record = Arc::clone(&seen);
    env.serve(Box::new(move |method, params| {
        record
            .lock()
            .unwrap()
            .push((method.to_string(), params.clone(), Instant::now()));
        accepting(log_path.clone(), false)(method, params)
    }));
    seen
}

#[test]
fn agent_run_claude_stream_json_passes_through_and_reports_the_result() {
    let env = Env::new("sumclaude");
    env.serve_accepting();
    let fixture = env.dir.join("claude.jsonl");
    // The credential in the agent's output must not reach the summary.
    let output = CLAUDE_FIXTURE.replace("Fixed the off-by-one", &format!("Fixed {AUTH}"));
    std::fs::write(&fixture, &output).unwrap();
    let out = env.run(
        true,
        &["agent", "run", "--", "cat", fixture.to_str().unwrap()],
    );
    assert_eq!(out.stdout, output.as_bytes(), "stdout changed");
    assert_eq!(out.stderr, b"");
    assert_eq!(out.status.code(), Some(0));
    let methods = env.methods();
    let update_at = methods.iter().rposition(|m| m == "child_run.update");
    let finish_at = methods.iter().position(|m| m == "child_run.finish");
    assert!(
        update_at.is_some() && update_at < finish_at,
        "final summary not sent before finish: {methods:?}"
    );
    let summaries: Vec<String> = env
        .requests()
        .into_iter()
        .filter(|r| r.method == "child_run.update")
        .map(|r| {
            assert_eq!(r.params["id"], RUN_ID);
            assert_eq!(r.params["child_auth"], AUTH);
            r.params["summary"].as_str().unwrap().to_string()
        })
        .collect();
    let last = summaries.last().unwrap();
    assert!(last.starts_with("Fixed "), "{last}");
    for s in &summaries {
        assert!(!s.contains(&AUTH[..16]), "credential in summary: {s}");
        assert!(s.chars().count() <= 512);
    }
}

#[test]
fn agent_run_codex_json_summaries_are_throttled_and_end_with_the_answer() {
    let env = Env::new("sumcodex");
    let seen = serve_timed(&env);
    let lines: Vec<&str> = CODEX_FIXTURE.lines().collect();
    let first = env.dir.join("a.jsonl");
    let second = env.dir.join("b.jsonl");
    let third = env.dir.join("c.jsonl");
    std::fs::write(&first, format!("{}\n", lines[..4].join("\n"))).unwrap();
    std::fs::write(&second, format!("{}\n", lines[4..7].join("\n"))).unwrap();
    std::fs::write(&third, format!("{}\n", lines[7..].join("\n"))).unwrap();
    // Three bursts: the second changes the summary within 5 s of the first
    // update, the third lands just before exit.
    let script = format!(
        "cat {}; sleep 2; cat {}; sleep 6; cat {}",
        first.display(),
        second.display(),
        third.display()
    );
    let out = env.run(true, &["agent", "run", "--", "sh", "-c", &script]);
    assert_eq!(out.stdout, CODEX_FIXTURE.as_bytes(), "stdout changed");
    assert_eq!(out.status.code(), Some(0));

    let seen = seen.lock().unwrap().clone();
    let updates: Vec<(String, Instant)> = seen
        .iter()
        .filter(|(m, _, _)| m == "child_run.update")
        .map(|(_, p, at)| (p["summary"].as_str().unwrap().to_string(), *at))
        .collect();
    let texts: Vec<&str> = updates.iter().map(|(s, _)| s.as_str()).collect();
    // The fixture's paths are not under the launcher's cwd: shown whole.
    assert_eq!(
        texts,
        [
            "1 tool call · running ls",
            "2 tool calls · editing /work/repo/src/foo.rs and 1 more",
            "ok",
        ],
    );
    // Every update but the final one is at least 5 s after the previous.
    for pair in updates[..updates.len() - 1].windows(2) {
        let gap = pair[1].1 - pair[0].1;
        assert!(gap >= Duration::from_millis(4900), "updates {gap:?} apart");
    }
    let finish_at = seen
        .iter()
        .find(|(m, _, _)| m == "child_run.finish")
        .map(|(_, _, at)| *at)
        .unwrap();
    assert!(updates.last().unwrap().1 <= finish_at);
}

#[test]
fn agent_run_hung_update_does_not_hold_the_output_or_the_exit() {
    let env = Env::new("hungupdate");
    let log_path = env.log_path.clone();
    env.serve(Box::new(move |method, _| match method {
        "child_run.start" => Ok(json!({"id": RUN_ID, "log_path": log_path.to_string_lossy()})),
        "child_run.update" => {
            std::thread::sleep(Duration::from_secs(60));
            Ok(json!({}))
        }
        _ => Ok(json!({})),
    }));
    let fixture = env.dir.join("claude.jsonl");
    std::fs::write(&fixture, CLAUDE_FIXTURE).unwrap();
    // The first summary goes out (and hangs) while the command still runs;
    // the final one, after it changed, must then be skipped.
    let script = format!(
        "head -n 5 {f}; sleep 1.5; tail -n +6 {f}; exit 4",
        f = fixture.display()
    );
    let started = Instant::now();
    let out = env.run(true, &["agent", "run", "--", "sh", "-c", &script]);
    let took = started.elapsed();
    assert_eq!(out.stdout, CLAUDE_FIXTURE.as_bytes(), "stdout changed");
    assert_eq!(out.status.code(), Some(4));
    let finish = env.request("child_run.finish");
    assert_eq!(finish.params["exit_code"], 4);
    let updates = env
        .methods()
        .iter()
        .filter(|m| *m == "child_run.update")
        .count();
    assert_eq!(updates, 1, "{:?}", env.methods());
    // ~1.5 s of work, the in-flight update's 3 s bound, then finish: one
    // more 3 s bound here would mean the final update waited on a hung GUI.
    assert!(
        took < Duration::from_secs(7),
        "launcher waited on updates: {took:?}"
    );
}

#[test]
fn agent_run_plain_text_output_sends_no_summaries() {
    let env = Env::new("sumtext");
    env.serve_accepting();
    let out = env.run(
        true,
        &[
            "agent",
            "run",
            "--",
            "sh",
            "-c",
            r#"printf '{"type":"other"}\nhello\n'; sleep 1.5; printf '[1]\n'"#,
        ],
    );
    assert_eq!(out.stdout, b"{\"type\":\"other\"}\nhello\n[1]\n");
    assert!(
        !env.methods().iter().any(|m| m == "child_run.update"),
        "{:?}",
        env.methods()
    );
}

// --------------------------------------------------------------- report

#[test]
fn agent_run_report_posts_summary_for_the_current_run() {
    let env = Env::new("report");
    env.serve_accepting();
    let out = env
        .command(true, &["agent", "report", "found", "3", "issues"])
        .env("CLAUDETTE_CHILD_RUN_ID", "run-from-env")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    let update = env.request("child_run.update");
    assert_eq!(update.params["id"], "run-from-env");
    assert_eq!(update.params["summary"], "found 3 issues");
    assert_eq!(update.params["child_auth"], AUTH);
}

#[test]
fn agent_run_report_id_flag_overrides_env_and_summary_is_truncated() {
    let env = Env::new("reportid");
    env.serve_accepting();
    let long = "s".repeat(900);
    let out = env
        .command(true, &["agent", "report", "--id", "explicit", &long])
        .env("CLAUDETTE_CHILD_RUN_ID", "run-from-env")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let update = env.request("child_run.update");
    assert_eq!(update.params["id"], "explicit");
    assert_eq!(
        update.params["summary"].as_str().unwrap().chars().count(),
        512
    );
}

#[test]
fn agent_run_report_is_a_quiet_noop_outside_a_tracked_run() {
    let env = Env::new("reportnoop");
    env.serve_accepting();
    // No identity at all.
    let out = env.run(false, &["agent", "report", "hello"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    // Identity but no run id.
    let out = env.run(true, &["agent", "report", "hello"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    assert!(env.requests().is_empty());
}

#[test]
fn agent_run_report_rejected_by_gui_warns_but_exits_zero() {
    let env = Env::new("reportrej");
    env.serve(Box::new(|_, _| Err("child_run: unknown run".into())));
    let out = env
        .command(true, &["agent", "report", "x"])
        .env("CLAUDETTE_CHILD_RUN_ID", "r")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not recorded"), "{stderr}");
    assert!(!stderr.contains(AUTH));
}
