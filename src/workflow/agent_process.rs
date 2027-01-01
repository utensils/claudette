//! Which process a run's agent works in, saved before the agent gets a task.
//!
//! An agent goes on when the app that started it is killed: it finishes its
//! turn and edits files, for as long as that takes. So the app notes the
//! process with the agent's row ([`WorkflowRuntime::note_agent_process`]), and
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

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::command::{StartedCommand, may_run};
use super::executor::{WorkflowRuntime, stored_access};
use super::store::ClaimOwner;
use super::workspace_turn::{Editor, EditorKind};
use crate::db::{Database, NotedProcesses};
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

/// What can be read of the noted processes. An entry of a later version is
/// left alone.
pub(super) fn read(noted: &[Value]) -> Vec<AgentProcess> {
    let read = |value: &Value| serde_json::from_value(value.clone()).ok();
    noted.iter().filter_map(read).collect()
}

/// Whether the agent edits files, by the run's copy of its bot.
pub(super) fn edits(agent: &NotedProcesses) -> bool {
    stored_access(agent.bot_config.clone()).edits_files()
}

impl WorkflowRuntime {
    /// A message is about to go to the process `pid` of `session`. If an agent
    /// of a run is at work there, note the process first. After an error the
    /// message must not go out: nobody could find the process after a crash.
    pub fn note_agent_process(
        &self,
        db_path: &Path,
        session: &str,
        pid: u32,
    ) -> Result<(), String> {
        if !self.may_be_bot(session) {
            return Ok(());
        }
        let noted = Database::open(db_path).and_then(|db| {
            let Some(row) = db.working_workflow_agent(session)? else {
                return Ok(());
            };
            let new = AgentProcess {
                process: running(pid),
                owner: self.owner().to_string(),
                left: false,
                unclear: false,
            };
            db.edit_workflow_processes(&row.run_id, &row.action_id, |noted| {
                if !read(noted).iter().any(|known| known.is(&new)) {
                    noted.push(serde_json::json!(new));
                }
            })
        });
        noted.map_err(|e| format!("could not note the bot's process: {e}"))
    }
}

/// The bot that edits files and that an earlier start of the app left at work
/// in the workspace. It names no session: its own chat has to wait as well.
pub(super) fn left_editor(db: &Database, workspace_id: &str) -> rusqlite::Result<Option<Editor>> {
    let mut agents = db.noted_workflow_processes(None)?;
    agents.retain(|agent| agent.workspace_id == workspace_id && edits(agent));
    let works = |agent: &NotedProcesses| {
        let mut noted = read(&agent.processes).into_iter();
        noted.any(|p| !p.unclear && p.is_left() && may_run(&p.process))
    };
    Ok(agents.into_iter().find(works).map(|agent| Editor {
        run_id: agent.run_id,
        action_id: agent.action_id,
        session_id: String::new(),
        bot: agent.bot,
        kind: EditorKind::Bot,
    }))
}
