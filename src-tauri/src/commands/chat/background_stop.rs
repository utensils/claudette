//! End what an agent started, together with the agent.
//!
//! The ordinary Stop is about the turn: it interrupts it and leaves background
//! commands alone. A bot that edits files must not keep a workspace for as
//! long as a dev server it started runs, so its background work has to end
//! with it. Whatever ends such a session goes through here: [`stop_background`]
//! keeps the session, and [`end_editing_bot`], [`end_editing_bots`] and
//! [`end_workspace_sessions`] remove it from `AppState.agents`.
//!
//! Two orders matter. A session missing from `AppState.agents` counts as idle,
//! so it stays there until its processes are gone. And an agent exits when its
//! stdin closes, after which nobody can tell which commands were its own, so
//! its handle ([`Taken`]) is dropped after the kill.

use std::path::Path;
use std::sync::Arc;

use claudette::agent::AgentSession;
use claudette::agent::background::AgentBackgroundTaskEvent;
use claudette::bots::BotPermission;
use claudette::db::Database;
use claudette::model::EndReason;
use tauri::{AppHandle, Emitter, Manager};

use crate::state::{AgentSessionState, AppState, ClaudeRemoteControlStatus, TeardownGuard};

/// How long the processes get to end by themselves.
const GRACE_MS: u64 = 500;

/// How long a killed process gets to disappear.
const SETTLE: std::time::Duration = std::time::Duration::from_secs(1);

/// How soon to look again whether somebody else's kill is over.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(20);

/// End the session's background tasks, and tell the windows.
pub(crate) async fn stop_background(app: &AppHandle, chat_session_id: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let stopped = end_background_work(&state, chat_session_id).await?;
    if stopped.is_empty() {
        return Ok(());
    }
    show_stopped(app, mark_stopped(&state, chat_session_id, &stopped));
    crate::tray::rebuild_tray(app);
    Ok(())
}

/// Build stop notifications for the tasks that were killed. Return what
/// [`show_stopped`] tells the windows.
pub(super) fn mark_stopped(
    state: &AppState,
    chat_session_id: &str,
    tasks: &[String],
) -> Vec<AgentBackgroundTaskEvent> {
    if tasks.is_empty() {
        return Vec::new();
    }
    let db = match Database::open(&state.db_path) {
        Ok(db) => db,
        Err(e) => {
            tracing::warn!(target: "claudette::chat", chat_session_id, error = %e, "could not mark tasks as stopped");
            return Vec::new();
        }
    };
    let Ok(Some(session)) = db.get_chat_session(chat_session_id) else {
        return Vec::new();
    };
    tasks
        .iter()
        .map(|task| AgentBackgroundTaskEvent::stopped(&session.workspace_id, chat_session_id, task))
        .collect()
}

/// Tell the windows about tasks that were killed.
pub(super) fn show_stopped(app: &AppHandle, events: Vec<AgentBackgroundTaskEvent>) {
    for event in events {
        let _ = app.emit("agent-background-task-status", &event);
    }
}

/// Whether the session belongs to a bot that edits files. Also yes when that
/// cannot be read: ending too much of an ordinary chat is better than leaving
/// a bot's commands behind in a workspace that is given to somebody else.
pub(crate) fn is_editing_bot(db: &Database, chat_session_id: &str) -> bool {
    let access = claudette::workflow::executor::session_bot(db, chat_session_id);
    edits_files(chat_session_id, access)
}

fn edits_files<E: std::fmt::Display>(
    chat_session_id: &str,
    access: Result<Option<BotPermission>, E>,
) -> bool {
    match access {
        Ok(access) => access.is_some_and(|a| a.edits_files()),
        Err(e) => {
            tracing::warn!(target: "claudette::chat", chat_session_id, error = %e, "could not read whether a session is a bot's; ending all it started");
            true
        }
    }
}

/// The sessions that [`is_editing_bot`] says yes to: all of them when the
/// database cannot be opened.
pub(crate) fn only_editing_bots(db_path: &Path, mut sessions: Vec<String>) -> Vec<String> {
    match Database::open(db_path) {
        Ok(db) => sessions.retain(|session| is_editing_bot(&db, session)),
        Err(e) => {
            tracing::warn!(target: "claudette::chat", error = %e, "could not read which sessions are bots; ending all they started");
        }
    }
    sessions
}

/// Keep a session whose turn was just taken from counting as idle, until its
/// processes are gone and the guard is dropped. If they cannot be killed, it
/// goes on counting as working, and the bot's watcher ends the session.
pub(super) fn mark_ending(session: &mut AgentSessionState) -> TeardownGuard {
    session.background_wake_active = true;
    session.teardown.begin(&session.workspace_id)
}

/// The session's process is gone or about to be: the next turn starts a new
/// one.
pub(super) fn drop_process(session: &mut AgentSessionState) {
    session.persistent_session = None;
    session.claude_remote_control = ClaudeRemoteControlStatus::disabled();
    session.claude_remote_control_monitor_pid = None;
    session.mcp_bridge = None;
}

/// Whether the process is an agent of this app still. One that ended may have
/// left its pid to a stranger, which must get no signal.
fn is_ours(pid: u32) -> Result<bool, String> {
    let child = claudette::process_tree::own_child(pid);
    child
        .map(|found| found.is_some())
        .map_err(|e| e.to_string())
}

/// Kill the processes with everything they started. A plain kill of an agent
/// leaves the commands it runs behind on Unix. One that this app did not start,
/// or that ended, is left alone.
pub(super) async fn kill_trees(roots: Vec<u32>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let mut ours = Vec::new();
        for pid in roots {
            if is_ours(pid)? {
                ours.push(pid as i32);
            }
        }
        crate::subprocess_cleanup::kill_processes_with_descendants(&ours, GRACE_MS);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// End an agent without what it started, if it is still ours.
async fn end_agent(pid: u32) {
    match is_ours(pid) {
        Ok(true) => {
            let _ = claudette::agent::stop_agent_graceful(pid).await;
        }
        Ok(false) => {}
        Err(error) => {
            tracing::warn!(target: "claudette::chat", pid, %error, "could not see whether an agent still runs");
        }
    }
}

/// Every OS process an agent session can own, deduplicated.
pub(crate) fn agent_pids(session: &AgentSessionState) -> Vec<u32> {
    let mut pids = Vec::new();
    for pid in [
        session.persistent_session.as_ref().map(|ps| ps.pid()),
        session.active_pid,
        session.claude_remote_control_monitor_pid,
    ]
    .into_iter()
    .flatten()
    {
        if !pids.contains(&pid) {
            pids.push(pid);
        }
    }
    pids
}

/// Which of the processes still run a moment after they were killed.
async fn survivors(mut pids: Vec<u32>) -> Vec<u32> {
    let deadline = tokio::time::Instant::now() + SETTLE;
    loop {
        let all = pids.clone();
        let look = tokio::task::spawn_blocking(move || {
            // Not to be told: it may run.
            pids.retain(|pid| is_ours(*pid).unwrap_or(true));
            pids
        });
        // Not looked at: they may all run.
        pids = look.await.unwrap_or(all);
        if pids.is_empty() || tokio::time::Instant::now() >= deadline {
            return pids;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// What a session ran, taken from it to be killed. Drop it after the kill.
pub(super) struct Taken {
    roots: Vec<u32>,
    tasks: Vec<String>,
    mid_turn: bool,
    session_id: String,
    turn: Option<u32>,
    monitor: Option<u32>,
    process: Option<Arc<AgentSession>>,
    bridge: Option<Arc<claudette::agent_mcp::bridge::McpBridgeSession>>,
    guard: TeardownGuard,
}

impl Taken {
    /// The session does not count as idle until [`Self::finish`]. `None` while
    /// somebody else kills what it ran: there would be nothing to take, and the
    /// caller would believe that everything is gone.
    fn from(session: &mut AgentSessionState) -> Option<Self> {
        if session.teardown.is_running() {
            return None;
        }
        let guard = mark_ending(session);
        let taken = Self {
            roots: agent_pids(session),
            tasks: session.running_background_tasks.iter().cloned().collect(),
            mid_turn: session.active_pid.is_some(),
            session_id: session.session_id.clone(),
            turn: session.active_pid.take(),
            monitor: session.claude_remote_control_monitor_pid.take(),
            process: session.persistent_session.take(),
            bridge: session.mcp_bridge.take(),
            guard,
        };
        drop_process(session);
        Some(taken)
    }

    /// The processes could not be killed: the session has them again, and
    /// counts as working, so that the next stop finds them. Not in place of a
    /// turn that began in it meanwhile.
    fn put_back(self, session: &mut AgentSessionState) {
        drop(self.guard);
        if session.persistent_session.is_none() && session.active_pid.is_none() {
            session.persistent_session = self.process;
            session.active_pid = self.turn;
            session.claude_remote_control_monitor_pid = self.monitor;
            session.mcp_bridge = self.bridge;
        }
    }

    /// The processes are gone, so the session no longer counts as working.
    /// False when a new turn began in it meanwhile: that one's tasks are its
    /// own and stay.
    fn finish(self, session: &mut AgentSessionState) -> bool {
        drop(self.guard);
        if session.persistent_session.is_none() && session.active_pid.is_none() {
            session.forget_background_tasks();
            // A turn that began meanwhile may be being stopped itself.
            return !session.teardown.is_running();
        }
        for task in &self.tasks {
            session.running_background_tasks.remove(task);
            session.background_task_output_paths.remove(task);
        }
        // It was set for the old process.
        session.background_wake_active = false;
        false
    }
}

/// Kill the session's idle agent process with everything it started, and
/// return the tasks that ended with it. Does nothing while a turn is in
/// flight. The conversation is kept: the next turn resumes it in a new
/// process.
///
/// The tasks count as running until their processes are gone, so the workspace
/// is not given to somebody else too early.
async fn end_background_work(
    state: &AppState,
    chat_session_id: &str,
) -> Result<Vec<String>, String> {
    let taken = loop {
        {
            let mut agents = state.agents.write().await;
            let Some(session) = agents.get_mut(chat_session_id) else {
                return Ok(Vec::new());
            };
            let background = !session.running_background_tasks.is_empty()
                || session.background_wake_active
                || session.teardown.is_running();
            if session.active_pid.is_some() || !background {
                return Ok(Vec::new());
            }
            if let Some(taken) = Taken::from(session) {
                break taken;
            }
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    };
    let killed = kill_trees(taken.roots.clone()).await;

    let (session_id, tasks) = (taken.session_id.clone(), taken.tasks.clone());
    if let Some(session) = state.agents.write().await.get_mut(chat_session_id) {
        taken.finish(session);
    }
    if !session_id.is_empty()
        && let Ok(db) = Database::open(&state.db_path)
    {
        // The turn was over, as for a chat that is put to sleep.
        let _ = db.end_agent_session(&session_id, EndReason::for_sleep(false));
    }
    killed.map(|()| tasks)
}

/// Take what the session of an editing bot runs, to end it with
/// [`end_taken`] while the session goes on. `None` for any other session.
pub(super) fn take_from_editing_bot(
    db_path: &Path,
    chat_session_id: &str,
    session: &mut AgentSessionState,
) -> Option<Taken> {
    if only_editing_bots(db_path, vec![chat_session_id.to_string()]).is_empty() {
        return None;
    }
    let remote_control = session.claude_remote_control.clone();
    let taken = Taken::from(session);
    // The caller decides whether it comes back with the next process.
    session.claude_remote_control = remote_control;
    taken
}

/// Kill what was taken. The session does not count as idle before that.
pub(super) async fn end_taken(
    state: &AppState,
    chat_session_id: &str,
    taken: Taken,
) -> Vec<AgentBackgroundTaskEvent> {
    if let Err(e) = kill_trees(taken.roots.clone()).await {
        tracing::warn!(target: "claudette::chat", chat_session_id, error = %e, "could not end an agent's processes");
    }
    let events = mark_stopped(state, chat_session_id, &taken.tasks);
    if let Some(session) = state.agents.write().await.get_mut(chat_session_id) {
        taken.finish(session);
    }
    events
}

/// End the process `pid` of a session, with everything it started, for a turn
/// that it began by itself and must not. The conversation is kept: the next
/// turn goes on with it in a new process. Unlike a Stop this needs no turn
/// that is marked as live, and says nothing in the chat.
pub(crate) async fn end_process(app: &AppHandle, chat_session_id: &str, pid: u32) {
    let state = app.state::<AppState>();
    let events = end_process_of(&state, chat_session_id, pid).await;
    show_stopped(app, events);
    crate::tray::rebuild_tray(app);
}

/// End whatever the session runs, a turn in flight included, with everything
/// it started: the person it ran for was removed. The conversation is kept,
/// and a turn that somebody else began in it meanwhile goes on. `Err` when a
/// process still runs: the session keeps it.
pub(crate) async fn end_all(app: &AppHandle, chat_session_id: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let ended = end_all_of(&state, chat_session_id, kill_trees).await;
    let result = ended.map(|events| show_stopped(app, events));
    crate::tray::rebuild_tray(app);
    result
}

async fn end_all_of(
    state: &AppState,
    chat_session_id: &str,
    kill: impl AsyncFnOnce(Vec<u32>) -> Result<(), String>,
) -> Result<Vec<AgentBackgroundTaskEvent>, String> {
    let taken = loop {
        {
            let mut agents = state.agents.write().await;
            let Some(session) = agents.get_mut(chat_session_id) else {
                return Ok(Vec::new());
            };
            if agent_pids(session).is_empty() && !session.teardown.is_running() {
                return Ok(Vec::new());
            }
            if let Some(taken) = Taken::from(session) {
                break taken;
            }
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    };
    let killed = kill(taken.roots.clone()).await;
    let left = survivors(taken.roots.clone()).await;
    if !left.is_empty() {
        if let Some(session) = state.agents.write().await.get_mut(chat_session_id) {
            taken.put_back(session);
        }
        let why = killed.err().unwrap_or_default();
        return Err(format!("processes {left:?} of the agent still run {why}"));
    }
    let chat = vec![(chat_session_id.to_string(), taken)];
    Ok(
        forget_ended(state, chat, Ending::MayGoOn, &|_| EndReason::Stopped)
            .await
            .0,
    )
}

async fn end_process_of(
    state: &AppState,
    chat_session_id: &str,
    pid: u32,
) -> Vec<AgentBackgroundTaskEvent> {
    let taken = {
        let mut agents = state.agents.write().await;
        // A newer process of the session is none of this one's business.
        let session = agents.get_mut(chat_session_id).filter(|s| {
            let process = s.persistent_session.as_ref();
            process.is_some_and(|ps| ps.pid() == pid)
        });
        session.and_then(Taken::from)
    };
    let Some(taken) = taken else {
        if let Err(e) = kill_trees(vec![pid]).await {
            tracing::warn!(target: "claudette::chat", chat_session_id, error = %e, "could not end an agent's process");
        }
        return Vec::new();
    };
    let session_id = taken.session_id.clone();
    let events = end_taken(state, chat_session_id, taken).await;
    if !session_id.is_empty()
        && let Ok(db) = Database::open(&state.db_path)
    {
        let _ = db.end_agent_session(&session_id, EndReason::for_sleep(false));
    }
    events
}

async fn is_ending(state: &AppState, chat_session_id: &str) -> bool {
    let agents = state.agents.read().await;
    agents
        .get(chat_session_id)
        .is_some_and(|session| session.teardown.is_running())
}

/// End the process that a new one replaces: an editing bot's with everything
/// it started, as nobody could find that later, any other one by itself.
pub(super) async fn end_replaced(
    app: &AppHandle,
    chat_session_id: &str,
    taken: Option<Taken>,
    pid: u32,
) {
    let state = app.state::<AppState>();
    match taken {
        Some(taken) => {
            show_stopped(app, end_taken(&state, chat_session_id, taken).await);
        }
        // A Stop is ending it with all it started. Without the agent, that
        // could not find its commands any more.
        None if is_ending(&state, chat_session_id).await => {}
        None => end_agent(pid).await,
    }
}

/// What becomes of a session that is ended.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    /// It can go on, so a turn that begins in it meanwhile is left alone.
    MayGoOn,
    /// It is closed or deleted. A turn that begins meanwhile ends too.
    Closed,
}

/// End the session of a bot that edits files, with everything it started, and
/// only then remove it from `AppState.agents`. Does nothing for any other
/// session. Settle the bot's run first (`commands::workflow`), or the end of
/// its turn counts as a failure.
///
/// `reason` closes the session's row; it is told whether a turn was in flight.
pub(crate) async fn end_editing_bot(
    app: &AppHandle,
    chat_session_id: &str,
    ending: Ending,
    reason: impl Fn(bool) -> EndReason,
) {
    let state = app.state::<AppState>();
    let chat = vec![chat_session_id.to_string()];
    show_stopped(app, end_bots_among(&state, chat, ending, reason).await);
}

/// [`end_editing_bot`] for every one of a workspace.
pub(crate) async fn end_editing_bots(
    app: &AppHandle,
    workspace_id: &str,
    ending: Ending,
    reason: impl Fn(bool) -> EndReason,
) {
    let state = app.state::<AppState>();
    let sessions = sessions_of(&state, workspace_id).await;
    show_stopped(app, end_bots_among(&state, sessions, ending, reason).await);
}

/// [`end_editing_bots`] for a caller without an app. Windows see the tabs of
/// the ended tasks as stopped once they load them again.
pub(crate) async fn end_editing_bots_quietly(state: &AppState, workspace_id: &str) {
    let sessions = sessions_of(state, workspace_id).await;
    end_bots_among(state, sessions, Ending::MayGoOn, EndReason::for_sleep).await;
}

async fn end_bots_among(
    state: &AppState,
    sessions: Vec<String>,
    ending: Ending,
    reason: impl Fn(bool) -> EndReason,
) -> Vec<AgentBackgroundTaskEvent> {
    let bots = only_editing_bots(&state.db_path, sessions);
    end_sessions(state, bots, ending, reason).await
}

/// End every session of a workspace whose files are about to be deleted, with
/// everything they started. Also after its rows are gone.
pub(crate) async fn end_workspace_sessions(state: &AppState, workspace_id: &str) {
    let sessions = sessions_of(state, workspace_id).await;
    end_sessions(state, sessions, Ending::Closed, |_| EndReason::Completed).await;
}

async fn sessions_of(state: &AppState, workspace_id: &str) -> Vec<String> {
    let agents = state.agents.read().await;
    let sessions = agents
        .iter()
        .filter(|(_, s)| s.workspace_id == workspace_id);
    sessions.map(|(id, _)| id.clone()).collect()
}

async fn end_sessions(
    state: &AppState,
    mut sessions: Vec<String>,
    ending: Ending,
    reason: impl Fn(bool) -> EndReason,
) -> Vec<AgentBackgroundTaskEvent> {
    let mut events = Vec::new();
    while !sessions.is_empty() {
        let taken: Vec<(String, Taken)> = {
            let mut agents = state.agents.write().await;
            let mut taken = Vec::new();
            sessions.retain(|id| {
                let Some(session) = agents.get_mut(id) else {
                    return false;
                };
                match Taken::from(session) {
                    Some(of_session) => taken.push((id.clone(), of_session)),
                    None => return true,
                }
                false
            });
            taken
        };
        if taken.is_empty() {
            if !sessions.is_empty() {
                tokio::time::sleep(LOOK_AGAIN).await;
            }
            continue;
        }
        let roots = taken.iter().flat_map(|(_, t)| t.roots.clone()).collect();
        if let Err(e) = kill_trees(roots).await {
            tracing::warn!(target: "claudette::chat", error = %e, "could not end an agent's processes");
        }
        let (of_these, again) = forget_ended(state, taken, ending, &reason).await;
        events.extend(of_these);
        sessions.extend(again);
    }
    events
}

/// The processes of these sessions are gone, and so are the sessions, unless a
/// new turn began in one. Returns those that must be ended again for that.
async fn forget_ended(
    state: &AppState,
    taken: Vec<(String, Taken)>,
    ending: Ending,
    reason: &impl Fn(bool) -> EndReason,
) -> (Vec<AgentBackgroundTaskEvent>, Vec<String>) {
    let (mut events, mut again, mut ended) = (Vec::new(), Vec::new(), Vec::new());
    for (id, taken) in &taken {
        events.extend(mark_stopped(state, id, &taken.tasks));
    }
    {
        let mut agents = state.agents.write().await;
        for (id, taken) in taken {
            let of_session = (id.clone(), taken.session_id.clone(), taken.mid_turn);
            let Some(session) = agents.get_mut(&id) else {
                ended.push(of_session);
                continue;
            };
            if taken.finish(session) {
                super::send::turn_usage::forget([&id]);
                agents.remove(&id);
            } else if ending == Ending::Closed {
                again.push(id);
            } else {
                // A new turn goes on in this session. Its questions and its
                // audit row are its own.
                continue;
            }
            ended.push(of_session);
        }
    }
    for (id, ..) in &ended {
        state.drain_mcp_replies_for_session(id).await;
    }
    if let Ok(db) = Database::open(&state.db_path) {
        for (_, session_id, mid_turn) in ended.iter().filter(|(_, sid, _)| !sid.is_empty()) {
            let _ = db.end_agent_session(session_id, reason(*mid_turn));
        }
    }
    (events, again)
}

#[cfg(test)]
#[cfg(unix)]
pub(crate) mod tests {
    use std::process::Stdio;
    use std::time::Duration;

    use claudette::agent::CodexAppServerSession;
    use claudette::plugin_runtime::PluginRegistry;
    use tokio::process::Child;

    use super::*;
    use crate::commands::chat::lifecycle::{take_stop_snapshot, tests::fresh_session};

    /// An agent process with a command in the background, and that command.
    /// Like the real ones, it exits when its stdin closes and leaves the
    /// command behind. The command ignores SIGTERM, so that a kill takes the
    /// whole grace period and the time before it is over can be looked at.
    pub(crate) async fn agent_with_command() -> (Child, i32) {
        let script = "(trap '' TERM; exec sleep 60) & echo $!; read line";
        let mut agent = claudette::process::command("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        let mut out = tokio::io::BufReader::new(agent.stdout.take().unwrap());
        tokio::io::AsyncBufReadExt::read_line(&mut out, &mut line)
            .await
            .unwrap();
        (agent, line.trim().parse().unwrap())
    }

    pub(crate) fn alive(pid: i32) -> bool {
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// Whether both are gone soon. Kills what is left.
    pub(crate) async fn gone(agent: &mut Child, command: i32) -> bool {
        let mut gone = false;
        for _ in 0..50 {
            // The command is reaped by init, soon after the kill.
            gone = agent.try_wait().unwrap().is_some() && !alive(command);
            if gone {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if !gone {
            let roots = [command, agent.id().unwrap_or(0) as i32];
            crate::subprocess_cleanup::kill_processes_with_descendants(&roots, 0);
        }
        gone
    }

    /// The session holds the agent's stdin, as in the app.
    async fn state_with(agent: &mut Child) -> (AppState, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        Database::open(&path).unwrap();
        let plugins = PluginRegistry::discover(dir.path());
        let state = AppState::new(path, dir.path().join("worktrees"), plugins);
        let mut session = fresh_session("sid", 3, None);
        let process = CodexAppServerSession::new_for_test(agent.id().unwrap())
            .with_stdin_for_test(agent.stdin.take().unwrap());
        session.persistent_session = Some(Arc::new(AgentSession::from_codex_app_server(process)));
        session.running_background_tasks.insert("task".into());
        let mut agents = state.agents.write().await;
        agents.insert("chat".into(), session);
        drop(agents);
        (state, dir)
    }

    /// What a wake that watched the agent does once that exits, which is
    /// before its commands are gone.
    async fn wake_loop_ends(state: &AppState, process: &Arc<AgentSession>) {
        let mut agents = state.agents.write().await;
        let session = agents.get_mut("chat").unwrap();
        crate::commands::chat::send::background_tasks::wake_ended_without_completion(
            session, process,
        );
        assert!(!session.background_wake_active && session.running_background_tasks.is_empty());
    }

    /// The bot's process, as a wake holds it.
    async fn process(state: &AppState) -> Arc<AgentSession> {
        let agents = state.agents.read().await;
        agents["chat"].persistent_session.clone().unwrap()
    }

    pub(crate) async fn idle(state: &AppState) -> bool {
        crate::commands::workflow::turn::live_sessions(state).await["chat"].idle()
    }

    #[tokio::test]
    async fn a_session_with_only_background_work_is_ended() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir) = state_with(&mut agent).await;
        // The ordinary Stop has nothing to interrupt or kill here.
        let mut agents = state.agents.write().await;
        let (_, interrupt, pid, _) = take_stop_snapshot(agents.get_mut("chat").unwrap());
        assert!(interrupt.is_none() && pid.is_none());
        drop(agents);
        assert!(!idle(&state).await && alive(command));

        let stopped = end_background_work(&state, "chat").await.unwrap();
        assert_eq!(stopped, ["task"]);
        assert!(
            gone(&mut agent, command).await,
            "the agent and its command are gone"
        );
        assert!(idle(&state).await);
        let agents = state.agents.read().await;
        let session = &agents["chat"];
        assert!(session.persistent_session.is_none());
        // The conversation goes on with the next turn.
        assert_eq!(
            (session.session_id.as_str(), session.turn_count),
            ("sid", 3)
        );
        drop(agents);
        assert!(
            end_background_work(&state, "chat")
                .await
                .unwrap()
                .is_empty()
        );
    }

    /// Stop during a turn: an editing bot's session counts as working until
    /// the commands of the turn are gone too.
    #[tokio::test]
    async fn a_stopped_turn_ends_with_its_commands() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir) = state_with(&mut agent).await;
        let mut agents = state.agents.write().await;
        let session = agents.get_mut("chat").unwrap();
        session.running_background_tasks.clear();
        session.active_pid = agent.id();
        let (_, _, pid, _) = take_stop_snapshot(session);
        let ending = mark_ending(session);
        let process = session.persistent_session.clone().unwrap();
        drop(agents);
        assert!(!idle(&state).await);
        // The agent is gone, its commands are not, and the wake cleans up.
        wake_loop_ends(&state, &process).await;
        assert!(!idle(&state).await);

        kill_trees(vec![pid.unwrap()]).await.unwrap();
        drop(ending);
        assert!(idle(&state).await);
        assert!(gone(&mut agent, command).await);

        // The app's Stop needs a running app, so read that it does the same,
        // and in this order.
        let source = include_str!("lifecycle.rs");
        let stop = &source[source.find("pub async fn stop_agent(").unwrap()..];
        let stop = &stop[..stop.find("pub async fn reset_agent_session(").unwrap()];
        let mut from = 0;
        for step in [
            "background_stop::is_editing_bot(",
            "take_stop_snapshot(session)",
            "ending = Some(background_stop::mark_ending(session))",
            "commands::workflow::on_user_stop(",
            ".filter(|_| !whole_tree)",
            "background_stop::kill_trees(vec![pid])",
            "drop(ending)",
            "session.forget_background_tasks()",
            "background_stop::drop_process(session)",
            "background_stop::mark_stopped(",
        ] {
            from += stop[from..].find(step).unwrap_or_else(|| panic!("{step}"));
        }
    }

    /// The person an ordinary chat ran for was removed: its agent ends in the
    /// middle of a turn and with what it runs in the background, so that
    /// nothing starts it again.
    #[tokio::test]
    async fn a_removed_persons_agent_ends_with_all_it_started() {
        for mid_turn in [true, false] {
            let (mut agent, command) = agent_with_command().await;
            let (state, _dir) = state_with(&mut agent).await;
            if mid_turn {
                let mut agents = state.agents.write().await;
                agents.get_mut("chat").unwrap().active_pid = agent.id();
            }
            end_all_of(&state, "chat", kill_trees).await.unwrap();
            assert!(gone(&mut agent, command).await);
            assert!(!state.agents.read().await.contains_key("chat"));
        }
    }

    /// The kill does not work the first time: that is not an end, and the
    /// session still has what the next try has to kill.
    #[tokio::test]
    async fn an_agent_that_survives_a_removal_is_ended_at_the_next_try() {
        for mid_turn in [true, false] {
            let (mut agent, command) = agent_with_command().await;
            let (state, _dir) = state_with(&mut agent).await;
            let pid = agent.id();
            if mid_turn {
                let mut agents = state.agents.write().await;
                agents.get_mut("chat").unwrap().active_pid = pid;
            }
            // Also when the kill says that it worked.
            for said in [Err("Access is denied".to_string()), Ok(())] {
                let err = end_all_of(&state, "chat", async |_| said).await;
                assert!(err.unwrap_err().contains(&pid.unwrap().to_string()));
                let agents = state.agents.read().await;
                let session = &agents["chat"];
                assert!(session.persistent_session.is_some());
                assert_eq!(session.active_pid, pid.filter(|_| mid_turn));
                assert!(session.running_background_tasks.contains("task"));
                assert!(!session.teardown.is_running());
                drop(agents);
                assert!(!idle(&state).await && alive(command));
            }
            end_all_of(&state, "chat", kill_trees).await.unwrap();
            assert!(gone(&mut agent, command).await);
            assert!(!state.agents.read().await.contains_key("chat"));
            // Nothing left to end.
            end_all_of(&state, "chat", kill_trees).await.unwrap();
        }
    }

    /// A turn that an agent began by itself while a bot edits files: nothing
    /// marks it as live, and it ends all the same, with its commands.
    #[tokio::test]
    async fn a_turn_nobody_allowed_ends_with_its_process() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir) = state_with(&mut agent).await;
        let pid = agent.id().unwrap();
        assert_eq!(state.agents.read().await["chat"].active_pid, None);
        end_process_of(&state, "chat", pid).await;
        assert!(gone(&mut agent, command).await);
        assert!(idle(&state).await);
        let agents = state.agents.read().await;
        assert!(agents["chat"].persistent_session.is_none());
        assert_eq!(agents["chat"].session_id, "sid", "the chat can go on");
        drop(agents);

        // The session has another process by now, which is left alone.
        let (mut old, old_command) = agent_with_command().await;
        let (mut new, new_command) = agent_with_command().await;
        let (state, _dir) = state_with(&mut new).await;
        end_process_of(&state, "chat", old.id().unwrap()).await;
        assert!(gone(&mut old, old_command).await);
        assert!(alive(new_command));
        assert!(
            state.agents.read().await["chat"]
                .persistent_session
                .is_some()
        );
        end_process_of(&state, "chat", new.id().unwrap()).await;
        assert!(gone(&mut new, new_command).await);
    }

    #[tokio::test]
    async fn a_turn_in_flight_is_left_alone() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir) = state_with(&mut agent).await;
        let mut agents = state.agents.write().await;
        agents.get_mut("chat").unwrap().active_pid = agent.id();
        drop(agents);
        assert!(
            end_background_work(&state, "chat")
                .await
                .unwrap()
                .is_empty()
        );
        assert!(alive(command));
        assert!(
            !state.agents.read().await["chat"]
                .running_background_tasks
                .is_empty()
        );
        crate::subprocess_cleanup::kill_processes_with_descendants(
            &[agent.id().unwrap() as i32],
            0,
        );
        agent.wait().await.unwrap();
    }

    /// Until the commands are gone the session is there and at work, so nobody
    /// else gets the workspace. Then it is removed.
    async fn is_ended_with_its_commands(ending: Ending, workspace: bool) {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir) = state_with(&mut agent).await;
        let workspace_id = {
            let mut agents = state.agents.write().await;
            let session = agents.get_mut("chat").unwrap();
            session.active_pid = agent.id();
            session.workspace_id.clone()
        };
        let process = process(&state).await;
        let end = async {
            match workspace {
                true => end_workspace_sessions(&state, &workspace_id).await,
                false => {
                    let chat = vec!["chat".to_string()];
                    end_sessions(&state, chat, ending, |_| EndReason::Stopped).await;
                }
            }
        };
        tokio::pin!(end);
        let brief = Duration::from_millis(GRACE_MS / 2);
        assert!(tokio::time::timeout(brief, &mut end).await.is_err());
        assert!(alive(command) && !idle(&state).await);
        wake_loop_ends(&state, &process).await;
        assert!(alive(command) && !idle(&state).await);
        end.await;
        assert!(!state.agents.read().await.contains_key("chat"));
        assert!(gone(&mut agent, command).await);
    }

    #[tokio::test]
    async fn a_session_is_there_until_its_commands_are_gone() {
        is_ended_with_its_commands(Ending::MayGoOn, false).await;
        is_ended_with_its_commands(Ending::Closed, false).await;
    }

    #[tokio::test]
    async fn the_sessions_of_a_deleted_workspace_end_with_their_commands() {
        is_ended_with_its_commands(Ending::Closed, true).await;
    }

    /// A turn that begins while the old process is killed: it goes on after a
    /// reset, and ends too when the session is closed.
    #[tokio::test]
    async fn a_turn_that_begins_meanwhile_only_survives_if_the_session_does() {
        for ending in [Ending::MayGoOn, Ending::Closed] {
            let (mut old, old_command) = agent_with_command().await;
            let (state, _dir) = state_with(&mut old).await;
            let (mut new, new_command) = agent_with_command().await;
            let db = Database::open(&state.db_path).unwrap();
            crate::commands::workspace_delete::tests::insert_workspace(&db);
            let repo = db.list_workspaces().unwrap()[0].repository_id.clone();
            db.insert_agent_session("sid", "w1", &repo).unwrap();
            let is_open = || {
                db.get_agent_session_end("sid")
                    .unwrap()
                    .unwrap()
                    .0
                    .is_none()
            };
            let end = end_sessions(&state, vec!["chat".into()], ending, |_| EndReason::Stopped);
            let begin = async {
                tokio::time::sleep(Duration::from_millis(GRACE_MS / 2)).await;
                let mut agents = state.agents.write().await;
                let session = agents.get_mut("chat").unwrap();
                session.active_pid = new.id();
                session.running_background_tasks.insert("new".into());
            };
            let _ = futures::join!(end, begin);
            assert!(gone(&mut old, old_command).await);
            let agents = state.agents.read().await;
            if ending == Ending::Closed {
                assert!(!agents.contains_key("chat"));
                assert!(gone(&mut new, new_command).await);
                assert!(!is_open());
                continue;
            }
            assert!(is_open(), "the new turn goes on under the same id");
            let session = &agents["chat"];
            assert_eq!(session.active_pid, new.id());
            assert!(!session.background_wake_active);
            assert!(session.running_background_tasks.iter().eq(["new"]));
            assert!(alive(new_command));
            let roots = [new.id().unwrap() as i32];
            crate::subprocess_cleanup::kill_processes_with_descendants(&roots, 0);
            assert!(gone(&mut new, new_command).await);
        }
    }

    /// The bot's watcher ends its background work.
    #[tokio::test]
    async fn a_wake_that_ends_does_not_free_a_session_that_is_being_ended() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir) = state_with(&mut agent).await;
        let process = process(&state).await;
        let end = end_background_work(&state, "chat");
        tokio::pin!(end);
        let brief = Duration::from_millis(GRACE_MS / 2);
        assert!(tokio::time::timeout(brief, &mut end).await.is_err());
        wake_loop_ends(&state, &process).await;
        assert!(alive(command) && !idle(&state).await);
        assert_eq!(end.await.unwrap(), ["task"]);
        assert!(idle(&state).await);
        assert!(gone(&mut agent, command).await);
    }

    /// A second one, such as a reset during a stop, has nothing left to kill.
    /// It must not take that for the end.
    #[tokio::test]
    async fn two_at_once_both_wait_until_the_commands_are_gone() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir) = state_with(&mut agent).await;
        let first = end_background_work(&state, "chat");
        let chat = || vec!["chat".to_string()];
        let second = end_sessions(&state, chat(), Ending::Closed, |_| EndReason::Stopped);
        let third = end_background_work(&state, "chat");
        tokio::pin!(first, second, third);
        let brief = Duration::from_millis(GRACE_MS / 4);
        assert!(tokio::time::timeout(brief, &mut first).await.is_err());
        assert!(tokio::time::timeout(brief, &mut second).await.is_err());
        assert!(tokio::time::timeout(brief, &mut third).await.is_err());
        assert!(alive(command) && !idle(&state).await);
        let (first, _, third) = futures::join!(first, second, third);
        assert_eq!(first.unwrap(), ["task"]);
        assert!(third.unwrap().is_empty());
        assert!(!state.agents.read().await.contains_key("chat"));
        assert!(gone(&mut agent, command).await);
    }

    /// An ordinary chat keeps what it left running when it is reset.
    #[tokio::test]
    async fn only_editing_bots_are_ended_this_way() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir) = state_with(&mut agent).await;
        let chat = vec!["chat".to_string()];
        end_bots_among(&state, chat, Ending::Closed, |_| EndReason::Stopped).await;
        assert!(alive(command) && state.agents.read().await.contains_key("chat"));
        let workspace = state.agents.read().await["chat"].workspace_id.clone();
        end_workspace_sessions(&state, &workspace).await;
        assert!(gone(&mut agent, command).await);
    }
    /// Make a new chat the tab of a bot, and return the chat's id.
    fn bot_session(db: &Database, permission: &str) -> String {
        use claudette::workflow::store::{self, Applied, Bots, ClaimOwner, NewRun};
        use claudette::workflow::{Event, Workflow};

        let chat = db.create_chat_session("w1").unwrap().id;
        let workflow = Workflow::from_value(serde_json::json!({
            "version": 1, "id": "w", "start": "ask",
            "steps": {
                "ask": { "type": "agents", "stage": "in_flight", "use": ["b"],
                         "access": "read", "report": "text", "on": { "answered": "done" } },
                "done": { "type": "end", "stage": "done" },
            }
        }))
        .unwrap();
        let copy = serde_json::json!({
            "bot": { "handle": "b", "name": "b", "permission": permission },
            "source": "app", "agent": {}, "instructions": "x",
        });
        let bots = Bots::from([("b".to_string(), copy)]);
        let run = NewRun {
            workspace_id: "w1",
            chat_session_id: &chat,
            chat_message_id: None,
            message: None,
            quote: None,
            workflow: &workflow,
            bots: &bots,
            commit: None,
        };
        let run = store::create_run(db, &run).unwrap();
        let Applied::Changed(change) = store::apply_event(db, &run, &Event::Start, None).unwrap()
        else {
            panic!("the run did not start");
        };
        let (action, owner) = (&change.actions[0].id, ClaimOwner::new());
        store::claim_action(db, &run, action, &owner)
            .unwrap()
            .unwrap();
        assert!(store::set_agent_session(db, &run, action, &owner, &chat, None).unwrap());
        chat
    }

    /// The session of [`state_with`] as that of an editing bot at work, whose
    /// task is running. Returns the bot's chat.
    pub(crate) async fn bot_at_work(agent: &mut Child) -> (AppState, tempfile::TempDir, String) {
        let (state, dir) = state_with(agent).await;
        let bot = {
            let db = Database::open(&state.db_path).unwrap();
            crate::commands::workspace_delete::tests::insert_workspace(&db);
            bot_session(&db, "standard")
        };
        let mut agents = state.agents.write().await;
        let mut session = agents.drain().next().unwrap().1;
        session.workspace_id = "w1".into();
        session.active_pid = agent.id();
        agents.insert(bot.clone(), session);
        drop(agents);
        (state, dir, bot)
    }

    #[tokio::test]
    async fn ending_a_session_reports_its_tasks_as_stopped() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir, bot) = bot_at_work(&mut agent).await;
        let bots = vec![bot.clone()];
        let events = end_bots_among(&state, bots, Ending::MayGoOn, |_| EndReason::Stopped).await;
        assert!(gone(&mut agent, command).await);
        // What the windows are told.
        let [event] = &events[..] else {
            panic!("{} events", events.len());
        };
        assert_eq!(event.chat_session_id, bot);
        assert_eq!(event.workspace_id, "w1");
        assert_eq!(event.task_id, "task");
        assert_eq!(event.status, "stopped");
    }

    /// Better too much than a bot's commands in somebody else's workspace.
    #[tokio::test]
    async fn everything_is_ended_when_the_bots_cannot_be_read() {
        let unreadable = Err::<Option<BotPermission>, _>("disk I/O error");
        assert!(edits_files("chat", unreadable));
        assert!(!edits_files("chat", Ok::<_, String>(None)));
        // The same when the database cannot be opened at all.
        for whole_workspace in [true, false] {
            let (mut agent, command) = agent_with_command().await;
            let (mut state, dir, bot) = bot_at_work(&mut agent).await;
            state.db_path = dir.path().to_path_buf();
            assert!(Database::open(&state.db_path).is_err());
            if whole_workspace {
                end_editing_bots_quietly(&state, "w1").await;
            } else {
                let stopped = |_| EndReason::Stopped;
                end_bots_among(&state, vec![bot.clone()], Ending::Closed, stopped).await;
            }
            assert!(gone(&mut agent, command).await);
            assert!(!state.agents.read().await.contains_key(&bot));
        }
    }

    /// The agent ended and its pid is another process's now. Here that is the
    /// command of an agent, which this process did not start itself.
    #[tokio::test]
    async fn a_process_that_is_not_ours_gets_no_signal() {
        let (mut agent, stranger) = agent_with_command().await;
        // It would end at the polite signal as well.
        let (mut other, pid) = agent_with_command().await;
        let quiet = other.id().unwrap();
        for pid in [stranger, pid] {
            assert!(!is_ours(pid as u32).unwrap());
            kill_trees(vec![pid as u32]).await.unwrap();
            end_agent(pid as u32).await;
            // Not `alive`: that also finds one that was killed and not reaped.
            let all = claudette::process_tree::running().unwrap();
            assert!(all.iter().any(|p| p.pid == pid as u32));
            assert!(survivors(vec![pid as u32]).await.is_empty());
        }
        // The roots of a session are looked at one by one.
        let roots = vec![stranger as u32, quiet];
        kill_trees(roots).await.unwrap();
        assert!(gone(&mut other, pid).await);
        assert!(alive(stranger));
        kill_trees(vec![agent.id().unwrap()]).await.unwrap();
        assert!(gone(&mut agent, stranger).await);

        let (mut agent, command) = agent_with_command().await;
        end_agent(agent.id().unwrap()).await;
        assert!(agent.try_wait().unwrap().is_some() && alive(command));
        assert!(!gone(&mut agent, command).await);
    }

    /// A new process takes over in the same session, for example with another
    /// environment.
    #[tokio::test]
    async fn a_bots_replaced_agent_ends_with_its_commands() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir, bot) = bot_at_work(&mut agent).await;
        let taken = {
            let mut agents = state.agents.write().await;
            let session = agents.get_mut(&bot).unwrap();
            assert!(take_from_editing_bot(&state.db_path, "ordinary", session).is_none());
            assert!(session.persistent_session.is_some());
            take_from_editing_bot(&state.db_path, &bot, session).unwrap()
        };
        assert!(is_ending(&state, &bot).await && !is_ending(&state, "ordinary").await);
        let end = end_taken(&state, &bot, taken);
        tokio::pin!(end);
        let brief = Duration::from_millis(GRACE_MS / 2);
        assert!(tokio::time::timeout(brief, &mut end).await.is_err());
        assert!(alive(command) && !busy_is_over(&state, &bot).await);
        assert_eq!(end.await.len(), 1);
        assert!(gone(&mut agent, command).await);
        assert!(busy_is_over(&state, &bot).await && !is_ending(&state, &bot).await);
        let source = include_str!("background_stop.rs");
        let replaced = &source[source.find("async fn end_replaced(").unwrap()..];
        let waits = replaced.find("None if is_ending(").unwrap();
        assert!(waits < replaced.find("end_agent(pid)").unwrap());

        // Every place where a turn replaces the process does this.
        let send = include_str!("send.rs");
        let send = &send[..send.find("#[cfg(test)]\nmod tests").unwrap()];
        let count = |text: &str| send.matches(text).count();
        assert_eq!(count("session.persistent_session = None;"), 5);
        // The fifth is the exit of the process.
        assert_eq!(count("background_stop::take_from_editing_bot("), 4);
        assert_eq!(count("background_stop::end_replaced("), 4);
        assert_eq!(count("stop_agent_graceful("), 0);
    }

    pub(crate) async fn busy_is_over(state: &AppState, chat: &str) -> bool {
        crate::commands::workflow::turn::live_sessions(state).await[chat].idle()
    }

    /// Sleep and archive end the bots that edit, and leave the other sessions
    /// to what they did before.
    #[tokio::test]
    async fn the_editing_bots_of_a_workspace_are_found_and_ended() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir) = state_with(&mut agent).await;
        let (editor, reader) = {
            let db = Database::open(&state.db_path).unwrap();
            crate::commands::workspace_delete::tests::insert_workspace(&db);
            (bot_session(&db, "standard"), bot_session(&db, "readonly"))
        };
        let mut agents = state.agents.write().await;
        let mut session = agents.drain().next().unwrap().1;
        session.workspace_id = "w1".into();
        agents.insert(editor.clone(), session);
        for other in [&reader, "ordinary"] {
            let mut session = fresh_session("sid", 1, None);
            session.workspace_id = "w1".into();
            agents.insert(other.to_string(), session);
        }
        drop(agents);
        let sessions = sessions_of(&state, "w1").await;
        assert_eq!(sessions.len(), 3);
        end_bots_among(&state, sessions, Ending::Closed, |_| EndReason::Completed).await;
        assert!(gone(&mut agent, command).await);
        let agents = state.agents.read().await;
        assert!(!agents.contains_key(&editor));
        assert!(agents.contains_key(&reader) && agents.contains_key("ordinary"));
    }
}
