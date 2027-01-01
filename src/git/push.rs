//! Pushing one approved commit, for a step of a workflow.
//!
//! The person's own push: their credentials, hooks and signing, in the
//! environment they work in, as for a [commit](super::commit). Git has no input
//! and, on Unix, no terminal, so a question ends the push and does not wait.
//!
//! **Never forced**, and only ever `<commit>:refs/heads/<branch>`: what the
//! person's settings would push along (tags, submodules) stays. Pushing the same
//! commit again does nothing, so an interrupted push is simply made again.
//!
//! A remote can be pushed to at another address than it is read from
//! (`pushurl`, `pushInsteadOf`). What is asked of it is asked of the address
//! the push goes to ([`Worktree::push_url`]).

use std::time::Duration;

use super::commit::{CommitError, GitProcess, Worktree};

/// How long a question to the remote may take.
const ASK_LIMIT: Duration = Duration::from_secs(60);
/// Never pushed to, whatever the repository says its base is.
const ALWAYS_PROTECTED: [&str; 2] = ["main", "master"];

/// Where a branch goes, and what it is to be merged into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub remote: String,
    /// As the remote names it: `main`, not `origin/main`.
    pub base: String,
}

/// What a remote says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteState {
    /// `None` when it does not say, as an empty repository.
    pub default_branch: Option<String>,
    /// The commit of the branch that was asked about, if it is there.
    pub branch: Option<String>,
}

/// Why nothing was pushed. Saved with a run, and worded by the UI: a code keeps
/// its name.
pub mod code {
    pub const NO_REMOTE: &str = "no_remote";
    /// The base branch is on another remote than the branch goes to.
    pub const BASE_ON_OTHER_REMOTE: &str = "base_on_other_remote";
    /// One push would go to several repositories, and only some might take it.
    pub const SEVERAL_PUSH_URLS: &str = "several_push_urls";
    pub const INVALID_NAME: &str = "invalid_name";
    /// The branch is one that others build on.
    pub const PROTECTED_BRANCH: &str = "protected_branch";
    /// The worktree is on another branch, or on none.
    pub const WRONG_BRANCH: &str = "wrong_branch";
    /// The branch is at another commit than the one to push.
    pub const BRANCH_MOVED: &str = "branch_moved";
    pub const UNCOMMITTED_CHANGES: &str = "uncommitted_changes";
    /// It did not say what it has. The text is git's.
    pub const REMOTE_UNREACHABLE: &str = "remote_unreachable";
    /// The remote or a hook said no, or git was ended. The text is git's.
    pub const PUSH_FAILED: &str = "push_failed";
    /// Git could not look at the worktree. The text is git's.
    pub const GIT_FAILED: &str = "git_failed";
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushError {
    /// The caller no longer wants it.
    Withdrawn,
    Refused {
        /// One of [`code`].
        code: &'static str,
        text: String,
    },
}

impl From<CommitError> for PushError {
    fn from(error: CommitError) -> Self {
        Self::of(code::GIT_FAILED, error)
    }
}

impl PushError {
    fn of(code: &'static str, error: CommitError) -> Self {
        match error {
            CommitError::Withdrawn => Self::Withdrawn,
            CommitError::Failed(text) => Self::Refused { code, text },
        }
    }
}

fn refused<T>(code: &'static str, text: impl Into<String>) -> Result<T, PushError> {
    let text = text.into();
    Err(PushError::Refused { code, text })
}

impl Worktree<'_> {
    /// The remote is `default_remote`, or the repository's first one.
    /// `base_branch` may be written with its remote.
    pub async fn push_target(
        &self,
        default_remote: Option<&str>,
        base_branch: &str,
    ) -> Result<Target, PushError> {
        let remotes = self.git(&["remote"]).await?;
        let remotes: Vec<&str> = remotes.lines().collect();
        let remote = match default_remote {
            Some(name) => remotes.iter().find(|remote| **remote == name),
            None => remotes.first(),
        };
        let Some(remote) = remote.copied() else {
            return refused(
                code::NO_REMOTE,
                match default_remote {
                    Some(name) => format!("the repository has no remote `{name}` to push to"),
                    None => "the repository has no remote to push to".into(),
                },
            );
        };
        let base = base_branch.trim();
        let base = (base.strip_prefix("refs/remotes/"))
            .or_else(|| base.strip_prefix("refs/heads/"))
            .unwrap_or(base);
        let of = |remote: &str| base.strip_prefix(remote)?.strip_prefix('/');
        // `team` and `team/web` can both be remotes: the longer one is meant.
        let named = (remotes.iter())
            .filter_map(|remote| Some((*remote, of(remote)?)))
            .max_by_key(|(remote, _)| remote.len());
        let base = match named {
            Some((other, _)) if other != remote => {
                return refused(
                    code::BASE_ON_OTHER_REMOTE,
                    format!(
                        "the base branch `{base}` is on the remote `{other}`, but the branch goes to \
                     `{remote}`"
                    ),
                );
            }
            Some((_, branch)) => branch,
            None => base,
        };
        check_name("base branch", base)?;
        check_name("remote", remote)?;
        Ok(Target {
            remote: remote.into(),
            base: base.into(),
        })
    }

    /// Whether `commit` may be pushed from here to `branch`: the worktree is on
    /// that branch and that commit, every tracked file is committed, and the
    /// branch is none that others build on.
    pub async fn check_push(
        &self,
        target: &Target,
        branch: &str,
        commit: &str,
    ) -> Result<(), PushError> {
        check_name("branch", branch)?;
        check_name("base branch", &target.base)?;
        check_name("remote", &target.remote)?;
        if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
            return refused(
                code::INVALID_NAME,
                format!("`{commit}` is not the full id of a commit"),
            );
        }
        check_not_protected(branch, [target.base.as_str()])?;
        let full = format!("refs/heads/{branch}");
        if self.git(&["check-ref-format", &full]).await.is_err() {
            return refused(
                code::INVALID_NAME,
                format!("`{branch}` is not the name of a branch"),
            );
        }
        let on = self.git(&["symbolic-ref", "-q", "HEAD"]).await;
        if on.as_ref().ok() != Some(&full) {
            return refused(
                code::WRONG_BRANCH,
                format!("the worktree is no longer on the branch `{branch}`"),
            );
        }
        let head = self.head().await?;
        if head != commit {
            return refused(
                code::BRANCH_MOVED,
                format!(
                    "the branch moved after the approval: {} was approved, and it is at {} now",
                    short(commit),
                    short(&head)
                ),
            );
        }
        // Not what is only untracked in a submodule: nobody can commit that here.
        let status = [
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=no",
            "--ignore-submodules=untracked",
        ];
        if !self.git(&status).await?.is_empty() {
            return refused(
                code::UNCOMMITTED_CHANGES,
                "files were changed after the approval and are not committed",
            );
        }
        Ok(())
    }

    /// The one address that a push to `remote` goes to. Asks only git's own
    /// settings.
    pub async fn push_url(&self, remote: &str) -> Result<String, PushError> {
        check_name("remote", remote)?;
        let ask = ["remote", "get-url", "--push", "--all", "--", remote];
        let urls = self.git(&ask).await?;
        let mut urls = urls.lines();
        match (urls.next(), urls.next()) {
            (Some(url), None) => Ok(url.into()),
            (None, _) => refused(
                code::NO_REMOTE,
                format!("the remote `{remote}` has no address to push to"),
            ),
            (Some(_), Some(_)) => refused(
                code::SEVERAL_PUSH_URLS,
                format!(
                    "the remote `{remote}` has more than one address to push to, and the commit is \
                     to go to one repository"
                ),
            ),
        }
    }

    /// Ask the repository that a push to `remote` goes to for its default
    /// branch and for `branch`.
    pub async fn remote_state(
        &self,
        remote: &str,
        branch: &str,
        withdrawn: impl Future<Output = ()>,
    ) -> Result<RemoteState, PushError> {
        let url = self.push_url(remote).await?;
        let full = format!("refs/heads/{branch}");
        let ask = ["ls-remote", "--symref", "--", &url, "HEAD", &full];
        let bounded = Worktree {
            limit: self.limit.min(ASK_LIMIT),
            ..*self
        };
        let said = bounded.git_alone(&ask, |_| {}, withdrawn).await;
        let said = said.map_err(|e| PushError::of(code::REMOTE_UNREACHABLE, e))?;
        let mut state = RemoteState::default();
        // `ref: <name>\tHEAD`, and `<id>\t<name>`. It also lists names that
        // only end like the ones asked for.
        for (value, name) in said.lines().filter_map(|line| line.split_once('\t')) {
            if name == full {
                state.branch = Some(value.into());
            } else if name == "HEAD"
                && let Some(default) = value.strip_prefix("ref: refs/heads/")
            {
                state.default_branch = Some(default.into());
            }
        }
        Ok(state)
    }

    /// Push `commit` to `branch`, and have the branch follow it. Call
    /// [`Self::check_push`] first, and [`Self::remote_state`] for `remote`. `running` is told the
    /// process, and `withdrawn` ends it.
    pub async fn push(
        &self,
        target: &Target,
        remote: &RemoteState,
        branch: &str,
        commit: &str,
        running: impl FnOnce(GitProcess),
        withdrawn: impl Future<Output = ()>,
    ) -> Result<(), PushError> {
        let known = [Some(target.base.as_str()), remote.default_branch.as_deref()];
        check_not_protected(branch, known.into_iter().flatten())?;
        let what = format!("{commit}:refs/heads/{branch}");
        let push = [
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--",
            &target.remote,
            &what,
        ];
        if let Err(why) = self.git_alone(&push, running, withdrawn).await {
            // It can have got there all the same: the answer was lost, or
            // another push of this commit was faster. If it was there before,
            // this failure is a hook's or the remote's no, and stands.
            let new = remote.branch.as_deref() != Some(commit);
            let withdrawn = why == CommitError::Withdrawn;
            if withdrawn || !new || !self.landed(&target.remote, branch, commit).await {
                return Err(PushError::of(code::PUSH_FAILED, why));
            }
        }
        // `push --set-upstream` does nothing for a commit given by its id. The
        // push stands without it.
        if self.follow(&target.remote, branch).await.is_err() {
            // What git says stays out of the log.
            tracing::warn!(target: "claudette::git", "could not set the upstream of a pushed branch");
        }
        Ok(())
    }

    /// Whether `commit` is at `branch` on the remote, or gets there in a moment.
    async fn landed(&self, remote: &str, branch: &str, commit: &str) -> bool {
        for look in 0..2 {
            if look > 0 {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            let state = self
                .remote_state(remote, branch, std::future::pending())
                .await;
            if state.is_ok_and(|state| state.branch.as_deref() == Some(commit)) {
                return true;
            }
        }
        false
    }

    async fn follow(&self, remote: &str, branch: &str) -> Result<(), CommitError> {
        let key = |of: &str| format!("branch.{branch}.{of}");
        let merge = format!("refs/heads/{branch}");
        for (key, value) in [(key("remote"), remote), (key("merge"), merge.as_str())] {
            self.git(&["config", "--local", "--replace-all", &key, value])
                .await?;
        }
        Ok(())
    }

    /// Run git in a session of its own: ssh and hooks ask on the terminal the
    /// app was started from, if there is one, even without any input.
    async fn git_alone(
        &self,
        args: &[&str],
        running: impl FnOnce(GitProcess),
        withdrawn: impl Future<Output = ()>,
    ) -> Result<String, CommitError> {
        let mut cmd = self.command(args).await?;
        cmd.kill_on_drop(true);
        #[cfg(unix)]
        // SAFETY: setsid may be called between fork and exec.
        unsafe {
            cmd.pre_exec(|| match libc::setsid() {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        self.finish(cmd, args[0], running, withdrawn).await
    }
}

/// Git would read a name that starts with a dash as an option.
fn check_name(what: &str, name: &str) -> Result<(), PushError> {
    if name.is_empty() {
        return refused(code::INVALID_NAME, format!("the {what} has no name"));
    }
    if name.starts_with('-') {
        return refused(
            code::INVALID_NAME,
            format!("the {what} `{name}` starts with a dash"),
        );
    }
    Ok(())
}

/// Whether `branch` is none that others build on: none of `others`, and not
/// `main` or `master`.
pub fn check_not_protected<'a>(
    branch: &str,
    others: impl IntoIterator<Item = &'a str>,
) -> Result<(), PushError> {
    let mut protected = ALWAYS_PROTECTED.into_iter().chain(others);
    if protected.any(|name| name.eq_ignore_ascii_case(branch)) {
        return refused(
            code::PROTECTED_BRANCH,
            format!(
                "`{branch}` is a branch that others build on, and a workflow never pushes to it"
            ),
        );
    }
    Ok(())
}

pub(crate) fn short(commit: &str) -> &str {
    commit.get(..9).unwrap_or(commit)
}
