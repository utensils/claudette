//! The commits a session's branch stands at.

use std::path::Path;

/// The branch's head commit and its merge base with `base_branch`, read in
/// `worktree`. A git failure (no worktree, not a repository, an unknown
/// base) gives `None`: the round is still recorded, without growth numbers.
pub async fn branch_shas(worktree: &str, base_branch: &str) -> (Option<String>, Option<String>) {
    if worktree.trim().is_empty() || !Path::new(worktree).is_dir() {
        return (None, None);
    }
    let head = crate::git::head_commit(worktree)
        .await
        .ok()
        .filter(|s| !s.is_empty());
    let base = match (&head, base_branch.trim()) {
        (Some(_), b) if !b.is_empty() => crate::diff::merge_base(worktree, "HEAD", b)
            .await
            .ok()
            .filter(|s| !s.is_empty()),
        _ => None,
    };
    (head, base)
}
