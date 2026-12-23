//! Small lookups the workspace chrome needs: the composer's pinned prompts
//! and the repo base branch shown in the header breadcrumb (`› main`).

use super::{Event, Worker, with_db};

pub async fn load_pinned_prompts(w: &Worker, repo_id: String) {
    let rid = repo_id.clone();
    let prompts = with_db(w, move |db| {
        db.list_pinned_prompts_for_composer(Some(&rid))
            .map_err(|e| e.to_string())
    })
    .await
    .unwrap_or_default();
    w.emitter.emit(Event::PinnedPrompts { repo_id, prompts });
}

/// `WorkspacePanelHeader`'s `defaultBranches[repoId]`: the configured base
/// branch, else the remote default, with any `origin/` prefix dropped.
pub async fn resolve_base_branch(w: &Worker, repo_id: String) {
    let rid = repo_id.clone();
    let Ok(Some(repo)) = with_db(w, move |db| {
        db.get_repository(&rid).map_err(|e| e.to_string())
    })
    .await
    else {
        return;
    };
    let branch = match repo.base_branch.clone() {
        Some(b) => Some(b),
        None => claudette::git::default_branch(&repo.path, repo.default_remote.as_deref())
            .await
            .ok(),
    };
    if let Some(b) = branch {
        w.emitter.emit(Event::BaseBranch {
            repo_id,
            branch: strip_remote(&b).to_string(),
        });
    }
}

pub fn strip_remote(branch: &str) -> &str {
    branch.strip_prefix("origin/").unwrap_or(branch)
}

#[cfg(test)]
mod tests {
    #[test]
    fn strips_origin_prefix() {
        assert_eq!(super::strip_remote("origin/main"), "main");
        assert_eq!(super::strip_remote("develop"), "develop");
    }
}
