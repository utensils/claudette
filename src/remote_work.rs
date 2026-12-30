//! Agent work a remote person started, and stopping it when they are
//! removed (issue #1487).
//!
//! A session keeps what it started in memory, which is gone once its grace
//! period or the app ends. So every start by a remote person is also a row
//! in `remote_work` ([`crate::db::Database::begin_remote_chat`] and the
//! other methods there). The rules:
//!
//! - **Who can be removed.** A person of another relay account (their grant
//!   no longer gives them the whole machine, or their identity was replaced
//!   by one the owner compared), and a directly paired device (its session
//!   is no longer in `server.toml`). Lowering a role removes nobody (D102).
//! - **Whose work it is.** Everybody who prompted a chat since the machine's
//!   owner last did ([`Starts::takes_over`]). The owner's own prompt or
//!   resume deletes the rows, so a later removal never touches it. An agent
//!   takes nothing over: what it schedules belongs to whoever started it.
//! - **Races.** A removal marks the rows in the transaction that takes the
//!   access away, and a start checks the access in the transaction that
//!   writes its row. SQLite serializes the two: the start is refused, or
//!   its row is there to be marked.
//! - **Stopping.** The mark stays until the program that runs the work (its
//!   `host`) has stopped it, so a stop that failed is tried again, also
//!   after a restart. A process that died left nothing to stop: its row is
//!   deleted at the next try.
//! - **Not stopping the owner's.** The owner's prompt holds the chat's lock
//!   for reading until its rows are gone, and a stop holds it for writing
//!   while it checks the row and stops ([`chat_lock`]).
//!   A takeover that the database does not take counts all the same, and is
//!   written later ([`save_takeovers`]).
//! - **Order.** Prompts wait for each other, so whose a chat is follows the
//!   order in which their messages are saved ([`saving`]): the owner takes
//!   over what was started before theirs, not what waits behind it.
//! - **A revoked paired device.** Only a session that a second, later look at
//!   `server.toml` misses too has ended, unless this process revoked it
//!   ([`session_revoked`]). A file without its list of sessions says nothing.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};

use tokio::sync::{Notify, OwnedRwLockReadGuard, RwLock};

use crate::db::Database;
use crate::db::remote_work::Rows;
use crate::factory::starter::Starter;
use crate::remote_access::CallerContext;

/// `disabled_reason` of a routine or wake-up whose creator was removed.
pub const ROUTINE_STARTER_REMOVED: &str = "starter_removed";

/// `last_error` of such a routine.
pub const ROUTINE_STARTER_REMOVED_BODY: &str =
    "The person who set this up lost access to this machine";

/// What a start is refused with when its person was removed meanwhile.
pub const NO_ACCESS_MESSAGE: &str =
    "you no longer have access to this machine; nothing was started";

/// What an agent is refused that would set up, change or resume a routine of
/// a removed person.
pub const ROUTINE_NOT_THE_AGENTS_MESSAGE: &str = "the person this routine belongs to no longer has \
     access to this machine; only the owner can set it up again";

/// One piece of work somebody started.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Work {
    /// The agent of a chat session.
    Chat(String),
    /// A factory run.
    Run(String),
    /// A routine or wake-up. Never stopped, only disabled.
    Routine(String),
}

impl Work {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Chat(_) => "chat",
            Self::Run(_) => "run",
            Self::Routine(_) => "routine",
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Chat(id) | Self::Run(id) | Self::Routine(id) => id,
        }
    }
}

/// On whose behalf something starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartedBy {
    /// The machine's owner, at this machine or from a device of their own
    /// relay account. Nothing removes them.
    Owner,
    /// Somebody who can be removed.
    Remote(Starts),
    /// An agent on this machine, in this chat when it said which.
    Agent { chat_session_id: Option<String> },
}

/// A remote person who starts something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Starts {
    /// A [`Starter::Person`] or a [`Starter::PairedDevice`].
    pub starter: Starter,
    /// They act as the machine's owner (D101): a paired device with the
    /// Owner role. The work is then no longer anybody else's.
    pub takes_over: bool,
}

impl StartedBy {
    /// Who an authenticated remote call is for. `Err` for a person who
    /// cannot be told apart from others the way grants are.
    pub fn caller(caller: &CallerContext) -> Result<Self, String> {
        match Starter::from_caller(caller).map_err(|e| e.to_string())? {
            Starter::Local | Starter::OwnDevice { .. } => Ok(Self::Owner),
            starter => {
                let takes_over =
                    matches!(starter, Starter::PairedDevice { .. }) && caller.is_owner_acting();
                Ok(Self::Remote(Starts {
                    starter,
                    takes_over,
                }))
            }
        }
    }
}

/// What a removal changed besides asking for stops.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removed {
    /// Factories that were paused.
    pub factories: Vec<String>,
    /// How many routines and wake-ups were disabled.
    pub routines: usize,
}

impl Removed {
    pub fn is_empty(&self) -> bool {
        self.factories.is_empty() && self.routines == 0
    }

    fn merge(&mut self, other: Self) {
        self.factories.extend(other.factories);
        self.routines += other.routines;
    }
}

static LOCKS: LazyLock<Mutex<HashMap<String, Weak<RwLock<()>>>>> = LazyLock::new(Default::default);
static STARTING: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Default::default);
static REMOVED: LazyLock<Mutex<Removed>> = LazyLock::new(Default::default);
static REVOKED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
/// What the owner took over that is not written yet, by database.
static UNSAVED: Mutex<Vec<(PathBuf, Rows)>> = Mutex::new(Vec::new());
static CHANGED: LazyLock<Arc<Notify>> = LazyLock::new(Default::default);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The lock between the owner taking `chat_session_id` over (read) and a
/// removal stopping it (write). Always taken before the locks of a send.
pub fn chat_lock(chat_session_id: &str) -> Arc<RwLock<()>> {
    let mut locks = lock(&LOCKS);
    if let Some(found) = locks.get(chat_session_id).and_then(Weak::upgrade) {
        return found;
    }
    locks.retain(|_, l| l.strong_count() > 0);
    let new = Arc::new(RwLock::new(()));
    locks.insert(chat_session_id.to_string(), Arc::downgrade(&new));
    new
}

/// A remote person's prompt that this process is delivering. Until it is
/// dropped a stop of the chat waits: it would find no agent yet.
#[derive(Debug)]
pub struct Starting(String);

impl Starting {
    pub fn new(chat_session_id: &str) -> Self {
        *lock(&STARTING)
            .entry(chat_session_id.to_string())
            .or_default() += 1;
        Self(chat_session_id.to_string())
    }

    /// Whether this is the only prompt being delivered to its chat.
    pub fn is_alone(&self) -> bool {
        lock(&STARTING).get(&self.0).is_none_or(|n| *n == 1)
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        let mut starting = lock(&STARTING);
        if let Some(n) = starting.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                starting.remove(&self.0);
            }
        }
        drop(starting);
        changed();
    }
}

impl From<StartedBy> for PromptBy {
    /// An agent's prompt takes nothing over and adds nobody.
    fn from(by: StartedBy) -> Self {
        match by {
            StartedBy::Owner => Self::Owner,
            StartedBy::Remote(starts) => Self::Remote(starts),
            StartedBy::Agent { .. } => Self::Agent,
        }
    }
}

/// On whose behalf a prompt goes to a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptBy {
    /// The machine's owner.
    Owner,
    /// Somebody who can be removed.
    Remote(Starts),
    /// The scheduler, for whoever's routine this is.
    Routine(String),
    /// An agent on this machine. The chat stays whose it was.
    Agent,
}

/// A prompt on its way to a chat, from [`Self::begin`] to [`Self::finish`].
/// Dropped without the latter (the call was cancelled), the rows it wrote
/// stay, since its agent may have started.
#[derive(Debug)]
pub struct ChatStart {
    prompt: Arc<Prompt>,
    /// While the owner takes the chat over.
    _taking_over: Option<OwnedRwLockReadGuard<()>>,
    starting: Option<Starting>,
}

#[derive(Debug)]
struct Prompt {
    db_path: PathBuf,
    host: &'static str,
    chat: String,
    by: PromptBy,
    /// What a prompt that takes the chat over found when it began, and then
    /// when it was saved.
    found: Mutex<Option<Rows>>,
}

tokio::task_local! {
    /// The prompt that the current task delivers ([`ChatStart::deliver`]).
    static DELIVERING: Arc<Prompt>;
}

/// The message of the prompt that the current task delivers to
/// `chat_session_id` is saved, or queued, next. Call it under the lock that
/// puts the chat's messages in order. `Err`: its person was removed while it
/// waited, and it must be neither saved nor sent.
pub fn saving(db: &Database, chat_session_id: &str) -> Result<(), String> {
    db.run_prompted(chat_session_id)
        .map_err(|e| e.to_string())?;
    DELIVERING
        .try_with(|prompt| match prompt.chat == chat_session_id {
            true => prompt.saving(db),
            false => Ok(()),
        })
        .unwrap_or(Ok(()))
}

impl Prompt {
    fn takes_over(&self) -> bool {
        match &self.by {
            PromptBy::Owner => true,
            PromptBy::Remote(starts) => starts.takes_over,
            PromptBy::Routine(_) | PromptBy::Agent => false,
        }
    }

    fn saving(&self, db: &Database) -> Result<(), String> {
        let failed = |e: rusqlite::Error| e.to_string();
        if self.takes_over() {
            *lock(&self.found) = Some(db.chat_rows(&self.chat).map_err(failed)?);
        }
        let allowed = match &self.by {
            PromptBy::Owner | PromptBy::Agent => Ok(true),
            PromptBy::Remote(s) => db.save_remote_chat(self.host, &self.chat, &s.starter),
            PromptBy::Routine(id) => db.begin_routine_chat(id, &self.chat),
        };
        match allowed.map_err(failed)? {
            true => Ok(()),
            false => Err(self.refusal()),
        }
    }

    fn refusal(&self) -> String {
        match self.by {
            PromptBy::Routine(_) => ROUTINE_STARTER_REMOVED_BODY,
            _ => NO_ACCESS_MESSAGE,
        }
        .into()
    }
}

impl ChatStart {
    /// Before the prompt is handed over, and before any lock of the send.
    /// `Err`: the person was removed, or that could not be recorded, and
    /// nothing may be sent.
    pub async fn begin(
        db_path: &Path,
        host: &'static str,
        chat: &str,
        by: PromptBy,
    ) -> Result<Self, String> {
        let open = || Database::open(db_path).map_err(|e| e.to_string());
        let by = match by {
            // A routine nobody can be removed from is the owner's.
            PromptBy::Routine(id)
                if !open()?.routine_is_remote(&id).map_err(|e| e.to_string())? =>
            {
                PromptBy::Owner
            }
            by => by,
        };
        let prompt = Prompt {
            db_path: db_path.to_path_buf(),
            host,
            chat: chat.to_string(),
            by,
            found: Mutex::default(),
        };
        let by = &prompt.by;
        let taking_over = match prompt.takes_over() {
            true => {
                let guard = chat_lock(chat).read_owned().await;
                let found = open()?.chat_rows(chat).map_err(|e| e.to_string())?;
                *lock(&prompt.found) = Some(found);
                Some(guard)
            }
            false => None,
        };
        // Before the row: a stop that sees the row must also see this.
        let starting =
            matches!(by, PromptBy::Remote(_) | PromptBy::Routine(_)).then(|| Starting::new(chat));
        let allowed = match by {
            PromptBy::Owner | PromptBy::Agent => true,
            PromptBy::Remote(starts) => open()?
                .begin_remote_chat(host, chat, &starts.starter)
                .map_err(|e| e.to_string())?,
            PromptBy::Routine(id) => open()?
                .begin_routine_chat(id, chat)
                .map_err(|e| e.to_string())?,
        };
        if !allowed {
            return Err(prompt.refusal());
        }
        Ok(Self {
            prompt: Arc::new(prompt),
            _taking_over: taking_over,
            starting,
        })
    }

    /// Hand the prompt over. The host calls [`saving`] once it is its turn.
    pub async fn deliver<F: Future>(&self, send: F) -> F::Output {
        DELIVERING.scope(Arc::clone(&self.prompt), send).await
    }

    /// As [`saving`], for a prompt that is not under [`Self::deliver`].
    pub fn saving(&self, db: &Database) -> Result<(), String> {
        self.prompt.saving(db)
    }

    /// The prompt was delivered, or not. A person removed meanwhile has
    /// their stop asked for, which the host then carries out. Never fails
    /// the prompt: a row that cannot be updated is still there to be marked.
    pub fn finish(self, delivered: bool) {
        let alone = self.starting.as_ref().is_none_or(Starting::is_alone);
        let p = &*self.prompt;
        let (host, chat) = (p.host, p.chat.as_str());
        // Its own row is not among them: that was written again since.
        if let Some(rows) = lock(&p.found).take().filter(|_| delivered) {
            take_over(&p.db_path, rows);
        }
        let done = Database::open(&p.db_path).and_then(|db| match (&p.by, delivered) {
            (PromptBy::Owner | PromptBy::Agent, _) => Ok(()),
            (PromptBy::Remote(s), true) => db.confirm_remote_chat(host, chat, &s.starter).map(drop),
            (PromptBy::Routine(id), true) => db.confirm_routine_chat(id, chat).map(drop),
            // Another prompt of theirs may have started the agent.
            (_, false) if !alone => Ok(()),
            (PromptBy::Remote(s), false) => db.abandon_remote_chat(host, chat, &s.starter),
            (PromptBy::Routine(id), false) => db.abandon_routine_chat(id, chat),
        });
        if let Err(error) = done {
            tracing::warn!(target: "claudette::relay", %chat, %error, "could not record who prompted a chat");
        }
    }
}

/// The owner has what `rows` are about, from now on, whether or not that can
/// be written now: their agent may run already.
fn take_over(db_path: &Path, rows: Rows) {
    if rows.is_empty() {
        return;
    }
    let saved = Database::open(db_path).and_then(|db| db.take_over_rows(&rows));
    if let Err(error) = saved {
        tracing::warn!(target: "claudette::relay", %error, "could not record that a chat is the owner's now; trying again");
        lock(&UNSAVED).push((db_path.to_path_buf(), rows));
        changed();
    }
}

/// Write the takeovers of `db_path` that failed before.
pub fn save_takeovers(db: &Database, db_path: &Path) -> rusqlite::Result<()> {
    let mut unsaved = lock(&UNSAVED);
    let mut result = Ok(());
    unsaved.retain(|(path, rows)| {
        if path == db_path && result.is_ok() {
            result = db.take_over_rows(rows);
            return result.is_err();
        }
        true
    });
    result
}

/// `rows` without those the owner took over, though that is not written yet.
pub fn not_taken_over(db_path: &Path, mut rows: Rows) -> Rows {
    for (path, taken) in lock(&UNSAVED).iter() {
        if path == db_path {
            rows.remove(taken);
        }
    }
    rows
}

tokio::task_local! {
    /// The program, and who the factory runs are for that the current call
    /// starts ([`starting_runs`]).
    static STARTING_RUNS: (&'static str, Starter);
}

/// Run a call of `starter` that starts factory runs in `host`. The host calls
/// [`run_planned`] for each.
pub async fn starting_runs<F: Future>(host: &'static str, starter: Starter, call: F) -> F::Output {
    STARTING_RUNS.scope((host, starter), call).await
}

/// The run exists and nothing of it was started yet: from here on it is the
/// caller's, whatever becomes of the call. `Err`: that could not be recorded,
/// or the caller was removed meanwhile, and the run must not start.
pub fn run_planned(db: &Database, run_id: &str) -> Result<(), String> {
    let recorded = STARTING_RUNS
        .try_with(|(host, starter)| db.record_remote_run(host, run_id, starter))
        .unwrap_or(Ok(true));
    match recorded.map_err(|e| e.to_string())? {
        true => Ok(()),
        false => {
            // Its row is there, and goes at the next look.
            changed();
            Err(NO_ACCESS_MESSAGE.into())
        }
    }
}

/// The run failed to start. If its prompt was never delivered, it is nobody's:
/// it can have been meant for a chat where somebody else's agent runs. Best
/// effort: a row that stays is one whose stop finds nothing, or that agent.
pub fn run_failed(db: &Database, run_id: &str) {
    if let Err(error) = db.abandon_remote_run(run_id) {
        tracing::warn!(target: "claudette::relay", run_id, %error, "could not forget who started a run that failed to start");
    }
}

/// Whether a remote person's prompt is being delivered to the chat.
pub fn is_starting(chat_session_id: &str) -> bool {
    lock(&STARTING).contains_key(chat_session_id)
}

/// A pairing or a pending stop changed: have the host look now rather than
/// at its next interval.
pub fn changed() {
    CHANGED.notify_one();
}

/// This process is revoking a paired session: it has ended as soon as
/// `server.toml` no longer holds it.
pub fn session_revoked(session_id: String) {
    lock(&REVOKED).insert(session_id);
    changed();
}

/// Whether [`session_revoked`] was told of it.
pub fn was_revoked(session_id: &str) -> bool {
    lock(&REVOKED).contains(session_id)
}

/// As [`changed`], after a write that took access away. What it changed is
/// kept until the host tells the window ([`take_removed`]).
pub fn access_changed(removed: Removed) {
    lock(&REMOVED).merge(removed);
    changed();
}

/// What removals changed since the last time this was called.
pub fn take_removed() -> Removed {
    std::mem::take(&mut *lock(&REMOVED))
}

/// Woken by [`changed`]. One waiter per process.
pub fn changes() -> Arc<Notify> {
    Arc::clone(&CHANGED)
}

/// The paired sessions one config file holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedSessions {
    pub config: PathBuf,
    /// Their stable ids, never the tokens.
    pub session_ids: std::collections::BTreeSet<String>,
}

#[cfg(test)]
mod tests;
