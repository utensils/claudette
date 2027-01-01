//! Whose turn it is in a workspace.
//!
//! Chats of one workspace may work side by side, as they always could. A bot
//! that edits files works alone: it waits until every agent of the workspace
//! is idle, and nothing else starts until it is done. [`WorkspaceTurns`] is
//! the one place that decides this. Every turn start asks it:
//!
//! - [`WorkspaceTurns::begin`] for any turn of a chat. The app calls it in
//!   `send_chat_message` and the few places that reach an agent without it.
//! - [`WorkspaceTurns::take`] for a bot that edits files, from the executor's
//!   only send.
//!
//! **One atomic step.** Both hold the workspace's door while they look and
//! write down the result. A chat turn counts from [`WorkspaceTurns::begin`]
//! until its [`StartedTurn`] is dropped, which its caller does once the live
//! session shows the turn. So there is no moment at which a turn is on its way
//! and a bot sees an idle workspace. Between processes the database's write
//! lock does the same for two bots, in [`Taking::record`].
//!
//! **Nobody has to release the turn.** It is read from what is so: a bot has
//! it while its agent row is unfinished, its run does not wait and the process
//! that claimed it is alive, and after that for as long as its session still
//! does something. Whatever ends the row (a report, Stop, the time limit, a
//! failed send, a closed tab, an archived workspace) or the process therefore
//! gives the turn back. [`super::turn_signal`] only makes somebody look sooner.
//!
//! **Bots start in the order they were called.** Many tries can run at once,
//! above all after a restart, so the order in which they come does not matter:
//! [`WorkspaceTurns::take`] refuses a bot while one whose run is older has not
//! finished. The database knows the order, so a restart or another try does
//! not change it.
//!
//! **A workflow's command** takes the turn like a bot that edits files. It has
//! no session, and it has the turn from the note that it begins
//! (`Database::note_workflow_command`) until the one that nothing of it runs
//! any more, whatever becomes of its run. The pull request of a step does the
//! same (`Database::note_workflow_pull_request`).
//!
//! **An agent that outlived the app**, after a crash, has the turn for as long as
//! its process runs (`super::agent_process`).
//!
//! **Read-only bots** are left out: they only wait for the chat they go on in,
//! and nobody waits for them. Their sessions cannot edit whoever sends into
//! them.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use tokio::sync::{OwnedMutexGuard, watch};

use super::agent_process::left_editor;
use super::executor::{session_bot, stored_access};
use super::store::{ClaimOwner, StoreError};
use super::turn_signal::{Look, Signal};
use crate::agent_host::SessionLiveness;
use crate::db::Database;

mod closing;
pub use closing::{Closing, InUse, unfinished_run};

/// How soon a bot that a stop did not end is stopped again.
const STOP_AGAIN: Duration = Duration::seconds(30);

/// Every session with a live agent, by chat session id.
pub type Live = HashMap<String, SessionLiveness>;

/// Starts the text of [`TurnRefused::Busy`]. Clients match on it.
pub const WORKSPACE_BUSY: &str = "workspace_busy:";

/// Whether an error text says that a bot has the workspace's turn, so that
/// nothing was sent and the same send can work later.
pub fn is_workspace_busy(error: &str) -> bool {
    error.contains(WORKSPACE_BUSY)
}

/// Why a turn may not start. Nothing was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnRefused {
    /// A bot is editing files.
    Busy { bot: String },
    /// An agent of a bot goes on although the Claudette that started it ended.
    Left { bot: String, process: String },
    /// A workflow's command runs, or something it left behind.
    Command { step: String },
    /// The step of a workflow pushes and opens a pull request.
    PullRequest { step: String },
    /// The workspace is about to be archived: see [`Closing`].
    Closing,
    /// It could not be found out, which must not count as a yes.
    Failed(String),
}

impl fmt::Display for TurnRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy { bot } => write!(
                f,
                "{WORKSPACE_BUSY} the bot {bot:?} is editing files in this workspace, so nothing \
                 was sent. Send it again when the bot is done, or stop the bot."
            ),
            Self::Left { bot, process } => write!(
                f,
                "{WORKSPACE_BUSY} {process}, which the bot {bot:?} started before Claudette \
                 restarted, still works in this workspace, so nothing was sent. Send it again \
                 when that process has ended."
            ),
            Self::Command { step } => write!(
                f,
                "{WORKSPACE_BUSY} the command of the workflow's step {step:?} is running in this \
                 workspace, so nothing was sent. Send it again when the command is done, or stop \
                 the run."
            ),
            Self::PullRequest { step } => write!(
                f,
                "{WORKSPACE_BUSY} the workflow's step {step:?} is opening a pull request from this \
                 workspace, so nothing was sent. Send it again when that is done, or stop the run."
            ),
            // Also busy: if the archive does not happen, the same send works.
            Self::Closing => write!(
                f,
                "{WORKSPACE_BUSY} the workspace is being archived, so nothing was sent."
            ),
            Self::Failed(e) => write!(f, "could not check whose turn it is: {e}"),
        }
    }
}

impl From<TurnRefused> for String {
    fn from(e: TurnRefused) -> Self {
        e.to_string()
    }
}

/// What a bot waits for. Stored as the run's `waiting_for`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocker {
    /// The agent of this chat works, or is about to, or asks something.
    Chat(String),
    /// Claude Remote Control is on in this chat. Its turns begin outside
    /// Claudette, where nobody can hold them back.
    RemoteControl(String),
    /// Another bot that edits files, in this session. Empty for one that is
    /// next and has no session yet.
    Bot(String),
}

impl fmt::Display for Blocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Chat(session) => write!(f, "chat:{session}"),
            Self::RemoteControl(session) => write!(f, "remote_control:{session}"),
            Self::Bot(session) => write!(f, "bot:{session}"),
        }
    }
}

/// Who has a workspace's turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Editor {
    pub run_id: String,
    #[serde(skip)]
    pub action_id: String,
    /// Only a bot of this app has one. Empty otherwise, also for an agent that
    /// outlived the app.
    pub session_id: String,
    /// The bot's name, for people. Otherwise the step.
    pub bot: String,
    pub kind: EditorKind,
    /// The process of an agent that outlived the app, for people.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorKind {
    /// A bot that edits files, or whose changes are being committed.
    Bot,
    /// The command of a workflow's step. It edits nothing, but what it says is
    /// only worth something if nobody else does either.
    Command,
    /// A step that pushes the approved commit and opens its pull request.
    PullRequest,
}

impl Editor {
    fn refusal(self) -> TurnRefused {
        if let Some(process) = self.left {
            return TurnRefused::Left {
                bot: self.bot,
                process,
            };
        }
        match self.kind {
            EditorKind::Bot => TurnRefused::Busy { bot: self.bot },
            EditorKind::Command => TurnRefused::Command { step: self.bot },
            EditorKind::PullRequest => TurnRefused::PullRequest { step: self.bot },
        }
    }

    fn is(&self, run_id: &str, action_id: &str) -> bool {
        self.run_id == run_id && self.action_id == action_id
    }
}

/// One per app process.
#[derive(Default)]
pub struct WorkspaceTurns {
    workspaces: Mutex<HashMap<String, Arc<WorkspaceTurn>>>,
    signal: Arc<Signal>,
}

struct WorkspaceTurn {
    workspace_id: String,
    signal: Arc<Signal>,
    /// Held while somebody finds out whether a turn may start.
    door: Arc<tokio::sync::Mutex<()>>,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    /// Chat turns that may start and are not live yet, per session.
    starting: HashMap<String, usize>,
    /// The same for the sessions of read-only bots, which hold up no bot but
    /// the one that goes on there.
    reading: HashMap<String, usize>,
    /// Somebody holds a [`Closing`].
    closing: bool,
    /// The bot this process gave the turn to. Kept past the end of its row,
    /// until its session is idle.
    editor: Option<Editor>,
    /// It was found to be done, and [`WorkspaceTurns::released`] has not said
    /// so yet.
    released: bool,
    /// When the editor's session was last stopped for what it still did after
    /// its report.
    stopped_at: Option<DateTime<Utc>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// A chat turn on its way. Keep it until the live session shows the turn, or
/// the send failed.
#[must_use = "the turn no longer counts once this is dropped"]
pub struct StartedTurn(Option<(Arc<WorkspaceTurn>, Starting)>);

enum Starting {
    Chat(String),
    ReadOnly(String),
}

fn one_less(starting: &mut HashMap<String, usize>, session: &str) {
    if let Some(count) = starting.get_mut(session) {
        *count -= 1;
        if *count == 0 {
            starting.remove(session);
        }
    }
}

impl Drop for StartedTurn {
    fn drop(&mut self) {
        let Some((turn, starting)) = self.0.take() else {
            return;
        };
        let mut seen = lock(&turn.seen);
        match starting {
            Starting::Chat(session) => one_less(&mut seen.starting, &session),
            Starting::ReadOnly(session) => one_less(&mut seen.reading, &session),
        }
        drop(seen);
        // It is live now, or its send failed.
        turn.signal.changed(&turn.workspace_id);
    }
}

/// Why a bot has to wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Blocked {
    pub blocker: Blocker,
    /// What had changed in the workspace before that was found out.
    pub seen: u64,
}

/// The turn is free, and stays so until this is dropped or recorded.
pub(super) struct Taking {
    _door: OwnedMutexGuard<()>,
    turn: Arc<WorkspaceTurn>,
    seen: u64,
}

impl Taking {
    /// Give the turn to `editor` if `write` says so, which saves the session
    /// in the agent's row. The bot of another
    /// process may have been faster.
    pub(super) fn record(
        self,
        db: &Database,
        editor: Editor,
        write: impl FnOnce(&Database) -> Result<bool, StoreError>,
    ) -> Result<Result<bool, Blocked>, StoreError> {
        // Held on `db`'s own connection, so `write` writes inside it.
        let tx = db.workflow_tx()?;
        if let Some(other) = recorded_editor(db, &self.turn.workspace_id)?
            && !other.is(&editor.run_id, &editor.action_id)
        {
            return Ok(Err(Blocked {
                blocker: Blocker::Bot(other.session_id),
                seen: self.seen,
            }));
        }
        let written = write(db)?;
        if written {
            db.set_workflow_run_waiting(&editor.run_id, None)?;
            tx.commit()?;
            let mut seen = lock(&self.turn.seen);
            seen.editor = Some(editor);
            seen.stopped_at = None;
        }
        Ok(Ok(written))
    }
}

impl WorkspaceTurns {
    fn of(&self, workspace_id: &str) -> Arc<WorkspaceTurn> {
        lock(&self.workspaces)
            .entry(workspace_id.to_string())
            .or_insert_with(|| {
                Arc::new(WorkspaceTurn {
                    workspace_id: workspace_id.to_string(),
                    signal: self.signal.clone(),
                    door: Arc::default(),
                    seen: Mutex::default(),
                })
            })
            .clone()
    }

    /// The workspaces something is remembered about.
    pub(super) fn known(&self) -> HashSet<String> {
        let mut known = self.signal.known();
        known.extend(lock(&self.workspaces).keys().cloned());
        known
    }

    /// Something happened in the workspace that may let a waiting bot begin,
    /// or end a bot's turn: an agent does less than before, or a run changed.
    /// Call it after the change. [`super::executor::Executor::watch_turns`]
    /// then looks.
    pub fn changed(&self, workspace_id: &str) {
        self.signal.changed(workspace_id);
    }

    /// Changes whenever a bot of this process is done, for whoever was refused
    /// with [`TurnRefused::Busy`] and tries again.
    pub fn freed(&self) -> watch::Receiver<u64> {
        self.signal.freed()
    }

    /// The app shuts down: the loops that wait for [`Self::closed`] end.
    pub fn close(&self) {
        self.signal.close();
    }

    pub async fn closed(&self) {
        self.signal.closed().await;
    }

    /// Forget a deleted workspace, unless somebody is at its door or a turn is
    /// on its way or a bot's own: whoever is keeps the `Arc`, which can only be
    /// copied under the map's lock.
    pub(super) fn forget(&self, workspace_id: &str) {
        let mut workspaces = lock(&self.workspaces);
        let unused = |turn: &Arc<WorkspaceTurn>| {
            Arc::strong_count(turn) == 1 && lock(&turn.seen).editor.is_none()
        };
        if workspaces.get(workspace_id).is_none_or(unused) {
            workspaces.remove(workspace_id);
            self.signal.forget(workspace_id);
        }
    }

    /// Ask for a turn in `session`. Every start of one goes through here,
    /// before anything is saved or sent for it. `live` is only awaited when it
    /// matters.
    pub async fn begin(
        &self,
        db_path: &Path,
        session: &str,
        live: impl Future<Output = Live> + Send,
    ) -> Result<StartedTurn, TurnRefused> {
        let failed = |e: rusqlite::Error| TurnRefused::Failed(e.to_string());
        let (workspace_id, reads_only) = {
            let db = Database::open(db_path).map_err(failed)?;
            let Some(chat) = db.get_chat_session(session).map_err(failed)? else {
                // The caller says what is wrong.
                return Ok(StartedTurn(None));
            };
            let reads_only = reads_only(&db, session).map_err(failed)?;
            (chat.workspace_id, reads_only)
        };
        let turn = self.of(&workspace_id);
        if reads_only {
            return begin_reading(turn, session).await;
        }
        let _door = turn.door.lock().await;
        if lock(&turn.seen).closing {
            return Err(TurnRefused::Closing);
        }
        let editor = editor_of(&turn, db_path, &workspace_id, live).await;
        if let Some(editor) = editor.map_err(failed)?
            && editor.session_id != session
        {
            return Err(editor.refusal());
        }
        *lock(&turn.seen)
            .starting
            .entry(session.to_string())
            .or_default() += 1;
        let chat = Starting::Chat(session.to_string());
        Ok(StartedTurn(Some((turn.clone(), chat))))
    }

    /// The bot that has the workspace's turn, if one has.
    pub async fn editor(
        &self,
        db_path: &Path,
        workspace_id: &str,
        live: impl Future<Output = Live> + Send,
    ) -> rusqlite::Result<Option<Editor>> {
        editor_of(&self.of(workspace_id), db_path, workspace_id, live).await
    }

    /// The turn for the bot of `run_id` and `action_id`, or what it has to
    /// wait for: any agent that works here, its own session included, and any
    /// editing bot that was called before it.
    pub(super) async fn take(
        &self,
        db_path: &Path,
        workspace_id: &str,
        run_id: &str,
        action_id: &str,
        live: impl Future<Output = Live> + Send,
    ) -> rusqlite::Result<Result<Taking, Blocked>> {
        let turn = self.of(workspace_id);
        // Before the look, so that a change during it is noticed.
        let seen = self.signal.changes(workspace_id);
        let blocked = |blocker| Ok(Err(Blocked { blocker, seen }));
        let door = turn.door.clone().lock_owned().await;
        let (starting, closing) = {
            let seen = lock(&turn.seen);
            (seen.starting.keys().next().cloned(), seen.closing)
        };
        if closing {
            return blocked(Blocker::Bot(String::new()));
        }
        if let Some(session) = starting {
            return blocked(Blocker::Chat(session));
        }
        let live = live.await;
        let editor = editor_of(&turn, db_path, workspace_id, async { live.clone() }).await?;
        let has_turn = match editor {
            Some(editor) if !editor.is(run_id, action_id) => {
                return blocked(Blocker::Bot(editor.session_id));
            }
            editor => editor.is_some(),
        };
        let db = Database::open(db_path)?;
        let mut working: Vec<_> = live
            .iter()
            .filter(|(_, l)| !l.idle() || l.remote_control)
            .collect();
        // The same answer each time, so the card does not flicker.
        working.sort_by_key(|(session, l)| (l.idle(), *session));
        for (session, l) in working {
            let here = db
                .get_chat_session(session)?
                .is_some_and(|c| c.workspace_id == workspace_id);
            if !here || reads_only(&db, session)? {
                continue;
            }
            return blocked(match l.idle() {
                false => Blocker::Chat(session.clone()),
                true => Blocker::RemoteControl(session.clone()),
            });
        }
        // One that has the turn already, and gets another message, is not
        // waiting in line.
        if !has_turn && let Some(session) = next_in_line(&db, workspace_id, run_id)? {
            return blocked(Blocker::Bot(session));
        }
        Ok(Ok(Taking {
            _door: door,
            turn,
            seen,
        }))
    }

    /// What a bot that goes on in `session` waits for, if a turn runs there or
    /// is on its way, whoever began it.
    pub(super) async fn taken(
        &self,
        workspace_id: &str,
        session: &str,
        live: impl Future<Output = Option<SessionLiveness>> + Send,
    ) -> Option<Blocked> {
        // Before the look, so that a change during it is noticed.
        let seen = self.signal.changes(workspace_id);
        let turn = self.of(workspace_id);
        let starts = {
            let seen = lock(&turn.seen);
            seen.starting.contains_key(session) || seen.reading.contains_key(session)
        };
        let busy = starts || live.await.is_some_and(|live| !live.idle());
        busy.then(|| Blocked {
            blocker: Blocker::Chat(session.into()),
            seen,
        })
    }

    /// The bot this process gave the workspace's turn to.
    pub(super) fn given_to(&self, workspace_id: &str) -> Option<Editor> {
        let turn = lock(&self.workspaces).get(workspace_id)?.clone();
        let seen = lock(&turn.seen);
        seen.editor.clone()
    }

    /// Whether to stop what the workspace's editor still does after its report.
    /// A stop that did not help is only tried again after [`STOP_AGAIN`].
    pub(super) fn may_stop(&self, workspace_id: &str, now: DateTime<Utc>) -> bool {
        let turn = self.of(workspace_id);
        let mut seen = lock(&turn.seen);
        let wait = seen.stopped_at.is_some_and(|at| now - at < STOP_AGAIN);
        if !wait {
            seen.stopped_at = Some(now);
        }
        !wait
    }

    /// Whether the workspace's turn came free since the last call.
    pub(super) fn released(&self, workspace_id: &str) -> bool {
        let turn = lock(&self.workspaces).get(workspace_id).cloned();
        turn.is_some_and(|turn| std::mem::take(&mut lock(&turn.seen).released))
    }

    /// The run's bot was refused. Follow it with [`Self::recheck`] as soon as
    /// the bot can be tried again.
    pub(super) fn wait(&self, run_id: &str, workspace_id: &str, blocked: &Blocked) {
        self.signal.wait(run_id, workspace_id, blocked.seen);
    }

    /// The run's bot is being tried, or the run is over.
    pub(super) fn no_longer_waits(&self, run_id: &str) {
        self.signal.no_longer_waits(run_id);
    }

    pub(super) fn recheck(&self, run_id: &str) {
        self.signal.recheck(run_id);
    }

    /// The runs that wait in the workspace, in no order: [`Self::take`] keeps
    /// that.
    pub(super) fn waiting_in(&self, workspace_id: &str) -> Vec<String> {
        self.signal.waiting_in(workspace_id)
    }

    /// Return when [`Self::due`] may have something.
    pub(super) async fn wait_until_due(&self) {
        self.signal.wait_until_due().await;
    }

    /// The workspaces to look at now, except those somebody looks at.
    pub(super) fn due(&self) -> Vec<Look> {
        self.signal.take_due()
    }

    /// Make every workspace due where a bot has or waits for a turn.
    pub(super) fn look_everywhere(&self) {
        self.signal.look_at(self.in_use());
    }

    /// The workspaces where a bot has or waits for a turn.
    pub(super) fn in_use(&self) -> HashSet<String> {
        let mut in_use = self.signal.waited_for();
        for (id, turn) in lock(&self.workspaces).iter() {
            let seen = lock(&turn.seen);
            if seen.editor.is_some() || seen.released {
                in_use.insert(id.clone());
            }
        }
        in_use
    }
}

/// The session of the first editing bot that was called before `run_id` and is
/// not done. An empty text if it has none yet, or if it is no bot.
fn next_in_line(
    db: &Database,
    workspace_id: &str,
    run_id: &str,
) -> rusqlite::Result<Option<String>> {
    let before = db.workflow_agents_called_before(workspace_id, run_id)?;
    let next = before
        .into_iter()
        .find(|(_, bot)| stored_access(bot.clone()).edits_files());
    if let Some((session, _)) = next {
        return Ok(Some(session.unwrap_or_default()));
    }
    let command = db.workflow_command_called_before(workspace_id, run_id)?;
    Ok(command.then(String::new))
}

/// The turn of a read-only bot's session. It waits for nobody, except to learn
/// whether a workspace that is being looked at is really closed.
async fn begin_reading(
    turn: Arc<WorkspaceTurn>,
    session: &str,
) -> Result<StartedTurn, TurnRefused> {
    let begin = || {
        let mut seen = lock(&turn.seen);
        if seen.closing {
            return Err(TurnRefused::Closing);
        }
        *seen.reading.entry(session.to_string()).or_default() += 1;
        let reading = Starting::ReadOnly(session.to_string());
        Ok(StartedTurn(Some((turn.clone(), reading))))
    };
    if let Ok(begun) = begin() {
        return Ok(begun);
    }
    let _door = turn.door.lock().await;
    begin()
}

/// Whether `session` belongs to a bot that cannot edit.
fn reads_only(db: &Database, session: &str) -> rusqlite::Result<bool> {
    Ok(session_bot(db, session)?.is_some_and(|access| !access.edits_files()))
}

async fn editor_of(
    turn: &WorkspaceTurn,
    db_path: &Path,
    workspace_id: &str,
    live: impl Future<Output = Live> + Send,
) -> rusqlite::Result<Option<Editor>> {
    // The memory first: a row that ends in between is still found there.
    let known = lock(&turn.seen).editor.clone();
    let recorded = recorded_editor(&Database::open(db_path)?, workspace_id)?;
    if recorded.is_some() {
        return Ok(recorded);
    }
    let Some(known) = known else { return Ok(None) };
    if live.await.get(&known.session_id).is_some_and(|l| !l.idle()) {
        return Ok(Some(known));
    }
    let mut seen = lock(&turn.seen);
    if seen.editor.as_ref() == Some(&known) {
        seen.editor = None;
        seen.released = true;
        drop(seen);
        turn.signal.free();
        turn.signal.changed(workspace_id);
    }
    Ok(None)
}

/// The bot that has the turn by what is saved, also one of another process.
/// This is all a process without bots, such as the standalone server, needs.
pub fn recorded_editor(db: &Database, workspace_id: &str) -> rusqlite::Result<Option<Editor>> {
    // First: the row of its bot may be at work again already, and would let
    // messages into the bot's own chat.
    let left = left_editor(db, workspace_id)?;
    if left.is_some() {
        return Ok(left);
    }
    for row in db.workflow_agents_at_work(workspace_id)? {
        if !stored_access(row.bot_config).edits_files()
            || !row
                .claimed_by
                .as_deref()
                .and_then(ClaimOwner::parse)
                .is_some_and(|owner| owner.is_running())
        {
            continue;
        }
        return Ok(Some(Editor {
            run_id: row.run_id,
            action_id: row.action_id,
            session_id: row.session_id,
            bot: row.bot,
            kind: EditorKind::Bot,
            left: None,
        }));
    }
    // One whose action is closed counts whoever began it: nobody has seen the
    // end of it yet.
    let has_turn = |closed: bool, claimed_by: &Option<String>| {
        let owner = claimed_by.as_deref().and_then(ClaimOwner::parse);
        closed || owner.is_some_and(|owner| owner.is_running())
    };
    let mut commands = db.workflow_commands_at_work()?.into_iter();
    let running =
        commands.find(|c| c.workspace_id == workspace_id && has_turn(c.closed, &c.claimed_by));
    if let Some(c) = running {
        return Ok(Some(Editor {
            run_id: c.run_id,
            action_id: c.action_id,
            session_id: String::new(),
            bot: c.step,
            kind: EditorKind::Command,
            left: None,
        }));
    }
    let mut opening = db.workflow_pull_requests_at_work()?.into_iter();
    let opening =
        opening.find(|p| p.workspace_id == workspace_id && has_turn(p.closed, &p.claimed_by));
    if let Some(p) = opening {
        return Ok(Some(Editor {
            run_id: p.run_id,
            action_id: p.action_id,
            session_id: String::new(),
            bot: p.step,
            kind: EditorKind::PullRequest,
            left: None,
        }));
    }
    Ok(None)
}

/// [`TurnRefused::Busy`] when a bot other than `session`'s own has the turn,
/// from the database alone: for a process that runs no bots.
pub fn check_recorded(db: &Database, session: &str) -> Result<(), TurnRefused> {
    let failed = |e: rusqlite::Error| TurnRefused::Failed(e.to_string());
    let Some(chat) = db.get_chat_session(session).map_err(failed)? else {
        return Ok(());
    };
    match recorded_editor(db, &chat.workspace_id).map_err(failed)? {
        Some(editor)
            if editor.session_id != session && !reads_only(db, session).map_err(failed)? =>
        {
            Err(editor.refusal())
        }
        _ => Ok(()),
    }
}
