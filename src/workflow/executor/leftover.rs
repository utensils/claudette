//! Ending the agents that an earlier start of the app left at work.
//!
//! An agent outlives an app that crashed or was killed
//! ([`agent_process`](super::super::agent_process)). [`Executor::tick`] ends
//! what is left of every one. A run also does so itself before each action
//! ([`Executor::earlier_agents_gone`]), so that no bot, command or commit
//! begins beside an earlier agent, whoever comes first.
//!
//! The rules are those for a command that was left:
//!
//! - What is surely the agent, and everything below it, is ended.
//! - What cannot be ended keeps the workspace, and the run asks its owner.
//! - What may be the agent and cannot be told is left alone. The workspace is
//!   free, and the run asks its owner once. So is a note nobody can read.
//! - What Claudette itself runs in, and another Claudette, is never ended
//!   ([`Spared`]). An agent that this one runs in counts as one that cannot be.
//!
//! An agent that only reads keeps nobody waiting but the same bot.

use std::collections::HashSet;

use futures::future::join_all;
use serde_json::Value;

use super::super::agent_process::{self, AgentProcess};
use super::super::command::{Leftover, STOP_GRACE, Spared, StartedCommand, stop_leftover};
use super::super::event::{Action, ActionKind, Event};
use super::super::state::Position;
use super::super::store;
use super::{Done, Executor, reason, warn};
use crate::bots::model::handle_key;
use crate::db::NotedProcesses;
use crate::process_tree;

/// An agent of an earlier start that something may be left of.
struct LeftAgent {
    handle: String,
    edits: bool,
    /// For people.
    named: String,
}

/// The processes below `roots`, which are left out, with what tells each from a
/// later one. Nothing when they are to be left alone.
fn below(roots: &[StartedCommand]) -> Vec<StartedCommand> {
    let same =
        |p: &&StartedCommand| p.start_id.is_some() && process_tree::start_id(p.pid) == p.start_id;
    let Ok(all) = process_tree::running() else {
        return Vec::new();
    };
    let Some(spared) = Spared::of_left(&all) else {
        return Vec::new();
    };
    let mut below = HashSet::new();
    for root in roots.iter().filter(same) {
        let found = process_tree::with_descendants(&all, &[root.pid]);
        below.extend(spared.allow(Some(root.pid), found).unwrap_or_default());
    }
    below.retain(|pid| !roots.iter().any(|root| root.pid == *pid));
    below.into_iter().map(agent_process::running).collect()
}

/// Whether it still runs, as far as can be told. Without a start that is so
/// while anything has its pid.
pub(super) fn still_runs(process: &StartedCommand) -> bool {
    match &process.start_id {
        Some(_) => process_tree::start_id(process.pid) == process.start_id,
        None => {
            process_tree::running().map_or(true, |all| all.iter().any(|p| p.pid == process.pid))
        }
    }
}

impl Executor {
    /// End the process of an agent. Also what it started that is still there
    /// after every try: without the agent, nobody could find that again.
    async fn end_agent(&self, process: &StartedCommand) -> (Leftover, Vec<StartedCommand>) {
        let before = below(std::slice::from_ref(process));
        #[cfg(test)]
        let found = match self
            .runtime
            .agents_do_not_end
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            true => Leftover::StillRunning,
            false => stop_leftover(process, STOP_GRACE).await,
        };
        #[cfg(not(test))]
        let found = stop_leftover(process, STOP_GRACE).await;
        if found != Leftover::StillRunning {
            return (found, Vec::new());
        }
        let mut still = below(&before);
        still.extend(before.into_iter().filter(still_runs));
        (found, still)
    }

    /// End what earlier starts of the app left of the agents of one run, or of
    /// all. Returns what may still run.
    async fn end_left_agents_of(&self, run_id: Option<&str>) -> Done<Vec<LeftAgent>> {
        let agents = self.open()?.noted_workflow_processes(run_id, None)?;
        let ended = join_all(agents.iter().map(|agent| self.end_processes(agent))).await;
        let mut left = Vec::new();
        for (agent, ended) in agents.iter().zip(ended) {
            match ended {
                Ok(of_agent) => left.extend(of_agent),
                // For a run's own action this must not count as gone.
                Err(e) if run_id.is_some() => return Err(e),
                Err(e) => warn(&agent.run_id, "could not see to an agent that was left", &e),
            }
        }
        Ok(left)
    }

    /// For every run. What could not be ended is tried again by the next
    /// [`Self::tick`].
    pub(super) async fn end_left_agents(&self) -> Done {
        self.end_left_agents_of(None).await.map(drop)
    }

    async fn end_processes(&self, agent: &NotedProcesses) -> Done<Vec<LeftAgent>> {
        let edits = agent_process::edits(agent);
        let left = |named: String| LeftAgent {
            handle: agent.handle.clone(),
            edits,
            named,
        };
        // Kept as it is until the owner was asked.
        let unread = agent.processes.iter().any(agent_process::unreadable);
        let unread = unread.then(|| left(format!("an unknown process of {}", agent.bot)));
        let mut noted = agent_process::read(&agent.processes);
        noted.retain(AgentProcess::is_left);
        if noted.is_empty() {
            return Ok(unread.into_iter().collect());
        }
        let ended = join_all(noted.iter().map(|p| self.end_agent(&p.process))).await;
        // What is noted from now on, in place of each.
        let mut now = Vec::new();
        for (p, (found, still)) in noted.iter().zip(ended) {
            match found {
                Leftover::NotRunning | Leftover::Stopped => {}
                // It was seen to run, so this is not free before it is gone.
                Leftover::ChildrenMayRun if p.left => now.push(p.clone()),
                // Nobody asks about a run that is over, and one that only reads
                // changes nothing.
                Leftover::ChildrenMayRun if agent.run_over || !edits => {}
                Leftover::ChildrenMayRun => now.push(p.not_clear()),
                Leftover::StillRunning => {
                    let left = p.and_left(p.process.clone());
                    // One without a start id ended before it was looked at. Its
                    // pid would stand for whoever gets it next.
                    let still = still.into_iter().filter(|child| child.start_id.is_some());
                    let children = still.map(|child| left.and_left(child));
                    let children: Vec<_> = children.collect();
                    // The agent first: it is the one that is named.
                    now.push(left);
                    now.extend(children);
                }
            }
        }
        self.note_instead(agent, &noted, &now)?;
        if !now.iter().any(|p| !p.unclear) {
            self.turn_let_go(&agent.workspace_id);
        }
        let named = now.iter().map(|p| left(agent_process::named(&p.process)));
        Ok(named.chain(unread).collect())
    }

    fn note_instead(
        &self,
        agent: &NotedProcesses,
        old: &[AgentProcess],
        new: &[AgentProcess],
    ) -> Done {
        let edit = |noted: &mut Vec<Value>| {
            let before = noted.len();
            noted.retain(|value| {
                let known = agent_process::read(std::slice::from_ref(value));
                !known.iter().any(|p| old.iter().any(|o| o.is(p)))
            });
            if noted.len() == before {
                // Somebody else saw to them meanwhile.
                return;
            }
            let mut added: Vec<&AgentProcess> = Vec::new();
            for p in new {
                if !added.iter().any(|a| a.is(p)) {
                    added.push(p);
                }
            }
            noted.extend(added.into_iter().map(|p| serde_json::json!(p)));
        };
        let db = self.open()?;
        Ok(db.edit_workflow_processes(&agent.run_id, &agent.action_id, edit)?)
    }

    /// End what an earlier start of the app left of the run's agents, before
    /// `action` is carried out. False when something may still run: then the
    /// action is settled, which asks the owner once its tries are used up.
    pub(super) async fn earlier_agents_gone(
        &self,
        run_id: &str,
        action: &Action,
        claimed: bool,
    ) -> Done<bool> {
        let mut left = self.end_left_agents_of(Some(run_id)).await?;
        left.retain(|agent| match &action.kind {
            ActionKind::RunAgent { agent: bot, .. } => {
                agent.edits || handle_key(bot) == handle_key(&agent.handle)
            }
            _ => agent.edits,
        });
        let Some(agent) = left.first() else {
            return Ok(true);
        };
        let named = &agent.named;
        match &action.kind {
            // Nothing begins for it.
            ActionKind::Cancel { .. } => return Ok(true),
            // It was cut off as well, and asks the owner anyway.
            ActionKind::RunCommand { .. } if claimed => return Ok(true),
            ActionKind::RunAgent { .. } => match self.work_done(run_id, &action.id)? {
                // As for a commit that failed, so that their `retry` commits
                // and runs no bot.
                Some(report) => {
                    let event = Event::CommitFailed {
                        action: action.id.clone(),
                        reason: format!(
                            "{}: the bot's agent from before Claudette restarted may still run: {named}",
                            reason::COMMIT_FAILED
                        ),
                    };
                    self.settle_failed_with(run_id, &event, Some(&report))?;
                }
                None => self.fail(run_id, &action.id, reason::STILL_RUNNING)?,
            },
            _ => {
                let reason = format!("{}: {named}", reason::STILL_RUNNING);
                self.fail(run_id, &action.id, &reason)?;
            }
        }
        self.owner_was_told(run_id)?;
        Ok(false)
    }

    /// The report of an agent that only has to commit, its own or that of the
    /// one before it.
    fn work_done(&self, run_id: &str, action: &str) -> Done<Option<Value>> {
        let (run, row) = {
            let db = self.open()?;
            let row = db.get_workflow_run_agent(run_id, action)?;
            (store::load(&db, run_id)?, row)
        };
        let Some(row) = row else { return Ok(None) };
        self.adopt_report(&run, &row)?;
        self.kept_report(run_id, action)
    }

    /// Once the run asks its owner, what nobody can tell is theirs to judge.
    fn owner_was_told(&self, run_id: &str) -> Done {
        let db = self.open()?;
        let asks = matches!(
            store::load(&db, run_id)?.state.position,
            Position::AskOwner { .. }
        );
        if !asks {
            return Ok(());
        }
        for agent in db.noted_workflow_processes(Some(run_id), None)? {
            db.edit_workflow_processes(run_id, &agent.action_id, |noted| {
                noted.retain(|value| {
                    let known = agent_process::read(std::slice::from_ref(value));
                    !known.is_empty() && !known.iter().any(|p| p.unclear)
                });
            })?;
        }
        Ok(())
    }
}
