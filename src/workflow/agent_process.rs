//! Which process a run's agent works in, saved before the agent gets a task.
//!
//! An agent goes on when the app that started it is killed: it finishes its
//! turn and edits files, for as long as that takes. So the app notes the
//! process with the agent's row ([`WorkflowRuntime::send_to_agent`]), and
//! the next start ends what is left of it before the run goes on
//! (`executor::leftover`). Until then a bot that edits files has the
//! workspace's turn ([`left_editor`]). That is read from the processes that
//! run, so nobody has to note that an agent ended, and a quit, which ends every
//! agent, holds nobody up.
//!
//! Every backend has one process per chat, which Claudette starts itself: the
//! Claude CLI, the Codex app-server and the ACP servers alike. What one of them
//! hands to a service that ran before is not below it, and is not known here.
//! Nor is what an agent started and that outlived it, when the agent itself
//! ended before the next start of the app: agents lead no session, so nothing
//! ties the two together any more.

use std::future::Future;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::command::{Leftover, STOP_GRACE, StartedCommand, may_run, stop_leftover};
use super::executor::{WorkflowRuntime, stored_access};
use super::store::ClaimOwner;
use super::workspace_turn::{Editor, EditorKind};
use crate::db::{Database, NotedProcesses};
use crate::model::workflow::WorkflowRunAgent;
use crate::process_tree;

/// One process of an agent. Read by later versions: a new field needs
/// `#[serde(default)]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct AgentProcess {
    #[serde(flatten)]
    pub process: StartedCommand,
    /// The start of the app that began it: a [`ClaimOwner`].
    owner: String,
    /// It was seen to run after every try to stop it.
    #[serde(default)]
    pub left: bool,
    /// Something of it may run, and nobody can tell. The workspace is free, but
    /// the run asks its owner before it goes on.
    #[serde(default)]
    pub unclear: bool,
}

impl AgentProcess {
    pub fn is(&self, other: &Self) -> bool {
        (self.process.pid, &self.process.start_id) == (other.process.pid, &other.process.start_id)
    }

    /// Whether the app that began it is gone. Otherwise that one looks after
    /// it.
    pub fn is_left(&self) -> bool {
        ClaimOwner::parse(&self.owner).is_some_and(|owner| !owner.is_running())
    }

    /// This process, or one that belongs to it, when it could not be stopped.
    pub fn and_left(&self, process: StartedCommand) -> Self {
        Self {
            process,
            left: true,
            unclear: false,
            ..self.clone()
        }
    }

    pub fn not_clear(&self) -> Self {
        Self {
            unclear: true,
            ..self.clone()
        }
    }
}

/// The process with this id, as it runs now.
pub(super) fn running(pid: u32) -> StartedCommand {
    let name = process_tree::process_name(pid).ok().flatten();
    StartedCommand {
        pid,
        start_id: process_tree::start_id(pid),
        boot_id: process_tree::boot_id(),
        program: name.unwrap_or_else(|| "agent".into()).into(),
    }
}

/// What can be read of the noted processes. The rest is [`unreadable`].
pub(super) fn read(noted: &[Value]) -> Vec<AgentProcess> {
    let read = |value: &Value| serde_json::from_value(value.clone()).ok();
    noted.iter().filter_map(read).collect()
}

/// Nobody can tell what this entry stands for, so the run asks its owner.
pub(super) fn unreadable(noted: &Value) -> bool {
    read(std::slice::from_ref(noted)).is_empty()
}

/// For people who have to end it.
pub(super) fn named(process: &StartedCommand) -> String {
    format!("{} (process {})", process.program.display(), process.pid)
}

/// Whether the agent edits files, by the run's copy of its bot.
pub(super) fn edits(agent: &NotedProcesses) -> bool {
    stored_access(agent.bot_config.clone()).edits_files()
}

/// A process a message goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendTo {
    /// The one the chat had.
    Kept(u32),
    /// Started for this message. Nobody has it yet, so it is ended when it
    /// does not get the message.
    New(u32),
}

impl WorkflowRuntime {
    /// Send a message to a process of `session`. If an agent of a run is at work
    /// there, its process is noted first: nobody could find it after a crash
    /// otherwise, so nothing is sent when that fails. Without the message the
    /// note goes again. For any other chat this only sends.
    pub async fn send_to_agent<T>(
        &self,
        db_path: &Path,
        session: &str,
        to: SendTo,
        send: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let (SendTo::Kept(pid) | SendTo::New(pid)) = to;
        let Some(row) = self.agent_at_work(db_path, session)? else {
            return send.await;
        };
        // One that died may have left its pid to a stranger.
        let process = match process_tree::own_child(pid) {
            Ok(Some((name, start_id))) => StartedCommand {
                pid,
                start_id: Some(start_id),
                boot_id: process_tree::boot_id(),
                program: name.into(),
            },
            Ok(None) => return Err(format!("the bot's process {pid} has ended")),
            Err(e) => return Err(format!("could not look at the bot's process {pid}: {e}")),
        };
        let sent = match self.note_process(db_path, &row, process.clone()) {
            Ok(()) => send.await,
            Err(e) => Err(format!("could not note the bot's process: {e}")),
        };
        if sent.is_err() {
            let goes_on = match to {
                // The caller ends it, as the chat knows it.
                SendTo::Kept(_) => false,
                SendTo::New(_) => {
                    let left = stop_leftover(&process, STOP_GRACE).await;
                    !matches!(left, Leftover::Stopped | Leftover::NotRunning)
                }
            };
            if !goes_on && let Err(error) = self.forget_process(db_path, &row, &process) {
                tracing::warn!(target: "claudette::workflow", %error, "could not forget a bot's process");
            }
        }
        sent
    }

    /// The agent of a run that works in `session`. Only for a session that is
    /// known to be a bot's it is an error when that cannot be found out.
    fn agent_at_work(
        &self,
        db_path: &Path,
        session: &str,
    ) -> Result<Option<WorkflowRunAgent>, String> {
        if !self.may_be_bot(session) {
            return Ok(None);
        }
        let found = Database::open(db_path).and_then(|db| db.working_workflow_agent(session));
        match found {
            Ok(found) => Ok(found),
            Err(e) if self.is_known_bot(session) => {
                Err(format!("could not look for the bot of this chat: {e}"))
            }
            Err(error) => {
                tracing::warn!(target: "claudette::workflow", %error, "could not see whether a chat is a bot's");
                Ok(None)
            }
        }
    }

    pub(super) fn note_process(
        &self,
        db_path: &Path,
        row: &WorkflowRunAgent,
        process: StartedCommand,
    ) -> rusqlite::Result<()> {
        let new = AgentProcess {
            process,
            owner: self.owner().to_string(),
            left: false,
            unclear: false,
        };
        Database::open(db_path)?.edit_workflow_processes(&row.run_id, &row.action_id, |noted| {
            if !read(noted).iter().any(|known| known.is(&new)) {
                noted.push(serde_json::json!(new));
            }
        })
    }

    fn forget_process(
        &self,
        db_path: &Path,
        row: &WorkflowRunAgent,
        process: &StartedCommand,
    ) -> rusqlite::Result<()> {
        Database::open(db_path)?.edit_workflow_processes(&row.run_id, &row.action_id, |noted| {
            noted.retain(|value| {
                let known = read(std::slice::from_ref(value));
                !known.iter().any(|known| known.process == *process)
            });
        })
    }
}

/// The bot that edits files and that an earlier start of the app left at work
/// in the workspace. It names no session: its own chat has to wait as well.
pub(super) fn left_editor(db: &Database, workspace_id: &str) -> rusqlite::Result<Option<Editor>> {
    for agent in db.noted_workflow_processes(None, Some(workspace_id))? {
        if !edits(&agent) {
            continue;
        }
        let works = |p: &AgentProcess| !p.unclear && p.is_left() && may_run(&p.process);
        if let Some(found) = read(&agent.processes).into_iter().find(works) {
            return Ok(Some(Editor {
                run_id: agent.run_id,
                action_id: agent.action_id,
                session_id: String::new(),
                bot: agent.bot,
                kind: EditorKind::Bot,
                left: Some(named(&found.process)),
            }));
        }
    }
    Ok(None)
}
