//! What a step with several agents needs beyond each agent's own launch.
//!
//! - **The same task.** Every agent of a step is told about one commit and one
//!   diff ([`Executor::step_change`]).
//! - **Read-only.** Before any of them begins, every bot of the step is looked
//!   at again as the run stored it ([`Executor::may_begin`]). The definition
//!   and the start only say what was true when the run was saved.
//! - **One commit.** The branch's head is read just before an agent gets its
//!   task and again when it answers. When it moved, the engine begins the step
//!   again, a limited number of times. Answers already in stay with the run,
//!   and [`super::detail`] never combines them.
//!
//! A step with one agent that the definition names has only the first half of [`Executor::may_begin`]:
//! its answer is about the commit it was asked about, whatever happens since.

use super::super::event::{Action, Event};
use super::super::format::{Access, AgentsStep, Step};
use super::super::state::Position;
use super::super::store::{self, LoadedRun};
use super::bot::{self, BotCopy};
use super::commit::committing_step;
use super::{Done, Executor, Place, ReportError, access, reason};
use crate::bots::model::handle_key;
use crate::db::Database;
use crate::model::workflow::{WorkflowAgentStatus, WorkflowRunAgent};

/// The present step, when a plugin chose its agents.
fn chosen_step(run: &LoadedRun) -> Option<&AgentsStep> {
    let Position::Working { step, .. } = &run.state.position else {
        return None;
    };
    match run.workflow.definition().steps.get(step) {
        Some(Step::Agents(step)) if step.choose.is_some() => Some(step),
        _ => None,
    }
}

/// The copy of a bot as the present step may use it.
fn copy_in_step(run: &LoadedRun, handle: &str) -> Option<Result<BotCopy, String>> {
    // By its exact name for bots called from a chat, which are kept so.
    let Some(_) = run.origin else {
        return run.bots.get(handle).map(BotCopy::read);
    };
    let copy = store::copy_of(&run.bots, handle)?;
    let step = run.state.step()?;
    match run.workflow.definition().steps.get(step) {
        Some(Step::Agents(step)) => Some(BotCopy::read(&access::limited(step.access, copy))),
        _ => None,
    }
}

/// Whether the agents of the present step answer for one commit: there are
/// several, or a plugin chose the one from that commit's change. Not an agent
/// that edits files, whose own commits move the branch. The step's access does
/// not say which it is: one that writes may run a bot that only reads.
fn is_shared(run: &LoadedRun) -> bool {
    let Position::Working { work, .. } = &run.state.position else {
        return false;
    };
    let only_reads = || {
        let mut copies = work
            .iter()
            .filter_map(|w| copy_in_step(run, w.agent.as_ref()?));
        copies.all(|copy| copy.is_ok_and(|copy| !copy.edits_files()))
    };
    work.len() > 1 || (chosen_step(run).is_some() && only_reads())
}

/// How to tell the run that the branch is at `commit`, which none of the
/// present step's agents did.
pub(super) fn moved(run: &LoadedRun, commit: Option<String>) -> Event {
    match chosen_step(run) {
        Some(step) if step.access == Access::Write => Event::ChooseAgain {
            commit,
            answer: None,
        },
        _ => Event::CommitChanged { commit },
    }
}

/// Whether an agent of `row`'s visit may have been given the task. A session is
/// recorded just before that, so for `row` itself the chat has to say.
fn has_begun(db: &Database, row: &WorkflowRunAgent) -> Done<bool> {
    let tries = db.list_workflow_run_agents(&row.run_id)?;
    let earlier = |t: &WorkflowRunAgent| t.visit == row.visit && t.action_id != row.action_id;
    if tries.iter().any(|t| earlier(t) && t.started_at.is_some()) {
        return Ok(true);
    }
    match &row.chat_session_id {
        Some(session) => Ok(db.count_chat_messages_for_session(session)? > 0),
        None => Ok(false),
    }
}

impl Executor {
    /// Whether an agent may get its task. If not, its try is settled.
    pub(super) async fn may_begin(&self, run_id: &str, row: &WorkflowRunAgent) -> Done<bool> {
        let not_allowed = match self.not_read_only(run_id)? {
            None => self.cannot_edit(row)?,
            why => why,
        };
        if let Some(why) = not_allowed {
            self.fail(run_id, &row.action_id, &why)?;
            return Ok(false);
        }
        if row.chat_session_id.is_none() && !self.stop_earlier_tries(row).await? {
            self.fail(run_id, &row.action_id, reason::STILL_RUNNING)?;
            return Ok(false);
        }
        Ok(true)
    }

    /// Why the agents of the present step may not work side by side: one of
    /// them can edit files, or nobody can tell. Each agent of the step gets the
    /// same answer, so none begins.
    fn not_read_only(&self, run_id: &str) -> Done<Option<String>> {
        let run = store::load(&self.open()?, run_id)?;
        let Position::Working { work, .. } = &run.state.position else {
            return Ok(None);
        };
        if work.len() < 2 {
            return Ok(None);
        }
        let edits = |handle: &&str| {
            let copy = copy_in_step(&run, handle);
            !copy.is_some_and(|c| c.is_ok_and(|c| !c.edits_files()))
        };
        let mut handles = work.iter().filter_map(|w| w.agent.as_deref());
        let found = handles.find(edits);
        Ok(found.map(|handle| format!("{}: {handle}", reason::NOT_READ_ONLY)))
    }

    /// Why a workflow's step that writes cannot run this bot: it may only read,
    /// so it could do nothing. [`access::read_only_writers`] says so before the
    /// run starts, but not about a bot that a plugin chose.
    fn cannot_edit(&self, row: &WorkflowRunAgent) -> Done<Option<String>> {
        let run = store::load(&self.open()?, &row.run_id)?;
        let reads = || BotCopy::read(&row.bot_config).is_ok_and(|copy| !copy.edits_files());
        let no = committing_step(&run, &row.step).is_some() && reads();
        Ok(no.then(|| format!("{}: {}", reason::CANNOT_EDIT, row.bot)))
    }

    /// A bot that begins anew is new work: whatever its earlier tries still do
    /// ends first. That is a turn of its own that never ended, unless it gave its
    /// result at an earlier visit, and what a try of this visit left in the
    /// background. Any other turn in their chats is a person's, or the last words
    /// of a bot that is done. False when one of them could not be stopped.
    async fn stop_earlier_tries(&self, row: &WorkflowRunAgent) -> Done<bool> {
        let tries = self.open()?.list_workflow_run_agents(&row.run_id)?;
        let earlier = tries
            .into_iter()
            .filter(|t| handle_key(&t.bot) == handle_key(&row.bot) && t.action_id != row.action_id);
        for t in earlier {
            let Some(session) = t.chat_session_id else {
                continue;
            };
            let here = t.visit == row.visit;
            let own = (here || t.status != WorkflowAgentStatus::Finished)
                && self.runtime.never_ended(&t.run_id, &t.action_id);
            let live = self.host.session(&session).await.unwrap_or_default();
            if !own && (!here || live.busy || live.needs_attention) {
                continue;
            }
            self.stop_bot(&t.run_id, &t.action_id, &session).await;
            let live = self.host.session(&session).await.unwrap_or_default();
            if live.busy || live.needs_attention {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The branch's changes, for the prompt of `row`'s agent. In a step with
    /// several agents, all of them get what the first one got. A restart of the
    /// app forgets it, so an agent that begins after one gets it anew.
    pub(super) async fn step_change(
        &self,
        row: &WorkflowRunAgent,
        place: &Place,
        base_branch: &str,
    ) -> Done<Option<String>> {
        let read = || bot::read_diff(&place.worktree, base_branch);
        if !is_shared(&store::load(&self.open()?, &row.run_id)?) {
            return Ok(read().await);
        }
        let shared = self.runtime.change(&row.run_id, row.visit);
        Ok(shared.get_or_init(read).await.clone())
    }

    /// Whether the branch moved on from the commit `action` is about. If so
    /// the step was told, and begins again or asks the owner. Ask after the
    /// prompt is made, so that everything in it is from before.
    ///
    /// A chosen agent that edits files is asked about too, until it has its
    /// task: it may have waited for its turn while somebody else committed.
    pub(super) async fn commit_moved(
        &self,
        run_id: &str,
        action: &Action,
        row: &WorkflowRunAgent,
        place: &Place,
    ) -> Done<bool> {
        let run = {
            let db = self.open()?;
            let run = store::load(&db, run_id)?;
            if !is_shared(&run) && (chosen_step(&run).is_none() || has_begun(&db, row)?) {
                return Ok(false);
            }
            run
        };
        let commit = self.head(place).await;
        // Unknown now says nothing. Its answer is looked at again.
        if commit.is_none() || commit == action.commit {
            return Ok(false);
        }
        // Whoever is chosen next may have nothing to wait for.
        self.open()?.set_workflow_run_waiting(run_id, None)?;
        self.apply(run_id, &moved(&run, commit), None)?;
        Ok(true)
    }

    /// The commit an answer that arrives now from `session` is about.
    pub(super) async fn answered_commit(
        &self,
        session: &str,
    ) -> Result<Option<String>, ReportError> {
        let failed = |e: store::StoreError| ReportError::Failed(e.to_string());
        let read = |db: Database| -> Done<_> {
            let Some(row) = db.working_workflow_agent(session)? else {
                return Ok(None);
            };
            let shared = is_shared(&store::load(&db, &row.run_id)?);
            let place = self.place(&db, &row.run_id)?;
            Ok(Some((row.commit, place.filter(|_| shared))))
        };
        let found = self.open().map_err(Into::into).and_then(read);
        let (asked, place) = found.map_err(failed)?.ok_or(ReportError::NotWorking)?;
        let Some(place) = place else {
            // Alone in its step: the commit it was asked about. With a newer
            // one the engine would drop the answer and ask again, in a chat
            // that is waiting for it.
            return Ok(asked);
        };
        let now = self.head(&place).await;
        if now.is_none() && asked.is_some() {
            // Not proof that it moved, nor that it did not.
            return Err(ReportError::Failed(
                "the branch's commit could not be read; call report_submit again".into(),
            ));
        }
        Ok(now)
    }

    pub(super) async fn head(&self, place: &Place) -> Option<String> {
        let base = place.base_branch().await;
        self.host.branch_shas(&place.worktree, &base).await.0
    }
}
