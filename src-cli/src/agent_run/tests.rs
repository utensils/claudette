//! Unit tests for `claudette agent …`: argument parsing, the fields sent to
//! `child_run.*`, and the capped log. End-to-end behaviour (passthrough,
//! degrade, exit codes, signals, stop, the IPC contract) is in
//! `src-cli/tests/agent_run.rs`, which drives the real binary.

use clap::Parser;

use super::tail_log::{TRUNCATED_MARKER, TailLog};
use super::text::{display_command, harness_for, scrub_and_truncate, truncate_chars};
use super::*;
use crate::commands::agent::Action;
use crate::{Cli, Command};

fn parse(args: &[&str]) -> Result<Action, clap::Error> {
    let cli = Cli::try_parse_from(std::iter::once("claudette").chain(args.iter().copied()))?;
    match cli.command {
        Command::Agent { action } => Ok(action),
        _ => panic!("not an agent command"),
    }
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn agent_run_parses_name_and_command_after_double_dash() {
    let action = parse(&[
        "agent", "run", "--name", "review", "--", "codex", "exec", "--json", "-m", "x",
    ])
    .unwrap();
    assert_eq!(
        action,
        Action::Run {
            name: Some("review".into()),
            command: strings(&["codex", "exec", "--json", "-m", "x"]),
        }
    );
}

#[test]
fn agent_run_parses_command_without_double_dash_and_keeps_its_flags() {
    // Everything from the first positional on belongs to the command, even
    // flags `claudette` itself knows (`--name`, the global `--json`).
    let action = parse(&["agent", "run", "make", "review", "--name", "n", "--json"]).unwrap();
    assert_eq!(
        action,
        Action::Run {
            name: None,
            command: strings(&["make", "review", "--name", "n", "--json"]),
        }
    );
}

#[test]
fn agent_run_requires_a_command() {
    assert!(parse(&["agent", "run"]).is_err());
    assert!(parse(&["agent", "run", "--name", "x", "--"]).is_err());
}

#[test]
fn agent_run_report_parses_id_and_joins_summary_words() {
    let action = parse(&["agent", "report", "--id", "r1", "found", "3", "issues"]).unwrap();
    assert_eq!(
        action,
        Action::Report {
            id: Some("r1".into()),
            summary: strings(&["found", "3", "issues"]),
        }
    );
    assert!(parse(&["agent", "report"]).is_err());
}

#[test]
fn agent_run_truncates_on_char_boundaries() {
    assert_eq!(truncate_chars("abc", 3), "abc");
    assert_eq!(truncate_chars("abcd", 3), "ab…");
    // Multi-byte chars: counted and cut as chars, never mid-byte.
    let s = "ééééé";
    let t = truncate_chars(s, 4);
    assert_eq!(t, "ééé…");
    assert_eq!(t.chars().count(), 4);
    assert_eq!(truncate_chars("🙂🙂🙂", 2), "🙂…");
    assert_eq!(truncate_chars("abc", 0), "");
}

#[test]
fn agent_run_start_params_respect_every_contract_limit() {
    let auth = "a".repeat(64);
    let long_arg = "x".repeat(5000);
    let argv = strings(&["codex", "exec", &long_arg]);
    let name = "n".repeat(500);
    let p = start_params(&auth, Some(&name), &argv, 4242);
    let chars = |k: &str| p[k].as_str().unwrap().chars().count();
    assert_eq!(chars("command"), MAX_COMMAND_CHARS);
    assert_eq!(chars("name"), MAX_NAME_CHARS);
    assert!(chars("harness") <= MAX_HARNESS_CHARS);
    assert_eq!(p["harness"], "codex");
    assert_eq!(p["pid"], 4242);
    assert_eq!(p["child_auth"], auth.as_str());

    let summary = "s".repeat(2000);
    let u = update_params(&auth, "r1", &summary);
    assert_eq!(
        u["summary"].as_str().unwrap().chars().count(),
        MAX_SUMMARY_CHARS
    );
}

#[test]
fn agent_run_start_params_omit_unknown_harness_and_absent_name() {
    let p = start_params("tok", None, &strings(&["make", "review"]), 1);
    assert!(p["harness"].is_null());
    assert!(p["name"].is_null());
    assert_eq!(p["command"], "make review");
}

#[test]
fn agent_run_redacts_the_credential_before_truncating() {
    let auth = "f00dfeed".repeat(8);
    // The credential straddles the cut: truncating first would keep a
    // prefix of it that no exact-match scrub recognises.
    let prefix = "y".repeat(MAX_COMMAND_CHARS - 40);
    let argv = vec![
        "env".to_string(),
        format!("{prefix}{auth}"),
        format!("CLAUDETTE_CHILD_AUTH={auth}"),
    ];
    let p = start_params(&auth, Some(&format!("n {auth}")), &argv, 1);
    for field in ["command", "name"] {
        let v = p[field].as_str().unwrap();
        assert!(
            !v.contains(&auth[..16]),
            "{field} leaks the credential: {v}"
        );
    }
    let s = scrub_and_truncate(&format!("done {auth}"), &auth, MAX_SUMMARY_CHARS);
    assert!(!s.contains(&auth[..16]));
    let u = update_params(&auth, "r", &format!("CLAUDETTE_CHILD_AUTH={auth}"));
    assert!(!u["summary"].as_str().unwrap().contains(&auth[..16]));
}

#[test]
fn agent_run_display_command_quotes_like_a_shell() {
    assert_eq!(
        display_command(&strings(&["claude", "-p", "review this", "it's", ""])),
        r#"claude -p 'review this' 'it'\''s' ''"#
    );
    assert_eq!(
        display_command(&strings(&["a/b.sh", "--x=1", "k@v:2"])),
        "a/b.sh --x=1 k@v:2"
    );
}

#[test]
fn agent_run_harness_comes_from_classify_argv() {
    assert_eq!(
        harness_for(&strings(&["/usr/local/bin/claude", "-p", "x"])),
        Some("claude".into())
    );
    assert_eq!(
        harness_for(&strings(&["cursor-agent", "-p"])),
        Some("cursor_agent".into())
    );
    assert_eq!(
        harness_for(&strings(&["node", "/x/node_modules/.bin/codex.js"])),
        Some("codex".into())
    );
    assert_eq!(harness_for(&strings(&["sh", "-c", "claude"])), None);
    assert_eq!(harness_for(&[]), None);
}

#[test]
fn agent_run_final_status_maps_stop_and_exit_code() {
    assert_eq!(final_status(false, 0), "completed");
    assert_eq!(final_status(false, 3), "failed");
    assert_eq!(final_status(false, 130), "failed");
    // A requested stop is `stopped` however the child went down.
    assert_eq!(final_status(true, 143), "stopped");
    assert_eq!(final_status(true, 0), "stopped");
}

#[test]
fn agent_run_parse_started_requires_id_and_log_path() {
    let ok = parse_started(&json!({"id": "r", "log_path": "/l"})).unwrap();
    assert_eq!((ok.id.as_str(), ok.log_path.as_str()), ("r", "/l"));
    assert!(parse_started(&json!({"id": "r"})).is_none());
    assert!(parse_started(&json!({"id": "", "log_path": "/l"})).is_none());
    assert!(parse_started(&json!(null)).is_none());
}

#[cfg(unix)]
#[test]
fn agent_run_exit_code_is_128_plus_signal() {
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(
        platform::exit_code(std::process::ExitStatus::from_raw(3 << 8)),
        3
    );
    // Raw wait status for "killed by SIGKILL" is the signal number.
    assert_eq!(
        platform::exit_code(std::process::ExitStatus::from_raw(9)),
        137
    );
    assert_eq!(
        platform::exit_code(std::process::ExitStatus::from_raw(15)),
        143
    );
}

#[test]
fn agent_run_spawn_failure_codes_match_a_shell() {
    let nf = std::io::Error::from(std::io::ErrorKind::NotFound);
    let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    assert_eq!(platform::spawn_failure_code(&nf), 127);
    assert_eq!(platform::spawn_failure_code(&denied), 126);
}

#[test]
fn agent_run_windows_resolver_finds_npm_cmd_shims_on_path() {
    use super::resolve::resolve_windows_program;
    use std::path::{Path, PathBuf};
    let a = PathBuf::from("/bin-a");
    let b = PathBuf::from("/bin-b");
    let path = std::env::join_paths([&a, &b]).unwrap();
    let files = [
        b.join("codex.cmd"),
        b.join("claude.exe"),
        a.join("claude.cmd"),
    ];
    let is_file = |p: &Path| files.iter().any(|f| f == p);
    let pathext = Some(".COM;.EXE;.BAT;.CMD");
    let r = |prog: &str| resolve_windows_program(prog, Some(path.as_os_str()), pathext, is_file);

    // A bare name finds the npm shim through PATHEXT.
    assert_eq!(r("codex"), Some(b.join("codex.cmd")));
    // PATH order wins over PATHEXT order: a/claude.cmd before b/claude.exe.
    assert_eq!(r("claude"), Some(a.join("claude.cmd")));
    // An explicit, listed extension is looked up as is.
    assert_eq!(r("claude.exe"), Some(b.join("claude.exe")));
    // Extensions match case-insensitively.
    assert_eq!(r("CODEX"), None, "the lookup uses the name as given");
    assert_eq!(r("codex.CMD"), None);
    let upper = [b.join("codex.CMD")];
    let upper_is_file = |p: &Path| upper.iter().any(|f| f == p);
    assert_eq!(
        resolve_windows_program("codex.CMD", Some(path.as_os_str()), pathext, upper_is_file),
        Some(b.join("codex.CMD"))
    );
    // Unknown names fall back to spawning as given.
    assert_eq!(r("nope"), None);
    assert_eq!(r(""), None);
    // A name with a directory part is not searched on PATH.
    let rel = PathBuf::from("tools/run");
    let rel_files = [PathBuf::from("tools/run.bat"), b.join("run.cmd")];
    let rel_is_file = |p: &Path| rel_files.iter().any(|f| f == p);
    assert_eq!(
        resolve_windows_program("tools/run", Some(path.as_os_str()), pathext, rel_is_file),
        Some(rel.with_extension("bat"))
    );
    // Unset PATHEXT uses the cmd.exe default; no PATH finds nothing.
    assert_eq!(
        resolve_windows_program("codex", Some(path.as_os_str()), None, is_file),
        Some(b.join("codex.cmd"))
    );
    assert_eq!(
        resolve_windows_program("codex", None, pathext, is_file),
        None
    );
}

/// On Windows the real resolver runs against the real PATH: `cmd` is
/// always there.
#[cfg(windows)]
#[test]
fn agent_run_windows_program_for_resolves_cmd_exe() {
    let p = super::resolve::program_for("cmd");
    assert!(
        p.to_string_lossy()
            .to_ascii_lowercase()
            .ends_with("cmd.exe"),
        "{p:?}"
    );
}

#[cfg(not(windows))]
#[test]
fn agent_run_program_for_leaves_lookup_to_the_os_off_windows() {
    assert_eq!(
        super::resolve::program_for("codex"),
        std::path::PathBuf::from("codex")
    );
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "claudette-agent-run-unit-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn agent_run_tail_log_keeps_the_newest_bytes_under_the_cap() {
    let dir = scratch("tail");
    let path = dir.join("run.log");
    let cap = 400u64;
    let mut log = TailLog::create(&path, cap).unwrap();
    let mut all = Vec::new();
    for i in 0..200 {
        let line = format!("line {i:04}\n");
        log.write(line.as_bytes()).unwrap();
        all.extend_from_slice(line.as_bytes());
        assert!(log.len() <= cap, "log grew past its cap: {}", log.len());
    }
    log.flush().unwrap();
    let on_disk = std::fs::read(&path).unwrap();
    assert_eq!(on_disk.len() as u64, log.len());
    assert!(on_disk.starts_with(TRUNCATED_MARKER));
    let tail = &on_disk[TRUNCATED_MARKER.len()..];
    assert!(all.ends_with(tail), "kept bytes are not the newest output");
    assert!(tail.len() as u64 >= cap / 2);
    assert!(tail.ends_with(b"line 0199\n"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_run_tail_log_handles_a_chunk_larger_than_the_cap() {
    let dir = scratch("big");
    let path = dir.join("run.log");
    let cap = 300u64;
    let mut log = TailLog::create(&path, cap).unwrap();
    log.write(b"first\n").unwrap();
    let big: Vec<u8> = (0..2000u32).map(|i| b'a' + (i % 26) as u8).collect();
    log.write(&big).unwrap();
    let on_disk = std::fs::read(&path).unwrap();
    assert!(on_disk.len() as u64 <= cap);
    assert!(on_disk.starts_with(TRUNCATED_MARKER));
    assert!(big.ends_with(&on_disk[TRUNCATED_MARKER.len()..]));
    // Small writes after compaction append normally.
    log.write(b"after\n").unwrap();
    assert!(std::fs::read(&path).unwrap().ends_with(b"after\n"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_run_tail_log_under_the_cap_is_verbatim() {
    let dir = scratch("verbatim");
    let path = dir.join("run.log");
    let mut log = TailLog::create(&path, 1024).unwrap();
    log.write(b"out\0\xff").unwrap();
    log.write(b"err\n").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"out\0\xfferr\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `Write` the test can read back after the copy thread is done.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn agent_run_copy_keeps_passing_output_through_when_the_log_fails() {
    let dir = scratch("logfail");
    let path = dir.join("ro.log");
    std::fs::write(&path, b"").unwrap();
    // Read-only handle: every log write fails.
    let ro = std::fs::File::open(&path).unwrap();
    let log = Arc::new(Mutex::new(Some(TailLog::from_file(ro, 1024))));
    let input: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let sink = Shared::default();
    spawn_copy(
        std::io::Cursor::new(input.clone()),
        sink.clone(),
        Arc::clone(&log),
        None,
    )
    .handle
    .join()
    .unwrap();
    assert_eq!(*sink.0.lock().unwrap(), input);
    assert!(log.lock().unwrap().is_none(), "failed log not dropped");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_run_copy_writes_every_chunk_to_the_log() {
    let dir = scratch("logok");
    let path = dir.join("run.log");
    let log = Arc::new(Mutex::new(Some(TailLog::create(&path, 1 << 20).unwrap())));
    let input: Vec<u8> = (0..150_000u32).map(|i| (i % 253) as u8).collect();
    let sink = Shared::default();
    spawn_copy(std::io::Cursor::new(input.clone()), sink.clone(), log, None)
        .handle
        .join()
        .unwrap();
    assert_eq!(*sink.0.lock().unwrap(), input);
    assert_eq!(std::fs::read(&path).unwrap(), input);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_run_does_not_forward_a_terminal_ctrl_c_twice() {
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    const SIGHUP: i32 = 1;
    // In the terminal's foreground group, Ctrl+C already reached the child.
    assert!(!platform::should_forward(SIGINT, true));
    // A SIGINT sent any other way is passed on.
    assert!(platform::should_forward(SIGINT, false));
    for sig in [SIGTERM, SIGHUP] {
        assert!(platform::should_forward(sig, true));
        assert!(platform::should_forward(sig, false));
    }
}

#[cfg(unix)]
#[test]
fn agent_run_sigint_constant_matches_libc() {
    assert_eq!(libc::SIGINT, 2);
}

#[test]
fn agent_run_stop_skips_pids_reused_during_the_grace() {
    use platform::{same_process, survivors};
    assert!(same_process(Some(1000), Some(1000)));
    assert!(!same_process(Some(1000), Some(2000)), "reused pid");
    assert!(!same_process(Some(1000), None), "gone");
    // Without a snapshot time there is nothing to compare: keep the old
    // behaviour (signal it if alive).
    assert!(same_process(None, Some(5)));
    assert!(same_process(None, None));

    let tree = [
        (10, Some(1_000)), // still the same process
        (11, Some(1_000)), // pid reused by a newer process
        (12, Some(1_000)), // exited
        (13, None),        // start time unknown at snapshot
        (14, Some(1_000)), // start time no longer readable
    ];
    let alive = |pid: u32| pid != 12;
    let start_of = |pid: u32| match pid {
        10 => Some(1_000),
        11 => Some(9_999),
        13 => Some(7),
        _ => None,
    };
    assert_eq!(survivors(&tree, alive, start_of), vec![10, 13]);
}

#[test]
fn agent_run_copy_writes_output_before_summarizing_it() {
    let summarizer = Arc::new(Mutex::new(summary::Summarizer::new(None)));
    // Hold the summarizer: a copy that parsed before writing would stall
    // here with nothing delivered.
    let held = summarizer.lock().unwrap();
    let sink = Shared::default();
    let log = Arc::new(Mutex::new(None));
    let copy = spawn_copy(
        std::io::Cursor::new(b"{\"type\":\"turn.started\"}\n".to_vec()),
        sink.clone(),
        log,
        Some(Arc::clone(&summarizer)),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while sink.0.lock().unwrap().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "output waited on the summarizer"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(held);
    copy.handle.join().unwrap();
    assert_eq!(*sink.0.lock().unwrap(), b"{\"type\":\"turn.started\"}\n");
}

#[test]
fn agent_run_summary_redacts_the_credential_before_any_truncation() {
    let auth = "f00dfeed".repeat(8);
    // The credential starts just before char 400, where a pre-redaction
    // cap would cut it and leave a prefix no exact-match scrub finds.
    for secret in [auth.clone(), format!("CLAUDETTE_CHILD_AUTH={auth}")] {
        let text = format!("{}{secret} trailing", "y".repeat(390));
        let line = json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "session_id": "s",
            "result": text,
        });
        let mut s = summary::Summarizer::new(None);
        s.push(format!("{line}\n").as_bytes());
        let summary = s.summary().expect("result summary");
        let sent = update_params(&auth, "r", &summary);
        let sent = sent["summary"].as_str().unwrap();
        assert!(
            !sent.contains(&auth[..8]),
            "credential prefix leaked: {sent}"
        );
        assert!(sent.chars().count() <= MAX_SUMMARY_CHARS);
    }
}
