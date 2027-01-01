//! What the end of a command means for its run.
//!
//! **Nothing changes unseen.** Before a command begins, what is checked out is
//! saved with its action ([`Snapshot`]). However it ends, also by a quit or a
//! crash, what differs then is saved with the result for the owner, and a
//! passed or failed command with a difference has no result.
//!
//! An action can close before anybody compared: a commit withdrew it, or git
//! could not say. So the next command of the run is also compared with the
//! earliest [`Snapshot`] of which the owner was not told. What it finds itself
//! still counts: it can pass because of a change that it then takes back.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::super::super::command::{
    ChangedBranch, ChangedFiles, CommandResult, NoResult, NotStarted, Outcome,
};
use super::super::super::event::{Action, Event, Ignored};
use super::super::super::format::outcome;
use super::super::super::store::Applied;
use super::super::{Done, Executor, Place, reason, warn};
use super::{Job, unknown};
use crate::git::{TrackedChanges, checked_out_branch, local_branch_exists, tracked_changes};

/// How many changed files are named.
const MAX_FILES: usize = 20;

/// What is checked out in a worktree, and how its tracked files differ from it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in super::super) struct Snapshot {
    pub commit: Option<String>,
    branch: Option<String>,
    files: TrackedChanges,
}

/// How a command ended, compared with how it began.
pub(super) struct Judged {
    pub result: CommandResult,
    /// The commit it ended on.
    commit: Option<String>,
    /// `result` names every change since the [`Snapshot`].
    compared: bool,
}

impl Snapshot {
    /// The files that differ from any of `all`.
    fn changed_files(&self, all: &[Self]) -> Option<ChangedFiles> {
        // Without a commit nothing was there to compare with.
        let all = all.iter().filter(|since| since.commit.is_some());
        let files = all.flat_map(|since| {
            let moved = self.commit != since.commit;
            self.files.changed_since(&since.files, moved)
        });
        let mut files: Vec<_> = files.collect::<BTreeSet<_>>().into_iter().collect();
        let count = files.len();
        files.truncate(MAX_FILES);
        (count > 0).then_some(ChangedFiles { files, count })
    }

    /// A branch that only got another name, as Claudette gives it, is the same:
    /// then none has the old name.
    async fn changed_branch(&self, since: &Self, worktree: &str) -> Option<ChangedBranch> {
        if self.branch == since.branch || since.commit.is_none() {
            return None;
        }
        if let (Some(from), Some(_)) = (&since.branch, &self.branch)
            && matches!(local_branch_exists(worktree, from).await, Ok(false))
        {
            return None;
        }
        Some(ChangedBranch {
            from: since.branch.clone(),
            to: self.branch.clone(),
        })
    }
}

impl Executor {
    pub(super) async fn snapshot(&self, place: &Place) -> Result<Snapshot, NoResult> {
        let mut commit = self.head(place).await;
        // Again if somebody commits just now: the files are about a commit.
        for _ in 0..3 {
            let Some(of) = &commit else {
                return Ok(Snapshot::default());
            };
            let files = tracked_changes(&place.worktree, of).await;
            let branch = checked_out_branch(&place.worktree).await;
            let now = self.head(place).await;
            if now == commit {
                return Ok(Snapshot {
                    commit,
                    branch: branch.map_err(unknown)?,
                    files: files.map_err(unknown)?,
                });
            }
            commit = now;
        }
        Err(unknown("the branch kept moving"))
    }

    /// Save what the command of `job` is compared with at its end.
    pub(super) fn save_snapshot(&self, job: &Job, now: &Snapshot) -> Result<(), NoResult> {
        let (run_id, action) = (&job.run_id, &job.action.id);
        let saved = self.open().and_then(|db| {
            let untold = db.untold_workflow_command_snapshot(run_id)?;
            let now = serde_json::json!(now).to_string();
            let untold = untold.as_ref().unwrap_or(&now);
            db.note_workflow_command_snapshot(run_id, action, untold, &now)
        });
        match saved {
            Ok(true) => Ok(()),
            Ok(false) => Err(unknown("the action is gone")),
            Err(e) => Err(unknown(e)),
        }
    }

    /// Compare what is there with what the command began with. Before the
    /// workspace is free: later changes are somebody else's.
    pub(super) async fn judged(
        &self,
        run_id: &str,
        action: &Action,
        place: &Place,
        mut result: CommandResult,
    ) -> Judged {
        let snapshots = async {
            let saved = (self.open())
                .and_then(|db| db.workflow_command_snapshots(run_id, &action.id))
                .map_err(unknown)?;
            let Some(saved) = saved else {
                return Ok(None);
            };
            let read = |saved: &String| serde_json::from_str::<Snapshot>(saved).map_err(unknown);
            let before = [read(&saved[0])?, read(&saved[1])?];
            let now = self.snapshot(place).await?;
            if now.commit.is_none() && before.iter().any(|b| b.commit.is_some()) {
                return Err(unknown("the branch's commit could not be read"));
            }
            Ok(Some((before, now)))
        };
        let (mut commit, mut compared) = (None, false);
        let mut why = None;
        match snapshots.await {
            // Nothing was started.
            Ok(None) => {}
            Ok(Some((before, now))) => {
                for before in &before {
                    if result.changed_branch.is_none() {
                        result.changed_branch = now.changed_branch(before, &place.worktree).await;
                    }
                }
                result.changed_files = now.changed_files(&before);
                // Another branch has other files, so it comes first.
                why = match (&result.changed_branch, &result.changed_files) {
                    (Some(_), _) => Some(NoResult::ChangedBranch),
                    (None, Some(_)) => Some(NoResult::ChangedFiles),
                    (None, None) => None,
                };
                commit = now.commit;
                // What still runs can change more.
                compared = !result.still_running;
            }
            Err(unknown) => why = Some(unknown),
        }
        // Any other outcome says more about what happened.
        if let (Outcome::Passed | Outcome::Failed { .. }, Some(reason)) = (&result.outcome, why) {
            result.outcome = Outcome::NoResult { reason };
        }
        Judged {
            result,
            commit,
            compared,
        }
    }

    /// Tell the run how the command ended.
    pub(super) fn command_ended(&self, run_id: &str, action: &str, ended: &Judged) -> Done {
        let (result, closing) = (&ended.result, self.env.closing());
        let (event, asks) = match &result.outcome {
            // The next launch asks, if it still has to.
            Outcome::NoResult { .. } | Outcome::Failed { .. } if closing => return Ok(()),
            Outcome::NoResult { reason } => {
                let reason = for_the_run(reason, result.still_running);
                let action = action.into();
                (Event::Failed { action, reason }, true)
            }
            Outcome::Passed | Outcome::Failed { .. } => {
                let passed = result.outcome == Outcome::Passed;
                let outcome = if passed {
                    outcome::PASSED
                } else {
                    outcome::FAILED
                };
                let event = Event::Finished {
                    action: action.into(),
                    outcome: outcome.into(),
                    commit: ended.commit.clone(),
                };
                (event, false)
            }
        };
        // As `Self::fail`, which settles nothing there either.
        if asks && self.place(&self.open()?, run_id)?.is_none() {
            return self.stop_run_later(run_id);
        }
        match self.apply(run_id, &event, Some(&serde_json::json!(result)))? {
            Applied::Changed(_) if ended.compared => {
                // If this fails, they are told of it again.
                if let Err(e) = self.open()?.note_workflow_command_snapshots_told(run_id) {
                    warn(run_id, "could not note what the owner was told", &e.into());
                }
                Ok(())
            }
            Applied::Ignored(
                why @ (Ignored::UnknownOutcome { .. } | Ignored::WrongEvent { .. }),
            ) if !asks => self.fail(run_id, action, &why.to_string()),
            _ => Ok(()),
        }
    }

    /// Ask the owner about a command that was not begun.
    pub(in super::super) fn no_result(&self, run_id: &str, action: &str, why: NoResult) -> Done {
        let ended = Judged {
            result: CommandResult::not_run(why),
            commit: None,
            compared: false,
        };
        self.command_ended(run_id, action, &ended)
    }
}

/// What the run's state says. Without any text of the command or of Nix,
/// because bots may be told of it.
fn for_the_run(why: &NoResult, still_running: bool) -> String {
    match why {
        NoResult::NotTrusted => reason::WORKSPACE_NOT_TRUSTED.into(),
        NoResult::Interrupted if still_running => {
            format!("{}: {}", reason::INTERRUPTED, reason::MAY_STILL_RUN)
        }
        NoResult::Interrupted => reason::INTERRUPTED.into(),
        why => format!("{}: {}", reason::NO_RESULT, why.code()),
    }
}

impl From<NotStarted> for CommandResult {
    fn from(why: NotStarted) -> Self {
        Self {
            still_running: why.still_running,
            ..Self::not_run(why.reason)
        }
    }
}
