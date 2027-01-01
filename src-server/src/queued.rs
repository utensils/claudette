//! Sends the messages that were queued during a turn, one after each turn.
//!
//! While a bot of the app edits files in the workspace, the next message waits
//! for it. It stays in its session's queue until it is sent, so the messages
//! keep their order, a stop clears those that wait like any others, and a turn
//! that begins meanwhile sends them when it ends. One that is given up on is
//! named in the chat, and its id can be used again.
//!
//! Whether the sender may prompt the chat is checked again when a message is
//! sent, since a factory or a bot can have taken the chat over meanwhile.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use claudette::remote_access::closed_chats::{QueuedPrompt, check_queued_prompt};
use claudette::workflow::workspace_turn::{TurnRefused, check_recorded};

use crate::ws::{AgentSessionState, QueuedMessage, ServerState};

const PAUSE: Duration = Duration::from_secs(2);
/// How often in a row the check may fail before the messages are given up on:
/// a minute. Until then a database that cannot be read counts as a bot, and
/// nothing is sent.
const FAILED_CHECKS: u32 = 30;

/// Who may work in the workspace, as far as this process can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Turn {
    Free,
    Busy,
    Unknown(String),
}

fn turn_of(state: &ServerState, chat_session_id: &str) -> Turn {
    let checked = claudette::db::Database::open(&state.db_path)
        .map_err(|e| TurnRefused::Failed(e.to_string()))
        .and_then(|db| check_recorded(&db, chat_session_id));
    match checked {
        Ok(()) => Turn::Free,
        Err(
            TurnRefused::Busy { .. }
            | TurnRefused::Left { .. }
            | TurnRefused::Command { .. }
            | TurnRefused::PullRequest { .. },
        ) => Turn::Busy,
        Err(e) => Turn::Unknown(String::from(e)),
    }
}

/// The agent process of a session, by address. The queue holds on to none, as
/// that would keep a stopped one alive.
type Process = usize;

fn process_of(session: &AgentSessionState) -> Option<Process> {
    let process = session.persistent_session.as_ref()?;
    Some(Arc::as_ptr(process) as usize)
}

/// The right to send a session's queue. The end of a later turn takes it over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ticket {
    id: u64,
    process: Option<Process>,
}

/// The session's turn ended: a ticket if messages are queued.
pub(crate) fn turn_ended(session: &mut AgentSessionState) -> Option<Ticket> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    session.active_pid = None;
    if session.pending_message_queue.is_empty() {
        return None;
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    session.queue_ticket = Some(id);
    Some(Ticket {
        id,
        process: process_of(session),
    })
}

/// Whether messages wait after a turn, and the holder of the ticket sends them.
/// A ticket never outlives its holder, so nothing waits for nobody.
pub(crate) fn waits(session: &AgentSessionState) -> bool {
    session.queue_ticket.is_some() && !session.pending_message_queue.is_empty()
}

/// The queued messages that are being sent, by chat and message id: from when
/// one leaves its queue until it is stored or has failed. In between it is in
/// neither place. Apart from the sessions, as one may go in the meantime.
#[derive(Default)]
pub(crate) struct Sending {
    ids: Mutex<HashSet<(String, String)>>,
    /// The tickets whose session was dropped by somebody who also dealt with
    /// its queue ([`drop_session`]), until their holder finds out.
    told: Mutex<HashSet<u64>>,
}

impl Sending {
    fn ids(&self) -> MutexGuard<'_, HashSet<(String, String)>> {
        self.ids.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn told(&self) -> MutexGuard<'_, HashSet<u64>> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Keeps a message in [`Sending`] until dropped.
struct SendingGuard {
    state: Arc<ServerState>,
    key: (String, String),
}

impl SendingGuard {
    /// Call it under the lock the message is taken from the queue with. `None`
    /// if the message has no id, so that nobody can send it again.
    fn new(state: &Arc<ServerState>, chat: &str, message: &QueuedMessage) -> Option<Self> {
        let key = (chat.to_string(), message.message_id.clone()?);
        state.sending.ids().insert(key.clone());
        let state = Arc::clone(state);
        Some(Self { state, key })
    }
}

impl Drop for SendingGuard {
    fn drop(&mut self) {
        self.state.sending.ids().remove(&self.key);
    }
}

/// Whether the message waits in the chat's queue, with or without a ticket, or
/// is on its way from there. It will be sent, or named in the chat if not.
pub(crate) async fn is_accepted(state: &ServerState, chat: &str, message_id: &str) -> bool {
    let agents = state.agents.read().await;
    let sessions = agents.get(chat).into_iter();
    let mut queue = sessions.flat_map(|s| &s.pending_message_queue);
    queue.any(|m| m.message_id.as_deref() == Some(message_id))
        || state
            .sending
            .ids()
            .contains(&(chat.to_string(), message_id.to_string()))
}

/// Take everything out of the session's queue, to be given up on: nothing
/// sends these any more, so their senders may send them again. Under the lock
/// of the sessions, so that no repeat is queued in between.
pub(crate) fn take_all(state: &ServerState, session: &mut AgentSessionState) -> Vec<QueuedMessage> {
    let taken: Vec<_> = session.pending_message_queue.drain(..).collect();
    release(state, &taken);
    taken
}

/// Drop a session and what it had queued. With `why`, the messages are named in
/// the chat; without, the chat goes too.
pub(crate) fn drop_session(
    state: &ServerState,
    agents: &mut HashMap<String, AgentSessionState>,
    chat_session_id: &str,
    why: Option<&str>,
) -> Option<AgentSessionState> {
    let mut session = agents.remove(chat_session_id)?;
    let queued = take_all(state, &mut session);
    if let Some(ticket) = session.queue_ticket {
        state.sending.told().insert(ticket);
    }
    if let Some(why) = why {
        tell_not_sent(state, &session.workspace_id, chat_session_id, &queued, why);
    }
    Some(session)
}

fn release(state: &ServerState, messages: &[QueuedMessage]) {
    let ids: Vec<_> = messages
        .iter()
        .filter_map(|m| m.message_id.as_deref())
        .collect();
    claudette::attribution::release_given_up(&state.db_path, &ids);
}

/// Name messages that were given up on in the chat.
pub(crate) fn tell_not_sent(
    state: &ServerState,
    workspace_id: &str,
    chat_session_id: &str,
    messages: &[QueuedMessage],
    why: &str,
) {
    for message in messages {
        tracing::warn!(target: "claudette::ws", chat_session_id = %chat_session_id, error = %why, "a queued message was not sent");
        crate::handler::post_system_message(
            state,
            workspace_id,
            chat_session_id,
            format!("Not sent: {why}. Your message was:\n\n{}", message.content),
        );
    }
}

/// The agent process of a session ended: drop the session, and name the messages
/// that were queued for it. While messages wait after a turn, the holder of the
/// ticket names them, so then only the process is taken out.
pub(crate) async fn process_ended(state: &ServerState, chat_session_id: &str) {
    let mut agents = state.agents.write().await;
    if let Some(session) = agents.get_mut(chat_session_id)
        && waits(session)
    {
        session.persistent_session = None;
        session.active_pid = None;
        session.pending_permissions.clear();
        return;
    }
    let ended = agents.remove(chat_session_id).map(|mut session| {
        let queued = take_all(state, &mut session);
        (session, queued)
    });
    drop(agents);
    if let Some((session, queued)) = ended {
        let why = "the agent process ended";
        tell_not_sent(state, &session.workspace_id, chat_session_id, &queued, why);
    }
}

/// What the holder of a ticket finds in the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// The same process, and no turn.
    Idle,
    /// Stopped, or a later turn has the queue.
    NotOurs,
    /// The session, or its process, is another one.
    Gone,
}

fn standing(session: Option<&AgentSessionState>, ticket: Ticket, now: Option<Process>) -> Standing {
    let Some(session) = session else {
        return Standing::Gone;
    };
    match session.queue_ticket {
        None => return Standing::Gone,
        Some(id) if id != ticket.id => return Standing::NotOurs,
        Some(_) => {}
    }
    // A turn that runs sends the queue when it ends. A stop, or an earlier
    // hand-over, left nothing to send.
    if session.active_pid.is_some() || session.pending_message_queue.is_empty() {
        return Standing::NotOurs;
    }
    match now {
        Some(process) if Some(process) == ticket.process => Standing::Idle,
        _ => Standing::Gone,
    }
}

/// What the queue needs from the server.
trait Chat: Send + Sync + 'static {
    fn turn(&self) -> Turn;
    fn process(&self, session: &AgentSessionState) -> Option<Process>;
    /// Whether the sender may still prompt this chat.
    fn may_send(&self, message: &QueuedMessage) -> QueuedPrompt;
    /// Give `message` to the agent. The session is marked as working already.
    fn send(&self, message: QueuedMessage) -> impl Future<Output = Result<(), String>> + Send;
    fn give_up(&self, messages: &[QueuedMessage], why: &str);
}

struct Queue<C> {
    state: Arc<ServerState>,
    chat_session_id: String,
    ticket: Ticket,
    chat: C,
}

enum Step {
    Done,
    /// A bot has the workspace, or a check failed, and why.
    Wait(Option<String>),
}

impl<C: Chat> Queue<C> {
    /// Send the next message if the workspace is free and the session still
    /// waits for it. `seen` keeps what is queued, in case the session goes.
    async fn step(&self, seen: &mut Vec<QueuedMessage>) -> Step {
        loop {
            // Checked while the ticket is still held and nothing is marked, so
            // that a message sent meanwhile goes behind these.
            let mut wait = match self.chat.turn() {
                Turn::Free => None,
                Turn::Busy => Some(None),
                Turn::Unknown(why) => Some(Some(format!(
                    "could not check whether a bot edits files: {why}"
                ))),
            };
            let mut checked = None;
            if wait.is_none()
                && let Some(message) = self.head().await
            {
                let check = self.chat.may_send(&message);
                if let QueuedPrompt::Unchecked(why) = &check {
                    wait = Some(Some(why.clone()));
                }
                checked = Some((message, check));
            }
            // Looking and marking the session as working is one step, so no
            // other turn starts in between.
            let mut agents = self.state.agents.write().await;
            let session = agents.get_mut(&self.chat_session_id);
            let process = session.as_ref().and_then(|s| self.chat.process(s));
            let session = match (standing(session.as_deref(), self.ticket, process), session) {
                (Standing::Idle, Some(session)) => session,
                (Standing::Gone, session) => {
                    match session {
                        Some(session) if session.queue_ticket == Some(self.ticket.id) => {
                            session.queue_ticket = None;
                            *seen = take_all(&self.state, session);
                        }
                        // Whoever dropped the session dealt with its queue.
                        _ if self.state.sending.told().remove(&self.ticket.id) => {
                            return Step::Done;
                        }
                        // Another session may have a repeat in its queue.
                        Some(_) => {}
                        None => release(&self.state, seen),
                    }
                    drop(agents);
                    self.chat.give_up(seen, "the agent session ended");
                    return Step::Done;
                }
                (_, session) => {
                    if let Some(session) = session
                        && session.queue_ticket == Some(self.ticket.id)
                    {
                        session.queue_ticket = None;
                    }
                    return Step::Done;
                }
            };
            if let Some(why) = wait {
                *seen = session.pending_message_queue.iter().cloned().collect();
                return Step::Wait(why);
            }
            let Some((message, check)) = checked
                .filter(|(message, _)| session.pending_message_queue.front() == Some(message))
            else {
                // Another message is the next one now.
                continue;
            };
            if let QueuedPrompt::Refused(why) = check {
                session.pending_message_queue.pop_front();
                release(&self.state, std::slice::from_ref(&message));
                drop(agents);
                self.chat.give_up(std::slice::from_ref(&message), &why);
                continue;
            }
            session.queue_ticket = None;
            session.active_pid = session.persistent_session.as_ref().map(|p| p.pid());
            session.turn_count += 1;
            session.pending_message_queue.pop_front();
            // `sending` until the message is stored or given up on.
            let sending = SendingGuard::new(&self.state, &self.chat_session_id, &message);
            drop(agents);
            if let Err(e) = self.chat.send(message.clone()).await {
                // The process is no use any more, so neither are the rest.
                let rest = self.take_rest(&message, sending).await;
                let lost: Vec<_> = std::iter::once(message).chain(rest).collect();
                self.chat.give_up(&lost, &e);
            }
            return Step::Done;
        }
    }

    async fn head(&self) -> Option<QueuedMessage> {
        let agents = self.state.agents.read().await;
        let session = agents.get(&self.chat_session_id)?;
        session.pending_message_queue.front().cloned()
    }

    /// The send of `message` failed: the session works on nothing.
    async fn take_rest(
        &self,
        message: &QueuedMessage,
        sending: Option<SendingGuard>,
    ) -> Vec<QueuedMessage> {
        let mut agents = self.state.agents.write().await;
        drop(sending);
        release(&self.state, std::slice::from_ref(message));
        let Some(session) = agents.get_mut(&self.chat_session_id) else {
            return Vec::new();
        };
        if self.chat.process(session) != self.ticket.process {
            return Vec::new();
        }
        session.active_pid = None;
        take_all(&self.state, session)
    }

    async fn wait(self, mut seen: Vec<QueuedMessage>, first: Option<String>, pause: Duration) {
        let mut failed = u32::from(first.is_some());
        loop {
            tokio::time::sleep(pause).await;
            let why = match self.step(&mut seen).await {
                Step::Done => return,
                Step::Wait(None) => {
                    failed = 0;
                    continue;
                }
                Step::Wait(Some(why)) => why,
            };
            failed += 1;
            if failed >= FAILED_CHECKS {
                let mut agents = self.state.agents.write().await;
                if let Some(session) = agents.get_mut(&self.chat_session_id)
                    && session.queue_ticket == Some(self.ticket.id)
                {
                    session.queue_ticket = None;
                    seen = take_all(&self.state, session);
                }
                drop(agents);
                self.chat.give_up(&seen, &why);
                return;
            }
        }
    }

    /// Send the next message now if possible, and otherwise in the background.
    async fn start(self, pause: Duration) {
        let mut seen = Vec::new();
        if let Step::Wait(failed) = self.step(&mut seen).await {
            tokio::spawn(self.wait(seen, failed, pause));
        }
    }
}

struct ServerChat {
    state: Arc<ServerState>,
    chat_session_id: String,
    workspace_id: String,
}

impl Chat for ServerChat {
    fn turn(&self) -> Turn {
        turn_of(&self.state, &self.chat_session_id)
    }

    fn process(&self, session: &AgentSessionState) -> Option<Process> {
        process_of(session)
    }

    fn may_send(&self, message: &QueuedMessage) -> QueuedPrompt {
        check_queued_prompt(
            &self.state.db_path,
            &self.chat_session_id,
            message.message_id.as_deref(),
        )
    }

    async fn send(&self, message: QueuedMessage) -> Result<(), String> {
        let (state, id) = (Arc::clone(&self.state), self.chat_session_id.clone());
        // Boxed: the turn it starts ends in `send_next` again.
        let sent: std::pin::Pin<Box<dyn Future<Output = _> + Send>> =
            Box::pin(crate::handler::dispatch_queued_message(state, id, message));
        sent.await
    }

    fn give_up(&self, messages: &[QueuedMessage], why: &str) {
        tell_not_sent(
            &self.state,
            &self.workspace_id,
            &self.chat_session_id,
            messages,
            why,
        );
    }
}

/// Send the next queued message of the session whose turn ended. Returns once
/// it is sent, or at once while it waits for a bot.
pub(crate) async fn send_next(
    state: Arc<ServerState>,
    workspace_id: String,
    chat_session_id: String,
    ticket: Ticket,
) {
    let chat = ServerChat {
        state: Arc::clone(&state),
        chat_session_id: chat_session_id.clone(),
        workspace_id,
    };
    let queue = Queue {
        state,
        chat_session_id,
        ticket,
        chat,
    };
    queue.start(PAUSE).await;
}

#[cfg(test)]
#[path = "queued_tests.rs"]
mod tests;
