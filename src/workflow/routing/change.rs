//! What a workspace changes, as a decision plugin is told it.
//!
//! The names come from the code under review, so nothing in them may be read
//! as structure: git ends each with a NUL, which no path can hold, and they
//! stay separate strings all the way into Lua. Nothing is left out in silence.
//! What cannot be told in full is an error.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

use crate::code_trust::git_guard;
use crate::diff;
use crate::plugin_runtime::decision::{ChangeStatus, ChangedFile};

/// Most changed files a plugin is given. Their tables take 6 MB of the
/// plugin's memory.
pub const MAX_FILES: usize = 10_000;
/// Most bytes read to count the lines of files git does not track.
const MAX_UNTRACKED_BYTES: u64 = 256 * 1024 * 1024;
/// Where git looks for a NUL to call a file binary.
const BINARY_PROBE: usize = 8_000;

/// Every file that differs between where the branch left `base_branch` and
/// the files on disk: committed, staged, unstaged and untracked. Sorted by
/// path, so one change always gives one list.
pub async fn read(worktree: &str, base_branch: &str) -> Result<Vec<ChangedFile>, String> {
    let base = diff::merge_base(worktree, "HEAD", base_branch)
        .await
        .map_err(|e| format!("the change could not be compared with {base_branch}: {e}"))?;
    // Every option that the repository's or the user's config could change is
    // given. A submodule counts when it points to another commit; git never
    // looks at the files inside.
    let tracked = [
        "diff",
        "--raw",
        "--numstat",
        "-z",
        "-M",
        "--no-relative",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=dirty",
        &base,
        "--",
    ];
    let mut files = parse_tracked(&git(worktree, &tracked).await?)?;
    let untracked = ["ls-files", "--others", "--exclude-standard", "-z"];
    let untracked = git(worktree, &untracked).await?;
    let mut paths = Vec::new();
    for path in untracked.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        paths.push(text(path)?);
    }
    let count = files.len() + paths.len();
    if count > MAX_FILES {
        return Err(format!(
            "the change has {count} files, and a plugin can be given at most {MAX_FILES}"
        ));
    }
    let root = PathBuf::from(worktree);
    let read = tokio::task::spawn_blocking(move || read_untracked(&root, paths));
    files.extend(read.await.map_err(|e| e.to_string())??);
    files.sort_by(|a, b| (&a.path, a.status as u8).cmp(&(&b.path, b.status as u8)));
    Ok(files)
}

async fn git(worktree: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let failed = |e: String| format!("the change could not be read: {e}");
    let mut command = git_guard::command_in(worktree)
        .await
        .map_err(|e| failed(e.to_string()))?;
    let output = command.args(args).output().await;
    let output = output.map_err(|e| failed(e.to_string()))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let message = String::from_utf8_lossy(&output.stderr);
        Err(failed(message.trim().to_string()))
    }
}

fn text(path: &[u8]) -> Result<String, String> {
    String::from_utf8(path.to_vec()).map_err(|_| {
        let shown = String::from_utf8_lossy(path);
        format!("the name of the changed file {shown:?} is not UTF-8")
    })
}

/// Read `git diff --raw --numstat -z`: first a record for each file, which
/// begins with a colon, and then the line counts of each.
fn parse_tracked(output: &[u8]) -> Result<Vec<ChangedFile>, String> {
    let unreadable = || "git described the change in a form that cannot be read".to_string();
    let mut fields = output.split(|b| *b == 0);
    let mut files: Vec<ChangedFile> = Vec::new();
    let mut by_path: HashMap<String, usize> = HashMap::new();
    while let Some(field) = fields.next() {
        if field.is_empty() {
            // Only after the last one: no record begins with nothing.
            if fields.next().is_some() {
                return Err(unreadable());
            }
            break;
        }
        let mut path = || fields.next().filter(|p| !p.is_empty()).map(text);
        if field[0] == b':' {
            // `:<mode> <mode> <hash> <hash> <status>`
            let status = field.rsplit(|b| *b == b' ').next().unwrap_or_default();
            let first = path().ok_or_else(unreadable)??;
            let (status, path, previous_path) = match status.first() {
                Some(b'A') => (ChangeStatus::Added, first, None),
                // T: the file became a link, or the reverse. U: in conflict.
                Some(b'M' | b'T' | b'U') => (ChangeStatus::Modified, first, None),
                Some(b'D') => (ChangeStatus::Deleted, first, None),
                Some(b'R') => {
                    let new = path().ok_or_else(unreadable)??;
                    (ChangeStatus::Renamed, new, Some(first))
                }
                _ => return Err(unreadable()),
            };
            // A file in conflict can come twice.
            if by_path.contains_key(&path) {
                continue;
            }
            by_path.insert(path.clone(), files.len());
            files.push(ChangedFile {
                path,
                status,
                previous_path,
                lines_added: None,
                lines_removed: None,
            });
        } else {
            // `<added>\t<removed>\t<path>`. For a rename the path is empty, and
            // the old and the new one follow.
            let mut parts = field.splitn(3, |b| *b == b'\t');
            let mut part = || parts.next().ok_or_else(unreadable);
            let (added, removed, name) = (part()?, part()?, part()?);
            let name = if name.is_empty() {
                path().ok_or_else(unreadable)??;
                path().ok_or_else(unreadable)??
            } else {
                text(name)?
            };
            let file = by_path.get(&name).map(|i| &mut files[*i]);
            let file = file.ok_or_else(unreadable)?;
            let count = |digits: &[u8]| match digits {
                b"-" => Ok(None),
                _ => std::str::from_utf8(digits)
                    .ok()
                    .and_then(|d| d.parse().ok())
                    .map(Some)
                    .ok_or_else(unreadable),
            };
            file.lines_added = count(added)?;
            file.lines_removed = count(removed)?;
        }
    }
    Ok(files)
}

fn read_untracked(root: &std::path::Path, paths: Vec<String>) -> Result<Vec<ChangedFile>, String> {
    let mut left = MAX_UNTRACKED_BYTES;
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let lines = count_lines(&root.join(&path), &mut left)
            .map_err(|e| format!("the new file {path:?} could not be read: {e}"))?;
        files.push(ChangedFile {
            path,
            status: ChangeStatus::Added,
            previous_path: None,
            lines_added: lines,
            lines_removed: lines.map(|_| 0),
        });
    }
    Ok(files)
}

/// The lines git would count if the file were added. `None` for a binary file
/// and for a repository inside this one. Spends `left`.
fn count_lines(path: &std::path::Path, left: &mut u64) -> std::io::Result<Option<u32>> {
    let kind = std::fs::symlink_metadata(path)?.file_type();
    if kind.is_symlink() {
        // Git stores where it points to, as one line. Never followed.
        return Ok(Some(1));
    }
    if !kind.is_file() {
        return Ok(None);
    }
    let mut file = File::open(path)?.take(*left + 1);
    let mut buffer = vec![0; 64 * 1024];
    let (mut lines, mut size, mut last) = (0u32, 0usize, b'\n');
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        let bytes = &buffer[..read];
        let probe = BINARY_PROBE.saturating_sub(size).min(read);
        if bytes[..probe].contains(&0) {
            return Ok(None);
        }
        size += read;
        *left = left.checked_sub(read as u64).ok_or_else(|| {
            let limit = MAX_UNTRACKED_BYTES / (1024 * 1024);
            std::io::Error::other(format!("files git does not track exceed {limit} MB"))
        })?;
        let ends = bytes.iter().filter(|b| **b == b'\n').count();
        lines = lines.saturating_add(ends as u32);
        last = bytes[read - 1];
    }
    // A last line without an end counts too.
    Ok(Some(lines.saturating_add(u32::from(last != b'\n'))))
}
