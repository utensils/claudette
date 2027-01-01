//! Finding the worktree that archive left on disk for a workspace.
//!
//! Archive keeps a worktree that holds uncommitted or untracked files (see
//! `git::remove_or_reclaim_worktree`) and records its path. Restore reopens
//! it, and whatever cleans up unowned worktrees must leave it alone, so both
//! ask here. Rows archived by a build that recorded nothing are searched for.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::git::{self, KeptWhy, Survivor, WorktreeInfo};
use crate::model::{Repository, Workspace, WorkspaceStatus};
use crate::path::canon_with_parent_fallback;

use super::OpsError;

/// What archive left on disk, as told to whoever asked for the archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftWorktree {
    pub path: String,
    pub why: LeftWhy,
    /// The worktree inside this one, or git's own words.
    pub detail: Option<String>,
    /// Whether Restore reopens it as it is. If not, the workspace's branch
    /// has to be checked out in it first.
    pub restorable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftWhy {
    UncommittedFiles,
    UnsavedCommits,
    NestedWorktree,
    /// Still a worktree; nothing in it was touched.
    NotRemoved,
    /// The repository did not list it as a worktree before the archive
    /// either. Nothing in it was touched, and it may hold work.
    NotAWorktree,
    /// The rest of a worktree without unsaved work that archive could only
    /// remove in part. Not the workspace's any more: Restore can't use it,
    /// and Storage lists it for deletion.
    Leftover,
}

impl LeftWorktree {
    /// `None` if nothing was left.
    pub async fn from_removal(
        removal: git::WorktreeRemoval,
        repo_path: &str,
        path: &str,
        branch: &str,
    ) -> Option<Self> {
        let (mut why, detail) = match removal {
            git::WorktreeRemoval::Removed => return None,
            git::WorktreeRemoval::Leftover(e) => (LeftWhy::Leftover, Some(e)),
            git::WorktreeRemoval::Kept(why) => match why {
                KeptWhy::UncommittedFiles => (LeftWhy::UncommittedFiles, None),
                KeptWhy::UnsavedCommits => (LeftWhy::UnsavedCommits, None),
                KeptWhy::NestedWorktree(inner) => (LeftWhy::NestedWorktree, Some(inner)),
                KeptWhy::NotRemoved(e) => (LeftWhy::NotRemoved, Some(e)),
            },
        };
        let survivor = git::surviving_worktree(repo_path, Path::new(path), branch).await;
        if why == LeftWhy::NotRemoved && matches!(survivor, Survivor::Stray(_)) {
            why = LeftWhy::NotAWorktree;
        }
        Some(Self {
            path: path.to_string(),
            why,
            detail,
            restorable: matches!(survivor, Survivor::Ours(_)),
        })
    }

    /// Whether the archived workspace still owns it.
    pub fn is_kept(&self) -> bool {
        self.why != LeftWhy::Leftover
    }

    /// For the places that have no translations: the CLI, a notification.
    pub fn describe(&self) -> String {
        let Self { path, detail, .. } = self;
        let detail = detail.as_deref().unwrap_or_default();
        let ignored = "Files git ignores, such as .env, were deleted.";
        let what = match self.why {
            LeftWhy::UncommittedFiles => {
                format!("Uncommitted files were kept at {path}. {ignored}")
            }
            LeftWhy::UnsavedCommits => format!(
                "The worktree was kept at {path}: it has commits that could be lost with it. {ignored}"
            ),
            LeftWhy::NestedWorktree => format!(
                "The worktree was kept at {path}: another worktree or repository is \
                 inside it, at {detail}. {ignored}"
            ),
            LeftWhy::NotRemoved => {
                format!("The worktree could not be removed and is still at {path}: {detail}.")
            }
            LeftWhy::NotAWorktree => {
                return format!(
                    "The directory at {path} was not removed: the repository doesn't list it as \
                     a worktree, so it may hold work. Move it before you restore the workspace."
                );
            }
            LeftWhy::Leftover => {
                return format!(
                    "The worktree could not be removed completely. What is left at {path} can't \
                     be restored and can be deleted: {detail}"
                );
            }
        };
        let next = if self.restorable {
            "Restore the workspace to reopen it."
        } else {
            "Check out the workspace's branch in it before you restore the workspace."
        };
        format!("{what} {next}")
    }
}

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
        /// Whether they are this workspace's all the same, so nothing else
        /// may delete or import them.
        claimed: bool,
    },
    /// Nothing at the paths that need no search, and the repository's
    /// worktrees could not be listed to look further: there may be one.
    Unknown(String),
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
        let taken = taken_by_others(owners, &ws.id);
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
            Kept::Unknown(why) => Err(OpsError::Repo(format!(
                "Can't restore: the repository's worktrees could not be listed: {why}"
            ))),
        }
    }

    pub async fn find(&self) -> Kept {
        self.find_among(&mut HashMap::new()).await
    }

    /// [`Self::find`], listing each repository's worktrees at most once.
    async fn find_among(&self, listings: &mut Listings) -> Kept {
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
            let listed = listed.map_err(|e| e.to_string());
            listings.insert(self.repo_path.clone(), listed);
        }
        let worktrees = match &listings[&self.repo_path] {
            Ok(worktrees) => worktrees,
            Err(why) => return Kept::Unknown(why.clone()),
        };
        for worktree in worktrees {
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

    /// Whether what is at `path` is this workspace's worktree, and not
    /// another workspace's.
    pub async fn check(&self, path: &Path) -> Kept {
        let unusable = |why, claimed| Kept::Unusable {
            path: path.to_path_buf(),
            why,
            claimed,
        };
        if let Some(owner) = self.owner(path) {
            let why = format!("{} belongs to the workspace `{owner}`", path.display());
            return unusable(why, false);
        }
        match git::surviving_worktree(&self.repo_path, path, &self.branch).await {
            Survivor::Ours(path) => Kept::At(PathBuf::from(path)),
            Survivor::NotOurs(why) => unusable(why, true),
            // The rest of a removal that got half way, unless archive said
            // that it kept something there.
            Survivor::Stray(why) => unusable(
                format!("{why}. Move or delete it, then restore again"),
                self.recorded.as_deref() == Some(path),
            ),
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

/// The worktrees of each repository, or why they could not be listed.
type Listings = HashMap<String, Result<Vec<WorktreeInfo>, String>>;

impl KeptLookups {
    pub fn load(db: &Database, worktree_base: &Path) -> Result<Self, rusqlite::Error> {
        let repos = db.list_repositories()?;
        let workspaces = db.list_workspaces()?;
        let records = db.kept_worktree_records()?;
        let owners = owners(&workspaces, &records);
        let mut lookups = Vec::new();
        for ws in workspaces {
            // Not only archived ones: a restore that was interrupted leaves
            // the row active, without its worktree.
            if ws.status == WorkspaceStatus::Active && ws.worktree_path.is_some() {
                continue;
            }
            if let Some(repo) = repos.iter().find(|r| r.id == ws.repository_id) {
                let lookup = KeptLookup::new(worktree_base, &ws, repo, &records, &owners);
                lookups.push((ws.id, lookup));
            }
        }
        Ok(Self(lookups))
    }

    /// The paths, in the form [`canon_with_parent_fallback`] gives. Where it
    /// can't be told which directories were kept, all of the repository's in
    /// Claudette's directory: whoever asks is about to offer the others for
    /// deletion.
    pub async fn paths(&self) -> HashSet<String> {
        let mut paths = HashSet::new();
        let mut listings = Listings::new();
        for (_, lookup) in &self.0 {
            match lookup.find_among(&mut listings).await {
                Kept::At(path)
                | Kept::Unusable {
                    path,
                    claimed: true,
                    ..
                } => {
                    paths.insert(comparable(&path));
                }
                Kept::Unknown(why) => {
                    tracing::warn!(target: "claudette::workspace", repo = %lookup.repo_path, error = %why, "could not list worktrees; taking all of the repository's directories as kept");
                    let entries = std::fs::read_dir(&lookup.repo_dir).into_iter().flatten();
                    paths.extend(entries.flatten().map(|entry| comparable(&entry.path())));
                }
                Kept::Unusable { claimed: false, .. } | Kept::Nothing => {}
            }
        }
        paths
    }

    /// What was left for one workspace.
    pub async fn find(&self, workspace_id: &str) -> Kept {
        match self.0.iter().find(|(id, _)| id == workspace_id) {
            Some((_, lookup)) => lookup.find().await,
            None => Kept::Nothing,
        }
    }
}

impl Kept {
    /// The directory that is the workspace's, reopenable or not.
    pub fn claimed_path(&self) -> Option<String> {
        match self {
            Kept::At(path)
            | Kept::Unusable {
                path,
                claimed: true,
                ..
            } => Some(path.to_string_lossy().into_owned()),
            Kept::Unusable { claimed: false, .. } | Kept::Nothing | Kept::Unknown(_) => None,
        }
    }

    /// Whether deleting the workspace must leave its branch: there is, or may
    /// be, a kept worktree that needs it. Git itself protects the branch only
    /// while it is checked out there.
    pub fn needs_branch(&self) -> bool {
        self.claimed_path().is_some() || matches!(self, Kept::Unknown(_))
    }
}

/// The worktree archive recorded for this workspace, unless another one has
/// it now. For a row that lost its path to an interrupted restore.
pub(super) fn recorded_worktree(
    db: &Database,
    ws: &Workspace,
) -> Result<Option<String>, rusqlite::Error> {
    let records = db.kept_worktree_records()?;
    let taken = taken_by_others(&owners(&db.list_workspaces()?, &records), &ws.id);
    let recorded = records.get(&ws.id).cloned();
    Ok(recorded.filter(|path| {
        let path = canonical(Path::new(path));
        taken.iter().all(|(other, _)| *other != path)
    }))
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
        WorkspaceStatus::Active => {
            (ws.worktree_path.clone()).or_else(|| records.get(&ws.id).cloned())
        }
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

fn taken_by_others(owners: &[Owner], workspace_id: &str) -> Vec<(PathBuf, String)> {
    let others = owners.iter().filter(|o| o.workspace_id != workspace_id);
    others.map(|o| (o.path.clone(), o.name.clone())).collect()
}

fn canonical(path: &Path) -> PathBuf {
    PathBuf::from(comparable(path))
}

fn comparable(path: &Path) -> String {
    canon_with_parent_fallback(&path.to_string_lossy())
}

#[cfg(test)]
#[path = "kept_worktree_tests.rs"]
mod tests;
