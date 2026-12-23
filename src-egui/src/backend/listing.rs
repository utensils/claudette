//! File tree and finder. Keep ignored files out of checkpoint snapshots.
//! Git's NUL delimiters preserve tabs, newlines and quoted path characters.
use std::collections::{BTreeSet, HashMap};
use std::process::Stdio;

use claudette::model::diff::GitStatusEntry;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::{Emitter, Event};

// Preserve the native finder's capacity for tracked files. Limit ignored
// entries so builds cannot flood the tree.
const MAX_FILES: usize = 50_000;
const IGNORED_LIMIT: usize = 10_000;
const PER_BUCKET: usize = 200;
const SKIP: &[&str] = &[
    "node_modules",
    "target",
    ".gradle",
    "Pods",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".nuxt",
];

#[derive(Debug, Clone, Default)]
pub(crate) struct Listing {
    pub paths: std::sync::Arc<crate::file_links::Index>,
    pub statuses: HashMap<String, GitStatusEntry>,
}

pub async fn load(
    tx: &Emitter,
    workspace_id: String,
    worktree: String,
    started: std::time::Instant,
) {
    let files = collect(&worktree).await;
    tx.emit(Event::FileList {
        started,
        workspace_id,
        files,
    });
}

fn hidden(path: &str) -> bool {
    path.split_once('/')
        .is_some_and(|(dir, _)| SKIP.contains(&dir))
}

async fn collect(worktree: &str) -> Result<Listing, String> {
    let (git, mut files) = tokio::try_join!(
        async {
            claudette::diff::file_tree_git_status_with_suppressed(worktree)
                .await
                .map_err(|e| e.to_string())
        },
        async {
            let mut files = BTreeSet::new();
            paths(worktree, false, |path| {
                if !hidden(path) {
                    files.insert(path.to_owned());
                }
                files.len() < MAX_FILES
            })
            .await?;
            Ok(files)
        }
    )?;
    files.retain(|path| !git.suppressed_paths.contains(path));
    for path in git.statuses.keys() {
        if files.len() == MAX_FILES {
            break;
        }
        if !hidden(path) {
            files.insert(path.clone());
        }
    }
    if files.len() < IGNORED_LIMIT {
        let mut counts = HashMap::new();
        paths(worktree, true, |path| {
            if !hidden(path) && !git.suppressed_paths.contains(path) && !files.contains(path) {
                let bucket = path.split_once('/').map_or("", |(dir, _)| dir);
                let count = counts.entry(bucket.to_owned()).or_insert(0usize);
                if *count < PER_BUCKET {
                    files.insert(path.to_owned());
                    *count += 1;
                }
            }
            files.len() < IGNORED_LIMIT
        })
        .await?;
    }
    let mut statuses = git.statuses;
    statuses.retain(|path, _| files.contains(path));
    Ok(Listing {
        paths: std::sync::Arc::new(crate::file_links::Index::new(files.into_iter().collect())),
        statuses,
    })
}

async fn paths(
    worktree: &str,
    ignored: bool,
    mut visit: impl FnMut(&str) -> bool,
) -> Result<(), String> {
    let mut cmd = claudette::code_trust::git_guard::command_in(worktree)
        .await
        .map_err(|e| format!("Cannot list files: {e}"))?;
    claudette::env::enriched_env().apply(&mut cmd);
    cmd.args([
        "ls-files",
        "-z",
        "--others",
        "--exclude-standard",
        if ignored { "--ignored" } else { "--cached" },
        "--",
    ]);
    // Let Git prune large ignored trees before traversing them.
    for dir in SKIP {
        cmd.arg(format!(":(top,exclude){dir}/"));
    }
    let mut child = cmd
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Cannot list files: {e}"))?;
    let mut reader = BufReader::new(child.stdout.take().ok_or("Cannot read Git output")?);
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader
            .read_until(0, &mut line)
            .await
            .map_err(|e| e.to_string())?
            == 0
        {
            break;
        }
        if let Ok(path) = std::str::from_utf8(line.strip_suffix(&[0]).unwrap_or(&line))
            && !path.is_empty()
            && !visit(path)
        {
            let _ = child.kill().await;
            return Ok(());
        }
    }
    if child.wait().await.map_err(|e| e.to_string())?.success() {
        Ok(())
    } else {
        Err("Git could not list workspace files".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::model::diff::{FileStatus, GitFileLayer};

    #[tokio::test]
    async fn lists_deleted_files_with_their_layer_and_limits_ignored_folders_independently() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let git = |args: &[&str]| {
            let mut cmd =
                claudette::process::std_command(claudette::git::resolve_git_path_blocking());
            claudette::env::enriched_env().apply_std(&mut cmd);
            assert!(
                cmd.current_dir(root)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        };
        git(&["init", "-q"]);
        std::fs::write(root.join("gone.txt"), "was tracked").unwrap();
        git(&["add", "gone.txt"]);
        git(&[
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=unused",
            "commit",
            "-qm",
            "base",
        ]);
        std::fs::remove_file(root.join("gone.txt")).unwrap();
        git(&["add", "-u"]);
        std::fs::write(root.join(".gitignore"), "cache/\nignored local\ntarget/\n").unwrap();
        std::fs::create_dir(root.join("target")).unwrap();
        std::fs::create_dir(root.join("cache")).unwrap();
        std::fs::write(root.join("ignored local"), "").unwrap();
        std::fs::write(root.join("target/output"), "").unwrap();
        std::fs::write(root.join("hello world"), "").unwrap();
        for i in 0..205 {
            std::fs::write(root.join(format!("cache/{i}")), "").unwrap();
        }
        let l = collect(root.to_str().unwrap()).await.unwrap();
        assert!(l.paths.iter().any(|p| p == "gone.txt"));
        assert_eq!(l.statuses["gone.txt"].status, FileStatus::Deleted);
        assert_eq!(l.statuses["gone.txt"].layer, GitFileLayer::Staged);
        assert_eq!(l.statuses["hello world"].layer, GitFileLayer::Untracked);
        assert_eq!(
            l.paths.iter().filter(|p| p.starts_with("cache/")).count(),
            PER_BUCKET
        );
        assert!(!l.paths.iter().any(|p| p.starts_with("target/")));
        assert!(l.paths.iter().any(|p| p == "ignored local"));
        assert!(!l.statuses.contains_key("ignored local"));
    }
}
