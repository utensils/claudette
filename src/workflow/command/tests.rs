//! With real processes. Nothing here waits a fixed time to prove something: a
//! script says that it is ready by writing a file, and tests wait for that.

use std::future::pending;

use super::output::Cleaner;
use super::*;
use crate::env_provider::ResolvedEnv;

/// Longer than anything here takes, also on a busy machine.
const LONG: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(10);

const LIMITS: Limits = Limits {
    timeout: LONG,
    grace: LONG,
    output_end: LONG,
};

/// A folder to run in. A script may write the pid of one process that could be
/// left behind to `child` there; it is killed with the fixture.
struct Fixture {
    dir: tempfile::TempDir,
    since_ms: u64,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let since_ms = process_tree::start_time_ms(std::process::id()).unwrap();
        Self { dir, since_ms }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    async fn start(&self, program: &str, args: &[&str], limits: Limits) -> RunningCommand {
        self.try_start(program, args, limits).await.unwrap()
    }

    async fn try_start(
        &self,
        program: &str,
        args: &[&str],
        limits: Limits,
    ) -> Result<RunningCommand, NoResult> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        send(start(CommandSpec {
            program,
            args: &args,
            dir: self.path(),
            resolved_env: None,
            workspace_env: None,
            limits,
        }))
        .await
    }

    async fn sh(&self, script: &str, limits: Limits) -> RunningCommand {
        self.start("sh", &["-c", script], limits).await
    }

    fn child(&self) -> Option<u32> {
        let text = std::fs::read_to_string(self.path().join("child")).ok()?;
        text.strip_suffix('\n')?.trim().parse().ok()
    }

    /// The process that the script named, once it did.
    async fn named(&self) -> u32 {
        until(|| self.child()).await
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(pid) = self.child()
            && runs(pid)
            && process_tree::start_time_ms(pid).is_some_and(|at| at >= self.since_ms)
        {
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        }
    }
}

/// Runs of a workflow are carried out on any thread.
fn send<T: Send>(future: T) -> T {
    future
}

fn runs(pid: u32) -> bool {
    process_tree::running()
        .unwrap()
        .iter()
        .any(|p| p.pid == pid)
}

async fn until<T>(mut look: impl FnMut() -> Option<T>) -> T {
    let found = async {
        loop {
            match look() {
                Some(found) => return found,
                None => tokio::time::sleep(LOOK).await,
            }
        }
    };
    tokio::time::timeout(LONG, found).await.expect("in time")
}

async fn until_gone(pid: u32) {
    until(|| (!runs(pid)).then_some(())).await;
}

async fn finish(running: RunningCommand) -> CommandResult {
    finish_or_stop(running, pending()).await
}

async fn finish_or_stop(
    running: RunningCommand,
    cancel: impl Future<Output = ()> + Send,
) -> CommandResult {
    let result = tokio::time::timeout(LONG, send(running.wait(cancel)));
    let result = result.await.expect("the result does not wait for ever");
    assert!(!result.still_running);
    result
}

#[tokio::test]
async fn the_exit_code_decides_and_a_foreign_signal_is_no_result() {
    let f = Fixture::new();
    let outcome = async |script| finish(f.sh(script, LIMITS).await).await.outcome;
    assert_eq!(outcome("exit 0").await, Outcome::Passed);
    assert_eq!(outcome("exit 7").await, Outcome::Failed { exit_code: 7 });
    let signal = NoResult::Signal { signal: 9 };
    assert_eq!(outcome("kill -9 $$").await, no_result(signal));
}

#[tokio::test]
async fn arguments_reach_the_program_unchanged() {
    let f = Fixture::new();
    let args = [
        "[%s]",
        "$HOME `id` $(id) ~ *",
        "a; exit 3 && b | c > d < e &",
        "'single' \"double\" \\back",
        "",
        "two\nlines",
        "%PATH% ^ ü",
    ];
    let result = finish(f.start("printf", &args, LIMITS).await).await;
    let expected: String = args[1..].iter().map(|a| format!("[{a}]")).collect();
    assert_eq!(result.output.text, expected);
    assert_eq!(result.outcome, Outcome::Passed);
}

#[tokio::test]
async fn output_keeps_its_order_and_there_is_no_input() {
    let f = Fixture::new();
    let script = "cat; i=0; while [ $i -lt 200 ]; do echo o$i; echo e$i >&2; i=$((i+1)); done";
    let result = finish(f.sh(script, LIMITS).await).await;
    let expected: String = (0..200).map(|i| format!("o{i}\ne{i}\n")).collect();
    assert_eq!(result.output.text, expected);
    assert_eq!(result.output.dropped_bytes, 0);
}

#[tokio::test]
async fn only_the_end_of_a_large_output_is_kept() {
    let f = Fixture::new();
    let script = "head -c 3000000 /dev/zero | tr '\\0' x; echo; echo end";
    let output = finish(f.sh(script, LIMITS).await).await.output;
    assert_eq!(output.text.len(), MAX_OUTPUT_BYTES);
    assert!(output.text.ends_with("x\nend\n"));
    let total = output.text.len() as u64 + output.dropped_bytes;
    assert_eq!(total, 3_000_005);
}

#[tokio::test]
async fn an_endless_output_ends_with_the_timeout() {
    let f = Fixture::new();
    let timeout = Duration::from_millis(500);
    let limits = Limits { timeout, ..LIMITS };
    let result = finish(f.start("yes", &["claudette"], limits).await).await;
    let reason = NoResult::TimedOut { after_seconds: 0 };
    assert_eq!(result.outcome, no_result(reason));
    assert!(result.output.text.len() <= MAX_OUTPUT_BYTES);
    assert!(result.duration_ms >= 500);
}

fn cleaned(pieces: &[&[u8]]) -> CommandOutput {
    let mut cleaner = Cleaner::default();
    pieces.iter().for_each(|piece| cleaner.push(piece));
    cleaner.finish()
}

#[test]
fn output_is_plain_text_however_it_is_cut_into_pieces() {
    let raw = b"\x1b[1;31mred\x1b[0m \x1b]8;;http://x\x1b\\link\x1b]8;;\x07 \x1b(Bok\r\n\
        10%\r20%\r\r\na\0b\x08 \xc3\xa9 \xff\xe2\x82 \xf0\x9f\x98\x80\t\x1b]0;open\nrest \x1b[3\ncut \xe2\x82";
    let expected =
        "red link ok\n10%\n20%\nab \u{e9} \u{fffd}\u{fffd} \u{1f600}\t\nrest \ncut \u{fffd}";
    assert_eq!(cleaned(&[raw]).text, expected);
    let bytes: Vec<&[u8]> = raw.chunks(1).collect();
    assert_eq!(cleaned(&bytes).text, expected);
}

#[test]
fn the_cut_never_splits_a_character() {
    let text = format!("{}ab", "\u{20ac}".repeat(MAX_OUTPUT_BYTES));
    let output = cleaned(&[text.as_bytes()]);
    assert!(output.text.len() <= MAX_OUTPUT_BYTES && output.text.len() > MAX_OUTPUT_BYTES - 3);
    assert!(output.text.starts_with('\u{20ac}'));
    let total = output.dropped_bytes as usize + output.text.len();
    assert_eq!(total, text.len());
}

#[tokio::test]
async fn invalid_utf8_from_a_program_is_replaced() {
    let f = Fixture::new();
    let result = finish(f.sh(r"printf 'a\377b\303'", LIMITS).await).await;
    assert_eq!(result.output.text, "a\u{fffd}b\u{fffd}");
}

#[tokio::test]
async fn nothing_starts_without_a_program_or_a_folder() {
    let f = Fixture::new();
    for program in ["claudette-no-such-program", "./missing", ""] {
        let error = f.try_start(program, &[], LIMITS).await.err();
        let program = program.to_string();
        assert_eq!(error, Some(NoResult::ProgramNotFound { program }));
    }
    let gone = f.path().join("gone");
    let spec = CommandSpec {
        program: "sh",
        args: &[],
        dir: &gone,
        resolved_env: None,
        workspace_env: None,
        limits: LIMITS,
    };
    let error = start(spec).await.err();
    assert!(matches!(error, Some(NoResult::CouldNotStart { .. })));
}

#[tokio::test]
async fn the_environment_and_path_are_those_of_the_workspace() {
    let f = Fixture::new();
    // A link, because a file just written may still be open in a process that
    // another test is starting.
    let bin = f.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let sh = which::which("sh").unwrap();
    std::os::unix::fs::symlink(sh, bin.join("claudette-tool")).unwrap();

    let vars = [("PATH", "bin"), ("FROM_PROVIDER", "yes")]
        .map(|(name, value)| (name.to_string(), Some(value.to_string())));
    let resolved = ResolvedEnv {
        vars: vars.into_iter().collect(),
        sources: Vec::new(),
    };
    let workspace = WorkspaceEnv {
        workspace_name: "name".into(),
        workspace_id: "ws-1".into(),
        workspace_path: String::new(),
        root_path: String::new(),
        default_branch: String::new(),
        branch_name: String::new(),
        session_vars: Vec::new(),
    };
    let args = [
        "-c".to_string(),
        "echo $FROM_PROVIDER $CLAUDETTE_WORKSPACE_ID; pwd -P".to_string(),
    ];
    let spec = CommandSpec {
        program: "claudette-tool",
        args: &args,
        dir: f.path(),
        resolved_env: Some(&resolved),
        workspace_env: Some(&workspace),
        limits: LIMITS,
    };
    let running = start(spec).await.unwrap();
    assert_eq!(running.started().program, bin.join("claudette-tool"));
    let dir = f.path().canonicalize().unwrap();
    let expected = format!("yes ws-1\n{}\n", dir.display());
    assert_eq!(finish(running).await.output.text, expected);

    // The app's own PATH does not have it.
    let without = f.try_start("claudette-tool", &[], LIMITS).await.err();
    assert!(matches!(without, Some(NoResult::ProgramNotFound { .. })));
}

#[tokio::test]
async fn untrusted_code_starts_nothing() {
    let f = Fixture::new();
    std::fs::create_dir(f.path().join(".git")).unwrap();
    crate::code_trust::write_marker(f.path()).unwrap();
    let error = f.try_start("touch", &["ran"], LIMITS).await.err();
    assert_eq!(error, Some(NoResult::NotTrusted));
    assert!(!f.path().join("ran").exists());
}

/// Ignores the polite stop, as does all it starts, and names itself.
const STUBBORN: &str =
    r#"sh -c 'trap "" TERM; echo $$ > child; while :; do sleep 1; done' claudette-f1 &"#;

#[tokio::test]
async fn a_grandchild_that_ignores_the_polite_stop_is_killed() {
    let f = Fixture::new();
    let grace = Duration::from_millis(300);
    let limits = Limits { grace, ..LIMITS };
    let running = f.sh(&format!("{STUBBORN} wait"), limits).await;
    let stop = async {
        f.named().await;
    };
    let result = finish_or_stop(running, stop).await;
    assert_eq!(result.outcome, no_result(NoResult::Stopped));
    assert!(!runs(f.named().await));
}

#[tokio::test]
async fn a_stopped_command_may_clean_up_but_never_passes() {
    let f = Fixture::new();
    let script = "trap 'echo bye; exit 0' TERM; echo $$ > child; while :; do sleep 0.05; done";
    let running = f.sh(script, LIMITS).await;
    let stop = async {
        f.named().await;
    };
    let result = finish_or_stop(running, stop).await;
    assert_eq!(result.outcome, no_result(NoResult::Stopped));
    assert!(result.output.text.contains("bye"));
}

#[tokio::test]
async fn a_child_that_outlives_the_command_is_stopped() {
    let f = Fixture::new();
    // In a process group of its own, as some build tools do.
    let script = r#"perl -e 'setpgrp; open F, ">child"; print F "$$\n"; close F;
        exec "sleep", "98761"' &
        while ! [ -s child ]; do sleep 0.05; done"#;
    let result = finish(f.sh(script, LIMITS).await).await;
    assert_eq!(result.outcome, Outcome::Passed);
    let child = f.named().await;
    assert!(!runs(child));
}

#[tokio::test]
async fn a_result_does_not_wait_for_a_server_that_left_with_the_output_open() {
    let f = Fixture::new();
    let script = r#"perl -MPOSIX -e 'POSIX::setsid(); open F, ">child"; print F "$$\n"; close F;
        exec "sleep", "98762"' &
        while ! [ -s child ]; do sleep 0.05; done; echo done"#;
    let output_end = Duration::from_secs(2);
    let limits = Limits {
        output_end,
        ..LIMITS
    };
    let result = finish(f.sh(script, limits).await).await;
    assert_eq!(result.outcome, Outcome::Passed);
    assert_eq!(result.output.text, "done\n");
    // It left on purpose, so it is not the command's any more.
    assert!(runs(f.named().await));
}

#[tokio::test]
async fn dropping_a_command_or_its_wait_stops_it() {
    let grace = Duration::from_millis(300);
    let limits = Limits { grace, ..LIMITS };

    let f = Fixture::new();
    let running = f.sh(&format!("{STUBBORN} wait"), limits).await;
    let (command, grandchild) = (running.started().pid, f.named().await);
    drop(running);
    until_gone(command).await;
    until_gone(grandchild).await;

    let f = Fixture::new();
    let running = f.sh(&format!("{STUBBORN} wait"), limits).await;
    let command = running.started().pid;
    let grandchild = tokio::select! {
        _ = running.wait(pending()) => panic!("it does not end by itself"),
        pid = f.named() => pid,
    };
    until_gone(command).await;
    until_gone(grandchild).await;
}

#[tokio::test]
async fn a_leftover_is_known_by_its_start_and_not_by_its_pid_alone() {
    let f = Fixture::new();
    let running = f.sh(&format!("{STUBBORN} wait"), LIMITS).await;
    assert_eq!(
        process_tree::session_of(running.started().pid),
        Some(running.started().pid)
    );
    let grandchild = f.named().await;
    let saved = serde_json::to_string(running.started()).unwrap();
    // The app is gone, without a chance to stop anything.
    std::mem::forget(running);
    let saved: StartedCommand = serde_json::from_str(&saved).unwrap();
    let grace = Duration::from_millis(300);

    for start_id in [Some("another start".to_string()), None] {
        let pid = saved.pid;
        let program = saved.program.clone();
        let reused = StartedCommand {
            pid,
            start_id,
            program,
        };
        assert_eq!(stop_leftover(&reused, grace).await, Leftover::NotRunning);
        assert!(runs(pid) && runs(grandchild));
    }

    assert_eq!(stop_leftover(&saved, grace).await, Leftover::Stopped);
    assert!(!runs(saved.pid) && !runs(grandchild));
    assert_eq!(stop_leftover(&saved, grace).await, Leftover::NotRunning);
}

#[tokio::test]
async fn a_pid_that_became_somebody_elses_during_a_stop_is_left_alone() {
    let f = Fixture::new();
    let running = f.sh(&format!("{STUBBORN} wait"), LIMITS).await;
    let (pid, grandchild) = (running.started().pid, f.named().await);
    let before = Tree::new(pid, Some("another start".into()));
    let gone = before.stop_in_background(Duration::ZERO).await;
    assert_eq!(gone, Ok(true));
    assert!(runs(pid) && runs(grandchild));
    let grace = Duration::ZERO;
    let stopped = stop_leftover(running.started(), grace).await;
    assert_eq!(stopped, Leftover::Stopped);
}

#[tokio::test]
async fn a_result_can_be_saved_and_its_debug_text_shows_no_output() {
    let f = Fixture::new();
    let result = finish(f.sh("echo secret; exit 2", LIMITS).await).await;
    let saved = serde_json::to_value(&result).unwrap();
    assert_eq!(
        saved["outcome"],
        serde_json::json!({"type": "failed", "exit_code": 2})
    );
    assert_eq!(
        serde_json::from_value::<CommandResult>(saved).unwrap(),
        result
    );
    assert!(!format!("{result:?}").contains("secret"));
}
