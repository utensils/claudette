//! With real processes. Nothing here waits a fixed time to prove something: a
//! script says that it is ready by writing a file, and tests wait for that.

use std::future::pending;

use super::output::Cleaner;
use super::*;
use crate::env_provider::{FAKE_NIX, ResolvedEnv, ResolvedSource};

/// Longer than anything here takes, also on a busy machine.
const LONG: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(10);

const LIMITS: Limits = Limits {
    timeout: LONG,
    grace: LONG,
    output_end: LONG,
};

/// [`super::start`] for nobody who saves or cancels anything.
async fn start(spec: CommandSpec<'_>) -> Result<RunningCommand, NoResult> {
    let started = super::start(spec, pending(), |_| true).await;
    started.map_err(|e| e.reason)
}

/// A folder to run in. A script may write the pid of one process that could be
/// left behind to `child` there; it is killed with the fixture.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self { dir }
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
        let Some(pid) = self.child() else { return };
        // Not asked through the code under test. The name, because the pid may
        // be another process's by now.
        let name = crate::process::std_command("ps")
            .args(["-o", "comm=", "-p", &pid.to_string()])
            .output();
        let name = String::from_utf8(name.unwrap().stdout).unwrap();
        let name = name.trim().rsplit('/').next().unwrap();
        if ["sh", "dash", "bash", "sleep", "perl", "top"].contains(&name) {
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

fn provided<'a>(vars: impl IntoIterator<Item = (&'a str, &'a str)>) -> ResolvedEnv {
    let vars = vars.into_iter();
    ResolvedEnv {
        vars: vars.map(|(k, v)| (k.into(), Some(v.into()))).collect(),
        sources: Vec::new(),
    }
}

fn workspace() -> WorkspaceEnv {
    WorkspaceEnv {
        workspace_name: "name".into(),
        workspace_id: "ws-1".into(),
        workspace_path: "path".into(),
        root_path: "root".into(),
        default_branch: "main".into(),
        branch_name: "branch".into(),
        session_vars: Vec::new(),
    }
}

/// `env` in the workspace, as sorted lines.
async fn environment(f: &Fixture, resolved: &ResolvedEnv, workspace: &WorkspaceEnv) -> Vec<String> {
    let spec = CommandSpec {
        program: "env",
        args: &[],
        dir: f.path(),
        resolved_env: Some(resolved),
        workspace_env: Some(workspace),
        limits: LIMITS,
    };
    let output = finish(start(spec).await.unwrap()).await.output;
    output.text.lines().map(String::from).collect()
}

#[tokio::test]
async fn a_command_gets_nothing_that_belongs_to_an_agent() {
    use crate::agent_mcp::server::*;
    use crate::child_run::{ENV_CHAT_SESSION_ID, ENV_CHILD_AUTH};
    let of_an_agent = [
        ENV_SOCKET_ADDR,
        ENV_TOKEN,
        ENV_HOOK_TOKEN,
        ENV_INTERACTION_ENABLED,
        ENV_DOCUMENTS_ENABLED,
        ENV_RICH_BLOCKS_ENABLED,
        ENV_APP_CHAT_MODE,
        ENV_CHAT_SESSION_ID,
        ENV_CHILD_AUTH,
        // Set in crates that depend on this one.
        "CLAUDETTE_CHILD_RUN_ID",
        "CLAUDETTE_SESSION_ID",
        "CLAUDETTE_FACTORY_ID",
        "CLAUDETTE_FACTORY_RUN_ID",
        "CLAUDETTE_FACTORY_ROLE",
        // Of Claude Code and Codex.
        "CLAUDECODE",
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "ANTHROPIC_AUTH_TOKEN",
        "CODEX_THREAD_ID",
        "CODEX_SESSION_ID",
    ];
    let f = Fixture::new();
    let kept = ("FROM_PROVIDER", "yes");
    let resolved = provided(
        of_an_agent
            .map(|name| (name, "leaked"))
            .into_iter()
            .chain([kept]),
    );
    let mut workspace = workspace();
    workspace.session_vars = vec![
        ("CLAUDETTE_SESSION_ID", "leaked".into()),
        ("ANY_SESSION_VARIABLE", "leaked".into()),
    ];
    let env = environment(&f, &resolved, &workspace).await;
    let names: Vec<&str> = env.iter().filter_map(|l| l.split('=').next()).collect();
    for name in of_an_agent.into_iter().chain(["ANY_SESSION_VARIABLE"]) {
        assert!(!names.contains(&name), "{name}");
    }
    workspace.session_vars.clear();
    let expected = workspace.vars().into_iter().chain([kept]);
    for (name, value) in expected {
        assert!(env.contains(&format!("{name}={value}")), "{name}");
    }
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

    let resolved = provided([("PATH", "bin"), ("FROM_PROVIDER", "yes")]);
    let workspace = workspace();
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

    let other_start = StartedCommand {
        start_id: Some("another start".into()),
        ..saved.clone()
    };
    let other_boot = StartedCommand {
        boot_id: Some("another boot".into()),
        ..saved.clone()
    };
    let no_start = StartedCommand {
        start_id: None,
        ..saved.clone()
    };
    for (record, expected) in [
        (&other_start, Leftover::NotRunning),
        (&other_boot, Leftover::NotRunning),
        (&no_start, Leftover::ChildrenMayRun),
    ] {
        assert_eq!(stop_leftover(record, grace).await, expected);
        assert!(runs(saved.pid) && runs(grandchild));
    }

    assert_eq!(stop_leftover(&saved, grace).await, Leftover::Stopped);
    assert!(!runs(saved.pid) && !runs(grandchild));
    for record in [&saved, &no_start] {
        let again = stop_leftover(record, grace).await;
        assert_eq!(again, Leftover::NotRunning);
    }
}

#[tokio::test]
async fn children_of_a_command_that_ended_are_reported_and_left_alone() {
    let f = Fixture::new();
    let script = format!("{STUBBORN} while ! [ -s child ]; do sleep 0.05; done");
    let running = f.sh(&script, LIMITS).await;
    let mut saved = running.started().clone();
    std::mem::forget(running);
    let child = f.named().await;
    until_gone(saved.pid).await;

    let start_id = saved.start_id.take();
    for start_id in [start_id, None] {
        saved.start_id = start_id;
        let found = stop_leftover(&saved, Duration::ZERO).await;
        assert_eq!(found, Leftover::ChildrenMayRun);
        assert!(runs(child));
    }
    // They cannot have survived a restart of the machine.
    saved.boot_id = Some("another boot".into());
    let found = stop_leftover(&saved, Duration::ZERO).await;
    assert_eq!(found, Leftover::NotRunning);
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

/// A command with a program that counts as another Claudette once
/// [`other_app`] has seen it. Ends by itself when there is a file `go`.
const OTHER_APP: &str =
    "sleep 60 & echo $! > child; until [ -e go ]; do kill -0 $! || exit 9; sleep 0.05; done";

async fn other_app(f: &Fixture) -> u32 {
    let pid = f.named().await;
    super::spared::ACTS_AS_APP.lock().unwrap().push(pid);
    pid
}

#[tokio::test]
async fn another_claudette_that_a_command_started_ends_with_it() {
    // By itself, by a stop, at the time limit, and when it is dropped.
    let f = Fixture::new();
    let running = f.sh(OTHER_APP, LIMITS).await;
    let ends = async {
        let app = other_app(&f).await;
        std::fs::write(f.path().join("go"), "").unwrap();
        app
    };
    let (app, result) = tokio::join!(ends, finish(running));
    assert!(!result.still_running && result.outcome == Outcome::Passed);
    assert!(!runs(app));

    let f = Fixture::new();
    let running = f.sh(OTHER_APP, LIMITS).await;
    let stop = async {
        other_app(&f).await;
    };
    assert!(!finish_or_stop(running, stop).await.still_running);
    assert!(!runs(f.named().await));

    let f = Fixture::new();
    let timeout = Duration::from_secs(3);
    let running = f.sh(OTHER_APP, Limits { timeout, ..LIMITS }).await;
    let (app, result) = tokio::join!(other_app(&f), finish(running));
    assert!(!result.still_running && !runs(app));

    let f = Fixture::new();
    let running = f.sh(OTHER_APP, LIMITS).await;
    let app = other_app(&f).await;
    drop(running);
    until_gone(app).await;

    // And when the app quits, which only has what was saved.
    let f = Fixture::new();
    let running = f.sh(OTHER_APP, LIMITS).await;
    let app = other_app(&f).await;
    let ended = stop_own(running.started(), Duration::ZERO).await;
    assert_eq!(ended, Leftover::Stopped);
    assert!(!runs(app));
}

#[tokio::test]
async fn another_claudette_in_what_was_left_goes_on() {
    let f = Fixture::new();
    let running = f.sh(OTHER_APP, LIMITS).await;
    let app = other_app(&f).await;
    let saved = running.started().clone();
    std::mem::forget(running);
    let ended = stop_leftover(&saved, Duration::ZERO).await;
    assert_eq!(ended, Leftover::Stopped);
    assert!(!runs(saved.pid) && runs(app));
    let app = Tree::new(app, process_tree::start_id(app));
    assert_eq!(app.stop_in_background(Duration::ZERO).await, Ok(true));
}

/// Every signal goes through a tree, and this one holds the test itself.
#[tokio::test]
async fn a_tree_that_holds_this_process_gets_no_signal() {
    let me = std::process::id();
    let tree = Tree::new(me, process_tree::start_id(me));
    assert_eq!(tree.stop_in_background(Duration::ZERO).await, Ok(false));
    let all = process_tree::running().unwrap();
    let parent = all.iter().find(|p| p.pid == me).unwrap().ppid;
    let mut tree = Tree::new(parent, process_tree::start_id(parent));
    tree.ask_to_quit();
    assert_eq!(tree.stop_in_background(Duration::ZERO).await, Ok(false));
}

/// Another way to not be reaped: the tree does not know the process.
#[tokio::test]
async fn a_command_that_does_not_end_is_never_called_gone() {
    let f = Fixture::new();
    let grace = Duration::from_millis(300);
    let mut running = f.sh("exec sleep 98763", Limits { grace, ..LIMITS }).await;
    let pid = running.started().pid;
    running.tree = Some(Tree::new(pid, Some("another start".into())));
    let result = running.wait(async {}).await;
    assert!(result.still_running);
    // The last resort did end it.
    until_gone(pid).await;
}

/// `top` is setuid root: it may be killed, but `proc_pidinfo` hides it.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_setuid_program_is_seen_and_stopped() {
    let exists = |pid: u32| unsafe { libc::kill(pid as i32, 0) } == 0;
    let limits = Limits {
        grace: Duration::from_millis(500),
        ..LIMITS
    };
    const TOP: &str = "echo $$ > child; exec /usr/bin/top -l 0 > /dev/null";

    let f = Fixture::new();
    let running = f.sh(TOP, limits).await;
    let is_top = |pid| {
        let all = process_tree::running().unwrap();
        all.iter()
            .any(|p| p.pid == pid && p.name == "top")
            .then_some(())
    };
    let pid = running.started().pid;
    let stop = async {
        until(|| is_top(pid)).await;
    };
    let result = finish_or_stop(running, stop).await;
    assert_eq!(result.outcome, no_result(NoResult::Stopped));
    assert!(!exists(pid));

    let f = Fixture::new();
    let script = format!("sh -c '{TOP}' & while [ -z \"$t\" ]; do t=$(pgrep -x -P $$ top); done");
    let result = finish(f.sh(&script, limits).await).await;
    assert_eq!(result.outcome, Outcome::Passed);
    assert!(!exists(f.named().await));

    let f = Fixture::new();
    let running = f.start("/usr/bin/top", &["-l", "0"], limits).await;
    let saved = running.started().clone();
    std::fs::write(f.path().join("child"), format!("{}\n", saved.pid)).unwrap();
    assert!(saved.start_id.is_some());
    std::mem::forget(running);
    let found = stop_leftover(&saved, limits.grace).await;
    assert_eq!(found, Leftover::Stopped);
    assert!(!runs(saved.pid));
}

/// A folder with a devshell. `bin` is on the host's PATH, `devbin` on the one
/// in the devshell. Files in the folder say how the fake `nix` fails.
struct NixFixture {
    f: Fixture,
    resolved: ResolvedEnv,
}

impl NixFixture {
    fn new() -> Self {
        let f = Fixture::new();
        std::fs::write(f.path().join("flake.nix"), "").unwrap();
        // Written by another process: one that is started here meanwhile could
        // keep a file open that this one writes, and then it cannot be run.
        let script = r#"mkdir bin devbin
            ln -s /bin/sh bin/tool; ln -s /bin/sh devbin/tool; ln -s /bin/sh devbin/only-here
            cat > devbin/broken <<'END'
#!/no/such/interpreter
END
            cat > nix <<'END'
#!/bin/sh
echo call >> calls
if [ -e slow ]; then echo $$ > child; while :; do sleep 0.05; done; fi
if [ -e fails ] || { [ -e fails-later ] && [ $(wc -l < calls) -gt 1 ]; }; then
  echo "hook says secret"; echo "error: the flake is broken" >&2; exit 1
fi
echo "hook says hi"
while [ "$1" != --command ]; do shift; done
shift
export PATH="$PWD/devbin:$PATH"
exec "$@"
END
            chmod +x nix devbin/broken"#;
        let made = crate::process::std_command("sh")
            .args(["-c", script])
            .current_dir(f.path())
            .status();
        assert!(made.unwrap().success());
        FAKE_NIX.set(Some(f.path().join("nix")));
        // As when the provider could not read the PATH in the devshell.
        let mut resolved = provided([("PATH", "bin")]);
        resolved.sources.push(ResolvedSource {
            plugin_name: "env-nix-devshell".into(),
            detected: true,
            vars_contributed: 0,
            cached: false,
            evaluated_at: std::time::SystemTime::now(),
            error: None,
        });
        Self { f, resolved }
    }

    fn set(&self, file: &str) {
        std::fs::write(self.f.path().join(file), "").unwrap();
    }

    async fn start(
        &self,
        program: &str,
        args: &[&str],
        limits: Limits,
    ) -> Result<RunningCommand, NoResult> {
        let started = self.start_until(program, args, limits, pending(), |_| true);
        started.await.map_err(|e| e.reason)
    }

    async fn start_until(
        &self,
        program: &str,
        args: &[&str],
        limits: Limits,
        cancel: impl Future<Output = ()> + Send,
        began: impl FnMut(&StartedCommand) -> bool + Send,
    ) -> Result<RunningCommand, NotStarted> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let spec = CommandSpec {
            program,
            args: &args,
            dir: self.f.path(),
            resolved_env: Some(&self.resolved),
            workspace_env: None,
            limits,
        };
        let started = tokio::time::timeout(LONG, send(super::start(spec, cancel, began))).await;
        started.expect("a slow nix is not waited for for ever")
    }
}

#[tokio::test]
async fn in_a_devshell_the_program_in_there_runs() {
    let nix = NixFixture::new();
    let odd = "$HOME `id` \"'; exit 1\n%";
    for tool in ["tool", "only-here"] {
        let args = ["-c", "printf '[%s]' \"$@\"; exit 3", "-", odd, ""];
        let running = nix.start(tool, &args, LIMITS).await.unwrap();
        let program = running.started().program.clone();
        let expected = nix.f.path().join("devbin").join(tool);
        assert_eq!(
            program.parent().unwrap().canonicalize().unwrap(),
            expected.parent().unwrap().canonicalize().unwrap()
        );
        assert_eq!(program.file_name(), expected.file_name());
        let result = finish(running).await;
        assert_eq!(result.outcome, Outcome::Failed { exit_code: 3 });
        assert_eq!(result.output.text, format!("hook says hi\n[{odd}][]"));
    }
    // Not the devshell's but this folder's, by its path.
    let running = nix.start("./bin/tool", &["-c", ""], LIMITS).await.unwrap();
    assert_eq!(finish(running).await.outcome, Outcome::Passed);
}

#[tokio::test]
async fn a_failing_nix_or_a_program_it_lacks_is_never_a_failed_command() {
    let nix = NixFixture::new();
    let program = "claudette-no-such-program".to_string();
    let error = nix.start(&program, &[], LIMITS).await.err();
    assert_eq!(error, Some(NoResult::ProgramNotFound { program }));

    let could_not_start = |case: &str, outcome: &Outcome| {
        let reason = matches!(
            outcome,
            Outcome::NoResult {
                reason: NoResult::CouldNotStart { .. }
            }
        );
        assert!(reason, "{case}: {outcome:?}");
    };
    // Nix worked when it was asked for the program, and not after that.
    let nix = NixFixture::new();
    nix.set("fails-later");
    let running = nix.start("tool", &["-c", ""], LIMITS).await.unwrap();
    could_not_start("nix fails later", &finish(running).await.outcome);

    let working = NixFixture::new();
    let broken = working.start("broken", &[], LIMITS).await.unwrap();
    let outcome = finish(broken).await.outcome;
    could_not_start("a program that cannot be started", &outcome);

    nix.set("fails");
    let error = nix.start("tool", &[], LIMITS).await.err();
    let expected = "`nix develop` failed: error: the flake is broken";
    let error_expected = NoResult::CouldNotStart {
        error: expected.into(),
    };
    assert_eq!(error, Some(error_expected));
}

#[tokio::test]
async fn a_slow_nix_ends_with_the_timeout_or_when_nobody_waits() {
    let nix = NixFixture::new();
    nix.set("slow");
    let timeout = Duration::from_millis(500);
    let limits = Limits { timeout, ..LIMITS };
    let error = nix.start("tool", &[], limits).await.err();
    assert_eq!(error, Some(NoResult::TimedOut { after_seconds: 0 }));

    let nix = NixFixture::new();
    nix.set("slow");
    let pid = tokio::select! {
        _ = nix.start("tool", &[], LIMITS) => panic!("nix does not answer"),
        pid = nix.f.named() => pid,
    };
    until_gone(pid).await;
}

/// Entering the devshell runs code of the folder, so whoever starts a command
/// has to know that process too, and when it is gone.
#[tokio::test]
async fn looking_up_the_program_is_named_and_gone_when_it_is_cancelled() {
    let nix = NixFixture::new();
    nix.set("slow");
    let mut named = Vec::new();
    let cancel = async {
        nix.f.named().await;
    };
    let began = |process: &StartedCommand| {
        named.push(process.clone());
        true
    };
    let stopped = nix.start_until("tool", &[], LIMITS, cancel, began).await;
    assert_eq!(stopped.err(), Some(NoResult::Stopped.into()));
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].pid, nix.f.named().await);
    assert!(named[0].start_id.is_some() && !runs(named[0].pid));

    // Both are named, and one that cannot be saved does not go on.
    for known in [0, 1] {
        let nix = NixFixture::new();
        let mut asked = 0;
        let began = |_: &StartedCommand| {
            asked += 1;
            asked <= known
        };
        let args = ["-c", "sleep 600"];
        let stopped = nix.start_until("tool", &args, LIMITS, pending(), began);
        assert_eq!(stopped.await.err(), Some(NoResult::Stopped.into()));
        assert_eq!(asked, known + 1);
    }
}

#[test]
fn a_time_limit_of_zero_is_the_default() {
    assert_eq!(Limits::for_step(Some(0)), Limits::for_step(None));
    let two = Limits::for_step(Some(2)).timeout;
    assert_eq!(two, Duration::from_secs(120));
}

#[test]
fn a_started_command_can_be_saved_whatever_its_path_is() {
    use std::os::unix::ffi::OsStrExt;
    let started = StartedCommand {
        pid: 1,
        start_id: None,
        boot_id: None,
        program: std::ffi::OsStr::from_bytes(b"/a\xff/b").into(),
    };
    let saved = serde_json::to_value(&started).unwrap();
    assert_eq!(saved["program"], "/a\u{fffd}/b");
    serde_json::from_value::<StartedCommand>(saved).unwrap();
}

#[test]
fn a_terminal_code_without_an_end_does_not_hide_the_rest() {
    for start in ["\x1b[", "\x1b]", "\x1b "] {
        let fill = if start == "\x1b " { " " } else { "1" };
        let text = format!("{start}{}end\n", fill.repeat(10_000));
        assert!(cleaned(&[text.as_bytes()]).text.len() > 5_000, "{start:?}");
    }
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
