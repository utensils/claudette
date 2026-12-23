//! Name a new workspace and its branch after the first prompt, once
//! (`try_auto_rename`).

use std::path::Path;

use claudette::agent::NamingTarget;
use claudette::db::Database;
use claudette::env::WorkspaceEnv;

use super::{Event, Worker, with_db};
use crate::backend::lifecycle::LifecycleUpdate;

pub(super) struct Claim {
    workspace: String,
    name: String,
    branch: String,
    preferences: Option<String>,
}

/// Take the workspace's one-shot rename. A later failure doesn't give it
/// back: only the first prompt ever names a workspace.
pub(super) async fn claim(w: &Worker, workspace_id: &str) -> Option<Claim> {
    let id = workspace_id.to_owned();
    with_db(w, move |db| {
        if !db
            .claim_branch_auto_rename(&id)
            .map_err(|e| e.to_string())?
        {
            return Ok(None);
        }
        let Some(ws) = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|ws| ws.id == id)
        else {
            return Ok(None);
        };
        let repo = db
            .get_repository(&ws.repository_id)
            .map_err(|e| e.to_string())?;
        Ok(Some(Claim {
            workspace: ws.id,
            name: ws.name,
            branch: ws.branch_name,
            preferences: repo.and_then(|r| r.branch_rename_preferences),
        }))
    })
    .await
    .unwrap_or_else(|error| {
        tracing::warn!(target: "claudette::egui", %error, "could not claim the branch auto-rename");
        None
    })
}

pub(super) async fn run(
    w: &Worker,
    claim: Claim,
    worktree: &str,
    prompt: &str,
    env: &WorkspaceEnv,
    target: &NamingTarget,
) {
    let slug = match claudette::agent::generate_branch_name_with_target(
        prompt,
        worktree,
        claim.preferences.as_deref(),
        Some(env),
        target,
    )
    .await
    {
        Ok(slug) => slug,
        Err(error) => {
            tracing::warn!(target: "claudette::egui", %error, "branch auto-rename: no name");
            return;
        }
    };
    let Ok((mode, custom)) = with_db(w, |db| {
        Ok(claudette::ops::workspace::read_branch_prefix_settings(db))
    })
    .await
    else {
        return;
    };
    let prefix = claudette::ops::workspace::resolve_branch_prefix(&mode, &custom).await;
    match rename(&w.db_path, &claim, worktree, &prefix, &slug).await {
        Ok((name, branch)) => {
            w.emitter
                .emit(Event::Lifecycle(Box::new(LifecycleUpdate::AutoRenamed {
                    workspace_id: claim.workspace,
                    name,
                    branch,
                })))
        }
        Err(error) => {
            tracing::warn!(target: "claudette::egui", %error, "branch auto-rename failed")
        }
    }
}

/// Try the slug, then `-2` and `-3` while the name or the branch is taken.
async fn rename(
    db_path: &Path,
    claim: &Claim,
    worktree: &str,
    prefix: &str,
    slug: &str,
) -> Result<(String, String), String> {
    for name in [slug.to_owned(), format!("{slug}-2"), format!("{slug}-3")] {
        let branch = format!("{prefix}{name}");
        let (path, id) = (db_path.to_owned(), claim.workspace.clone());
        let (n, b) = (name.clone(), branch.clone());
        let write = move |name: String, branch: String| {
            let (path, id) = (path.clone(), id.clone());
            async move {
                crate::backend::blocking(move || {
                    Database::open(&path)
                        .and_then(|db| db.rename_workspace(&id, &name, &branch))
                        .map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())?
            }
        };
        match write(n, b).await {
            Err(e) if e.contains("UNIQUE constraint failed") => continue,
            other => other?,
        }
        if let Err(e) = claudette::git::rename_branch(worktree, &claim.branch, &branch).await {
            write(claim.name.clone(), claim.branch.clone()).await?;
            if e.to_string().contains("already exists") {
                continue;
            }
            return Err(e.to_string());
        }
        return Ok((name, branch));
    }
    Err(format!("every name for {slug} is taken"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{repository, workspace};

    async fn git(dir: &Path, args: &[&str]) -> String {
        let out = claudette::process::command("git")
            .args(args)
            .current_dir(dir)
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    #[tokio::test]
    async fn renames_the_row_and_the_branch_past_taken_names() {
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("tree");
        std::fs::create_dir(&tree).unwrap();
        git(&tree, &["init", "-q", "-b", "brave-fern"]).await;
        git(
            &tree,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
        )
        .await;
        // The branch for the plain slug exists, and another workspace has
        // the `-2` name.
        git(&tree, &["branch", "me/fix-login"]).await;
        let db_path = dir.path().join("app.db");
        let db = Database::open(&db_path).unwrap();
        db.insert_repository(&repository("r")).unwrap();
        let mut ws = workspace("w");
        ws.name = "brave-fern".into();
        ws.branch_name = "brave-fern".into();
        db.insert_workspace(&ws).unwrap();
        let mut other = workspace("other");
        other.name = "fix-login-2".into();
        db.insert_workspace(&other).unwrap();
        assert!(db.claim_branch_auto_rename("w").unwrap());
        assert!(!db.claim_branch_auto_rename("w").unwrap(), "only once");

        let claim = Claim {
            workspace: "w".into(),
            name: ws.name.clone(),
            branch: ws.branch_name.clone(),
            preferences: None,
        };
        let done = rename(&db_path, &claim, tree.to_str().unwrap(), "me/", "fix-login")
            .await
            .unwrap();
        assert_eq!(done, ("fix-login-3".into(), "me/fix-login-3".into()));
        assert_eq!(git(&tree, &["branch", "--show-current"]).await, done.1);
        let row = db
            .list_workspaces()
            .unwrap()
            .into_iter()
            .find(|w| w.id == "w")
            .unwrap();
        assert_eq!((row.name, row.branch_name), done);
    }
}
