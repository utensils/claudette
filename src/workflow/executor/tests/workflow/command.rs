//! Commands of a run, with real processes: scripts in the worktree, which say
//! in files of the temporary folder what they do.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;

use super::action::{failed, only};
use super::*;
use crate::model::CodeTrust;
use crate::process_tree;
use crate::workflow::command::{
    ChangedBranch, ChangedFiles, CommandResult, Limits, NoResult, StartedCommand,
};
use crate::workflow::event::ActionKind;
use crate::workflow::executor::command::{Job, Unwanted};
use crate::workflow::executor::detail::command_output;
use crate::workflow::executor::detail::progress::{CommandShown, StepStatus};
use crate::workflow::executor::runtime::Commanding;
use crate::workflow::format::Step;
use crate::workflow::workspace_turn::{EditorKind, InUse, TurnRefused, recorded_editor};

/// Says that it began, and goes on until `go` is there. Like the next one it
/// ends with the temporary folder, whatever a failed test leaves.
const WAITS: &str =
    "echo $$ >> \"$T/began\"\nwhile [ -d \"$T\" ] && [ ! -e \"$T/go\" ]; do sleep 0.05; done\n";
/// The same, and does not listen to a polite stop.
const STUBBORN: &str =
    "trap '' TERM HUP INT\necho $$ >> \"$T/began\"\nwhile [ -d \"$T\" ]; do sleep 0.05; done\n";

fn check(on_failed: &str) -> Value {
    json!({"type": "command", "run": ["./check.sh", "one arg"],
           "on": {"passed": "done", "failed": on_failed}})
}

fn is_running(pid: u32) -> bool {
    process_tree::running()
        .unwrap()
        .iter()
        .any(|p| p.pid == pid)
}

impl Fixture {
    /// A committed `check.sh`. `$T` is the temporary folder.
    fn with_script(body: &str) -> Self {
        let f = Self::with_git();
        f.script("check.sh", body);
        f.git(&["add", "."]);
        f.git(&["commit", "-m", "a check"]);
        f
    }

    pub(super) fn script(&self, name: &str, body: &str) {
        let t = self.dir.path().display();
        self.write_file(name, &format!("#!/bin/sh\nT='{t}'\n{body}"));
        let may_run = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(self.worktree().join(name), may_run).unwrap();
    }

    pub(super) fn note(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }

    /// Every process that said it began.
    fn began(&self) -> Vec<u32> {
        let began = self.note("began");
        began.lines().map(|pid| pid.parse().unwrap()).collect()
    }

    pub(super) fn go(&self) {
        std::fs::write(self.dir.path().join("go"), "").unwrap();
    }

    /// A run at its command, which said that it began.
    async fn at_command(&self) -> (String, u32) {
        let run = self.start(&only(check("done")), &cast()).await;
        self.executor.drive(Some(&run)).await;
        until("the command", || self.note("began").ends_with('\n')).await;
        (run, self.began()[0])
    }

    /// The turn that a task of the executor begins for `bot` runs.
    pub(super) async fn is_sent(&self, run: &str, bot: &str) {
        let session = || self.latest(run, bot).chat_session_id;
        until("its chat", || session().is_some()).await;
        let session = session().unwrap();
        for _ in 0..600 {
            let live = self.host.session(&session).await;
            let begun = self
                .executor
                .runtime
                .has_begun(run, &self.latest(run, bot).action_id);
            if begun && live.is_some_and(|live| live.busy) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{bot} never began");
    }

    pub(super) async fn is_over(&self, run: &str) {
        let state = || store::load(&self.db(), run).unwrap().state;
        until("the end of the run", || state().is_over()).await;
    }

    pub(super) async fn asks(&self, run: &str) -> Why {
        let asks = || matches!(self.position(run), Position::AskOwner { .. });
        until("a question", asks).await;
        self.why(run)
    }

    /// The commands of a run that ended, in order.
    fn commands(&self, run: &str) -> Vec<CommandShown> {
        let history = self.shown(run).history.into_iter();
        history.filter_map(|v| v.command).collect()
    }

    fn no_result(&self, run: &str) -> NoResult {
        match self.commands(run).pop().unwrap().result.outcome {
            Outcome::NoResult { reason } => reason,
            other => panic!("{other:?}"),
        }
    }

    /// The run was asked about its last command, which changed `files`.
    fn names(&self, run: &str, files: &[&str]) -> CommandResult {
        let result = self.commands(run).pop().unwrap().result;
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        let count = files.len();
        let changed = (count > 0).then_some(ChangedFiles { files, count });
        assert_eq!(result.changed_files, changed);
        result
    }

    /// The command of a run, claimed and noted as by [`Executor::begin_command`].
    fn job(&self, run: &str) -> (Job, Commanding) {
        let me = self.executor.runtime.owner().clone();
        let db = self.db();
        let action = store::pending_actions(&db, run).unwrap().remove(0);
        store::claim_action(&db, run, &action.id, &me).unwrap();
        let noted = db.note_workflow_command(run, &action.id, &me.to_string(), None);
        assert!(noted.unwrap());
        let loaded = store::load(&db, run).unwrap();
        let Some(Step::Command(step)) = loaded.workflow.definition().steps.get(&action.step) else {
            panic!("no command: {action:?}");
        };
        let place = self.executor.place(&db, run).unwrap().unwrap();
        let here = (self.executor.runtime).commanding((run, &action.id), "w1");
        (Job::new(run, &action, step, place), here)
    }

    pub(super) fn set_trust(&self, trust: CodeTrust) {
        if trust.is_trusted() {
            crate::code_trust::clear_marker(&self.worktree()).unwrap();
        }
        self.db().set_workspace_code_trust("w1", trust).unwrap();
    }

    pub(super) fn claimed_by(&self, owner: &str) {
        let sql = format!("UPDATE workflow_actions SET claimed_by = '{owner}'");
        self.db().execute_batch(&sql).unwrap();
    }

    pub(super) async fn chat_turn(&self) -> Result<(), TurnRefused> {
        let live = self.host.live_sessions();
        let turns = self.executor.turns();
        turns.begin(&self.path, &self.chat, live).await.map(drop)
    }

    /// What a command looks like in the database whose app is gone.
    fn left(&self, run: &str, started: &StartedCommand) -> String {
        let me = self.executor.runtime.owner().clone();
        let db = self.db();
        let action = store::pending_actions(&db, run).unwrap().remove(0);
        store::claim_action(&db, run, &action.id, &me).unwrap();
        assert!(
            db.note_workflow_command(run, &action.id, &me.to_string(), None)
                .unwrap()
        );
        let started = serde_json::to_string(started).unwrap();
        assert!(
            db.note_workflow_command_process(run, &action.id, &started)
                .unwrap()
        );
        action.id
    }
}

/// A process of its own session that only ends when it is killed here.
struct Leftover(std::process::Child, StartedCommand);

impl Leftover {
    fn new() -> Self {
        let mut cmd = crate::process::std_command("perl");
        cmd.args(["-e", "use POSIX; POSIX::setsid(); sleep 300"]);
        let child = cmd.spawn().unwrap();
        let started = StartedCommand {
            pid: child.id(),
            start_id: process_tree::start_id(child.id()),
            boot_id: process_tree::boot_id(),
            program: "perl".into(),
        };
        Self(child, started)
    }

    fn runs(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Leftover {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ----- rounds -----

/// The command fails, a bot fixes what it says, and it runs again on the new
/// commit. The owner sees both rounds.
#[tokio::test]
async fn a_bot_fixes_what_a_command_found_and_it_runs_again() {
    let f = Fixture::with_script(
        "echo x >> \"$T/began\"\necho \"got <$1> $(cat app.txt)\"\ngrep -q good app.txt || exit 3\n",
    );
    let mut steps = steps();
    steps["checks"]["run"] = json!(["./check.sh", "one arg"]);
    let run = f.start(&workflow("build", steps), &cast()).await;
    f.write_file("app.txt", "bad\n");
    f.reports(&run, "builder", &worked("completed")).await;
    let first = f.head_sha();
    f.executor.drive(Some(&run)).await;
    until("the fix", || f.agents(&run).len() == 2).await;
    f.is_sent(&run, "builder").await;

    let prompt = f.last_send().1;
    for part in [
        "### Failed command",
        "./check.sh one arg",
        "exit code 3",
        "got <one arg> bad",
        "the output of a program",
    ] {
        assert!(prompt.contains(part), "{part:?} is missing: {prompt}");
    }
    f.write_file("app.txt", "good\n");
    f.reports(&run, "builder", &worked("completed")).await;
    f.executor.drive(Some(&run)).await;
    until("the review", || f.sends().len() == 4).await;

    let second = f.head_sha();
    assert_ne!(first, second);
    assert_eq!(f.note("began"), "x\nx\n");
    let rounds = f.commands(&run);
    let seen: Vec<_> = rounds
        .iter()
        .map(|c| (c.result.outcome.clone(), c.result.output.text.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            (Outcome::Failed { exit_code: 3 }, "got <one arg> bad\n"),
            (Outcome::Passed, "got <one arg> good\n"),
        ]
    );
    let commits: Vec<_> = (f.shown(&run).history.into_iter())
        .filter(|v| v.step == "checks")
        .map(|v| (v.round, v.commit.unwrap()))
        .collect();
    assert_eq!(commits, [(1, first), (2, second)]);
}

#[tokio::test]
async fn what_is_shown_is_cut_and_the_rest_can_be_read() {
    let f =
        Fixture::with_script("i=0\nwhile [ $i -lt 2500 ]; do echo 123456789; i=$((i+1)); done\n");
    let run = f.start(&only(check("done")), &cast()).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    let shown = f.commands(&run).remove(0);
    assert!(shown.more_output);
    assert_eq!(shown.result.output.text.len(), 16 * 1024);
    assert_eq!(shown.result.output.dropped_bytes, 25_000 - 16 * 1024);
    let all = command_output(&f.db(), &run, &shown.action_id).unwrap();
    let all = all.unwrap();
    assert_eq!((all.text.len(), all.dropped_bytes), (25_000, 0));
    assert!(all.text.ends_with(&shown.result.output.text));
    assert!(
        command_output(&f.db(), &run, "1/other/run/1")
            .unwrap()
            .is_none()
    );
}

// ----- the workspace's turn -----

#[tokio::test]
async fn nobody_else_works_while_a_command_runs() {
    let f = Fixture::with_script(WAITS);
    add_writer(&f.db(), "writer");
    let (run, _) = f.at_command().await;
    let refused = f.chat_turn().await.unwrap_err();
    assert_eq!(refused, TurnRefused::Command { step: "act".into() });
    assert!(refused.to_string().starts_with("workspace_busy:"));
    let editor = recorded_editor(&f.db(), "w1").unwrap().unwrap();
    assert_eq!(
        (editor.kind, editor.run_id),
        (EditorKind::Command, run.clone())
    );
    let bot = f.saved(&["writer"]).await;
    f.executor.drive(Some(&bot)).await;
    assert_eq!(f.sends().len(), 0);

    // Whoever looks at it meanwhile does not begin it again.
    let many = (0..5).map(|_| f.executor.drive(None));
    futures::future::join_all(many).await;
    f.go();
    f.is_over(&run).await;
    assert_eq!(f.began().len(), 1);
    until("the turn", || {
        recorded_editor(&f.db(), "w1").unwrap().is_none()
    })
    .await;
    f.executor.settle_turns(Utc::now()).await;
    assert_eq!(f.sends().len(), 1);
}

#[tokio::test]
async fn a_command_waits_for_whoever_works_and_a_quit_meanwhile_costs_nothing() {
    let mut f = Fixture::with_script("echo $$ >> \"$T/began\"\n");
    f.host.set_live(
        &f.chat,
        crate::agent_host::SessionLiveness {
            busy: true,
            ..Default::default()
        },
    );
    let run = f.start(&only(check("done")), &cast()).await;
    f.executor.drive(Some(&run)).await;
    let waits = f.db().get_workflow_run(&run).unwrap().unwrap().waiting_for;
    assert_eq!(waits, Some(format!("chat:{}", f.chat)));
    assert_eq!(f.began(), [0; 0]);

    // It had not begun, so the owner is not asked.
    f.restart();
    f.open_app().await;
    f.is_over(&run).await;
    assert_eq!(f.began().len(), 1);
    assert_eq!(f.commands(&run)[0].result.outcome, Outcome::Passed);
}

/// A bot of a run that began later does not go first.
#[tokio::test]
async fn a_waiting_command_keeps_its_place() {
    let f = Fixture::with_script("echo $$ >> \"$T/began\"\n");
    add_writer(&f.db(), "writer");
    f.host.set_live(
        &f.chat,
        crate::agent_host::SessionLiveness {
            busy: true,
            ..Default::default()
        },
    );
    let run = f.start(&only(check("done")), &cast()).await;
    f.executor.drive(Some(&run)).await;
    f.host.set_idle(&f.chat);
    let bot = f.saved(&["writer"]).await;
    f.executor.drive(Some(&bot)).await;
    assert_eq!(f.sends().len(), 0);
    f.executor.settle_turns(Utc::now()).await;
    f.is_over(&run).await;
    until("the turn", || {
        recorded_editor(&f.db(), "w1").unwrap().is_none()
    })
    .await;
    f.executor.settle_turns(Utc::now()).await;
    assert_eq!(f.sends().len(), 1);
}

// ----- after a crash -----

/// Once, whatever the app finds: what is left is stopped, and the owner asked.
#[tokio::test]
async fn a_command_a_crash_cut_off_is_stopped_and_not_repeated() {
    let mut f = Fixture::with_script("echo $$ >> \"$T/began\"\n");
    let run = f.start(&only(check("done")), &cast()).await;
    let mut process = Leftover::new();
    f.left(&run, &process.1);
    f.restart();
    f.open_app().await;
    assert_eq!(f.asks(&run).await, failed("interrupted"));
    assert!(!process.runs());
    assert_eq!(f.began(), [0; 0]);
    f.chat_turn().await.unwrap();

    // Only their answer runs it.
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(f.began().len(), 1);
}

#[tokio::test]
async fn another_process_with_the_same_id_is_left_alone() {
    let mut f = Fixture::with_script("true\n");
    let run = f.start(&only(check("done")), &cast()).await;
    let mut process = Leftover::new();
    let started = StartedCommand {
        start_id: Some("1".into()),
        ..process.1.clone()
    };
    f.left(&run, &started);
    f.restart();
    f.open_app().await;
    f.asks(&run).await;
    assert!(process.runs());
}

/// Nobody can tell whether it is the command, so the owner is told so.
#[tokio::test]
async fn a_process_nobody_can_name_asks_the_owner() {
    let mut f = Fixture::with_script("true\n");
    let run = f.start(&only(check("done")), &cast()).await;
    let mut process = Leftover::new();
    let started = StartedCommand {
        start_id: None,
        ..process.1.clone()
    };
    f.left(&run, &started);
    f.restart();
    f.open_app().await;
    assert_eq!(f.asks(&run).await, failed("interrupted: may_still_run"));
    assert!(process.runs());
}

/// What a crash leaves is the real process, and a result that was saved is
/// used.
#[tokio::test]
async fn the_process_is_saved_before_its_result_and_the_result_is_used() {
    let mut f = Fixture::with_script(WAITS);
    let (run, pid) = f.at_command().await;
    let saved = f.db().workflow_commands_at_work().unwrap().remove(0);
    assert_eq!(saved.boot_id, process_tree::boot_id());
    let started: StartedCommand = serde_json::from_value(saved.started.unwrap()).unwrap();
    assert_eq!(started.pid, pid);
    assert_eq!(started.start_id, process_tree::start_id(pid));
    f.go();
    f.is_over(&run).await;
    f.restart();
    f.open_app().await;
    assert_eq!(f.began().len(), 1);
    assert_eq!(f.commands(&run)[0].result.outcome, Outcome::Passed);
}

// ----- stopping -----

/// The stop returns when the command and its child are gone, and until then
/// nobody else gets the workspace.
#[tokio::test]
async fn stopping_the_run_ends_the_command_and_what_it_started() {
    let f = Fixture::with_script(&format!(
        "(trap '' TERM HUP INT; while [ -d \"$T\" ]; do sleep 0.05; done) &\necho $! > \"$T/child\"\n{STUBBORN}"
    ));
    let (run, pid) = f.at_command().await;
    let child: u32 = f.note("child").trim().parse().unwrap();
    let stopping = tokio::spawn({
        let (executor, run) = (f.executor.clone(), run.clone());
        async move { executor.stop_run(&run).await.unwrap() }
    });
    until("the stop", || f.status(&run) == R::Stopped).await;
    assert!(is_running(pid));
    let refused = f.chat_turn().await;
    assert!(
        matches!(refused, Err(TurnRefused::Command { .. })),
        "{refused:?}"
    );
    let closed = f.executor.turns();
    let closed = closed.close_if_idle(&f.path, "w1", async { Ok(()) }).await;
    assert_eq!(closed.unwrap_err(), InUse::Run(run.clone()));
    stopping.await.unwrap();
    assert!(!is_running(pid) && !is_running(child));
    f.chat_turn().await.unwrap();
    assert_eq!(f.began().len(), 1);
}

/// A run that ended while its app was gone, and one whose process could not be
/// stopped: the next pass frees the workspace.
#[tokio::test]
async fn a_command_that_outlived_its_run_keeps_the_workspace_until_it_is_gone() {
    let mut f = Fixture::with_script("true\n");
    let run = f.start(&only(check("done")), &cast()).await;
    let mut process = Leftover::new();
    let action = f.left(&run, &process.1);
    f.db()
        .note_workflow_command_left(&run, &action, None)
        .unwrap();
    f.executor.apply(&run, &Event::Stop, None).unwrap();
    // Whoever began it is gone, and nobody has looked yet.
    f.restart();
    let refused = f.chat_turn().await;
    assert!(
        matches!(refused, Err(TurnRefused::Command { .. })),
        "{refused:?}"
    );
    assert!(process.runs());
    f.executor.tick(Utc::now()).await.unwrap();
    assert!(!process.runs());
    f.chat_turn().await.unwrap();
}

/// Another Claudette on the same database looks after its own.
#[tokio::test]
async fn a_command_of_another_app_that_runs_is_left_to_it() {
    let f = Fixture::with_script("true\n");
    let run = f.start(&only(check("done")), &cast()).await;
    let mut process = Leftover::new();
    f.left(&run, &process.1);
    let other = store::ClaimOwner::new();
    f.claimed_by(&other.to_string());
    f.executor.apply(&run, &Event::Stop, None).unwrap();
    f.executor.tick(Utc::now()).await.unwrap();
    assert!(process.runs());
    assert!(f.chat_turn().await.is_err());
    f.claimed_by(DEAD_OWNER);
    f.executor.tick(Utc::now()).await.unwrap();
    assert!(!process.runs());
}

/// Its process could not be saved, so nobody can look for it. It did not
/// survive a restart of the machine, though.
#[tokio::test]
async fn what_nobody_can_look_for_is_gone_after_a_reboot() {
    let f = Fixture::with_script("true\n");
    let run = f.start(&only(check("done")), &cast()).await;
    let me = f.executor.runtime.owner().clone();
    let action = store::pending_actions(&f.db(), &run).unwrap().remove(0);
    store::claim_action(&f.db(), &run, &action.id, &me).unwrap();
    let (db, boot) = (f.db(), process_tree::boot_id().unwrap());
    let noted = db.note_workflow_command(&run, &action.id, &me.to_string(), Some(&boot));
    assert!(noted.unwrap());
    db.note_workflow_command_left(&run, &action.id, None)
        .unwrap();
    f.executor.apply(&run, &Event::Stop, None).unwrap();
    let left = db.workflow_commands_at_work().unwrap().remove(0);
    assert!(left.left && left.started.is_none() && left.closed);
    f.executor.tick(Utc::now()).await.unwrap();
    assert!(f.chat_turn().await.is_err());

    db.execute_batch(
        "UPDATE workflow_actions
         SET extra_json = json_set(extra_json, '$.command.boot_id', 'another')
         WHERE kind = 'run_command'",
    )
    .unwrap();
    f.executor.tick(Utc::now()).await.unwrap();
    f.chat_turn().await.unwrap();
}

/// Saving it again is the last chance to know it later.
#[tokio::test]
async fn a_process_that_is_left_keeps_what_is_known_of_it() {
    let f = Fixture::with_script("true\n");
    let run = f.start(&only(check("done")), &cast()).await;
    let (job, _here) = f.job(&run);
    let started = || {
        let left = f.db().workflow_commands_at_work().unwrap().remove(0);
        left.started.map(|started| started["pid"].clone())
    };
    for (process, expected) in [(Some(r#"{"pid": 7}"#), 7), (None, 7)] {
        (f.db())
            .note_workflow_command_left(&run, &job.action.id, process)
            .unwrap();
        assert_eq!(started(), Some(json!(expected)));
    }
}

/// Listed while another pass had its claim, which gave it back: nothing was
/// begun, so there is nothing to ask.
#[tokio::test]
async fn an_action_that_was_given_back_meanwhile_is_not_interrupted() {
    let f = Fixture::with_script("echo $$ >> \"$T/began\"\n");
    let run = f.start(&only(check("done")), &cast()).await;
    let me = f.executor.runtime.owner().clone();
    let action = store::pending_actions(&f.db(), &run).unwrap().remove(0);
    store::claim_action(&f.db(), &run, &action.id, &me).unwrap();
    let stale = store::open_actions(&f.db()).unwrap().remove(0);
    assert!(stale.claimed);
    f.db()
        .unclaim_workflow_command(&run, &action.id, &me.to_string())
        .unwrap();
    f.executor.try_carry_out(stale, None).await.unwrap();
    assert!(matches!(f.position(&run), Position::Working { .. }));
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(f.began().len(), 1);
}

/// Seen to run after every try to stop it, and nothing proves now that it is
/// the same one: still not free.
#[tokio::test]
async fn what_could_not_be_stopped_is_not_forgotten() {
    let f = Fixture::with_script("true\n");
    let run = f.start(&only(check("done")), &cast()).await;
    let process = Leftover::new();
    let started = StartedCommand {
        start_id: None,
        ..process.1.clone()
    };
    let action = f.left(&run, &started);
    f.db()
        .note_workflow_command_left(&run, &action, None)
        .unwrap();
    f.executor.apply(&run, &Event::Stop, None).unwrap();
    f.executor.tick(Utc::now()).await.unwrap();
    assert!(f.chat_turn().await.is_err());
    drop(process);
    f.executor.tick(Utc::now()).await.unwrap();
    f.chat_turn().await.unwrap();
}

/// It does not hang on a command that does not listen, leaves nothing behind,
/// and the next launch asks.
#[tokio::test]
async fn a_quit_ends_the_command_and_the_next_launch_asks() {
    let mut f = Fixture::with_script(STUBBORN);
    let (run, pid) = f.at_command().await;
    f.env.closing.store(true, Ordering::SeqCst);
    f.executor.turns().close();
    let quit = f.executor.end_commands_to_quit();
    let quit = tokio::time::timeout(Duration::from_secs(30), quit);
    quit.await.expect("the quit hangs");
    assert!(!is_running(pid));
    assert_eq!(f.status(&run), R::Running);

    f.restart();
    f.open_app().await;
    assert_eq!(f.asks(&run).await, failed("interrupted"));
    assert_eq!(f.began().len(), 1);
}

#[tokio::test]
async fn a_quit_before_the_start_begins_it_at_the_next_launch() {
    let mut f = Fixture::with_script("echo $$ >> \"$T/began\"\n");
    let env = f.env.clone();
    *f.env.on_command_env.lock().unwrap() = Some(Box::new(move || {
        env.closing.store(true, Ordering::SeqCst);
    }));
    // Otherwise it is started before anybody looks.
    f.env.slow_command_env.store(true, Ordering::SeqCst);
    let run = f.start(&only(check("done")), &cast()).await;
    f.executor.drive(Some(&run)).await;
    f.executor.end_commands_to_quit().await;
    assert_eq!(f.began(), [0; 0]);
    f.env.slow_command_env.store(false, Ordering::SeqCst);
    f.restart();
    f.open_app().await;
    f.is_over(&run).await;
    assert_eq!(f.began().len(), 1);
}

#[tokio::test]
async fn a_workspace_that_is_deleted_waits_for_its_command() {
    let f = Fixture::with_script(STUBBORN);
    let (_, pid) = f.at_command().await;
    f.executor.settle_workspace_runs("w1").unwrap();
    f.db().delete_workspace("w1").unwrap();
    f.executor.wait_for_commands("w1").await;
    assert!(!is_running(pid));
}

// ----- what may run -----

/// Trust is the owner's to take back at any time: before the step, while the
/// environment is made, and while the command runs.
#[tokio::test]
async fn a_command_only_runs_while_the_workspace_is_trusted() {
    let f = Fixture::with_script(WAITS);
    let run = f.start(&only(check("done")), &cast()).await;
    f.set_trust(CodeTrust::Untrusted);
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, failed("workspace_not_trusted"));
    assert_eq!(f.no_result(&run), NoResult::NotTrusted);

    f.set_trust(CodeTrust::Trusted);
    let path = f.path.clone();
    *f.env.on_command_env.lock().unwrap() = Some(Box::new(move || {
        let db = Database::open(&path).unwrap();
        db.set_workspace_code_trust("w1", CodeTrust::Untrusted)
            .unwrap();
    }));
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, failed("workspace_not_trusted"));
    assert_eq!(f.began(), [0; 0]);

    f.set_trust(CodeTrust::Trusted);
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    until("the command", || f.note("began").ends_with('\n')).await;
    let pid = f.began()[0];
    f.set_trust(CodeTrust::Untrusted);
    assert_eq!(f.asks(&run).await, failed("workspace_not_trusted"));
    assert!(!is_running(pid));
}

/// The last look is right before the start, and sees what only the database
/// knows: here nobody has put the marker into the worktree yet.
#[tokio::test]
async fn trust_is_read_again_right_before_the_start() {
    let f = Fixture::with_script("echo $$ >> \"$T/began\"\n");
    let run = f.start(&only(check("done")), &cast()).await;
    let (job, here) = f.job(&run);
    let Ok(ready) = f.executor.ready(&job).await else {
        panic!("not ready");
    };
    f.db()
        .execute_batch("UPDATE workspaces SET code_trust = 'untrusted'")
        .unwrap();
    assert!(crate::code_trust::trust_at(&f.worktree()).is_trusted());
    let started = f
        .executor
        .start_command(&job, &ready, &here, std::future::pending());
    let refused = started.await.err().map(|e| e.reason);
    assert_eq!(refused, Some(NoResult::NotTrusted));
    assert_eq!(f.began(), [0; 0]);
}

/// What runs is what the owner approved at the start, or typed there. Their
/// workflow file can change a moment later.
#[tokio::test]
async fn the_command_that_runs_is_the_one_the_run_began_with() {
    use crate::workflow::catalog::{self, Expected};
    let replaced = vec!["./check.sh".to_string(), "typed".into()];
    for (typed, ran) in [(None, "approved\n"), (Some(replaced), "typed\n")] {
        let f = Fixture::ready();
        f.script("check.sh", "echo \"$1\" >> \"$T/ran\"\n");
        f.git(&["add", "."]);
        f.git(&["commit", "-m", "a check"]);
        let steps = |arg: &str| {
            let done = json!({"type": "end", "stage": "done"});
            let act = json!({"type": "command", "stage": "in_flight", "needs_approval": false,
                             "run": ["./check.sh", arg], "on": {"passed": "done", "failed": "done"}});
            json!({"act": act, "done": done})
        };
        let mut start = f.typed("act", steps("approved"));
        start.commands = BTreeMap::from_iter(typed.map(|run| ("act".to_string(), run)));
        let run = f.started(start).await;
        let edited = serde_json::from_value(json!({
            "version": 1, "id": "ship", "title": "Ship it", "start": "act", "steps": steps("edited"),
        }));
        catalog::save(&f.db(), "ship", Expected::Anything, &edited.unwrap()).unwrap();
        f.executor.drive(Some(&run)).await;
        f.is_over(&run).await;
        assert_eq!(f.note("ran"), ran);
    }
}

/// The same for a file in the worktree, which anybody who edits files there
/// can change between the approval and the step.
#[tokio::test]
async fn editing_a_repositorys_workflow_file_changes_no_run() {
    use crate::workflow::approval;
    use crate::workflow::catalog::{self, REPO_WORKFLOWS_DIR};
    let f = Fixture::ready();
    f.script("check.sh", "echo \"$1\" >> \"$T/ran\"\n");
    f.git(&["add", "."]);
    f.git(&["commit", "-m", "a check"]);
    std::fs::create_dir_all(f.worktree().join(REPO_WORKFLOWS_DIR)).unwrap();
    let file = |arg: &str| {
        let text = json!({
            "version": 1, "id": "theirs", "title": "Check", "start": "act",
            "steps": {
                "act": {"type": "command", "stage": "in_flight", "needs_approval": false,
                        "run": ["./check.sh", arg], "on": {"passed": "done", "failed": "done"}},
                "done": {"type": "end", "stage": "done"},
            },
        });
        let name = format!("{REPO_WORKFLOWS_DIR}/theirs.json");
        f.write_file(&name, &text.to_string());
    };
    file("approved");
    let source = WorkflowSource::Repository;
    let shown = approval::shown(&f.db(), source, Some("r1"), "theirs").unwrap();
    approval::approve(&f.db(), source, Some("r1"), "theirs", &shown.fingerprint).unwrap();
    let listed = catalog::get_from(&f.db(), Some("r1"), source, "theirs").unwrap();
    let start = crate::workflow::executor::preflight::StartWorkflow {
        workspace_id: "w1".into(),
        chat_session_id: Some(f.chat.clone()),
        chat_message_id: None,
        source,
        workflow_id: "theirs".into(),
        shown_revision: listed.shown_revision.unwrap(),
        request: None,
        quote: None,
        commands: BTreeMap::new(),
    };
    let run = f.started(start).await;
    file("edited");
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(f.note("ran"), "approved\n");
}

/// The action says what to run, and the run's own workflow has the last word.
#[tokio::test]
async fn a_command_that_is_not_its_steps_does_not_run() {
    let f = Fixture::with_script("echo $$ >> \"$T/began\"\n");
    let run = f.start(&only(check("done")), &cast()).await;
    f.db()
        .execute_batch(
            "UPDATE workflow_actions
             SET action_json = replace(action_json, 'one arg', 'other') WHERE kind = 'run_command'",
        )
        .unwrap();
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, failed("command_changed"));
    assert_eq!(f.began(), [0; 0]);
}

// ----- what its end means -----

#[tokio::test]
async fn a_command_that_changes_tracked_files_has_no_result() {
    let f = Fixture::with_script("echo more >> app.txt\necho new > new.txt\necho done\n");
    // Changed before, which is no reason to refuse.
    f.write_file(".gitignore", "ignored\nother\n");
    let run = f.start(&only(check("done")), &cast()).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, failed("no_result: changed_files"));
    assert_eq!(f.no_result(&run), NoResult::ChangedFiles);
    f.names(&run, &["app.txt"]);
    assert_eq!(f.commands(&run)[0].result.output.text, "done\n");
    let state = store::load(&f.db(), &run).unwrap().state;
    assert!(state.evidence.is_empty());
}

/// Its result says nothing about the new commit, so it runs again on that.
#[tokio::test]
async fn a_commit_during_the_command_makes_it_run_again() {
    let f = Fixture::with_script(WAITS);
    let (run, _) = f.at_command().await;
    f.write_file("app.txt", "two\n");
    f.git(&["commit", "-am", "somebody else's"]);
    f.go();
    f.is_over(&run).await;
    assert_eq!(f.began().len(), 2);
    let visits = f.shown(&run).history;
    let at_it: Vec<_> = (visits.iter().filter(|v| v.step == "act"))
        .map(|v| (v.status, v.commit.clone().unwrap()))
        .collect();
    let head = f.head_sha();
    assert_eq!(
        at_it,
        [
            (StepStatus::Replaced, head.clone()),
            (StepStatus::Done, head)
        ]
    );
}

/// A commit made while it waited is noticed before it starts.
#[tokio::test]
async fn a_command_starts_on_the_commit_the_run_knows() {
    let f = Fixture::with_script("echo $$ >> \"$T/began\"\n");
    let run = f.start(&only(check("done")), &cast()).await;
    f.write_file("app.txt", "two\n");
    f.git(&["commit", "-am", "somebody else's"]);
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(f.began().len(), 1);
    let evidence = store::load(&f.db(), &run).unwrap().state.evidence;
    assert_eq!(evidence["act"].commit, Some(f.head_sha()));
}

/// Nix can name secrets in what it says. The owner reads it, and nothing a bot
/// is told has it.
#[tokio::test]
async fn why_a_command_did_not_start_is_told_to_the_owner_only() {
    let f = Fixture::with_script("grep -q good app.txt\n");
    let mut steps = steps();
    steps["checks"]["run"] = json!(["./check.sh"]);
    let run = f.start(&workflow("build", steps), &cast()).await;
    f.write_file("app.txt", "bad\n");
    f.reports(&run, "builder", &worked("completed")).await;
    let action = store::pending_actions(&f.db(), &run).unwrap().remove(0);
    let me = f.executor.runtime.owner().clone();
    store::claim_action(&f.db(), &run, &action.id, &me).unwrap();
    let error = "error: access-tokens = github.com=ghp_secret";
    let why = NoResult::CouldNotStart {
        error: error.into(),
    };
    f.executor.no_result(&run, &action.id, why.clone()).unwrap();
    assert_eq!(f.asks(&run).await, failed("no_result: could_not_start"));
    assert_eq!(f.no_result(&run), why);

    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    f.is_sent(&run, "builder").await;
    until("the fix", || f.sends().len() == 2).await;
    assert!(f.last_send().1.contains("### Failed command"));
    for (_, prompt, _) in f.sends() {
        assert!(!prompt.contains("ghp_secret"), "{prompt}");
    }
    let stored = store::load(&f.db(), &run).unwrap();
    let state = serde_json::to_string(&stored.state).unwrap();
    let events = format!("{:?}", store::events(&f.db(), &run).unwrap());
    assert!(!state.contains("ghp_secret") && !events.contains("ghp_secret"));
}

// ----- what it left changed -----

/// Changes `app.txt` the first time it runs, and waits.
const FORMATS_ONCE: &str = "[ -e \"$T/once\" ] || echo more >> app.txt\n: > \"$T/once\"\n";

/// The repeat would begin with the file as the first command left it, and pass.
#[tokio::test]
async fn a_commit_during_the_command_hides_no_other_change() {
    let f = Fixture::with_script(&format!("{FORMATS_ONCE}{WAITS}"));
    let (run, _) = f.at_command().await;
    f.write_file("other.txt", "two\n");
    f.git(&["add", "other.txt"]);
    f.git(&["commit", "-m", "somebody else's"]);
    f.go();
    assert_eq!(f.asks(&run).await, failed("no_result: changed_files"));
    f.names(&run, &["app.txt"]);
    assert_eq!(f.began().len(), 1);

    // They know now, so it can run on what is there.
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(f.names(&run, &[]).outcome, Outcome::Passed);
}

/// The commit was noticed first, so the action closed before the command ended
/// and nobody compared. The next command is compared with what the first was.
#[tokio::test]
async fn what_a_withdrawn_command_changed_is_named_by_the_next() {
    let f = Fixture::with_script(&format!("{FORMATS_ONCE}{WAITS}"));
    let (run, _) = f.at_command().await;
    f.write_file("other.txt", "two\n");
    f.git(&["add", "other.txt"]);
    f.git(&["commit", "-m", "somebody else's"]);
    let commit = Some(f.head_sha());
    f.executor
        .apply(&run, &Event::CommitChanged { commit }, None)
        .unwrap();
    f.executor.drive(Some(&run)).await;
    until("the repeat", || {
        f.note("began").ends_with('\n') && f.began().len() == 2
    })
    .await;
    f.go();
    assert_eq!(f.asks(&run).await, failed("no_result: changed_files"));
    f.names(&run, &["app.txt"]);
}

/// The first command saw a clean file, and the next one passed because of a
/// change that it took back. Then its end looks like what the first saw.
#[tokio::test]
async fn a_change_that_a_command_found_and_took_back_is_named() {
    let f = Fixture::with_script(&format!("{WAITS}git checkout -q -- app.txt\n"));
    let (run, _) = f.at_command().await;
    f.write_file("other.txt", "two\n");
    f.git(&["add", "other.txt"]);
    f.git(&["commit", "-m", "somebody else's"]);
    f.write_file("app.txt", "makes it pass\n");
    let commit = Some(f.head_sha());
    f.executor
        .apply(&run, &Event::CommitChanged { commit }, None)
        .unwrap();
    f.executor.drive(Some(&run)).await;
    until("the repeat", || {
        f.note("began").ends_with('\n') && f.began().len() == 2
    })
    .await;
    f.go();
    assert_eq!(f.asks(&run).await, failed("no_result: changed_files"));
    f.names(&run, &["app.txt"]);
    assert_eq!(f.git(&["status", "--porcelain"]), "");
}

/// Making the environment can enter a devshell, whose hook is code too.
#[tokio::test]
async fn what_changes_while_the_environment_is_made_counts() {
    let f = Fixture::with_script("echo $$ >> \"$T/began\"\n");
    let app = f.worktree().join("app.txt");
    *f.env.on_command_env.lock().unwrap() =
        Some(Box::new(move || std::fs::write(app, "hook\n").unwrap()));
    let run = f.start(&only(check("done")), &cast()).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, failed("no_result: changed_files"));
    f.names(&run, &["app.txt"]);

    let f = Fixture::with_script("echo $$ >> \"$T/began\"\n");
    let repo = f.worktree();
    *f.env.on_command_env.lock().unwrap() = Some(Box::new(move || {
        std::fs::write(repo.join("app.txt"), "two\n").unwrap();
        git(&repo, &["commit", "-am", "somebody else's"]);
    }));
    let run = f.start(&only(check("done")), &cast()).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(f.began().len(), 1);
    let evidence = store::load(&f.db(), &run).unwrap().state.evidence;
    assert_eq!(evidence["act"].commit, Some(f.head_sha()));
}

/// What the providers started is not known here, so the workspace is not free
/// before they are done.
#[tokio::test]
async fn a_stop_or_lost_trust_waits_for_the_environment() {
    for stop in [true, false] {
        let f = Fixture::with_script("echo $$ >> \"$T/began\"\n");
        f.env.slow_command_env.store(true, Ordering::SeqCst);
        let run = f.start(&only(check("done")), &cast()).await;
        f.executor.drive(Some(&run)).await;
        match stop {
            true => drop(f.executor.apply(&run, &Event::Stop, None).unwrap()),
            false => f.set_trust(CodeTrust::Untrusted),
        }
        let free = async || {
            while recorded_editor(&f.db(), "w1").unwrap().is_some() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        // A slow machine can only make this miss a mistake.
        let early = tokio::time::timeout(Duration::from_secs(3), free()).await;
        assert!(early.is_err(), "free while the providers work, {stop}");
        f.env.slow_command_env.store(false, Ordering::SeqCst);
        let freed = tokio::time::timeout(Duration::from_secs(60), free()).await;
        freed.expect("the workspace gets free");
        if !stop {
            assert_eq!(f.asks(&run).await, failed("workspace_not_trusted"));
        }
        assert_eq!(f.began(), [0; 0]);
    }
}

/// A bot or a write step after the repeat would work with the change, or
/// commit it.
#[tokio::test]
async fn a_command_that_ran_out_of_time_names_what_it_changed() {
    let f = Fixture::with_script(&format!("{FORMATS_ONCE}{WAITS}"));
    let run = f.start(&only(check("done")), &cast()).await;
    let (mut job, here) = f.job(&run);
    job.limits.timeout = Duration::from_secs(3);
    let limited = f.executor.run_command(&job, &here);
    let limited = tokio::time::timeout(Duration::from_secs(60), limited).await;
    limited.expect("the limit counts").unwrap();
    drop(here);
    assert_eq!(f.asks(&run).await, failed("no_result: timed_out"));
    let result = f.names(&run, &["app.txt"]);
    let reason = NoResult::TimedOut { after_seconds: 3 };
    assert_eq!(result.outcome, Outcome::NoResult { reason });
    assert!(f.began().iter().all(|pid| !is_running(*pid)));

    f.go();
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(f.names(&run, &[]).outcome, Outcome::Passed);
}

#[tokio::test]
async fn a_killed_command_and_one_a_quit_ended_name_what_they_changed() {
    let f = Fixture::with_script("echo more >> app.txt\nkill -KILL $$\n");
    let run = f.start(&only(check("done")), &cast()).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, failed("no_result: signal"));
    f.names(&run, &["app.txt"]);

    let mut f = Fixture::with_script(&format!("{FORMATS_ONCE}{WAITS}"));
    let (run, _) = f.at_command().await;
    f.env.closing.store(true, Ordering::SeqCst);
    f.executor.turns().close();
    f.executor.end_commands_to_quit().await;
    f.restart();
    f.open_app().await;
    assert_eq!(f.asks(&run).await, failed("interrupted"));
    let result = f.names(&run, &["app.txt"]);
    let reason = NoResult::Interrupted;
    assert_eq!(result.outcome, Outcome::NoResult { reason });
}

/// The same commit, but what is committed next goes elsewhere.
#[tokio::test]
async fn a_command_that_ends_on_another_branch_has_no_result() {
    for (git, to) in [
        ("checkout -q -b other", Some("other")),
        ("checkout -q --detach", None),
    ] {
        let f = Fixture::with_script(&format!("git {git}\n"));
        let run = f.start(&only(check("done")), &cast()).await;
        f.executor.drive(Some(&run)).await;
        assert_eq!(f.asks(&run).await, failed("no_result: changed_branch"));
        let result = f.names(&run, &[]);
        let changed = ChangedBranch {
            from: Some("claudette/ws".into()),
            to: to.map(String::from),
        };
        assert_eq!(result.changed_branch, Some(changed));
    }
}

/// Claudette names a branch after its first prompt, which can take a while.
#[tokio::test]
async fn a_branch_that_gets_another_name_is_the_same() {
    let f = Fixture::with_script(WAITS);
    let (run, _) = f.at_command().await;
    f.git(&["branch", "-m", "claudette/ws", "dark-mode"]);
    f.go();
    f.is_over(&run).await;
    assert_eq!(f.names(&run, &[]).outcome, Outcome::Passed);
}

// ----- what it is started with -----

#[tokio::test]
async fn a_command_gets_the_environment_of_its_workspace() {
    let f = Fixture::with_script("echo \"$OF_A_PROVIDER $CLAUDETTE_WORKSPACE_ID\"\n");
    (f.env.command_env.lock().unwrap().vars)
        .insert("OF_A_PROVIDER".into(), Some("from direnv".into()));
    let run = f.start(&only(check("done")), &cast()).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(f.commands(&run)[0].result.output.text, "from direnv w1\n");
}

/// That the limit of a job ends it is above.
#[tokio::test]
async fn a_command_gets_the_time_limit_of_its_step() {
    for (minutes, expected) in [(Some(7), 7), (None, 30)] {
        let f = Fixture::with_script("true\n");
        let mut step = check("done");
        if let Some(minutes) = minutes {
            step["timeout_minutes"] = json!(minutes);
        }
        let run = f.start(&only(step), &cast()).await;
        let (job, _here) = f.job(&run);
        assert!(matches!(&job.action.kind, ActionKind::RunCommand { run } if *run == job.run));
        assert_eq!(job.limits, Limits::for_step(minutes));
        assert_eq!(job.limits.timeout, Duration::from_secs(expected * 60));
    }
}

/// A file that is locked just then reads as not trusted.
#[tokio::test]
async fn one_failed_look_at_the_trust_stops_no_command() {
    let f = Fixture::with_script("true\n");
    let run = f.start(&only(check("done")), &cast()).await;
    let (job, _here) = f.job(&run);
    let trust = |sql: &'static str| {
        let (path, worktree) = (f.path.clone(), f.worktree());
        Box::new(move || {
            let db = Database::open(&path).unwrap();
            db.execute_batch(sql).unwrap();
            // A look that finds no trust writes it.
            crate::code_trust::clear_marker(&worktree).unwrap();
        }) as Box<dyn FnOnce() + Send>
    };
    let untrusted = "UPDATE workspaces SET code_trust = 'untrusted'";
    let trusted = "UPDATE workspaces SET code_trust = 'trusted'";
    let withdrawn = "UPDATE workflow_actions SET claimed_by = NULL";
    // In the order of its looks, from the last.
    *f.env.on_closing.lock().unwrap() = vec![
        trust(withdrawn),
        trust(untrusted),
        trust(trusted),
        trust(untrusted),
    ];
    let why = f.executor.until_unwanted(&job).await;
    assert!(matches!(why, Unwanted::Withdrawn));
}

// ----- entering a devshell -----

/// A workspace with a devshell whose hook does not end, and does not listen.
/// Its pid is in `began`. Before that it changes `app.txt`, and with `go` it is a
/// devshell like any other.
fn with_slow_devshell() -> Fixture {
    use std::time::SystemTime;
    let f = Fixture::with_script("true\n");
    f.script("check", "echo ran >> \"$T/ran\"\n");
    let enters = "if [ -e \"$T/go\" ]; then\n\
                  while [ \"$1\" != --command ]; do shift; done; shift\n\
                  PATH=\"$PWD:$PATH\" exec \"$@\"\nfi\n";
    f.script("nix", &format!("{enters}echo more >> app.txt\n{STUBBORN}"));
    f.write_file("flake.nix", "");
    f.git(&["add", "."]);
    f.git(&["commit", "-m", "a devshell"]);
    crate::env_provider::FAKE_NIX.set(Some(f.worktree().join("nix")));
    let source = crate::env_provider::ResolvedSource {
        plugin_name: "env-nix-devshell".into(),
        detected: true,
        vars_contributed: 0,
        cached: false,
        evaluated_at: SystemTime::now(),
        error: None,
    };
    f.env.command_env.lock().unwrap().sources.push(source);
    f
}

/// The hook is code of the repository that edits files as it likes.
async fn at_devshell(f: &Fixture) -> (String, u32) {
    // By its name, or nothing is looked up.
    let mut step = check("done");
    step["run"] = json!(["check"]);
    let run = f.start(&only(step), &cast()).await;
    f.executor.drive(Some(&run)).await;
    until("the devshell", || f.note("began").ends_with('\n')).await;
    (run, f.began()[0])
}

#[tokio::test]
async fn a_stop_frees_the_workspace_when_the_devshell_is_gone() {
    let f = with_slow_devshell();
    let (run, pid) = at_devshell(&f).await;
    // A crash would find it.
    until("its process", || {
        let left = f.db().workflow_commands_at_work().unwrap().pop();
        left.and_then(|c| c.started)
            .is_some_and(|started| started["pid"] == json!(pid))
    })
    .await;
    let stopping = tokio::spawn({
        let (executor, run) = (f.executor.clone(), run.clone());
        async move { executor.stop_run(&run).await.unwrap() }
    });
    until("the stop", || f.status(&run) == R::Stopped).await;
    assert!(is_running(pid));
    assert!(f.chat_turn().await.is_err());
    stopping.await.unwrap();
    assert!(!is_running(pid));
    f.chat_turn().await.unwrap();
    assert_eq!(f.note("ran"), "");
}

#[tokio::test]
async fn a_quit_leaves_no_devshell_behind() {
    let mut f = with_slow_devshell();
    let (run, pid) = at_devshell(&f).await;
    f.env.closing.store(true, Ordering::SeqCst);
    f.executor.turns().close();
    let quit = f.executor.end_commands_to_quit();
    let quit = tokio::time::timeout(Duration::from_secs(30), quit);
    quit.await.expect("the quit hangs");
    assert!(!is_running(pid));
    assert_eq!(f.status(&run), R::Running);
    assert_eq!(f.note("ran"), "");

    // The command had not begun, so it does now. What the hook changed is not
    // forgotten.
    f.go();
    f.restart();
    f.open_app().await;
    assert_eq!(f.asks(&run).await, failed("no_result: changed_files"));
    f.names(&run, &["app.txt"]);
    assert_eq!(f.note("ran"), "ran\n");
}
