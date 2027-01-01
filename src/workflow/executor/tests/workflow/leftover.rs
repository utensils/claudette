//! Agents that outlived the app, with real processes: a script in the place of
//! an agent, whose starter is killed.

use std::sync::atomic::AtomicUsize;

use super::action::failed;
use super::*;
use crate::process_tree;
use crate::workflow::agent_process::{self, SendTo};
use crate::workflow::executor::leftover::still_runs;
use crate::workflow::workspace_turn::{
    EditorKind, InUse, TurnRefused, check_recorded, recorded_editor,
};

/// Does not mind that nobody reads what it says, and goes on editing, as its
/// child does. It ends with the temporary folder, or after a minute.
const AGENT: &str = r#"
trap '' PIPE HUP
works() { i=0; while [ -d "$T" ] && [ $i -lt 1200 ]; do echo x; echo x >> "$T/repo/$1"; sleep 0.05; i=$((i+1)); done; }
works child.txt & echo $! > "$T/child"
echo $$ > "$T/agent"
works agent.txt
"#;

fn is_running(pid: u32) -> bool {
    process_tree::running()
        .unwrap()
        .iter()
        .any(|p| p.pid == pid)
}

/// What a crash leaves of an agent and its child.
struct Survivor {
    pid: u32,
    child: u32,
    known: [(u32, Option<String>); 2],
}

impl Survivor {
    /// Started as agents are: with pipes, and in the session of the app.
    fn of(f: &Fixture) -> Self {
        let t = f.dir.path();
        let script = format!("T='{}'\n{AGENT}", t.display());
        std::fs::write(t.join("agent.sh"), script).unwrap();
        for old in ["agent", "child"] {
            let _ = std::fs::remove_file(t.join(old));
        }
        let mut app = crate::process::std_command("sh")
            .args(["-c", "sh \"$0\" & wait"])
            .arg(t.join("agent.sh"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let read = |name: &str| {
            for _ in 0..600 {
                let text = std::fs::read_to_string(t.join(name)).unwrap_or_default();
                if text.ends_with('\n') {
                    return text.trim().parse().unwrap();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("the agent never began");
        };
        let (pid, child) = (read("agent"), read("child"));
        app.kill().unwrap();
        app.wait().unwrap();
        drop(app);
        assert_ne!(process_tree::session_of(pid), Some(pid));
        let known = [pid, child].map(|pid| (pid, process_tree::start_id(pid)));
        Self { pid, child, known }
    }

    fn runs(&self) -> [bool; 2] {
        [is_running(self.pid), is_running(self.child)]
    }

    fn kill(&self, which: usize) {
        let (pid, start) = &self.known[which];
        if start.is_some() && process_tree::start_id(*pid) == *start {
            // SAFETY: kill takes any pid, and this one is ours.
            unsafe { libc::kill(*pid as libc::pid_t, libc::SIGKILL) };
        }
    }
}

impl Drop for Survivor {
    fn drop(&mut self) {
        self.kill(0);
        self.kill(1);
    }
}

const GONE: [bool; 2] = [false, false];
const RUNS: [bool; 2] = [true, true];

impl Fixture {
    /// As if the app had started the process and sent to `agent` in it.
    fn works_in(&self, agent: &WorkflowRunAgent, pid: u32) {
        let process = agent_process::running(pid);
        let runtime = &self.executor.runtime;
        runtime.note_process(&self.path, agent, process).unwrap();
    }

    async fn send(&self, chat: &str, to: SendTo, says: Result<(), &str>) -> Result<(), String> {
        let send = async { says.map_err(String::from) };
        let runtime = &self.executor.runtime;
        runtime.send_to_agent(&self.path, chat, to, send).await
    }

    /// The latest agent of the run at work in a process that outlives the app.
    async fn crashed(&mut self, run: &str) -> Survivor {
        let survivor = Survivor::of(self);
        let agent = self.agents(run).pop().unwrap();
        assert_eq!(agent.status, A::Running);
        self.works_in(&agent, survivor.pid);
        self.restart();
        survivor
    }

    /// The builder at work, and then the app is gone.
    async fn builder_crashed() -> (Self, String, Survivor) {
        let mut f = Self::with_git();
        let run = f.start(&only_build(), &cast()).await;
        let survivor = f.crashed(&run).await;
        (f, run, survivor)
    }

    /// The run goes on before the first look at what was left.
    async fn goes_on(&self, run: &str) {
        let me = self.executor.runtime.owner();
        store::recover_claims(&self.db(), me, ClaimOwner::is_running).unwrap();
        self.executor.drive(Some(run)).await;
    }

    /// The agent's result, without what the run does next.
    async fn gives(&self, agent: &WorkflowRunAgent, report: &Value) {
        let taken = self.executor.submit_report(session(agent), report).await;
        assert_eq!(taken, Ok(()));
    }

    async fn turn_in(&self, session: &str) -> Result<(), TurnRefused> {
        let live = self.host.live_sessions();
        let turns = self.executor.turns();
        turns.begin(&self.path, session, live).await.map(drop)
    }

    fn noted(&self, run: &str) -> Vec<agent_process::AgentProcess> {
        let noted = self.db().noted_workflow_processes(Some(run), None).unwrap();
        noted
            .iter()
            .flat_map(|a| agent_process::read(&a.processes))
            .collect()
    }

    /// Change what is noted of the one process.
    fn change_note(&self, run: &str, key: &str, value: Value) {
        let action = self.agents(run).pop().unwrap().action_id;
        let edit = |noted: &mut Vec<Value>| noted[0][key] = value;
        self.db()
            .edit_workflow_processes(run, &action, edit)
            .unwrap();
    }

    fn cannot_end(&self, yes: bool) {
        let flag = &self.executor.runtime.agents_do_not_end;
        flag.store(yes, Ordering::SeqCst);
    }

    /// How many processes of the survivor run when a bot is sent to.
    fn at_send(&self, survivor: &Survivor) -> Arc<AtomicUsize> {
        let seen = Arc::new(AtomicUsize::new(99));
        let (to, pids) = (seen.clone(), [survivor.pid, survivor.child]);
        *self.env.on_send.lock().unwrap() = Some(Box::new(move || {
            let run = pids.iter().filter(|pid| is_running(**pid)).count();
            to.store(run, Ordering::SeqCst);
        }));
        seen
    }
}

// ----- before anything else happens -----

#[tokio::test]
async fn a_bot_begins_again_only_after_what_is_left_of_it_ended() {
    let (f, run, survivor) = Fixture::builder_crashed().await;
    let seen = f.at_send(&survivor);
    assert_eq!(survivor.runs(), RUNS);
    f.goes_on(&run).await;
    assert_eq!(seen.load(Ordering::SeqCst), 0);
    assert_eq!(f.sends().len(), 1);
    assert_eq!(f.noted(&run), []);
    assert_eq!(f.agent(&run).status, A::Running);
}

/// Bots called from a chat have the same executor.
#[tokio::test]
async fn so_does_a_bot_called_from_a_chat() {
    let mut f = Fixture::with_git();
    add_writer(&f.db(), "writer");
    let (run, _) = f.running(&["writer"]).await;
    let survivor = f.crashed(&run).await;
    let seen = f.at_send(&survivor);
    f.goes_on(&run).await;
    assert_eq!(seen.load(Ordering::SeqCst), 0);
    assert_eq!(f.sends().len(), 1);
}

#[tokio::test]
async fn nothing_is_committed_while_the_agent_still_edits() {
    let mut f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let survivor = Survivor::of(&f);
    let agent = f.agent(&run);
    f.works_in(&agent, survivor.pid);
    f.gives(&agent, &worked("completed")).await;
    let hook = f.worktree().join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let sees = format!(
        "#!/bin/sh\nfor p in {} {}; do kill -0 $p && echo $p; done > .git/seen 2>/dev/null\ntrue\n",
        survivor.pid, survivor.child
    );
    std::fs::write(&hook, sees).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    f.restart();
    f.goes_on(&run).await;
    assert_eq!(f.status(&run), R::Done);
    let seen = std::fs::read_to_string(f.worktree().join(".git/seen")).unwrap();
    assert_eq!(seen, "");
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    assert_eq!(f.sends(), []);
}

/// The builder gave its result and is committed, and its agent goes on.
#[tokio::test]
async fn no_command_runs_beside_an_agent_of_an_earlier_step() {
    let mut f = Fixture::with_git();
    let mut steps = steps();
    steps["checks"]["run"] = json!([
        "sh",
        "-c",
        "kill -0 $(cat ../agent) 2>/dev/null && exit 3; exit 0"
    ]);
    let run = f.start(&workflow("build", steps), &cast()).await;
    let survivor = Survivor::of(&f);
    f.works_in(&f.agent(&run), survivor.pid);
    // Its own files would be changed by now.
    f.write_file(".git/info/exclude", "agent.txt\nchild.txt\n");
    f.reports(&run, "builder", &worked("completed")).await;
    assert!(matches!(f.position(&run), Position::Working { .. }));
    assert_eq!(survivor.runs(), RUNS);
    f.restart();
    f.executor.drive(Some(&run)).await;
    let reviews = || f.agents(&run).len() == 3;
    until("the review after a passed check", reviews).await;
    assert_eq!(survivor.runs(), GONE);
}

// ----- whose turn it is -----

/// From the launch on, for every process that has the database, and also in the
/// bot's own chat.
#[tokio::test]
async fn nobody_begins_in_the_workspace_before_the_agent_ended() {
    let (f, run, survivor) = Fixture::builder_crashed().await;
    let own = session(&f.agent(&run)).to_string();
    let name = process_tree::process_name(survivor.pid).unwrap().unwrap();
    let process = format!("{name} (process {})", survivor.pid);
    for claims_moved in [false, true] {
        if claims_moved {
            // The row of the bot is this app's now, as if it were at work.
            let me = f.executor.runtime.owner();
            store::recover_claims(&f.db(), me, ClaimOwner::is_running).unwrap();
        }
        for chat in [&f.chat, &own] {
            let left = TurnRefused::Left {
                bot: "builder".into(),
                process: process.clone(),
            };
            assert_eq!(f.turn_in(chat).await.unwrap_err(), left);
            assert_eq!(check_recorded(&f.db(), chat), Err(left));
        }
    }
    let elsewhere = f.db().noted_workflow_processes(None, Some("w2")).unwrap();
    assert!(elsewhere.is_empty());
    let editor = recorded_editor(&f.db(), "w1").unwrap().unwrap();
    assert_eq!((editor.kind, editor.run_id), (EditorKind::Bot, run.clone()));

    // Stopping the run ends it as well.
    f.executor.stop_run(&run).await.unwrap();
    assert_eq!(f.status(&run), R::Stopped);
    assert_eq!(survivor.runs(), GONE);
    f.turn_in(&f.chat).await.unwrap();
}

/// Nobody is left to do it but the pass after the launch.
#[tokio::test]
async fn the_agent_of_a_run_that_is_over_is_ended_too() {
    let mut f = Fixture::with_git();
    add_writer(&f.db(), "writer");
    let (run, agents) = f.running(&["writer"]).await;
    let survivor = Survivor::of(&f);
    f.works_in(&agents[0], survivor.pid);
    f.gives(&agents[0], &answer()).await;
    assert_eq!(f.status(&run), R::Done);
    f.restart();
    assert!(f.turn_in(&f.chat).await.is_err());
    let idle = std::future::ready(Ok(()));
    let close = f.executor.turns().close_if_idle(&f.path, "w1", idle);
    assert_eq!(close.await.unwrap_err(), InUse::Run(run.clone()));
    f.env.turns.lock().unwrap().clear();
    f.executor.tick(Utc::now()).await.unwrap();
    assert_eq!(survivor.runs(), GONE);
    assert_eq!(f.noted(&run), []);
    f.turn_in(&f.chat).await.unwrap();
    assert!(f.env.turns.lock().unwrap().contains(&"w1".into()));
}

/// It is ended before it begins again, and until then nobody waits for it.
#[tokio::test]
async fn a_bot_that_only_reads_is_ended_but_holds_nobody_up() {
    let mut f = Fixture::with_git();
    let run = f.start(&workflow("plan", steps()), &cast()).await;
    let survivor = f.crashed(&run).await;
    f.turn_in(&f.chat).await.unwrap();
    assert_eq!(recorded_editor(&f.db(), "w1").unwrap(), None);
    assert_eq!(survivor.runs(), RUNS);
    let seen = f.at_send(&survivor);
    f.goes_on(&run).await;
    assert_eq!(seen.load(Ordering::SeqCst), 0);
    assert_eq!(f.sends().len(), 1);
}

#[tokio::test]
async fn a_bot_that_only_reads_does_not_begin_beside_itself() {
    let mut f = Fixture::with_git();
    let run = f.start(&workflow("plan", steps()), &cast()).await;
    let survivor = f.crashed(&run).await;
    f.cannot_end(true);
    f.goes_on(&run).await;
    let why = f.why(&run);
    assert!(no_answer(&why, reason::STILL_RUNNING), "{why:?}");
    assert_eq!(f.sends(), []);
    f.turn_in(&f.chat).await.unwrap();
    assert_eq!(survivor.runs(), RUNS);
}

/// Another Claudette on this database, or this one.
#[tokio::test]
async fn the_agent_of_an_app_that_runs_is_left_alone() {
    let f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let survivor = Survivor::of(&f);
    f.works_in(&f.agent(&run), survivor.pid);
    f.executor.tick(Utc::now()).await.unwrap();
    f.executor.drive(None).await;
    assert_eq!(survivor.runs(), RUNS);
    assert_eq!(f.noted(&run).len(), 1);
}

// ----- not the agent -----

#[tokio::test]
async fn another_process_with_its_id_or_from_before_a_reboot_is_left_alone() {
    for (key, value) in [("start_id", json!("1")), ("boot_id", json!("another"))] {
        let (f, run, other) = Fixture::builder_crashed().await;
        f.change_note(&run, key, value);
        f.turn_in(&f.chat).await.unwrap();
        f.open_app().await;
        assert_eq!(other.runs(), RUNS, "{key}");
        assert_eq!(f.sends().len(), 1, "{key}");
        assert_eq!(f.noted(&run), []);
    }
}

/// A run of an earlier version: as before.
#[tokio::test]
async fn without_a_note_the_bot_goes_on_at_once() {
    let mut f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let other = Survivor::of(&f);
    f.restart();
    f.turn_in(&f.chat).await.unwrap();
    f.open_app().await;
    assert_eq!(f.sends().len(), 1);
    assert_eq!(f.agent(&run).status, A::Running);
    assert_eq!(other.runs(), RUNS);
}

// ----- what cannot be ended, or told -----

fn no_answer(why: &Why, reason: &str) -> bool {
    matches!(why, Why::AgentsFailed { agents } if agents.values().all(|r| r == reason))
}

#[tokio::test]
async fn an_agent_that_cannot_be_ended_asks_the_owner_and_keeps_the_workspace() {
    let (f, run, survivor) = Fixture::builder_crashed().await;
    f.cannot_end(true);
    f.open_app().await;
    for _ in 0..2 {
        let why = f.why(&run);
        assert!(no_answer(&why, reason::STILL_RUNNING), "{why:?}");
        assert_eq!(f.sends(), []);
        assert!(f.turn_in(&f.chat).await.is_err());
        f.owner_says(&run, "retry", None).await;
        f.executor.drive(Some(&run)).await;
    }
    // What the agent started keeps it too, when the agent itself is gone.
    survivor.kill(0);
    until("its end", || !is_running(survivor.pid)).await;
    assert!(is_running(survivor.child));
    assert!(f.turn_in(&f.chat).await.is_err());

    f.cannot_end(false);
    f.executor.tick(Utc::now()).await.unwrap();
    assert_eq!(survivor.runs(), GONE);
    f.turn_in(&f.chat).await.unwrap();
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.sends().len(), 1);
}

/// The work is done, so the owner's `retry` commits it and runs no bot.
#[tokio::test]
async fn a_commit_that_has_to_wait_for_the_owner_keeps_the_report() {
    let mut f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let survivor = Survivor::of(&f);
    let agent = f.agent(&run);
    f.works_in(&agent, survivor.pid);
    f.gives(&agent, &worked("completed")).await;
    f.restart();
    f.cannot_end(true);
    f.open_app().await;
    for _ in 0..2 {
        let Why::CommitFailed { reason } = f.why(&run) else {
            panic!("{:?}", f.why(&run));
        };
        assert!(
            reason.contains(&format!("process {}", survivor.pid)),
            "{reason}"
        );
        assert_eq!(f.git(&["rev-list", "--count", "main..HEAD"]), "0");
        f.owner_says(&run, "retry", None).await;
        f.executor.drive(Some(&run)).await;
    }
    f.cannot_end(false);
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(f.git(&["rev-list", "--count", "main..HEAD"]), "1");
    assert_eq!(f.sends(), []);
}

/// Without its start the process may be anybody's. The owner is asked once, and
/// the workspace is free, as for a command.
#[tokio::test]
async fn a_process_nobody_can_name_is_left_to_the_owner() {
    let (f, run, other) = Fixture::builder_crashed().await;
    f.change_note(&run, "start_id", Value::Null);
    assert!(f.turn_in(&f.chat).await.is_err());
    f.open_app().await;
    let why = f.why(&run);
    assert!(no_answer(&why, reason::STILL_RUNNING), "{why:?}");
    assert_eq!(other.runs(), RUNS);
    assert_eq!(f.sends(), []);
    f.turn_in(&f.chat).await.unwrap();
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.sends().len(), 1);
    assert_eq!(other.runs(), RUNS);
}

/// The run asks its owner something else, which can take days.
#[tokio::test]
async fn nor_does_it_keep_the_workspace_while_the_run_waits() {
    let mut f = Fixture::with_git();
    let mut steps = steps();
    steps["checks"]["run"] = json!(["/no/such/program"]);
    let run = f.start(&workflow("build", steps), &cast()).await;
    let other = Survivor::of(&f);
    f.works_in(&f.agent(&run), other.pid);
    f.write_file(".git/info/exclude", "agent.txt\nchild.txt\n");
    f.change_note(&run, "start_id", Value::Null);
    f.reports(&run, "builder", &worked("completed")).await;
    f.executor.drive(Some(&run)).await;
    let asks = || matches!(f.position(&run), Position::AskOwner { .. });
    until("the question", asks).await;
    let asked = f.why(&run);
    f.restart();
    assert!(f.turn_in(&f.chat).await.is_err());
    f.open_app().await;
    assert_eq!(f.why(&run), asked);
    f.turn_in(&f.chat).await.unwrap();
    assert_eq!(other.runs(), RUNS);
}

#[tokio::test]
async fn a_command_that_has_to_wait_for_the_owner_names_the_process() {
    let mut f = Fixture::with_git();
    let mut steps = steps();
    steps["checks"]["run"] = json!(["sh", "-c", "echo x > ../ran"]);
    let run = f.start(&workflow("build", steps), &cast()).await;
    let survivor = Survivor::of(&f);
    f.works_in(&f.agent(&run), survivor.pid);
    f.write_file(".git/info/exclude", "agent.txt\nchild.txt\n");
    f.reports(&run, "builder", &worked("completed")).await;
    f.restart();
    f.cannot_end(true);
    f.executor.drive(Some(&run)).await;
    let name = process_tree::process_name(survivor.pid).unwrap().unwrap();
    let reason = format!("still_running: {name} (process {})", survivor.pid);
    assert_eq!(f.why(&run), failed(&reason));
    assert!(!f.dir.path().join("ran").exists());
}

// ----- the note -----

/// A process this test started, as the app starts agents.
struct Child(std::process::Child);

impl Child {
    fn new() -> Self {
        let mut sleep = crate::process::std_command("sleep");
        Self(sleep.arg("60").spawn().unwrap())
    }

    fn runs(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn the_process_is_noted_once_and_only_for_a_bot_at_work() {
    let f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let agent = f.agent(&run);
    let bot = session(&agent);
    let (one, two) = (Child::new(), Child::new());
    let pid = one.0.id();
    f.send(bot, SendTo::New(pid), Ok(())).await.unwrap();
    f.send(bot, SendTo::Kept(pid), Ok(())).await.unwrap();
    let noted = f.noted(&run);
    assert_eq!(noted.len(), 1);
    let process = &noted[0].process;
    assert_eq!(
        (process.pid, &process.start_id),
        (pid, &process_tree::start_id(pid))
    );
    assert_eq!(process.boot_id, process_tree::boot_id());
    f.send(bot, SendTo::New(two.0.id()), Ok(())).await.unwrap();
    assert_eq!(f.noted(&run).len(), 2);

    f.send(&f.chat, SendTo::Kept(pid), Ok(())).await.unwrap();
    f.executor.stop_run(&run).await.unwrap();
    let before = f.noted(&run);
    f.send(bot, SendTo::Kept(pid), Ok(())).await.unwrap();
    assert_eq!(f.noted(&run), before);
}

/// The agent died between two messages and its pid was given out again.
#[tokio::test]
async fn a_process_the_app_did_not_start_is_not_noted() {
    let f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let stranger = Survivor::of(&f);
    for to in [SendTo::Kept(stranger.pid), SendTo::New(stranger.pid)] {
        let bot = session(&f.agent(&run)).to_string();
        let sent = f.send(&bot, to, Ok(())).await.unwrap_err();
        assert!(sent.contains("has ended"), "{sent}");
    }
    assert_eq!(f.noted(&run), []);
    assert_eq!(stranger.runs(), RUNS);
}

#[tokio::test]
async fn without_the_message_there_is_no_note_and_no_new_process() {
    let f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let bot = session(&f.agent(&run)).to_string();
    let (mut kept, mut new) = (Child::new(), Child::new());
    let to = [SendTo::Kept(kept.0.id()), SendTo::New(new.0.id())];
    for to in to {
        let sent = f.send(&bot, to, Err("broken pipe")).await;
        assert_eq!(sent, Err("broken pipe".into()));
        assert_eq!(f.noted(&run), []);
    }
    assert!(kept.runs() && !new.runs());

    // The same when the note cannot be saved: then nothing is sent.
    let mut new = Child::new();
    let sql = "UPDATE workflow_run_agents SET extra_json = '{broken'";
    f.db().execute_batch(sql).unwrap();
    let sent = f.send(&bot, SendTo::New(new.0.id()), Ok(())).await;
    assert!(sent.unwrap_err().contains("could not note"));
    assert!(!new.runs());
}

/// Only a bot's message may wait for what concerns bots.
#[tokio::test]
async fn an_ordinary_chat_sends_whatever_happens_to_the_note() {
    let f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let bot = session(&f.agent(&run)).to_string();
    let child = Child::new();
    // Nobody has loaded which chats are bots, and the database cannot be read.
    let runtime = WorkflowRuntime::default();
    let folder = f.dir.path();
    let to = SendTo::Kept(child.0.id());
    let sent = runtime.send_to_agent(folder, &f.chat, to, async { Ok(()) });
    assert_eq!(sent.await, Ok(()));
    runtime.add_bot(&bot);
    let sent = runtime.send_to_agent(folder, &bot, to, async { Ok(()) });
    assert!(sent.await.is_err());
}

#[tokio::test]
async fn an_entry_nobody_can_read_asks_the_owner_once() {
    for broken in [json!([{"later": 1}]), json!("text"), json!(null)] {
        let mut f = Fixture::with_git();
        let run = f.start(&only_build(), &cast()).await;
        let sql = "UPDATE workflow_run_agents SET extra_json = json_object('processes', json(?1))";
        f.db().conn().execute(sql, [broken.to_string()]).unwrap();
        f.restart();
        f.open_app().await;
        let why = f.why(&run);
        assert!(no_answer(&why, reason::STILL_RUNNING), "{broken}: {why:?}");
        assert_eq!(f.sends(), []);
        f.owner_says(&run, "retry", None).await;
        f.executor.drive(Some(&run)).await;
        assert_eq!(f.sends().len(), 1);
    }
}

/// Something that could not be stopped holds the workspace, also when nobody
/// could read its start.
#[tokio::test]
async fn what_was_left_without_its_start_is_kept() {
    let (f, run, survivor) = Fixture::builder_crashed().await;
    let mut process = agent_process::running(survivor.child);
    process.start_id = None;
    assert!(still_runs(&process));
    f.change_note(&run, "start_id", Value::Null);
    f.change_note(&run, "left", json!(true));
    f.executor.tick(Utc::now()).await.unwrap();
    assert!(f.turn_in(&f.chat).await.is_err());
    assert_eq!(survivor.runs(), RUNS);
    survivor.kill(0);
    survivor.kill(1);
    until("its end", || survivor.runs() == GONE).await;
    assert!(!still_runs(&process));
    f.executor.tick(Utc::now()).await.unwrap();
    assert_eq!(f.noted(&run), []);
}
