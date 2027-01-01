//! Finding the worktree that archive left on disk for a workspace.
//!
//! Archive keeps a worktree that holds uncommitted or untracked files (see
//! `git::remove_or_reclaim_worktree`) and records its path. Restore reopens
//! it, and whatever cleans up unowned worktrees must leave it alone, so both
//! ask here. Rows archived by a build that recorded nothing are searched for.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::db::Database;
use crate::git::{self, Survivor, WorktreeInfo};
use crate::model::{Repository, Workspace, WorkspaceStatus};

use super::OpsError;

/// What archive left behind for a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    Nothing,
    /// This worktree, on the workspace's branch.
    At(PathBuf),
    /// Files that can't be reopened as this workspace's worktree, and why.
    Unusable {
        path: PathBuf,
        why: String,
    },
}

/// Everything needed to look for one workspace's kept worktree, read from the
/// database first because the search runs git (and `Database` is not `Sync`).
pub struct KeptLookup {
    repo_path: String,
    branch: String,
    recorded: Option<PathBuf>,
    /// Where Claudette puts this repository's worktrees.
    repo_dir: PathBuf,
    default_path: PathBuf,
    /// Worktrees that belong to other workspaces, with the name of each.
    taken: Vec<(PathBuf, String)>,
}

impl KeptLookup {
    pub fn load(
        db: &Database,
        worktree_base: &Path,
        ws: &Workspace,
        repo: &Repository,
    ) -> Result<Self, rusqlite::Error> {
        let records = db.kept_worktree_records()?;
        let owners = owners(&db.list_workspaces()?, &records);
        Ok(Self::new(worktree_base, ws, repo, &records, &owners))
    }

    fn new(
        worktree_base: &Path,
        ws: &Workspace,
        repo: &Repository,
        records: &HashMap<String, String>,
        owners: &[Owner],
    ) -> Self {
        let taken = owners
            .iter()
            .filter(|owner| owner.workspace_id != ws.id)
            .map(|owner| (owner.path.clone(), owner.name.clone()))
            .collect();
        let repo_dir = worktree_base.join(&repo.path_slug);
        Self {
            repo_path: repo.path.clone(),
            branch: ws.branch_name.clone(),
            recorded: records.get(&ws.id).map(PathBuf::from),
            default_path: repo_dir.join(&ws.name),
            repo_dir,
            taken,
        }
    }

    /// Where a restore must put the worktree, or why it can't.
    pub async fn restore_path(&self) -> Result<PathBuf, OpsError> {
        match self.find().await {
            Kept::Nothing => Ok(self.default_path.clone()),
            Kept::At(path) => Ok(path),
            Kept::Unusable { why, .. } => Err(OpsError::Repo(format!(
                "Can't restore: {why}. Its files were not touched."
            ))),
        }
    }

    pub async fn find(&self) -> Kept {
        self.find_among(&mut HashMap::new()).await
    }

    /// [`Self::find`], listing each repository's worktrees at most once.
    async fn find_among(&self, listings: &mut HashMap<String, Vec<WorktreeInfo>>) -> Kept {
        // The recorded path; then the default one, which is where a row
        // archived by an older build has it unless it was renamed.
        for path in self.recorded.iter().chain([&self.default_path]) {
            if git::holds_files(path) {
                return self.check(path).await;
            }
        }
        if self.recorded.is_some() {
            return Kept::Nothing;
        }
        // A workspace renamed after it was created (Claudette does that on the
        // first prompt) keeps its first directory. Only Claudette's own
        // directory for the repository is searched: a worktree the user made
        // elsewhere for this branch is theirs.
        let repo_dir = canonical(&self.repo_dir);
        if !listings.contains_key(&self.repo_path) {
            let listed = git::list_worktrees(&self.repo_path).await;
            listings.insert(self.repo_path.clone(), listed.unwrap_or_default());
        }
        for worktree in &listings[&self.repo_path] {
            let path = canonical(Path::new(&worktree.path));
            if worktree.branch.as_deref() == Some(&self.branch)
                && path.parent() == Some(&repo_dir)
                && git::holds_files(&path)
                && self.owner(&path).is_none()
            {
                return self.check(&path).await;
            }
        }
        Kept::Nothing
    }

    async fn check(&self, path: &Path) -> Kept {
        let unusable = |why| Kept::Unusable {
            path: path.to_path_buf(),
            why,
        };
        if let Some(owner) = self.owner(path) {
            return unusable(format!(
                "{} belongs to the workspace `{owner}`",
                path.display()
            ));
        }
        match git::surviving_worktree(&self.repo_path, path, &self.branch).await {
            Survivor::Ours(path) => Kept::At(PathBuf::from(path)),
            Survivor::NotOurs(why) => unusable(why),
            Survivor::None => Kept::Nothing,
        }
    }

    fn owner(&self, path: &Path) -> Option<&str> {
        let path = canonical(path);
        let taken = self.taken.iter().find(|(other, _)| *other == path);
        taken.map(|(_, name)| name.as_str())
    }
}

/// The directories archive left for archived workspaces, usable or not. Code
/// that removes worktrees no workspace owns must skip these.
pub struct KeptLookups(Vec<(String, KeptLookup)>);

impl KeptLookups {
    pub fn load(db: &Database, worktree_base: &Path) -> Result<Self, rusqlite::Error> {
        let repos = db.list_repositories()?;
        let workspaces = db.list_workspaces()?;
        let records = db.kept_worktree_records()?;
        let owners = owners(&workspaces, &records);
        let mut lookups = Vec::new();
        for ws in workspaces {
            if ws.status != WorkspaceStatus::Archived {
                continue;
            }
            if let Some(repo) = repos.iter().find(|r| r.id == ws.repository_id) {
                let lookup = KeptLookup::new(worktree_base, &ws, repo, &records, &owners);
                lookups.push((ws.id, lookup));
            }
        }
        Ok(Self(lookups))
    }

    /// The paths, as git and the file system spell them.
    pub async fn paths(&self) -> HashSet<String> {
        let mut paths = HashSet::new();
        let mut listings = HashMap::new();
        for (_, lookup) in &self.0 {
            let found = lookup.find_among(&mut listings).await;
            let (Kept::At(path) | Kept::Unusable { path, .. }) = found else {
                continue;
            };
            // Another workspace's worktree is that workspace's to claim.
            if lookup.owner(&path).is_none() {
                paths.insert(canonical(&path).to_string_lossy().into_owned());
                paths.insert(path.to_string_lossy().into_owned());
            }
        }
        paths
    }

    /// The directory left for one workspace, if any.
    pub async fn path_of(&self, workspace_id: &str) -> Option<String> {
        let (_, lookup) = self.0.iter().find(|(id, _)| id == workspace_id)?;
        match lookup.find().await {
            Kept::At(path) => Some(path),
            Kept::Unusable { path, .. } if lookup.owner(&path).is_none() => Some(path),
            Kept::Unusable { .. } | Kept::Nothing => None,
        }
        .map(|path| path.to_string_lossy().into_owned())
    }
}

/// A workspace and the worktree that is its own: the one it has, or the one
/// archive recorded.
struct Owner {
    workspace_id: String,
    name: String,
    path: PathBuf,
}

fn owners(workspaces: &[Workspace], records: &HashMap<String, String>) -> Vec<Owner> {
    let own_path = |ws: &Workspace| match ws.status {
        WorkspaceStatus::Active => ws.worktree_path.clone(),
        WorkspaceStatus::Archived => records.get(&ws.id).cloned(),
    };
    let owner = |ws: &Workspace| {
        Some(Owner {
            workspace_id: ws.id.clone(),
            name: ws.name.clone(),
            path: canonical(Path::new(&own_path(ws)?)),
        })
    };
    workspaces.iter().filter_map(owner).collect()
}

fn canonical(path: &Path) -> PathBuf {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    PathBuf::from(crate::path::strip_verbatim_prefix(&canonical.to_string_lossy()).to_string())
}

#[cfg(test)]
#[path = "kept_worktree_tests.rs"]
mod tests;
