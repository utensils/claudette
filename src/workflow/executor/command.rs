//! Running the command of a workflow's step. [`super::super::command`] knows
//! how to run one; this knows when, and what its end means for the run.
//!
//! - **Alone.** A command takes the workspace's turn like a bot that edits
//!   files, and has it until nothing of it runs any more, also when its run is
//!   stopped before that. One that has to wait gives its claim back, so a claim
//!   always means that somebody may have begun.
//! - **On its own task.** It can take half an hour, and [`Executor::drive`] is
//!   called from places that must go on. What follows its result is driven from
//!   that task.
//! - **Never twice without the owner.** That it begins is saved before anything
//!   is started, and its process before anybody waits for it. Whoever finds its
//!   claim later stops what is left of it and asks the owner
//!   ([`Executor::interrupted_command`]).
//! - **Only what the owner agreed to.** Just before it starts, the command has
//!   to be the one in the run's own copy of the workflow, and the workspace has
//!   to be trusted. If that trust is taken back while it runs, it is stopped.
//! - **Only exit codes are results**, and only about files somebody saw: a
//!   command that leaves tracked files changed, or another branch, has none
//!   (see [`result`]). Without a result the owner is asked. What the run's state
//!   says about it is a [`reason`](super::reason) without any text of the
//!   command or of Nix; the owner finds the rest in [`super::detail`].
//! - **A commit during it** is the engine's to judge: the result names the
//!   head it ended on, and the engine begins the step again if it is another.

use std::future::Future;
use std::path::Path;
use std::pin::{Pin, pin};
use std::time::Duration;

use futures::future::join_all;

use super::super::command::{
    self, CommandResult, CommandSpec, Leftover, Limits, NoResult, NotStarted, Outcome,
    RunningCommand, STOP_GRACE, StartedCommand, stop_leftover, stop_own,
};
use super::super::event::{Action, Event};
use super::super::format::{CommandStep, Step};
use super::super::store::{self, ClaimOwner};
use super::super::workspace_turn::{Editor, EditorKind};
use super::runtime::{Busy, Commanding};
use super::{Done, Executor, Place, Turn, reason, warn};
use crate::code_trust;
use crate::db::{CommandAtWork, Database};
use crate::env::WorkspaceEnv;
use crate::env_provider::ResolvedEnv;
use crate::process_tree;

pub(super) mod result;

/// How often a command that runs looks whether the run still wants it.
const LOOK: Duration = Duration::from_millis(250);
/// The longest a cancel waits for a command to end. Stopping one takes two
/// times the grace at most, and its output a little more.
const END: Duration = Duration::from_secs(15);
/// How long a quit waits before it kills, and then how long for that.
const QUIT_STEP: Duration = Duration::from_secs(2);

/// Why a command is not to run any longer.
pub(super) enum Unwanted {
    /// The app is quitting.
    Quit,
    /// Its run was stopped, or the action withdrawn.
    Withdrawn,
    NotTrusted,
}

/// What a command is started with.
pub(super) struct Ready {
    env: ResolvedEnv,
    named: WorkspaceEnv,
}

/// Why it is not ready.
pub(super) enum NotReady {
    /// The branch is at another commit than the step is about.
    Moved(Option<String>),
    NoResult(NoResult),
}

impl From<NoResult> for NotReady {
    fn from(reason: NoResult) -> Self {
        Self::NoResult(reason)
    }
}

/// A command that is to run.
pub(super) struct Job {
    pub run_id: String,
    pub action: Action,
    pub run: Vec<String>,
    pub limits: Limits,
    pub place: Place,
}

impl Job {
    pub fn new(run_id: &str, action: &Action, step: &CommandStep, place: Place) -> Self {
        Self {
            run_id: run_id.into(),
            action: action.clone(),
            run: step.run.clone(),
            limits: Limits::for_step(step.timeout_minutes),
            place,
        }
    }
}

fn is_trusted(db: &Database, place: &Place) -> bool {
    let stored = code_trust::for_workspace(db, &place.workspace.id);
    code_trust::effective(stored, place.worktree.as_ref()).is_trusted()
}

fn unknown(error: impl std::fmt::Display) -> NoResult {
    NoResult::Unknown {
        error: error.to_string(),
    }
}

impl Executor {
    /// Start a command nobody began, or wait for the workspace's turn. Returns
    /// without waiting for its end.
    pub(super) async fn begin_command(
        &self,
        run_id: &str,
        action: &Action,
        run: &[String],
        busy: &Busy<'_>,
    ) -> Done {
        let me = self.runtime.owner().to_string();
        if self.env.closing() {
            // For the next launch to begin.
            let db = self.open()?;
            return Ok(db.unclaim_workflow_command(run_id, &action.id, &me)?);
        }
        self.runtime.turns.no_longer_waits(run_id);
        let (stored, place) = {
            let db = self.open()?;
            (store::load(&db, run_id)?, self.place(&db, run_id)?)
        };
        let Some(place) = place else {
            return self.stop_run_later(run_id);
        };
        // The run's own copy, with what the owner typed at the start in it.
        let steps = &stored.workflow.definition().steps;
        let step = match steps.get(&action.step) {
            Some(Step::Command(step)) if step.run == run => step,
            _ => return self.fail(run_id, &action.id, reason::COMMAND_CHANGED),
        };
        let job = Job::new(run_id, action, step, place);
        if !is_trusted(&self.open()?, &job.place) {
            return self.no_result(run_id, &action.id, NoResult::NotTrusted);
        }

        let turn = Turn {
            workspace_id: job.place.workspace.id.clone(),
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
                    kind: EditorKind::Command,
                    left: None,
                };
                let boot = process_tree::boot_id();
                let note = |db: &Database| {
                    Ok(db.note_workflow_command(run_id, &action.id, &me, boot.as_deref())?)
                };
                taking.record(&self.open()?, editor, note)?
            }
        };
        match begun {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            Err(blocked) => {
                self.open()?
                    .unclaim_workflow_command(run_id, &action.id, &me)?;
                return self.wait_for(&turn, &blocked);
            }
        }
        let here = (self.runtime).commanding((run_id, &action.id), &turn.workspace_id);
        busy.sent();
        tokio::spawn(self.clone().carry_out_command(job, here));
        self.env.turn_changed(&turn.workspace_id);
        self.env.run_updated(run_id);
        Ok(())
    }

    /// Boxed, because what comes next may be a command as well.
    fn carry_out_command(
        self,
        job: Job,
        here: Commanding,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            if let Err(e) = self.run_command(&job, &here).await {
                // Its claim stays, so the next pass asks the owner.
                warn(&job.run_id, "could not carry out a command", &e);
            }
            drop(here);
            self.turn_let_go(&job.place.workspace.id);
            if self.env.closing() {
                return;
            }
            self.drive(Some(&job.run_id)).await;
        })
    }

    pub(super) async fn run_command(&self, job: &Job, here: &Commanding) -> Done {
        let (run_id, action) = (job.run_id.as_str(), job.action.id.as_str());
        let mut unwanted = pin!(self.until_unwanted(job));
        let mut why = None;
        let ready = {
            let mut ready = pin!(self.ready(job));
            let first = tokio::select! {
                biased;
                unwanted = &mut unwanted => Err(unwanted),
                ready = &mut ready => Ok(ready),
            };
            match first {
                Ok(ready) => ready,
                Err(unwanted) => {
                    // What the environment providers started can be a devshell's
                    // hook, which edits files. Nobody here knows its process,
                    // so it has the workspace until they are done.
                    if !matches!(unwanted, Unwanted::Quit) {
                        tokio::select! {
                            _ = &mut ready => {}
                            () = self.runtime.turns.closed() => {}
                        }
                    }
                    why = Some(unwanted);
                    Err(NoResult::Stopped.into())
                }
            }
        };
        let started = match ready {
            Ok(ready) => {
                let cancel = async { why = Some(unwanted.as_mut().await) };
                self.start_command(job, &ready, here, cancel).await
            }
            Err(NotReady::Moved(commit)) => {
                self.command_over(run_id, action)?;
                let moved = Event::CommitChanged { commit };
                return self.apply(run_id, &moved, None).map(drop);
            }
            Err(NotReady::NoResult(reason)) => Err(reason.into()),
        };
        let mut result = match started {
            Ok(running) => {
                self.env.run_updated(run_id);
                let cancel = async { why = Some(unwanted.await) };
                running.wait(cancel).await
            }
            Err(NotStarted {
                still_running: false,
                ..
            }) if matches!(why, Some(Unwanted::Quit)) => {
                // Only its program was being looked up, so it can begin anew.
                let me = self.runtime.owner().to_string();
                return Ok(self.open()?.unclaim_workflow_command(run_id, action, &me)?);
            }
            Err(not_started) => not_started.into(),
        };
        if let Some(Unwanted::NotTrusted) = why {
            result.outcome = Outcome::NoResult {
                reason: NoResult::NotTrusted,
            }
        }
        let still_running = result.still_running;
        let ended = match why {
            // Nobody is told of it now: the next launch asks the owner, or the
            // next command of the run is compared with what this one was.
            Some(Unwanted::Quit | Unwanted::Withdrawn) => None,
            _ => Some(self.judged(run_id, &job.action, &job.place, result).await),
        };
        match still_running {
            false => self.command_over(run_id, action)?,
            true => {
                let process = here.process().map(|p| serde_json::json!(p).to_string());
                (self.open()?).note_workflow_command_left(run_id, action, process.as_deref())?;
            }
        }
        match ended {
            Some(ended) => self.command_ended(run_id, action, &ended),
            None => Ok(()),
        }
    }

    /// Ready once the command should not run any longer.
    pub(super) async fn until_unwanted(&self, job: &Job) -> Unwanted {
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
                // What cannot be read counts as not trusted, and can be read
                // a moment later.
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

    /// Look at what is there, and then make the environment.
    ///
    /// That can enter the devshell, which runs code of the repository. What it
    /// starts is not saved, because only the plugin runtime knows it: after a
    /// crash or a quit right then, or the provider's own time limit, something
    /// of it can go on while the workspace is free.
    pub(super) async fn ready(&self, job: &Job) -> Result<Ready, NotReady> {
        let place = &job.place;
        let now = self.snapshot(place).await?;
        if now.commit.is_none() && job.action.commit.is_some() {
            return Err(unknown("the branch's commit could not be read").into());
        }
        if now.commit != job.action.commit {
            return Err(NotReady::Moved(now.commit));
        }
        self.save_snapshot(job, &now)?;
        let env = self
            .env
            .command_env(&place.workspace, &place.repo_path)
            .await;
        let base = place.base_branch().await;
        let named = WorkspaceEnv::from_workspace(&place.workspace, &place.repo_path, base);
        // Making it can take long.
        let head = self.head(place).await;
        if head != now.commit {
            return match head {
                None => Err(unknown("the branch's commit could not be read").into()),
                head => Err(NotReady::Moved(head)),
            };
        }
        Ok(Ready { env, named })
    }

    /// Each process is saved right after its start, in the database and `here`.
    pub(super) async fn start_command(
        &self,
        job: &Job,
        ready: &Ready,
        here: &Commanding,
        cancel: impl Future<Output = ()> + Send,
    ) -> Result<RunningCommand, NotStarted> {
        let Some((program, args)) = job.run.split_first() else {
            return Err(unknown("the command is empty").into());
        };
        let trusted = self.open().is_ok_and(|db| is_trusted(&db, &job.place));
        if !trusted {
            return Err(NoResult::NotTrusted.into());
        }
        let spec = CommandSpec {
            program,
            args,
            dir: Path::new(&job.place.worktree),
            resolved_env: Some(&ready.env),
            workspace_env: Some(&ready.named),
            limits: job.limits,
        };
        let began = |process: &StartedCommand| {
            here.started(process);
            let saved = self.open().and_then(|db| {
                let process = serde_json::json!(process).to_string();
                db.note_workflow_command_process(&job.run_id, &job.action.id, &process)
            });
            // Otherwise nobody would know it again after a crash.
            matches!(saved, Ok(true))
        };
        command::start(spec, cancel, began).await
    }

    /// Nothing of the command runs any more: the workspace is free.
    fn command_over(&self, run_id: &str, action: &str) -> Done {
        Ok(self.open()?.note_workflow_command_over(run_id, action)?)
    }

    /// Whoever waits for the workspace may look again.
    pub(super) fn turn_let_go(&self, workspace_id: &str) {
        self.runtime.turns.changed(workspace_id);
        self.env.turn_changed(workspace_id);
    }

    // ----- what is left of one -----

    /// A command that somebody claimed, and nobody runs: stop what is left of
    /// it, and ask the owner. It may have taken effect, so it is never run
    /// again without them.
    pub(super) async fn interrupted_command(&self, run_id: &str, action: &Action) -> Done {
        let (left, place) = {
            let db = self.open()?;
            let left = db.workflow_command_at_work(run_id, &action.id)?;
            (left, self.place(&db, run_id)?)
        };
        let Some(place) = place else {
            if let Some(left) = &left {
                self.end_left(left).await?;
            }
            return self.stop_run_later(run_id);
        };
        let (gone, free) = match &left {
            Some(left) => stop_left(left).await,
            None => (true, false),
        };
        let result = CommandResult {
            still_running: !gone,
            ..CommandResult::not_run(NoResult::Interrupted)
        };
        let ended = self.judged(run_id, action, &place, result).await;
        if let Some(left) = left.filter(|_| free) {
            self.free(&left)?;
        }
        self.command_ended(run_id, &action.id, &ended)
    }

    /// The action of a command was withdrawn. Return when nothing of it runs
    /// any more, or it cannot be stopped.
    pub(super) async fn end_command(&self, run_id: &str, action: &str) -> Done {
        let gone = async {
            while self.runtime.runs_command(run_id, action) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        if tokio::time::timeout(END, gone).await.is_err() {
            // Whoever runs it goes on trying, and the workspace stays taken.
            return Ok(());
        }
        let left = self.open()?.workflow_command_at_work(run_id, action)?;
        if let Some(left) = left {
            self.end_left(&left).await?;
        }
        Ok(())
    }

    /// Try again to stop the commands whose action is closed, and which nobody
    /// looks after: the workspace is not free before they are gone.
    pub(super) async fn end_left_commands(&self) -> Done {
        let mut left = self.open()?.workflow_commands_at_work()?;
        left.retain(|c| {
            let owner = c.claimed_by.as_deref().and_then(ClaimOwner::parse);
            let other = owner.filter(|owner| owner != self.runtime.owner());
            c.closed
                && !self.runtime.runs_command(&c.run_id, &c.action_id)
                && !other.is_some_and(|owner| owner.is_running())
        });
        for (c, done) in left
            .iter()
            .zip(join_all(left.iter().map(|c| self.end_left(c))).await)
        {
            if let Err(e) = done {
                warn(&c.run_id, "could not see to a command that was left", &e);
            }
        }
        Ok(())
    }

    /// Stop a command that nobody waits for, and free its workspace if it can
    /// be.
    async fn end_left(&self, left: &CommandAtWork) -> Done {
        match stop_left(left).await {
            (_, true) => self.free(left),
            (_, false) => Ok(()),
        }
    }

    fn free(&self, left: &CommandAtWork) -> Done {
        self.command_over(&left.run_id, &left.action_id)?;
        self.turn_let_go(&left.workspace_id);
        Ok(())
    }

    /// Wait until no command runs in the workspace, for one that is being
    /// deleted. Its runs have to be over.
    pub async fn wait_for_commands(&self, workspace_id: &str) {
        self.commands_end(Some(workspace_id), END).await;
    }

    /// The app is quitting, and [`WorkspaceTurns::close`] was called, which
    /// ends the commands. Wait a moment for that, and kill what is left.
    ///
    /// [`WorkspaceTurns::close`]: super::WorkspaceTurns::close
    pub async fn end_commands_to_quit(&self) {
        if self.commands_end(None, QUIT_STEP).await {
            return;
        }
        let left = self.runtime.commands_in(None).into_iter().flatten();
        let killed = join_all(left.map(|started| async move {
            stop_own(&started, Duration::ZERO).await;
        }));
        let _ = tokio::time::timeout(QUIT_STEP, killed).await;
    }

    async fn commands_end(&self, workspace_id: Option<&str>, limit: Duration) -> bool {
        let none = async {
            while !self.runtime.commands_in(workspace_id).is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(limit, none).await.is_ok()
    }
}

/// Stop a command that nobody waits for. Whether it is gone, with all it
/// started, and whether its workspace is free: also when nothing says more than
/// that something of it may run.
async fn stop_left(left: &CommandAtWork) -> (bool, bool) {
    let started = left.started.clone();
    let started = started.and_then(|s| serde_json::from_value::<StartedCommand>(s).ok());
    let found = match &started {
        Some(started) => stop_leftover(started, STOP_GRACE).await,
        None if is_of_another_boot(left) => Leftover::NotRunning,
        // It ended between the start and the save, if it began at all.
        None => Leftover::ChildrenMayRun,
    };
    let gone = matches!(found, Leftover::NotRunning | Leftover::Stopped);
    (
        gone,
        gone || found == Leftover::ChildrenMayRun && !left.left,
    )
}

/// No process outlives the start of the machine it ran in.
fn is_of_another_boot(left: &CommandAtWork) -> bool {
    let (then, now) = (left.boot_id.as_ref(), process_tree::boot_id());
    then.zip(now.as_ref())
        .is_some_and(|(then, now)| then != now)
}
