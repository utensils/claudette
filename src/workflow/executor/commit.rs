//! Committing what the bot of a `write` step changed, before its result counts.
//!
//! The report comes while the bot's turn still runs. It is kept in the agent's
//! row ([`Executor::keep_report`]), which stays unfinished, so the bot still
//! has the workspace's turn. Once its session is idle, [`Executor::commit_kept`]
//! commits everything git does not ignore and gives the result, with the new
//! head as its commit. Bots called from a chat never come here.
//!
//! **Once, whatever happens.** [`Attempt`] is saved in the row before git runs.
//! After a crash the same agent comes back here: a git that still runs is
//! waited for, and if its commit is there, that is the result and nothing else
//! is committed. If it is not there, the changes are, and are committed as if
//! for the first time.
//!
//! **A commit that fails** has no result ([`Event::CommitFailed`]): the owner
//! is asked, with what git said, and the changes stay in the worktree. Their
//! `retry` makes a new agent row, which [`Executor::adopt_report`] gives the
//! report of the last one, so that no bot runs again.
//!
//! **A run that is stopped** meanwhile ends git, also one that an earlier start
//! of the app left running, and the changes stay.

use std::time::Duration;

use chrono::Utc;
use serde_json::Value;

use super::super::event::{Action, Event, Ignored};
use super::super::format::{Access, AgentsStep, Definition, Step};
use super::super::store::{self, Applied, LoadedRun};
use super::super::workspace_turn::{Editor, EditorKind};
use super::bot::BotCopy;
use super::{Done, Executor, Place, Turn, reason, report, warn};
use crate::agent_host::deadline::{DeadlineState, deadline_state};
use crate::bots::model::handle_key;
use crate::db::Database;
use crate::git::commit::{self, Attempt, CommitError, Worktree};
use crate::model::SessionStatus;
use crate::model::workflow::{WorkflowAgentStatus, WorkflowRunAgent};

/// How often a commit on its way looks whether the run still wants it.
const LOOK: Duration = Duration::from_millis(250);
/// The longest first line of a commit message, in characters.
const MAX_SUBJECT_CHARS: usize = 72;
/// The most of the request that goes below it, in characters.
const MAX_BODY_CHARS: usize = 2_000;

/// The step, if Claudette commits what its bot changes.
pub(super) fn committing_step<'r>(run: &'r LoadedRun, step: &str) -> Option<&'r AgentsStep> {
    run.origin.as_ref()?;
    match run.workflow.definition().steps.get(step) {
        Some(Step::Agents(step)) if step.access == Access::Write => Some(step),
        _ => None,
    }
}

/// Whether the chat is there and open.
pub(super) fn open_chat(db: &Database, session: &str) -> rusqlite::Result<bool> {
    let chat = db.get_chat_session(session)?;
    Ok(chat.is_some_and(|chat| chat.status == SessionStatus::Active))
}

impl Executor {
    /// Keep the report of `row`'s agent until its changes are committed. False
    /// when it is over, or gave one before. `visit` as in [`Self::adopt_report`].
    pub(super) fn keep_report(
        &self,
        row: &WorkflowRunAgent,
        report: &Value,
        visit: Option<u32>,
    ) -> Done<bool> {
        let report = report.to_string();
        Ok(self
            .open()?
            .keep_workflow_report(&row.run_id, &row.action_id, &report, visit)?)
    }

    /// Whether the notes of an open agent cannot be read. Then nobody can tell
    /// whether it gave its report, so its try is over, and its session with it.
    pub(super) async fn lost_notes(&self, run_id: &str, action: &str) -> Done<bool> {
        let (run, row, why) = {
            let db = self.open()?;
            let Some(why) = db.damaged_workflow_notes(run_id, action)? else {
                return Ok(false);
            };
            let row = db.get_workflow_run_agent(run_id, action)?;
            (store::load(&db, run_id)?, row, why)
        };
        let Some(row) = row.filter(|r| r.finished_at.is_none()) else {
            return Ok(false);
        };
        let action = action.to_string();
        let reason = format!("{}: {why}", reason::DAMAGED_NOTES);
        // Its changes may be waiting for their commit, so a bot does not run
        // again on top of them before the owner has seen it.
        let event = match committing_step(&run, &row.step) {
            Some(_) => Event::CommitFailed { action, reason },
            None => Event::Failed { action, reason },
        };
        self.settle_failed(run_id, &event)?;
        if let Some(session) = &row.chat_session_id {
            self.stop_bot(run_id, &row.action_id, session).await;
        }
        Ok(true)
    }

    /// End the git that an earlier start of the app left at work for an agent
    /// that was cancelled.
    pub(super) async fn end_leftover_commit(&self, run_id: &str, action: &str) {
        let noted = self
            .open()
            .and_then(|db| db.noted_workflow_commit(run_id, action));
        let attempt = match noted {
            Ok(noted) => noted.and_then(|a| serde_json::from_value::<Attempt>(a).ok()),
            Err(e) => return warn(run_id, "could not look for a git process", &e.into()),
        };
        if let Some(process) = attempt.and_then(|a| a.process) {
            commit::end_leftover(&process).await;
        }
    }

    /// The report of an agent whose changes are to be committed.
    pub(super) fn kept_report(&self, run_id: &str, action: &str) -> Done<Option<Value>> {
        Ok(self.open()?.kept_workflow_report(run_id, action)?)
    }

    /// The owner's `retry` after a commit that failed: give `row` the report
    /// of the agent before it, and that one's chat if it is still open, so
    /// that a later step can go on in it. True when `row` only has to commit,
    /// or is over. Not for another bot, which a `choose` step may have now.
    pub(super) fn adopt_report(&self, run: &LoadedRun, row: &WorkflowRunAgent) -> Done<bool> {
        if committing_step(run, &row.step).is_none() || row.chat_session_id.is_some() {
            return Ok(false);
        }
        let db = self.open()?;
        let rows = db.list_workflow_run_agents(&row.run_id)?;
        let before = rows.iter().take_while(|r| r.action_id != row.action_id);
        let Some(before) = before.last() else {
            return Ok(false);
        };
        let not_committed = before.step == row.step
            && handle_key(&before.bot) == handle_key(&row.bot)
            && before.status == WorkflowAgentStatus::Failed
            && (before.error.as_deref()).is_some_and(|e| e.starts_with(reason::COMMIT_FAILED));
        let Some(report) = before.report.as_ref().filter(|_| not_committed) else {
            return Ok(false);
        };
        // First, because a crash after it leaves an agent that only commits,
        // and one with a chat but no report would be sent its task.
        // What the owner wrote since the work was done is still to be told.
        let worked = db.workflow_work_visits(&row.run_id)?;
        let visit = worked.get(&before.action_id).copied();
        let visit = Some(visit.unwrap_or(before.visit));
        if !self.keep_report(row, report, visit)? {
            // Somebody else was faster.
            return Ok(true);
        }
        if let Some(session) = &before.chat_session_id
            && open_chat(&db, session)?
        {
            let me = self.runtime.owner();
            store::set_agent_session(&db, &row.run_id, &row.action_id, me, session, None)?;
        }
        Ok(true)
    }

    /// Commit what the agent of `action` changed, and give its result. Does
    /// nothing while its session is still at work; the end of its turn comes
    /// back here.
    pub(super) async fn commit_kept(&self, run_id: &str, action: &Action, report: &Value) -> Done {
        self.runtime.turns.no_longer_waits(run_id);
        let (run, row, place) = {
            let db = self.open()?;
            let row = db.get_workflow_run_agent(run_id, &action.id)?;
            (store::load(&db, run_id)?, row, self.place(&db, run_id)?)
        };
        let Some(row) = row.filter(|r| r.finished_at.is_none()) else {
            return Ok(());
        };
        let Some(place) = place else {
            return self.stop_run_later(run_id);
        };
        let copy = match BotCopy::read(&row.bot_config) {
            Ok(copy) => copy,
            Err(e) => return self.fail(run_id, &action.id, &e),
        };
        let checked = match committing_step(&run, &row.step) {
            Some(step) => report::check(copy.bot.answer_format, step.report(), report),
            None => Err("the step does not commit".into()),
        };
        let outcome = match checked {
            Ok(outcome) => outcome,
            Err(e) => return self.fail(run_id, &action.id, &e),
        };
        if !self.is_done_working(&place, &row).await {
            return Ok(());
        }
        let turn = Turn {
            workspace_id: place.workspace.id.clone(),
            run_id: run_id.into(),
            action_id: action.id.clone(),
            bot: copy.session_name(),
            goes_on: false,
        };
        let taking = match self.take_turn(&turn).await? {
            Ok(taking) => taking,
            Err(blocked) => return self.wait_for(&turn, &blocked),
        };
        let editor = Editor {
            run_id: turn.run_id.clone(),
            action_id: turn.action_id.clone(),
            session_id: row.chat_session_id.clone().unwrap_or_default(),
            bot: turn.bot.clone(),
            kind: EditorKind::Bot,
            left: None,
        };
        let mine = |db: &Database| self.still_wanted(db, &row);
        match taking.record(&self.open()?, editor, mine)? {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            Err(blocked) => return self.wait_for(&turn, &blocked),
        }
        self.env.turn_changed(&turn.workspace_id);
        self.env.run_updated(run_id);

        let committed = {
            let _committing = self.runtime.committing(run_id, &action.id);
            self.commit(&run, &row, &place).await
        };
        let event = match committed {
            Ok(head) => Event::Finished {
                action: action.id.clone(),
                outcome: outcome.into(),
                commit: Some(head),
            },
            Err(CommitError::Withdrawn) => return Ok(()),
            // Quitting may be what ended git. The next launch looks again.
            Err(_) if self.env.closing() => return Ok(()),
            Err(CommitError::Failed(why)) => Event::CommitFailed {
                action: action.id.clone(),
                reason: format!("{}: {why}", reason::COMMIT_FAILED),
            },
        };
        match self.apply(run_id, &event, Some(report))? {
            // The step's outcomes were checked before the report was kept.
            Applied::Ignored(
                why @ (Ignored::UnknownOutcome { .. } | Ignored::WrongEvent { .. }),
            ) => self.fail(run_id, &action.id, &why.to_string()),
            _ => Ok(()),
        }
    }

    fn still_wanted(&self, db: &Database, row: &WorkflowRunAgent) -> Done<bool> {
        let me = self.runtime.owner().to_string();
        Ok(db.holds_workflow_agent(&row.run_id, &row.action_id, &me)?)
    }

    /// Whether the session of `row`'s agent does nothing any more. It may
    /// finish its turn, within its time. What it left in the background, or
    /// asks after its report, would keep the step from ending, and is stopped.
    async fn is_done_working(&self, place: &Place, row: &WorkflowRunAgent) -> bool {
        let Some(session) = &row.chat_session_id else {
            return true;
        };
        let live = self.host.session(session).await.unwrap_or_default();
        if live.idle() {
            return true;
        }
        let now = Utc::now();
        let late = deadline_state(row.deadline.as_deref(), now) == DeadlineState::Passed;
        let turns = &self.runtime.turns;
        if live.busy && !live.needs_attention && !late || !turns.may_stop(&place.workspace.id, now)
        {
            return false;
        }
        self.stop_bot(&row.run_id, &row.action_id, session).await;
        let live = self.host.session(session).await;
        live.is_none_or(|live| live.idle())
    }

    /// Commit everything in the worktree, unless an attempt for this agent did
    /// already, and return the head.
    async fn commit(
        &self,
        run: &LoadedRun,
        row: &WorkflowRunAgent,
        place: &Place,
    ) -> Result<String, CommitError> {
        let failed = |e: &dyn std::fmt::Display| CommitError::Failed(e.to_string());
        let trust =
            crate::code_trust::effective(place.workspace.code_trust, place.worktree.as_ref());
        if !trust.is_trusted() {
            // Its hooks are the branch's own files.
            return Err(CommitError::Failed(
                "the workspace is not trusted, so git may not run its hooks".into(),
            ));
        }
        let mut env = self
            .env
            .command_env(&place.workspace, &place.repo_path)
            .await;
        let base_branch = place.base_branch().await;
        let named = crate::env::WorkspaceEnv::from_workspace(
            &place.workspace,
            &place.repo_path,
            base_branch,
        );
        for (name, value) in named.vars() {
            env.vars.insert(name.into(), Some(value.into()));
        }
        let worktree = Worktree {
            path: &place.worktree,
            env: &env,
            limit: commit::LIMIT,
        };

        let withdrawn = || async {
            loop {
                let wanted = self.open().map_err(Into::into);
                let wanted = wanted.and_then(|db| self.still_wanted(&db, row));
                if matches!(wanted, Ok(false)) {
                    return;
                }
                tokio::time::sleep(LOOK).await;
            }
        };
        let before = self
            .open()
            .and_then(|db| db.noted_workflow_commit(&row.run_id, &row.action_id))
            .map_err(|e| failed(&e))?;
        if let Some(before) = before {
            let attempt: Attempt = serde_json::from_value(before).map_err(|e| failed(&e))?;
            if let Some(process) = &attempt.process {
                tokio::select! {
                    () = commit::wait_for(process, commit::LIMIT) => {}
                    () = withdrawn() => {
                        commit::end_leftover(process).await;
                        return Err(CommitError::Withdrawn);
                    }
                }
            }
            if let Some(head) = worktree.made(&attempt).await? {
                return Ok(head);
            }
        }

        // The run may have been stopped during all of this.
        let wanted = self.open().map_err(Into::into);
        let wanted = wanted.and_then(|db| self.still_wanted(&db, row));
        if !wanted.map_err(|e| failed(&e))? {
            return Err(CommitError::Withdrawn);
        }
        let staged = worktree.stage(withdrawn()).await?;
        let Some(tree) = staged.tree else {
            return Ok(staged.head);
        };
        let request = self.open().and_then(|db| db.get_workflow_run(&row.run_id));
        let request = request.map_err(|e| failed(&e))?.and_then(|run| run.message);
        let (subject, body) = message(run.workflow.definition(), &row.step, request.as_deref());
        let attempt = Attempt {
            base: staged.head,
            tree,
            subject,
            process: None,
        };
        let noted = self.open().and_then(|db| {
            let attempt = serde_json::json!(attempt).to_string();
            db.note_workflow_commit(&row.run_id, &row.action_id, &attempt)
        });
        if !noted.map_err(|e| failed(&e))? {
            return Err(CommitError::Withdrawn);
        }
        let running = |process| {
            let noted = self.open().and_then(|db| {
                let process = serde_json::json!(process).to_string();
                db.note_workflow_commit_process(&row.run_id, &row.action_id, &process)
            });
            if let Err(e) = noted {
                warn(&row.run_id, "could not note a git process", &e.into());
            }
        };
        let made = worktree.make(&attempt, &body, running, withdrawn());
        made.await
    }
}

/// The commit's first line and the rest, from the step and the request.
fn message(definition: &Definition, step: &str, request: Option<&str>) -> (String, String) {
    let title = definition.steps.get(step).and_then(Step::title);
    let title = one_line(title.unwrap_or(step));
    let request = plain(request.unwrap_or_default());
    let first = request.lines().find(|line| !line.trim().is_empty());
    let first = one_line(first.unwrap_or_default());
    let whole = match first.is_empty() {
        true => title,
        false => format!("{title}: {first}"),
    };
    let subject = cut(&whole, MAX_SUBJECT_CHARS);
    let mut body = Vec::new();
    if subject != whole || one_line(&request) != first {
        body.push(cut(request.trim(), MAX_BODY_CHARS));
    }
    let workflow = one_line(definition.title.as_deref().unwrap_or(&definition.id));
    body.push(format!("Step {step} of the workflow {workflow}."));
    (subject, body.join("\n\n"))
}

fn plain(text: &str) -> String {
    let kept = |c: &char| !c.is_control() || *c == '\n';
    text.replace('\t', " ").chars().filter(kept).collect()
}

fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    plain(&words.join(" "))
}

fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit - 3).collect();
    format!("{}...", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition(title: Option<&str>) -> Definition {
        serde_json::from_value(serde_json::json!({
            "version": 1, "id": "plan-to-pr", "start": "build",
            "steps": {"build": {"type": "agents", "stage": "in_flight", "title": title,
                                "use": ["b"], "access": "write"}},
        }))
        .unwrap()
    }

    #[test]
    fn a_message_comes_from_the_step_and_the_request() {
        let of = |title, request| message(&definition(title), "build", request);
        let step = "Step build of the workflow plan-to-pr.";
        assert_eq!(of(None, None), ("build".into(), step.into()));
        assert_eq!(
            of(Some("Build it"), Some("\n  Add a  dark\tmode \n")),
            ("Build it: Add a dark mode".into(), step.into())
        );
        let (subject, body) = of(
            Some("Build"),
            Some("Add a mode\u{1b}[31m\n\nWith a switch."),
        );
        assert_eq!(subject, "Build: Add a mode[31m");
        assert_eq!(body, format!("Add a mode[31m\n\nWith a switch.\n\n{step}"));
        let long = "é".repeat(5_000);
        let (subject, body) = of(Some("Build"), Some(&long));
        assert_eq!(subject.chars().count(), MAX_SUBJECT_CHARS);
        assert!(subject.ends_with("..."));
        assert_eq!(
            body.chars().count(),
            MAX_BODY_CHARS + 2 + step.chars().count()
        );
    }
}
