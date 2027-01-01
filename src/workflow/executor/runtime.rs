//! What an executor remembers while the app runs. Nothing here has to survive
//! a restart: the database says what is left to do.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use tokio::sync::OnceCell;

use super::super::command::StartedCommand;
use super::super::store::ClaimOwner;
use super::super::workspace_turn::WorkspaceTurns;
use crate::bots::BotPermission;
use crate::db::Database;
use crate::ops::changes::PullRequestGates;

/// One per app process.
#[derive(Default)]
pub struct WorkflowRuntime {
    owner: ClaimOwner,
    sessions: Mutex<Sessions>,
    work: Mutex<HashMap<Key, Phase>>,
    changes: Mutex<HashMap<String, (u32, Change)>>,
    /// The turns this process began for agents.
    begun: Mutex<HashMap<Key, Begun>>,
    /// The agents whose changes are being committed right now.
    commits: Mutex<HashSet<Key>>,
    commands: Mutex<HashMap<Key, RunningHere>>,
    /// Shared with everything else in the app that opens pull requests.
    gates: PullRequestGates,
    pub turns: WorkspaceTurns,
    /// As if no agent an earlier start left could be stopped.
    #[cfg(test)]
    pub(super) agents_do_not_end: std::sync::atomic::AtomicBool,
}

/// A command this process runs, or a pull request it opens, from before it
/// starts until nothing of it is left, or cannot be stopped.
struct RunningHere {
    workspace_id: String,
    started: Option<StartedCommand>,
}

/// The turns of an agent.
struct Begun {
    session: String,
    /// Just before its first message was sent.
    at: Instant,
    /// The same for its last, which may be the reminder.
    last: Instant,
    /// A turn that began since `last` has ended.
    over: bool,
}

/// The diff the agents of one step are told about.
type Change = Arc<OnceCell<Option<String>>>;

/// A run and one of its actions.
type Key = (String, String);

#[derive(Default)]
struct Sessions {
    loaded: bool,
    /// Every session a bot works or worked in.
    bots: HashSet<String>,
    /// Chats a run was started from.
    origins: HashSet<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Somebody is carrying the action out right now.
    Busy,
    /// The agent got its task from this process, and its turn end will tell.
    Sent,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl WorkflowRuntime {
    pub(in crate::workflow) fn owner(&self) -> &ClaimOwner {
        &self.owner
    }

    /// One pull request at a time is opened for a workspace, whoever asks for
    /// it. Give these to every other caller of
    /// [`create_pull_request_once`](crate::ops::changes::create_pull_request_once).
    pub fn pull_request_gates(&self) -> &PullRequestGates {
        &self.gates
    }

    /// Learn the sessions of the runs in the database. Until this worked once,
    /// every session may be a bot's and the hooks look in the database.
    pub fn load_sessions(&self, db: &Database) -> rusqlite::Result<()> {
        let (bots, origins) = db.workflow_sessions()?;
        let mut sessions = lock(&self.sessions);
        sessions.bots.extend(bots);
        sessions.origins.extend(origins);
        sessions.loaded = true;
        Ok(())
    }

    /// Whether a bot may have worked in this session. A bot this process
    /// started never gets a false "no": its session is added before the write
    /// that makes it a bot's. One of another process on the same database can,
    /// until [`Self::session_bot`] or the next tick finds it. So this may only
    /// skip work, and never decide what a session is allowed.
    pub fn may_be_bot(&self, chat_session_id: &str) -> bool {
        let sessions = lock(&self.sessions);
        !sessions.loaded || sessions.bots.contains(chat_session_id)
    }

    /// Whether it is certain that it is one.
    pub fn is_known_bot(&self, chat_session_id: &str) -> bool {
        lock(&self.sessions).bots.contains(chat_session_id)
    }

    /// The access of the bot `chat_session_id` belongs to, always from the
    /// database, for whatever limits a session. A bot found here is remembered,
    /// so the hooks apply to it from now on.
    pub fn session_bot(
        &self,
        db: &Database,
        chat_session_id: &str,
    ) -> rusqlite::Result<Option<BotPermission>> {
        let bot = super::session_bot(db, chat_session_id)?;
        if bot.is_some() {
            self.add_bot(chat_session_id);
        }
        Ok(bot)
    }

    /// Whether an active run may need this session.
    pub fn may_be_needed(&self, chat_session_id: &str) -> bool {
        self.may_be_bot(chat_session_id) || lock(&self.sessions).origins.contains(chat_session_id)
    }

    pub fn add_bot(&self, chat_session_id: &str) {
        lock(&self.sessions).bots.insert(chat_session_id.into());
    }

    pub(super) fn add_origin(&self, chat_session_id: &str) {
        lock(&self.sessions).origins.insert(chat_session_id.into());
    }

    pub(super) fn known_sessions(&self) -> HashSet<String> {
        let sessions = lock(&self.sessions);
        sessions.bots.union(&sessions.origins).cloned().collect()
    }

    /// Only for a session that was deleted: a bot's must never be missing.
    pub(super) fn forget_session(&self, chat_session_id: &str) {
        let mut sessions = lock(&self.sessions);
        sessions.bots.remove(chat_session_id);
        sessions.origins.remove(chat_session_id);
        lock(&self.begun).retain(|_, begun| begun.session != chat_session_id);
    }

    /// Take an action to work on it. `None` when this process already does or
    /// did: a claim says which process has an action, this says which task.
    pub(super) fn begin(&self, run: &str, action: &str) -> Option<Busy<'_>> {
        let key = (run.to_string(), action.to_string());
        let mut work = lock(&self.work);
        if work.contains_key(&key) {
            return None;
        }
        work.insert(key.clone(), Phase::Busy);
        Some(Busy { runtime: self, key })
    }

    /// The agent has no task to end any more, so its action can be taken again.
    pub(super) fn not_sent(&self, run: &str, action: &str) {
        let key = (run.to_string(), action.to_string());
        let mut work = lock(&self.work);
        if work.get(&key) == Some(&Phase::Sent) {
            work.remove(&key);
        }
    }

    /// The agent is about to get a message in `session`.
    pub(super) fn begins(&self, run: &str, action: &str, session: &str) {
        let key = (run.to_string(), action.to_string());
        let now = Instant::now();
        let mut begun = lock(&self.begun);
        let begun = begun.entry(key).or_insert_with(|| Begun {
            session: session.into(),
            at: now,
            last: now,
            over: false,
        });
        (begun.last, begun.over) = (now, false);
    }

    /// Whether this process sent the agent anything. If not, no turn in its
    /// chat is the agent's.
    pub(super) fn has_begun(&self, run: &str, action: &str) -> bool {
        lock(&self.begun).contains_key(&(run.to_string(), action.to_string()))
    }

    /// Whether a turn that began at `began` is the agent's, or came after its
    /// first: not one that was there before it.
    pub(super) fn is_of(&self, run: &str, action: &str, began: Instant) -> bool {
        let key = (run.to_string(), action.to_string());
        let begun = lock(&self.begun);
        begun.get(&key).is_some_and(|begun| begun.at <= began)
    }

    /// A turn in `session` that began at `began` ended.
    pub(super) fn turn_over(&self, session: &str, began: Instant) {
        for begun in lock(&self.begun).values_mut() {
            begun.over |= begun.session == session && begun.last <= began;
        }
    }

    /// Whether the turn this process began for the agent never ended. What
    /// runs in its session after that is somebody else's.
    pub(super) fn never_ended(&self, run: &str, action: &str) -> bool {
        let key = (run.to_string(), action.to_string());
        lock(&self.begun).get(&key).is_some_and(|begun| !begun.over)
    }

    pub(super) fn committing(&self, run: &str, action: &str) -> Committing<'_> {
        let key = (run.to_string(), action.to_string());
        lock(&self.commits).insert(key.clone());
        Committing { runtime: self, key }
    }

    /// Wait until git has let go of the changes of an agent that was
    /// cancelled, but not for one that does not end.
    pub(super) async fn until_committed(&self, run: &str, action: &str) {
        let key = (run.to_string(), action.to_string());
        for _ in 0..200 {
            if !lock(&self.commits).contains(&key) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    /// What the agents of a run's `visit` share. An earlier visit's is dropped:
    /// its agents are over.
    pub(super) fn change(&self, run: &str, visit: u32) -> Change {
        let mut changes = lock(&self.changes);
        let entry = changes.entry(run.into()).or_default();
        if entry.0 < visit {
            *entry = (visit, Change::default());
        }
        if entry.0 == visit {
            entry.1.clone()
        } else {
            Change::default()
        }
    }

    /// Forget the agents of a run that is over, but not what they were sent:
    /// their sessions are stopped after this.
    pub(super) fn forget(&self, run: &str) {
        self.turns.no_longer_waits(run);
        lock(&self.changes).remove(run);
        lock(&self.work).retain(|(of, _), phase| of != run || *phase == Phase::Busy);
    }
}

/// This process runs a command until this is dropped. Then its action can be
/// taken again, if it is still open.
pub(super) struct Commanding {
    runtime: Arc<WorkflowRuntime>,
    key: Key,
}

impl WorkflowRuntime {
    pub(super) fn commanding(
        self: &Arc<Self>,
        (run, action): (&str, &str),
        workspace: &str,
    ) -> Commanding {
        let key = (run.to_string(), action.to_string());
        let here = RunningHere {
            workspace_id: workspace.into(),
            started: None,
        };
        lock(&self.commands).insert(key.clone(), here);
        let runtime = self.clone();
        Commanding { runtime, key }
    }

    pub(super) fn runs_command(&self, run: &str, action: &str) -> bool {
        lock(&self.commands).contains_key(&(run.to_string(), action.to_string()))
    }

    /// The processes of the commands that run here, in `workspace` or in all.
    /// `None` for one that has none yet.
    pub(super) fn commands_in(&self, workspace: Option<&str>) -> Vec<Option<StartedCommand>> {
        let commands = lock(&self.commands);
        let here = commands.values();
        let here = here.filter(|c| workspace.is_none_or(|w| w == c.workspace_id));
        here.map(|c| c.started.clone()).collect()
    }
}

impl Commanding {
    pub fn started(&self, process: &StartedCommand) {
        if let Some(here) = lock(&self.runtime.commands).get_mut(&self.key) {
            here.started = Some(process.clone());
        }
    }
}

impl Commanding {
    /// The last process that was started.
    pub fn process(&self) -> Option<StartedCommand> {
        let commands = lock(&self.runtime.commands);
        commands
            .get(&self.key)
            .and_then(|here| here.started.clone())
    }
}

impl Drop for Commanding {
    fn drop(&mut self) {
        lock(&self.runtime.commands).remove(&self.key);
        self.runtime.not_sent(&self.key.0, &self.key.1);
    }
}

/// Dropped before [`Self::sent`], the action can be taken again.
pub(super) struct Busy<'a> {
    runtime: &'a WorkflowRuntime,
    key: Key,
}

impl Busy<'_> {
    pub fn sent(&self) {
        lock(&self.runtime.work).insert(self.key.clone(), Phase::Sent);
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        let mut work = lock(&self.runtime.work);
        if work.get(&self.key) == Some(&Phase::Busy) {
            work.remove(&self.key);
        }
    }
}

pub(super) struct Committing<'a> {
    runtime: &'a WorkflowRuntime,
    key: Key,
}

impl Drop for Committing<'_> {
    fn drop(&mut self) {
        lock(&self.runtime.commits).remove(&self.key);
    }
}
