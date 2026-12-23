//! How a pull request's review workspaces stand, and what its row says.

use std::cmp::Ordering;
use std::collections::HashMap;

use claudette::db::WorkspaceScmLinkRow;
use claudette::model::{Workspace, WorkspaceStatus};
use claudette::ops::review_changes::{NewCommits, ReviewChange};
use claudette::ops::review_runs::{ReviewLinkView, ReviewRunState};
use claudette::scm::types::PullRequest;

/// The links by workspace id.
pub type Links = HashMap<String, ReviewLinkView>;

/// The `reviewed_at` of a link in epoch milliseconds (the database writes UTC).
pub fn reviewed_at_ms(link: &WorkspaceScmLinkRow) -> Option<i64> {
    let at = link.reviewed_at.as_deref()?;
    crate::format::parse_timestamp(at).map(|d| d.timestamp_millis())
}

/// How the last review in a review workspace stands. Whether it waits for the
/// user while it runs is on its chat session (`needs_attention`), which comes
/// first.
pub fn review_progress(view: &ReviewLinkView) -> Option<ReviewRunState> {
    let run = view.review_run.as_ref().map(|r| r.state);
    if let Some(state) = run.filter(|s| *s != ReviewRunState::Finished) {
        return Some(state);
    }
    let Some(started) = view.link.review_head_sha.as_ref() else {
        return run;
    };
    // Without a run (the app was restarted), or with an older one: a review
    // that was started on a commit it never finished.
    Some(if view.link.reviewed_sha.as_ref() == Some(started) {
        ReviewRunState::Finished
    } else {
        ReviewRunState::Failed
    })
}

fn is_review_of(link: &WorkspaceScmLinkRow, repo: &str, number: u64) -> bool {
    link.purpose == "review"
        && link.kind == "pr"
        && link.repo_id == repo
        && u64::try_from(link.number) == Ok(number)
}

fn with_status<'a>(
    workspaces: &[&'a Workspace],
    id: &str,
    status: WorkspaceStatus,
) -> Option<&'a Workspace> {
    workspaces
        .iter()
        .find(|w| w.id == id && w.status == status)
        .copied()
}

/// The active review workspace of a pull request. There is at most one.
pub fn active_review<'a, 'l>(
    links: &'l Links,
    workspaces: &[&'a Workspace],
    repo: &str,
    number: u64,
) -> Option<(&'a Workspace, &'l ReviewLinkView)> {
    links
        .values()
        .filter(|v| is_review_of(&v.link, repo, number))
        .find_map(|v| {
            with_status(workspaces, &v.link.workspace_id, WorkspaceStatus::Active).map(|w| (w, v))
        })
}

/// The backend's times have one-second steps, so ties fall back to the newer
/// workspace.
fn newer_review(a: &WorkspaceScmLinkRow, b: &WorkspaceScmLinkRow) -> Ordering {
    reviewed_at_ms(a)
        .unwrap_or(0)
        .cmp(&reviewed_at_ms(b).unwrap_or(0))
        .then_with(|| a.created_at.cmp(&b.created_at))
        .then_with(|| a.workspace_id.cmp(&b.workspace_id))
}

/// The latest finished review of a pull request whose workspace is archived.
/// An unfinished one never counts, and never hides an older finished one.
pub fn last_archived_review<'l>(
    links: &'l Links,
    workspaces: &[&Workspace],
    repo: &str,
    number: u64,
) -> Option<&'l ReviewLinkView> {
    links
        .values()
        .filter(|v| {
            is_review_of(&v.link, repo, number)
                && v.link.reviewed_sha.is_some()
                && with_status(workspaces, &v.link.workspace_id, WorkspaceStatus::Archived)
                    .is_some()
        })
        .max_by(|a, b| newer_review(&a.link, &b.link))
}

/// The active workspace on a pull request's own branch, however it was made,
/// except a review workspace, whatever branch that is on. Only for a pull
/// request known to come from this repository: a fork's `main` is not yours,
/// and an unknown origin counts as a fork.
pub fn workspace_on_pr_branch<'a>(
    pr: &PullRequest,
    workspaces: &[&'a Workspace],
    links: &Links,
    repo: &str,
) -> Option<&'a Workspace> {
    if pr.is_fork != Some(false) || pr.branch.is_empty() {
        return None;
    }
    workspaces
        .iter()
        .find(|w| {
            w.repository_id == repo
                && w.status == WorkspaceStatus::Active
                && w.branch_name == pr.branch
                && links.get(&w.id).is_none_or(|v| v.link.purpose != "review")
        })
        .copied()
}

fn linked_work_workspace<'a>(input: &Input<'a, '_>, number: u64) -> Option<&'a Workspace> {
    input
        .workspaces
        .iter()
        .rev()
        .filter(|w| w.status == WorkspaceStatus::Active)
        .filter_map(|w| {
            let link = &input.links.get(&w.id)?.link;
            (link.kind == "pr"
                && link.repo_id == input.repo
                && u64::try_from(link.number) == Ok(number)
                && link.purpose != "review")
                .then_some((*w, link))
        })
        // The newest link wins.
        .max_by(|a, b| a.1.created_at.cmp(&b.1.created_at))
        .map(|(w, _)| w)
}

/// The time of the user's own review on the provider, if there is one.
fn own_review_at_ms(pr: &PullRequest, current_user: Option<&str>) -> Option<Option<i64>> {
    let own = pr
        .latest_reviews
        .iter()
        .flatten()
        .find(|r| super::pulls::is_same_login(&r.login, current_user))?;
    Some(
        own.submitted_at
            .as_deref()
            .and_then(crate::format::parse_timestamp)
            .map(|d| d.timestamp_millis()),
    )
}

pub struct Input<'a, 'b> {
    pub pr: &'b PullRequest,
    pub repo: &'b str,
    /// This project's workspaces (others are ignored).
    pub workspaces: &'b [&'a Workspace],
    pub links: &'a Links,
    /// Whether a chat session of this workspace asks for the user.
    pub needs_attention: &'b dyn Fn(&str) -> bool,
    /// The new-commit counts, as far as they are there.
    pub changes: &'b [ReviewChange],
    /// The user's login on the provider.
    pub current_user: Option<&'b str>,
}

/// What the user has to do with a pull request. Every kind with a workspace
/// rules out starting another one.
#[derive(Debug, Clone)]
pub enum Relation<'a> {
    /// The review asks a question, or wants a plan or a post approved.
    NeedsYou {
        workspace: &'a Workspace,
    },
    Reviewing {
        workspace: &'a Workspace,
        /// RFC 3339.
        started_at: Option<&'a str>,
    },
    OwnWorkspace {
        workspace: &'a Workspace,
    },
    /// The last review ended before it was done.
    Unfinished {
        workspace: &'a Workspace,
        stopped: bool,
    },
    /// There is a review workspace, but not how its review stands.
    ReviewUnknown {
        workspace: &'a Workspace,
    },
    /// `count` is `None` when the commits can't be counted, or not yet.
    NewCommits {
        workspace: &'a Workspace,
        count: Option<u32>,
    },
    /// `up_to_date` is false when the provider doesn't say what the head is,
    /// so nothing claims that nothing is new.
    Reviewed {
        workspace: &'a Workspace,
        link: &'a ReviewLinkView,
        up_to_date: bool,
    },
    /// Reviewed in a workspace that is archived now, or only on the provider
    /// (`link` is `None`).
    ReviewedBefore {
        #[cfg_attr(not(test), allow(dead_code, reason = "tests check which link"))]
        link: Option<&'a ReviewLinkView>,
        at_ms: Option<i64>,
    },
    NotReviewed,
}

/// Which one state a pull request's row shows. The order is the rule: a review
/// that is under way comes before your own workspace on the branch, and a pull
/// request with an active review workspace is never `NotReviewed`.
pub fn relation<'a>(input: &Input<'a, '_>) -> Relation<'a> {
    let pr = input.pr;
    let links: &'a Links = input.links;
    let active = active_review(links, input.workspaces, input.repo, pr.number);
    let progress = active.and_then(|(_, link)| review_progress(link));
    if let Some((workspace, link)) = active {
        if (input.needs_attention)(&workspace.id) || progress == Some(ReviewRunState::Waiting) {
            return Relation::NeedsYou { workspace };
        }
        if progress == Some(ReviewRunState::Running) {
            let started_at = link.review_run.as_ref().map(|r| r.started_at.as_str());
            return Relation::Reviewing {
                workspace,
                started_at,
            };
        }
    }

    let own = workspace_on_pr_branch(pr, input.workspaces, links, input.repo)
        .or_else(|| linked_work_workspace(input, pr.number));
    if let Some(workspace) = own {
        return Relation::OwnWorkspace { workspace };
    }

    if let Some((workspace, link)) = active {
        // Before the commits: a review that was cut short still carries the
        // commit of the one before it.
        if let Some(state @ (ReviewRunState::Stopped | ReviewRunState::Failed)) = progress {
            return Relation::Unfinished {
                workspace,
                stopped: state == ReviewRunState::Stopped,
            };
        }
        let Some(reviewed) = link
            .link
            .reviewed_sha
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
        else {
            return Relation::ReviewUnknown { workspace };
        };
        let head = pr
            .head_sha
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        return match head {
            Some(head) if head != reviewed => {
                let count = input
                    .changes
                    .iter()
                    .find(|c| {
                        c.workspace_id == workspace.id
                            && c.reviewed_sha == reviewed
                            && c.head_sha == head
                    })
                    .and_then(|c| match c.commits {
                        NewCommits::Counted { count } => Some(count),
                        _ => None,
                    });
                Relation::NewCommits { workspace, count }
            }
            head => Relation::Reviewed {
                workspace,
                link,
                up_to_date: head.is_some(),
            },
        };
    }

    if let Some(link) = last_archived_review(links, input.workspaces, input.repo, pr.number) {
        return Relation::ReviewedBefore {
            link: Some(link),
            at_ms: reviewed_at_ms(&link.link),
        };
    }
    match own_review_at_ms(pr, input.current_user) {
        Some(at_ms) => Relation::ReviewedBefore { link: None, at_ms },
        None => Relation::NotReviewed,
    }
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
