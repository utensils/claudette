//! Pushes one approved commit and opens its pull request. Knows nothing of
//! workflow runs.
//!
//! - **Exactly that commit**, by its id, to the workspace's own branch, and
//!   never forced. See [`crate::git::push`].
//! - **At most one pull request.** An open one from the branch is used.
//!   Otherwise one is opened, behind the workspace's gate in
//!   [`create_pull_request_once`], and only after the provider said that there
//!   is none. Whatever goes wrong while it is opened, nothing is opened again
//!   here: it is looked for, and if it is not there the answer is
//!   [`Ending::Unknown`].
//! - **Saved before it matters.** [`Progress`] is given to the caller's `save`
//!   before each act that cannot be taken back, and after it. An act whose
//!   `save` fails does not begin. After a crash, [`open`] gets the last one,
//!   looks at what is there, and goes on from it.
//!
//! What git or the provider says goes into a reason without credentials, and is
//! not logged.
//!
//! [`Progress`] and [`Ending`] are saved with a run, and read by later
//! versions: a field added to them needs `#[serde(default)]`.

use std::path::Path;
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use futures_util::future::{Fuse, FusedFuture, FutureExt};
use serde::{Deserialize, Serialize};

pub use self::provider::{OPERATIONS, Provider};
use crate::git::commit::{self, GitProcess, Worktree};
use crate::git::message::readable;
use crate::git::push::{PushError, Target, short};
use crate::ops::changes::{
    ActiveWorkspace, PullRequestGates, PullRequestHost, create_pull_request_once,
};
use crate::scm::types::{PrState, PullRequest};
use crate::scm::workspace_pr::{NewPullRequest, ScmOperations};

#[cfg(test)]
pub(crate) mod fake;
mod provider;
#[cfg(all(test, unix))]
mod tests;
pub mod text;

/// The source control action of a step that this carries out.
pub const CREATE_PULL_REQUEST: &str = "create_pull_request";

/// What to push, and what to open for it.
pub struct Request<'a> {
    pub workspace: &'a ActiveWorkspace,
    /// Its `limit` is the push's, hooks included.
    pub worktree: Worktree<'a>,
    /// Asked right before anything leaves this machine: whether the approval
    /// and the workspace's trust still stand. The worktree's own mark counts
    /// too.
    pub may: &'a May<'a>,
    /// From [`Worktree::push_target`].
    pub target: &'a Target,
    /// The full id of the commit the owner approved. The branch is the
    /// [`Provider`]'s.
    pub commit: &'a str,
    /// From [`text::compose`].
    pub title: String,
    pub body: String,
    pub pace: Pace,
}

pub type May<'a> = dyn Fn() -> Result<(), Reason> + Send + Sync + 'a;

/// The codes of a [`Reason`]. Stable: they are saved with a run, and the UI
/// words each one.
pub mod code {
    pub use crate::git::push::code::*;

    /// The workspace is not trusted now, so git may not run its hooks.
    pub const WORKSPACE_NOT_TRUSTED: &str = "workspace_not_trusted";
    /// The owner's approval does not stand for this commit any more.
    pub const APPROVAL_OUTDATED: &str = "approval_outdated";
    /// The branch on the remote is not where it was pushed to.
    pub const REMOTE_MOVED: &str = "remote_moved";
    /// No source control plugin is for the repository's remote.
    pub const NO_PROVIDER: &str = "no_provider";
    /// The provider could not be asked, so nothing was opened. The text is its
    /// own.
    pub const PROVIDER_FAILED: &str = "provider_failed";
    /// That plugin lacks one of [`OPERATIONS`](super::OPERATIONS).
    pub const PROVIDER_CANNOT: &str = "provider_cannot";
    /// The provider said no to opening one. The text is its own.
    pub const PROVIDER_REFUSED: &str = "provider_refused";
    /// The command line tool of that plugin is not installed.
    pub const PROVIDER_TOOL_MISSING: &str = "provider_tool_missing";
    /// The run could not be read, or how far this is not be saved, so it did
    /// not go on.
    pub const DATABASE_FAILED: &str = "database_failed";
    /// Of an [`Ending::Unknown`](super::Ending): a pull request may be open,
    /// and nobody saw it.
    pub const MAY_BE_OPEN: &str = "may_be_open";
    /// Of an [`Ending::Unknown`](super::Ending): one is open from this branch,
    /// and not at the pushed commit as far as the provider says.
    pub const AT_OTHER_COMMIT: &str = "at_other_commit";

    pub const ALL: [&str; 22] = [
        NO_REMOTE,
        BASE_ON_OTHER_REMOTE,
        SEVERAL_PUSH_URLS,
        INVALID_NAME,
        PROTECTED_BRANCH,
        WRONG_BRANCH,
        BRANCH_MOVED,
        UNCOMMITTED_CHANGES,
        REMOTE_UNREACHABLE,
        PUSH_FAILED,
        GIT_FAILED,
        WORKSPACE_NOT_TRUSTED,
        APPROVAL_OUTDATED,
        REMOTE_MOVED,
        NO_PROVIDER,
        PROVIDER_FAILED,
        PROVIDER_CANNOT,
        PROVIDER_REFUSED,
        PROVIDER_TOOL_MISSING,
        DATABASE_FAILED,
        MAY_BE_OPEN,
        AT_OTHER_COMMIT,
    ];
}

/// Why there is no result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reason {
    /// One of [`code`]. A later version can have more.
    pub code: String,
    /// What exactly, in English, with the words of git or the provider and
    /// without credentials. Show it as the output of a program.
    pub text: String,
}

impl Reason {
    pub(super) fn not_trusted() -> Self {
        let text = "the workspace is not trusted, so git may not run its hooks";
        Self::new(code::WORKSPACE_NOT_TRUSTED, text)
    }

    pub fn new(code: &str, text: impl AsRef<str>) -> Self {
        Self {
            code: code.into(),
            text: readable(text.as_ref()),
        }
    }
}

/// How often to look at a provider that may be a little behind: for a pull
/// request that was just opened, or for the commit that was just pushed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    pub looks: u32,
    pub between: Duration,
}

impl Pace {
    pub const DEFAULT: Self = Self {
        looks: 6,
        between: Duration::from_secs(2),
    };
}

/// How far it is. Save it with the action, and give it back after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    /// What it is about. Progress about anything else counts for nothing.
    pub commit: String,
    pub branch: String,
    #[serde(flatten)]
    pub step: Step,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
    /// The commit may be on the remote.
    Pushing {
        /// The git that pushes, once it runs.
        #[serde(default)]
        process: Option<GitProcess>,
    },
    /// The commit is on the remote.
    Pushed,
    /// And there may be a pull request nobody knows the number of.
    Creating,
    /// It was opened, and nobody has read yet which commit it is at.
    Opened { pull_request: OpenedPullRequest },
    /// It is open at the pushed commit.
    Created { pull_request: OpenedPullRequest },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenedPullRequest {
    pub number: u64,
    pub url: String,
    /// The pushed commit. The pull request is at it, except in
    /// [`Step::Opened`], where that is yet to be read.
    pub commit: String,
    /// False for one that was there already.
    pub created: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Ending {
    Done {
        pull_request: OpenedPullRequest,
    },
    /// This opened nothing. Ask the owner.
    Refused {
        reason: Reason,
    },
    /// A pull request may have been opened. Ask the owner, and never try again
    /// without them.
    Unknown {
        reason: Reason,
    },
    /// The caller no longer wants it, and nothing was opened. The commit may
    /// have been pushed.
    Stopped,
}

/// Keep this, and return true once it is safe. False when the caller no longer
/// wants the pull request.
pub type Save<'a> = dyn Fn(&Progress) -> Result<bool, String> + Send + Sync + 'a;

/// Push and open. `before` is the last [`Progress`] of an interrupted try.
/// `cancel` ends it, but not while a pull request is being opened: that is
/// waited for, for as long as the provider's plugin may take, so that the
/// answer is known. If this future is dropped instead, `before` is what counts.
pub async fn open<O: ScmOperations>(
    provider: &Provider<'_, O>,
    gates: &PullRequestGates,
    request: &Request<'_>,
    before: Option<&Progress>,
    save: &Save<'_>,
    cancel: impl Future<Output = ()>,
) -> Ending {
    let job = Job {
        provider,
        request,
        save,
    };
    let cancel = std::pin::pin!(cancel.fuse());
    match job.run(gates, before, cancel).await {
        Ok(pull_request) => Ending::Done { pull_request },
        Err(ending) => ending,
    }
}

/// End the push an earlier start of the app left running, for a run that is
/// stopped and not gone on with. A pull request cannot be taken back.
pub async fn end_leftover(before: &Progress) {
    if let Step::Pushing {
        process: Some(process),
    } = &before.step
    {
        commit::end_leftover(process).await;
    }
}

fn refused(code: &str, text: impl AsRef<str>) -> Ending {
    let reason = Reason::new(code, text);
    Ending::Refused { reason }
}

fn unknown(code: &str, text: impl AsRef<str>) -> Ending {
    let reason = Reason::new(code, text);
    Ending::Unknown { reason }
}

/// Nothing that git does here opens a pull request.
impl From<PushError> for Ending {
    fn from(error: PushError) -> Self {
        match error {
            PushError::Withdrawn => Self::Stopped,
            PushError::Refused { code, text } => refused(code, text),
        }
    }
}

struct Job<'a, O> {
    provider: &'a Provider<'a, O>,
    request: &'a Request<'a>,
    save: &'a Save<'a>,
}

/// Can be asked again after it was ready.
type Cancel<'c, F> = Pin<&'c mut Fuse<F>>;

impl<O: ScmOperations> Job<'_, O> {
    async fn run<F: Future<Output = ()>>(
        &self,
        gates: &PullRequestGates,
        before: Option<&Progress>,
        mut cancel: Cancel<'_, F>,
    ) -> Result<OpenedPullRequest, Ending> {
        let Request {
            worktree,
            target,
            commit,
            ..
        } = self.request;
        let branch = self.provider.workspace.branch.as_str();
        let about_this = |p: &&Progress| p.commit == *commit && p.branch == branch;
        let before = before.filter(about_this).map(|p| &p.step);
        if let Some(Step::Created { pull_request }) = before {
            return Ok(pull_request.clone());
        }
        if let Some(Step::Opened { pull_request }) = before {
            return self.adopt(pull_request.clone(), None, cancel).await;
        }
        // Before anything is refused or asked: it must not go on by itself.
        if let Some(Step::Pushing {
            process: Some(process),
        }) = before
        {
            commit::end_leftover(process).await;
        }
        let maybe_open = before == Some(&Step::Creating);
        if maybe_open {
            let found = tokio::select! {
                found = self.look() => found,
                () = cancel.as_mut() => {
                    return Err(unknown(code::MAY_BE_OPEN, "it was stopped before anybody looked whether the pull request was opened"));
                }
            };
            match found {
                Ok(Some(found)) => return self.adopt_found(&found, cancel).await,
                Ok(None) => {}
                Err(why) => {
                    return Err(unknown(
                        code::MAY_BE_OPEN,
                        format!(
                            "A pull request may have been opened before the app closed, and the \
                         provider could not be asked: {why}"
                        ),
                    ));
                }
            }
        }

        self.check_may()?;
        worktree.check_push(target, branch, commit).await?;
        let remote = worktree
            .remote_state(&target.remote, branch, cancel.as_mut())
            .await?;
        if maybe_open || before == Some(&Step::Pushed) {
            if remote.branch.as_deref() != Some(*commit) {
                return Err(refused(
                    code::REMOTE_MOVED,
                    format!(
                        "the branch `{branch}` on `{}` is no longer at {}, which was pushed there",
                        target.remote,
                        short(commit)
                    ),
                ));
            }
        } else {
            self.keep(Step::Pushing { process: None })?;
            let running = |process| {
                // Only to find a leftover. The push itself was noted before.
                let _ = (self.save)(&self.progress(Step::Pushing {
                    process: Some(process),
                }));
            };
            // The remote took its time, and hooks are about to run.
            worktree.check_push(target, branch, commit).await?;
            self.check_may()?;
            worktree
                .push(target, &remote, branch, commit, running, cancel.as_mut())
                .await?;
            self.keep(Step::Pushed)?;
        }
        self.open_once(gates, cancel).await
    }

    /// The pull request that is there, or a new one.
    async fn open_once<F: Future<Output = ()>>(
        &self,
        gates: &PullRequestGates,
        mut cancel: Cancel<'_, F>,
    ) -> Result<OpenedPullRequest, Ending> {
        let new = NewPullRequest {
            title: self.request.title.clone(),
            body: self.request.body.clone(),
            base: self.request.target.base.clone(),
            draft: false,
        };
        let mut once = Once {
            job: self,
            phase: Mutex::new(Phase::Looking),
            closed: None,
        };
        let why = loop {
            let made = {
                let workspace = self.request.workspace;
                let made = create_pull_request_once(&once, gates, workspace, &new);
                let mut made = std::pin::pin!(made);
                tokio::select! {
                    biased;
                    made = &mut made => made,
                    () = cancel.as_mut() => {
                        if !matches!(*once.phase(), Phase::Creating) {
                            return Err(Ending::Stopped);
                        }
                        made.await
                    }
                }
            };
            let made = match made {
                Ok(made) => made,
                Err(why) => break why.to_string(),
            };
            let pr = made.pull_request;
            if made.created {
                return self.adopt(self.opened(&pr, true), None, cancel).await;
            }
            // Without its commit it is what the gate remembers. It may have
            // been closed or merged since.
            if pr.head_sha.is_none() && once.closed.is_none() {
                let open = tokio::select! {
                    open = self.provider.still_open(pr.number) => open,
                    () = cancel.as_mut() => return Err(Ending::Stopped),
                };
                if matches!(open, Ok(None)) {
                    once.closed = Some(PullRequest {
                        state: PrState::Closed,
                        ..pr
                    });
                    continue;
                }
            }
            return self.adopt_found(&pr, cancel).await;
        };
        let said_no = match &*once.phase() {
            Phase::Looking => return Err(refused(code::PROVIDER_FAILED, why)),
            Phase::NotBegun(ending) => return Err(ending.clone()),
            Phase::Creating => false,
            Phase::SaidNo => true,
        };
        // It may be there all the same.
        let found = if said_no || cancel.is_terminated() {
            self.provider.open_one().await
        } else {
            tokio::select! {
                found = self.look() => found,
                () = cancel.as_mut() => self.provider.open_one().await,
            }
        };
        match found {
            Ok(Some(found)) => self.adopt_found(&found, cancel).await,
            _ if said_no => Err(refused(code::PROVIDER_REFUSED, why)),
            Ok(None) => Err(unknown(
                code::MAY_BE_OPEN,
                format!(
                    "Opening the pull request failed, and none from this branch was found afterwards. \
                 Look at the provider before you try again. {why}"
                ),
            )),
            Err(again) => Err(unknown(
                code::MAY_BE_OPEN,
                format!(
                    "Opening the pull request failed, and it could not be checked whether it was \
                 opened all the same: {again}\n{why}"
                ),
            )),
        }
    }

    /// [`Self::adopt`] one that was there already.
    async fn adopt_found<F: Future<Output = ()>>(
        &self,
        found: &PullRequest,
        cancel: Cancel<'_, F>,
    ) -> Result<OpenedPullRequest, Ending> {
        let head = found.head_sha.clone();
        self.adopt(self.opened(found, false), head, cancel).await
    }

    /// Use a pull request that is open, once it is at the pushed commit.
    /// `head` is the commit it is at, if that was read: somebody can push in the
    /// very moment it is opened.
    async fn adopt<F: Future<Output = ()>>(
        &self,
        opened: OpenedPullRequest,
        head: Option<String>,
        mut cancel: Cancel<'_, F>,
    ) -> Result<OpenedPullRequest, Ending> {
        let OpenedPullRequest { number, url, .. } = &opened;
        let commit = self.request.commit;
        let mut seen = Ok(Some(head.clone()));
        for look in 0..self.request.pace.looks.max(1) {
            if look > 0 || head.is_none() {
                let read = self.provider.still_open(*number).await;
                seen = read.map(|open| open.map(|pr| pr.head_sha));
            }
            if let Ok(Some(Some(seen))) = &seen
                && seen == commit
            {
                // Without it the next start finds the pull request again.
                let _ = self.keep(Step::Created {
                    pull_request: opened.clone(),
                });
                return Ok(opened);
            }
            if cancel.is_terminated() {
                break;
            }
            tokio::select! {
                () = tokio::time::sleep(self.request.pace.between) => {}
                () = cancel.as_mut() => {}
            }
        }
        let at = match seen {
            Ok(Some(Some(head))) => format!("is at {}", short(&head)),
            Ok(Some(None)) => "does not say which commit it is at".into(),
            Ok(None) => "was closed meanwhile".into(),
            Err(why) => format!("could not be read: {why}"),
        };
        Err(unknown(
            code::AT_OTHER_COMMIT,
            format!(
                "Pull request {number} from this branch {at}, not at {}, which was pushed. {url}",
                short(commit)
            ),
        ))
    }

    /// Look for the pull request until it shows, or the provider had its time.
    async fn look(&self) -> Result<Option<PullRequest>, String> {
        let mut found = self.provider.open_one().await;
        for _ in 1..self.request.pace.looks {
            if matches!(found, Ok(Some(_))) {
                break;
            }
            tokio::time::sleep(self.request.pace.between).await;
            found = self.provider.open_one().await;
        }
        found
    }

    fn check_may(&self) -> Result<(), Ending> {
        let Request { worktree, may, .. } = self.request;
        let path = Path::new(worktree.path);
        if !crate::code_trust::for_spawn(path, Some(worktree.env)).is_trusted() {
            // Its hooks are the branch's own files.
            return Err(Ending::Refused {
                reason: Reason::not_trusted(),
            });
        }
        may().map_err(|reason| Ending::Refused { reason })
    }

    fn opened(&self, pr: &PullRequest, created: bool) -> OpenedPullRequest {
        OpenedPullRequest {
            number: pr.number,
            url: pr.url.clone(),
            commit: self.request.commit.into(),
            created,
        }
    }

    fn progress(&self, step: Step) -> Progress {
        Progress {
            commit: self.request.commit.into(),
            branch: self.provider.workspace.branch.clone(),
            step,
        }
    }

    fn keep(&self, step: Step) -> Result<(), Ending> {
        match (self.save)(&self.progress(step)) {
            Ok(true) => Ok(()),
            Ok(false) => Err(Ending::Stopped),
            Err(why) => Err(refused(
                code::DATABASE_FAILED,
                format!("how far it is could not be saved: {why}"),
            )),
        }
    }
}

/// How far [`create_pull_request_once`] is, which its error does not tell.
enum Phase {
    /// Waiting for its turn, or for the provider's list.
    Looking,
    /// It was not to begin after all.
    NotBegun(Ending),
    /// From here on a pull request may be open.
    Creating,
    /// The provider was asked, and refused.
    SaidNo,
}

/// The provider, as [`create_pull_request_once`] needs it.
struct Once<'a, O> {
    job: &'a Job<'a, O>,
    phase: Mutex<Phase>,
    /// The pull request that the gate remembers as just opened, and that is
    /// not open any more.
    closed: Option<PullRequest>,
}

impl<O> Once<'_, O> {
    fn phase(&self) -> MutexGuard<'_, Phase> {
        self.phase.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl<O: ScmOperations> PullRequestHost for Once<'_, O> {
    async fn current_pull_request(&self, _: &str) -> Result<Option<PullRequest>, String> {
        let open = self.job.provider.open_one().await?;
        Ok(open.or_else(|| self.closed.clone()))
    }

    async fn open_pull_request(
        &self,
        _: &str,
        request: &NewPullRequest,
    ) -> Result<PullRequest, String> {
        let begins = (self.job.keep(Step::Creating)).and_then(|()| self.job.check_may());
        if let Err(ending) = begins {
            *self.phase() = Phase::NotBegun(ending);
            return Err("it did not begin".into());
        }
        *self.phase() = Phase::Creating;
        let made = self.job.provider.create(request).await.map_err(|not| {
            if not.refused {
                *self.phase() = Phase::SaidNo;
            }
            not.why
        })?;
        // It is open, whether this is saved or not.
        let _ = self.job.keep(Step::Opened {
            pull_request: self.job.opened(&made, true),
        });
        Ok(made)
    }
}
