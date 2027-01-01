//! Carrying out the step that pushes the approved commit and opens its pull
//! request. [`super::super::pull_request`] knows how; this knows when, and what
//! its end means for the run.
//!
//! - **Alone, on its own task**, as a [command](super::command): it has the
//!   workspace's turn until nothing of it is at work any more. Nobody else
//!   edits or commits while it pushes.
//! - **Saved step by step.** Each [`Progress`] is in the database before the
//!   next act. Whoever finds its claim after a restart goes on from there by
//!   itself, because the work looks at what there is before it does anything.
//!   A `retry` of the owner looks for what the try before it may have opened.
//! - **Only what is approved now.** Right before anything leaves this machine,
//!   the owner's answer, the commit it is about and the workspace's trust are
//!   read again ([`Executor::may_push`]).
//! - **No result asks the owner.** The run's state says why with a code alone,
//!   because bots may be told of it. What git or the provider said is in the
//!   action's result, which is its [`Ending`]; [`super::detail`] shows it.
//! - **A branch that moved** is the engine's to judge: the run goes back to
//!   where the owner approves the new commit.

use std::future::Future;
use std::pin::{Pin, pin};
use std::time::Duration;

use super::super::event::{Action, Event};
use super::super::format::{Definition, Report, Step};
use super::super::pull_request::{
    self, CREATE_PULL_REQUEST, Ending, Pace, Progress, Provider, Reason, Request, code,
    text::{Checked, compose},
};
use super::super::state::RunState;
use super::super::store::{self, ClaimOwner, LoadedRun};
use super::super::workspace_turn::{Editor, EditorKind};
use super::command::Unwanted;
use super::provider::Through;
use super::runtime::{Busy, Commanding};
use super::{Done, Executor, Place, Turn, context, reason, warn};
use crate::code_trust;
use crate::db::Database;
use crate::env::WorkspaceEnv;
use crate::git::commit::{self, Worktree};
use crate::git::{checked_out_branch, local_branch_exists};
use crate::ops::OpsError;
use crate::ops::changes::{ActiveWorkspace, active_workspace};
use crate::plugin_runtime::host_api::WorkspaceInfo;

/// How often it looks whether the run still wants it.
const LOOK: Duration = Duration::from_millis(250);
/// How the outcome of the step is called once there is a pull request.
const CREATED: &str = "created";

/// What the database says about it.
struct Known {
    title: String,
    body: String,
    before: Option<Progress>,
    workspace: Result<ActiveWorkspace, OpsError>,
}

/// What ended a try early, and what is left to say about one before it.
#[derive(Default)]
struct Cut {
    why: Option<Unwanted>,
    /// A try before this one may have opened a pull request, and nobody has
    /// looked yet.
    unseen: bool,
}

/// A pull request to open.
struct Job {
    run_id: String,
    action: Action,
    place: Place,
}

fn reason_of(code: &str, error: impl std::fmt::Display) -> Reason {
    Reason::new(code, error.to_string())
}

fn refused(code: &str, error: impl std::fmt::Display) -> Ending {
    let reason = reason_of(code, error);
    Ending::Refused { reason }
}

fn is_trusted(db: &Database, place: &Place) -> bool {
    let stored = code_trust::for_workspace(db, &place.workspace.id);
    code_trust::effective(stored, place.worktree.as_ref()).is_trusted()
}

impl Executor {
    /// Begin, or go on with what an earlier start of the app left, or wait for
    /// the workspace's turn. Returns without waiting for its end.
    pub(super) async fn begin_pull_request(
        &self,
        run_id: &str,
        action: &Action,
        busy: &Busy<'_>,
    ) -> Done {
        if self.env.closing() {
            // The claim stays, for the next launch to go on with.
            return Ok(());
        }
        self.runtime.turns.no_longer_waits(run_id);
        let place = self.place(&self.open()?, run_id)?;
        let Some(place) = place else {
            return self.stop_run_later(run_id);
        };
        let turn = Turn {
            workspace_id: place.workspace.id.clone(),
            run_id: run_id.into(),
            action_id: action.id.clone(),
            bot: action.step.clone(),
            goes_on: false,
        };
        let begun = match self.take_turn(&turn).await? {
            Err(blocked) => Err(blocked),
            Ok(taking) => {
                let editor = Editor {
                    run_id: turn.run_id.clone(),
                    action_id: turn.action_id.clone(),
                    session_id: String::new(),
                    bot: turn.bot.clone(),
                    kind: EditorKind::PullRequest,
                    left: None,
                };
                let me = self.runtime.owner().to_string();
                let note =
                    |db: &Database| Ok(db.note_workflow_pull_request(run_id, &action.id, &me)?);
                taking.record(&self.open()?, editor, note)?
            }
        };
        match begun {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            // A claim says nothing here: what was begun is in the progress.
            Err(blocked) => return self.wait_for(&turn, &blocked),
        }
        let here = (self.runtime).commanding((run_id, &action.id), &turn.workspace_id);
        busy.sent();
        let job = Job {
            run_id: run_id.into(),
            action: action.clone(),
            place,
        };
        tokio::spawn(self.clone().carry_out_pull_request(job, here));
        self.env.turn_changed(&turn.workspace_id);
        self.env.run_updated(run_id);
        Ok(())
    }

    /// Boxed, because what comes next may be one as well.
    fn carry_out_pull_request(
        self,
        job: Job,
        here: Commanding,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            if let Err(e) = self.run_pull_request(&job).await {
                // Its claim stays, so the next pass goes on.
                warn(&job.run_id, "could not carry out a pull request", &e);
            }
            drop(here);
            self.pull_request_let_go(&job.place.workspace.id);
            if self.env.closing() {
                return;
            }
            self.drive(Some(&job.run_id)).await;
        })
    }

    async fn run_pull_request(&self, job: &Job) -> Done {
        let mut cut = Cut::default();
        let ending = self.open_pull_request(job, &mut cut).await;
        let ending = match (ending, cut.why) {
            (Ending::Stopped, Some(Unwanted::NotTrusted)) => Ending::Refused {
                reason: Reason::not_trusted(),
            },
            (ending, _) => ending,
        };
        let ending = match ending {
            // This try opened nothing, and the one before it may have.
            Ending::Refused { reason } if cut.unseen => Ending::Unknown { reason },
            ending => ending,
        };
        let (run_id, action) = (&job.run_id, &job.action.id);
        if self.env.closing() && !matches!(ending, Ending::Done { .. }) {
            // The quit may be what ended it. The next launch looks again.
            return Ok(());
        }
        self.pull_request_ended(job, &ending).await?;
        // After the event: a crash before this leaves something to free, and
        // one before the event something to go on with.
        self.pull_request_over(run_id, action)
    }

    async fn open_pull_request(&self, job: &Job, cut: &mut Cut) -> Ending {
        let Job { action, place, .. } = job;
        let Some(commit) = action.commit.as_deref() else {
            return refused(code::GIT_FAILED, "the branch's commit is not known");
        };
        let known = match self.known(job) {
            Ok(known) => known,
            Err(e) => {
                cut.unseen = true;
                return refused(code::DATABASE_FAILED, e);
            }
        };
        let may_be_open = |p: &Progress| may_be_open(&p.step) && p.commit == commit;
        cut.unseen = known.before.as_ref().is_some_and(may_be_open);
        let mut unwanted = pin!(self.until_unwanted_pull_request(job));
        let env = tokio::select! {
            biased;
            unwanted = &mut unwanted => {
                cut.why = Some(unwanted);
                return Ending::Stopped;
            }
            env = self.pull_request_env(place) => env,
        };
        let Known {
            title,
            body,
            before,
            workspace,
        } = known;
        let workspace = match workspace {
            Ok(workspace) => workspace,
            Err(e) => return refused(code::GIT_FAILED, e),
        };
        // What was begun is about that branch, whatever its name is now.
        let branch = match &before {
            Some(before) => before.branch.clone(),
            None => branch_of(place).await,
        };
        let worktree = Worktree {
            path: &place.worktree,
            env: &env,
            limit: commit::LIMIT,
        };
        let base = place.base_branch().await;
        let target = match worktree.push_target(place.remote.as_deref(), &base).await {
            Ok(target) => target,
            Err(e) => return e.into(),
        };
        let found = self
            .find_provider(
                &place.workspace.repository_id,
                &place.repo_path,
                place.remote.as_deref(),
            )
            .await;
        let name = match found {
            Ok(name) => name,
            Err(none) => return refused(none.code(), none),
        };
        let ops = Through(self.env.as_ref());
        let calls = self.env.scm_calls();
        let provider = Provider {
            ops: &ops,
            semaphore: &calls,
            name: &name,
            workspace: WorkspaceInfo {
                id: place.workspace.id.clone(),
                name: place.workspace.name.clone(),
                branch,
                worktree_path: place.worktree.clone(),
                repo_path: place.repo_path.clone(),
                repo_id: Some(place.workspace.repository_id.clone()),
                code_trust: Some(place.workspace.code_trust),
            },
        };
        let request = Request {
            workspace: &workspace,
            worktree,
            may: &|| self.may_push(job),
            target: &target,
            commit,
            title,
            body,
            pace: PACE,
        };
        let save = |progress: &Progress| self.save_progress(job, progress);
        // From here on it is looked for before anything else.
        cut.unseen = false;
        let why = &mut cut.why;
        let cancel = async { *why = Some(unwanted.await) };
        let gates = self.runtime.pull_request_gates();
        pull_request::open(&provider, gates, &request, before.as_ref(), &save, cancel).await
    }

    fn known(&self, job: &Job) -> Done<Known> {
        let db = self.open()?;
        let run = store::load(&db, &job.run_id)?;
        let (title, body) = texts(&db, &job.run_id, &run)?;
        Ok(Known {
            title,
            body,
            before: self.progress_before(&db, job)?,
            workspace: active_workspace(&db, &job.place.workspace.id),
        })
    }

    /// The owner's own, as for a [commit](super::commit).
    async fn pull_request_env(&self, place: &Place) -> crate::env_provider::ResolvedEnv {
        let mut env = (self.env)
            .command_env(&place.workspace, &place.repo_path)
            .await;
        let base = place.base_branch().await;
        let named = WorkspaceEnv::from_workspace(&place.workspace, &place.repo_path, base);
        for (name, value) in named.vars() {
            env.vars.insert(name.into(), Some(value.into()));
        }
        env
    }

    /// How far an interrupted try got. Without one, whether the try before this
    /// one may have opened a pull request nobody saw: the owner asked for
    /// another, and it has to be looked for first.
    fn progress_before(&self, db: &Database, job: &Job) -> Done<Option<Progress>> {
        let read = |text: Option<String>| text.map(|text| serde_json::from_str(&text)).transpose();
        let damaged = |e: serde_json::Error| store::StoreError::Inconsistent {
            message: format!("how far a pull request is cannot be read: {e}"),
        };
        let (run_id, action) = (&job.run_id, &job.action.id);
        let own: Option<Progress> =
            read(db.workflow_pull_request(run_id, action)?).map_err(damaged)?;
        if own.is_some() {
            return Ok(own);
        }
        // One that cannot be read must not stand in the way for ever: the
        // provider is asked before anything is opened all the same.
        let earlier = db.workflow_pull_request_before(run_id, action)?;
        let earlier: Option<Progress> = read(earlier).ok().flatten();
        let earlier = earlier
            .filter(|p| may_be_open(&p.step) && Some(&p.commit) == job.action.commit.as_ref());
        // One whose number was known may be closed by now, so that is looked
        // for like any other.
        Ok(earlier.map(|p| Progress {
            step: pull_request::Step::Creating,
            ..p
        }))
    }

    /// Whether this commit may leave this machine now.
    fn may_push(&self, job: &Job) -> Result<(), Reason> {
        let failed = |e: store::StoreError| reason_of(code::DATABASE_FAILED, e);
        let db = self.open().map_err(|e| failed(e.into()))?;
        if !is_trusted(&db, &job.place) {
            return Err(Reason::not_trusted());
        }
        let (run_id, action) = (job.run_id.as_str(), job.action.id.as_str());
        let run = store::load(&db, run_id).map_err(failed)?;
        let me = self.runtime.owner().to_string();
        let wanted =
            (db.holds_workflow_action(run_id, action, &me)).map_err(|e| failed(e.into()))?;
        let step = run.workflow.definition().steps.get(&job.action.step);
        let asks = step.is_none_or(Step::needs_approval);
        match wanted && stands(&run.state, job.action.commit.as_ref(), asks) {
            true => Ok(()),
            false => Err(Reason::new(
                code::APPROVAL_OUTDATED,
                "the approval does not stand for this commit any more",
            )),
        }
    }

    /// Keep how far it is, for the next start of the app and for the run's
    /// page. What is so already is kept whatever became of the run.
    fn save_progress(&self, job: &Job, progress: &Progress) -> Result<bool, String> {
        use pull_request::Step as At;
        let (run_id, action) = (job.run_id.as_str(), job.action.id.as_str());
        let begins = matches!(progress.step, At::Pushing { process: None } | At::Creating);
        let me = self.runtime.owner().to_string();
        let saved = (self.open()).and_then(|db| {
            let text = serde_json::json!(progress).to_string();
            let owner = begins.then_some(me.as_str());
            let saved = db.save_workflow_pull_request(run_id, action, &text, owner)?;
            Ok(saved && (begins || db.holds_workflow_action(run_id, action, &me)?))
        });
        self.env.run_updated(run_id);
        saved.map_err(|e| e.to_string())
    }

    /// Ready once nobody wants it any longer.
    async fn until_unwanted_pull_request(&self, job: &Job) -> Unwanted {
        let me = self.runtime.owner().to_string();
        let mut trusted = true;
        loop {
            if self.env.closing() {
                return Unwanted::Quit;
            }
            // A database that cannot be read now says nothing.
            if let Ok(db) = self.open() {
                let held = db.holds_workflow_action(&job.run_id, &job.action.id, &me);
                if matches!(held, Ok(false)) {
                    return Unwanted::Withdrawn;
                }
                // Only the second time, because it may be readable by then.
                let before = std::mem::replace(&mut trusted, is_trusted(&db, &job.place));
                if !before && !trusted {
                    return Unwanted::NotTrusted;
                }
            }
            tokio::select! {
                () = self.runtime.turns.closed() => return Unwanted::Quit,
                () = tokio::time::sleep(LOOK) => {}
            }
        }
    }

    /// Tell the run, and the app.
    async fn pull_request_ended(&self, job: &Job, ending: &Ending) -> Done {
        let (run_id, action) = (job.run_id.as_str(), job.action.id.clone());
        if matches!(ending, Ending::Done { .. } | Ending::Unknown { .. }) {
            // Also for one that is only there perhaps: the app may see it.
            self.env.pull_request_changed(&job.place.workspace.id);
        }
        let result = Some(&serde_json::json!(ending));
        let reason = match ending {
            Ending::Stopped => return Ok(()),
            Ending::Done { pull_request } => {
                let event = Event::Finished {
                    action,
                    outcome: CREATED.into(),
                    commit: Some(pull_request.commit.clone()),
                };
                return self.apply(run_id, &event, result).map(drop);
            }
            Ending::Refused { reason } | Ending::Unknown { reason } => reason,
        };
        if self.place(&self.open()?, run_id)?.is_none() {
            return self.stop_run_later(run_id);
        }
        if reason.code == code::BRANCH_MOVED
            && let commit @ Some(_) = self.head(&job.place).await
        {
            let moved = Event::CommitChanged { commit };
            self.apply(run_id, &moved, None)?;
            // The event is not the action's own, so it does not save this.
            let why = serde_json::json!(ending).to_string();
            (self.open()?).save_workflow_pull_request_end(run_id, &action, &why)?;
            self.env.run_updated(run_id);
            return Ok(());
        }
        let reason = format!("{}: {}", reason::NO_PULL_REQUEST, reason.code);
        let event = Event::Failed { action, reason };
        self.apply(run_id, &event, result).map(drop)
    }

    fn pull_request_over(&self, run_id: &str, action: &str) -> Done {
        let me = self.runtime.owner().to_string();
        Ok((self.open()?).note_workflow_pull_request_over(run_id, action, &me)?)
    }

    fn pull_request_let_go(&self, workspace_id: &str) {
        self.runtime.turns.changed(workspace_id);
        self.env.turn_changed(workspace_id);
    }

    // ----- what is left of one -----

    /// End the pushes whose action is closed, and which nobody looks after: of
    /// a run that was stopped, perhaps before the app was opened again. Their
    /// workspaces are not free before that.
    pub(super) async fn end_left_pull_requests(&self) -> Done {
        for left in self.open()?.workflow_pull_requests_at_work()? {
            let owner = left.claimed_by.as_deref().and_then(ClaimOwner::parse);
            let other = owner.filter(|owner| owner != self.runtime.owner());
            if !left.closed
                || self.runtime.runs_command(&left.run_id, &left.action_id)
                || other.is_some_and(|owner| owner.is_running())
            {
                continue;
            }
            let progress = left.progress.as_deref();
            if let Some(Ok(progress)) = progress.map(serde_json::from_str::<Progress>) {
                pull_request::end_leftover(&progress).await;
            }
            self.pull_request_over(&left.run_id, &left.action_id)?;
            self.pull_request_let_go(&left.workspace_id);
        }
        Ok(())
    }
}

/// How often the provider is looked at again. Tests have one that is quick.
const PACE: Pace = Pace {
    looks: if cfg!(test) { 3 } else { Pace::DEFAULT.looks },
    between: if cfg!(test) {
        Duration::from_millis(20)
    } else {
        Pace::DEFAULT.between
    },
};

/// Whether an interrupted try at `step` may have left a pull request behind.
fn may_be_open(step: &pull_request::Step) -> bool {
    use pull_request::Step as At;
    matches!(step, At::Creating | At::Opened { .. })
}

/// Whether the run is at `commit`, and the owner's latest answer stands for the
/// commit the run is at, if the step `asks` for one.
fn stands(state: &RunState, commit: Option<&String>, asks: bool) -> bool {
    let decision = (state.decision.as_ref()).filter(|d| state.stands(d));
    commit.is_some() && state.commit.as_ref() == commit && (!asks || decision.is_some())
}

/// The workspace's branch. One that only got another name, as Claudette gives
/// it, is the same: then none has the old name.
async fn branch_of(place: &Place) -> String {
    let known = &place.workspace.branch_name;
    match checked_out_branch(&place.worktree).await {
        Ok(Some(now))
            if now != *known
                && matches!(local_branch_exists(&place.worktree, known).await, Ok(false)) =>
        {
            now
        }
        _ => known.clone(),
    }
}

/// The title and the text: what was asked for, the plan with the changes asked
/// for after it, and the results about
/// this commit.
fn texts(db: &Database, run_id: &str, run: &LoadedRun) -> Done<(String, String)> {
    let definition: &Definition = run.workflow.definition();
    let request = db.get_workflow_run(run_id)?.and_then(|run| run.message);
    let rows = db.list_workflow_run_agents(run_id)?;
    let mut checked: Vec<_> = (definition.steps.iter())
        .filter(|(_, step)| match step {
            Step::Command(_) => true,
            Step::Agents(step) => step.report() == Report::Findings,
            _ => false,
        })
        .filter_map(|(name, step)| {
            let result = run.state.current_evidence(name)?;
            let step = step.title().unwrap_or(name);
            let outcome = result.outcome.as_str();
            Some((result.visit, Checked { step, outcome }))
        })
        .collect();
    checked.sort_by_key(|(visit, _)| *visit);
    let checked: Vec<Checked<'_>> = checked.into_iter().map(|(_, c)| c).collect();
    Ok(compose(
        request.as_deref().unwrap_or_default(),
        &context::planned(definition, &rows, db.list_workflow_answers(run_id)?),
        &checked,
        definition.title.as_deref().unwrap_or(&definition.id),
    ))
}

/// Whether this version can carry out `step`'s source control action.
pub(super) fn can_do(action: &str) -> bool {
    action == CREATE_PULL_REQUEST
}
