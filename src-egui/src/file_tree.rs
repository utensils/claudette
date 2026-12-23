//! The worktree file tree (`DirNode`) and the sort order it uses, shared by
//! the Files tab, the fuzzy finder and the editor tabs.

use claudette::model::diff::{DiffFile, FileStatus, GitFileLayer, GitStatusEntry};
use std::collections::HashMap;

#[derive(Debug, Clone, Default)]
pub struct Badges {
    pub files: HashMap<String, GitStatusEntry>,
    pub folders: HashMap<String, (usize, FileStatus)>,
}

impl Badges {
    pub fn new(files: HashMap<String, GitStatusEntry>) -> Self {
        let mut folders = HashMap::new();
        for (path, entry) in &files {
            for (i, _) in path.match_indices('/') {
                let (count, dominant) = folders
                    .entry(path[..i].to_owned())
                    .or_insert_with(|| (0, entry.status.clone()));
                *count += 1;
                if priority(&entry.status) > priority(dominant) {
                    *dominant = entry.status.clone();
                }
            }
        }
        Self { files, folders }
    }

    pub fn activation(&self, ws: &str, path: &str) -> crate::state::Action {
        use crate::{backend::Layer, state::Action};
        if let Some(e) = self.files.get(path)
            && e.status == FileStatus::Deleted
        {
            return Action::OpenDiff {
                workspace_id: ws.into(),
                file: DiffFile {
                    path: path.into(),
                    status: FileStatus::Deleted,
                    additions: None,
                    deletions: None,
                },
                layer: Some(match e.layer {
                    GitFileLayer::Staged => Layer::Staged,
                    GitFileLayer::Untracked => Layer::Untracked,
                    GitFileLayer::Mixed | GitFileLayer::Unstaged => Layer::Unstaged,
                }),
            };
        }
        Action::OpenFile {
            workspace_id: ws.into(),
            path: path.into(),
        }
    }
}

/// The folder tint.
fn priority(status: &FileStatus) -> u8 {
    match status {
        FileStatus::Modified => 4,
        FileStatus::Deleted => 3,
        FileStatus::Renamed { .. } => 2,
        FileStatus::Added => 1,
    }
}

/// SessionTabs uses the combined index + working tree, ignoring committed
/// changes. An added file may also have unstaged edits.
pub fn tab_status(g: &claudette::model::diff::StagedDiffFiles) -> HashMap<String, GitStatusEntry> {
    fn rank(status: &FileStatus) -> u8 {
        match status {
            FileStatus::Deleted => 4,
            FileStatus::Added => 3,
            FileStatus::Renamed { .. } => 2,
            FileStatus::Modified => 1,
        }
    }
    let mut files: HashMap<String, GitStatusEntry> = HashMap::new();
    for (group, layer) in [
        (&g.untracked, GitFileLayer::Untracked),
        (&g.staged, GitFileLayer::Staged),
        (&g.unstaged, GitFileLayer::Unstaged),
    ] {
        for f in group {
            let e = files
                .entry(f.path.clone())
                .or_insert_with(|| GitStatusEntry {
                    status: f.status.clone(),
                    layer,
                });
            if rank(&f.status) > rank(&e.status) {
                e.status = f.status.clone();
            }
        }
    }
    files
}

/// A directory in the worktree file tree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DirNode {
    pub name: String,
    pub path: String,
    pub dirs: Vec<DirNode>,
    pub files: Vec<(String, String)>,
}

impl DirNode {
    /// Build from sorted relative paths (`a/b/c.rs`).
    pub fn build(paths: &[String]) -> Self {
        let mut root = DirNode::default();
        for p in paths {
            let parts: Vec<&str> = p.split('/').collect();
            let mut node = &mut root;
            for (i, part) in parts.iter().enumerate() {
                if i + 1 == parts.len() {
                    node.files.push((part.to_string(), p.clone()));
                } else {
                    let dir_path = parts[..=i].join("/");
                    let idx = match node.dirs.iter().position(|d| d.name == *part) {
                        Some(idx) => idx,
                        None => {
                            node.dirs.push(DirNode {
                                name: part.to_string(),
                                path: dir_path,
                                ..DirNode::default()
                            });
                            node.dirs.len() - 1
                        }
                    };
                    node = &mut node.dirs[idx];
                }
            }
        }
        root.sort();
        root
    }

    fn sort(&mut self) {
        self.dirs.sort_by_cached_key(|d| collation_key(&d.name));
        self.files.sort_by_cached_key(|f| collation_key(&f.0));
        for d in &mut self.dirs {
            d.sort();
        }
    }
}

/// A sort key approximating `String.prototype.localeCompare` (ICU root
/// collation), the file tree's order: punctuation before digits
/// before letters, punctuation in DUCET order (`_` < `-` < `.`), letters
/// case-insensitively, then case as the tiebreak.
pub fn collation_key(s: &str) -> (Vec<(u8, u32)>, String) {
    const PUNCT: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    let primary = s
        .chars()
        .map(|c| {
            if let Some(i) = PUNCT.find(c) {
                (0, i as u32)
            } else if c.is_ascii_digit() {
                (1, c as u32)
            } else {
                (2, c.to_lowercase().next().unwrap_or(c) as u32)
            }
        })
        .collect();
    (primary, s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{backend::Layer, state::Action};
    use claudette::model::diff::StagedDiffFiles;

    fn file(path: &str, status: FileStatus) -> DiffFile {
        DiffFile {
            path: path.into(),
            status,
            additions: None,
            deletions: None,
        }
    }

    #[test]
    fn badges_prioritize_current_changes_and_open_deleted_files_as_diffs() {
        let mut staged = StagedDiffFiles {
            committed: vec![file("history", FileStatus::Added)],
            staged: vec![file("lib/a", FileStatus::Added)],
            unstaged: vec![
                file("lib/a", FileStatus::Modified),
                file("lib/x/b", FileStatus::Deleted),
                file("lib/x/c", FileStatus::Modified),
            ],
            untracked: vec![file("lib/y", FileStatus::Added)],
        };
        let mut badges = Badges::new(tab_status(&staged));
        assert!(!badges.files.contains_key("history"));
        assert_eq!(badges.files["lib/a"].status, FileStatus::Added);
        assert_eq!(badges.files["lib/y"].layer, GitFileLayer::Untracked);
        assert_eq!(badges.folders["lib"], (4, FileStatus::Modified));
        assert_eq!(badges.folders["lib/x"], (2, FileStatus::Modified));
        assert!(matches!(
            badges.activation("w", "lib/a"),
            Action::OpenFile { .. }
        ));
        assert!(matches!(
            badges.activation("w", "lib/x/b"),
            Action::OpenDiff {
                layer: Some(Layer::Unstaged),
                ..
            }
        ));
        staged.unstaged[0].status = FileStatus::Deleted;
        assert_eq!(tab_status(&staged)["lib/a"].status, FileStatus::Deleted);
        badges.files.get_mut("lib/x/b").unwrap().layer = GitFileLayer::Mixed;
        assert!(matches!(
            badges.activation("w", "lib/x/b"),
            Action::OpenDiff {
                layer: Some(Layer::Unstaged),
                ..
            }
        ));
    }
}
