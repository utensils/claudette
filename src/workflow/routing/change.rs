//! What a workspace changes, as a decision plugin is told it.
//!
//! The change comes from the code under review, which may try to look smaller
//! than it is. Nothing is left out in silence: what cannot be told in full is an
//! error, and a file whose lines nobody can count has no count.
//!
//! "The change" is what git would commit if everything were added now. It is
//! collected in a copy of the index, which leaves the real one alone, and then
//! compared with the base. What the reviewed branch, or an agent in its
//! worktree, can do about it:
//!
//! - **File names** are never read as structure. Git ends each with a NUL, which
//!   no path can hold, and they stay separate strings all the way into Lua.
//! - **`.gitattributes`**, in any folder, can call a file binary (`-diff`,
//!   `binary`) or give it a diff driver, and its lines are then not counted. The
//!   comparison reads attributes from the empty tree instead ([`ATTRIBUTES`]).
//! - **`eol`, `text`, `working-tree-encoding` and `ident`** still apply when the
//!   files are collected, or a checkout with other line ends would look changed.
//!   They hide only what a commit would not hold either: line ends, the
//!   encoding, and the text git itself puts inside `$Id$`.
//! - **`filter`** makes git store something else than the file, such as an LFS
//!   pointer of three lines. A tracked file with a filter has no count.
//! - **A NUL** in a file makes git call it binary. It has no count.
//! - **`.gitignore`** hides untracked files, and that is right: they are no part
//!   of what would be committed, and build output would drown the rest. The
//!   changed `.gitignore` is itself listed, and a tracked file always is.
//! - **Submodules** are listed when they point to another commit, whatever
//!   `.gitmodules` says to ignore. What that brings is not in this repository,
//!   so there is no count. Neither has a repository inside this one that is not
//!   tracked. Uncommitted work inside a submodule cannot be committed here.
//! - **Mode changes** are listed as modified, with no lines. **Links** are listed
//!   and count as the one line git stores. They are never followed.
//! - **Renames** give both names. Without a match git gives the two files, which
//!   says more and not less.
//! - **Index flags** (`assume-unchanged`, `skip-worktree`) hide edits. No commit
//!   carries them, but a command in the worktree sets them. They are cleared in
//!   the copy. A file that a sparse checkout left out is as it was committed.
//! - **The rest of `.git`** (`info/attributes`, `info/exclude`, the config) and
//!   the user's own files like it are not in a commit and are believed. An
//!   attribute there can take a count away, never make one smaller.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::AsyncWriteExt;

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
/// The option that says where attributes come from. Since git 2.41. An older
/// git refuses it, and there is no other way to count what attributes hide.
const ATTRIBUTES: &str = "--attr-source";
/// What git exits with when it does not know an option.
const UNKNOWN_OPTION: i32 = 129;
/// The mode of a submodule.
const SUBMODULE: &[u8] = b"160000";

/// Every file that differs between where the branch left `base_branch` and
/// the files on disk: committed, staged, unstaged and untracked. Sorted by
/// path, so one change always gives one list.
pub async fn read(worktree: &str, base_branch: &str) -> Result<Vec<ChangedFile>, String> {
    let base = diff::merge_base(worktree, "HEAD", base_branch)
        .await
        .map_err(|e| format!("the change could not be compared with {base_branch}: {e}"))?;
    let index = Index::collect(worktree).await?;
    let mut files = index.compare(&base).await?;
    let untracked = ["ls-files", "--others", "--exclude-standard", "-z"];
    let untracked = index.git(&untracked, b"").await?;
    let mut paths = Vec::new();
    for path in entries(&untracked) {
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

/// A copy of the worktree's index that holds every tracked file as it is on
/// disk. Gone when dropped.
struct Index<'a> {
    worktree: &'a str,
    dir: tempfile::TempDir,
}

impl<'a> Index<'a> {
    async fn collect(worktree: &'a str) -> Result<Self, String> {
        let failed = |e: std::io::Error| format!("the change could not be read: {e}");
        let real = run(worktree, None, &["rev-parse", "--git-path", "index"], b"").await?;
        let real = Path::new(worktree).join(text(real.trim_ascii_end())?);
        let dir = tempfile::tempdir().map_err(failed)?;
        copy_index(&real, &dir.path().join("index")).map_err(failed)?;
        let index = Self { worktree, dir };
        index.clear_flags().await?;
        index.git(&["add", "-u", "--sparse"], b"").await?;
        // Nothing may be left that only the files on disk have.
        let left = [
            "diff-files",
            "--name-only",
            "-z",
            "--ignore-submodules=dirty",
        ];
        let left = index.git(&left, b"").await?;
        match entries(&left).next() {
            None => Ok(index),
            Some(path) => Err(format!(
                "git did not take in the change to {:?}",
                String::from_utf8_lossy(path)
            )),
        }
    }

    async fn clear_flags(&self) -> Result<(), String> {
        let (mut assumed, mut skipped) = (Vec::new(), Vec::new());
        // `<tag> <path>`: S is skip-worktree, and any small letter
        // assume-unchanged.
        let listed = self.git(&["ls-files", "-v", "-z"], b"").await?;
        for entry in entries(&listed) {
            let (tag, path) = (entry[0], entry.get(2..).unwrap_or_default());
            if tag.is_ascii_lowercase() {
                assumed.extend_from_slice(path);
                assumed.push(0);
            }
            if tag.eq_ignore_ascii_case(&b'S')
                && Path::new(self.worktree)
                    .join(text(path)?)
                    .symlink_metadata()
                    .is_ok()
            {
                skipped.extend_from_slice(path);
                skipped.push(0);
            }
        }
        // One at a time: given both, git heeds only the last.
        for (flag, paths) in [
            ("--no-assume-unchanged", assumed),
            ("--no-skip-worktree", skipped),
        ] {
            if !paths.is_empty() {
                let update = ["update-index", flag, "-z", "--stdin"];
                self.git(&update, &paths).await?;
            }
        }
        Ok(())
    }

    /// The tracked files that differ from `base`.
    async fn compare(&self, base: &str) -> Result<Vec<ChangedFile>, String> {
        // Its name depends on the hash the repository uses.
        let empty = self.git(&["hash-object", "-t", "tree", "--stdin"], b"");
        let empty = text(empty.await?.trim_ascii_end())?;
        let attributes = format!("{ATTRIBUTES}={empty}");
        // Every option that the repository's or the user's config could change
        // is given.
        let diff = [
            &attributes,
            "diff",
            "--cached",
            "--raw",
            "--numstat",
            "-z",
            "-M",
            "-l1000",
            "--diff-algorithm=myers",
            "--no-relative",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            base,
            "--",
        ];
        let mut files = parse_tracked(&self.git(&diff, b"").await?)?;
        let mut paths = Vec::new();
        for file in &files {
            paths.extend_from_slice(file.path.as_bytes());
            paths.push(0);
        }
        // `<path> <attribute> <value>` for each, in the same order.
        let filters = ["check-attr", "-z", "--stdin", "filter"];
        let filters = self.git(&filters, &paths).await?;
        let filters: Vec<&[u8]> = filters.split(|b| *b == 0).collect();
        let mut filters = filters.as_chunks::<3>().0.iter();
        for file in &mut files {
            match filters.next() {
                Some([path, _, value]) if *path == file.path.as_bytes() => {
                    if !matches!(*value, b"unspecified" | b"unset") {
                        (file.lines_added, file.lines_removed) = (None, None);
                    }
                }
                _ => return Err("git did not say which files have a filter".into()),
            }
        }
        Ok(files)
    }

    async fn git(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>, String> {
        run(
            self.worktree,
            Some(&self.dir.path().join("index")),
            args,
            input,
        )
        .await
    }
}

/// Git compares a file's time with the index's to tell whether its other
/// records of the file can be trusted, so the copy keeps the time.
fn copy_index(from: &Path, to: &Path) -> std::io::Result<()> {
    let changed = match std::fs::metadata(from) {
        Ok(found) => found.modified()?,
        // Nothing was ever added.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    // Read first: an index replaced since then only looks older than it is,
    // and git then looks at more files.
    std::fs::write(to, std::fs::read(from)?)?;
    File::options().write(true).open(to)?.set_modified(changed)
}

fn entries(output: &[u8]) -> impl Iterator<Item = &[u8]> {
    output.split(|b| *b == 0).filter(|entry| !entry.is_empty())
}

pub(super) async fn run(
    worktree: &str,
    index: Option<&Path>,
    args: &[&str],
    input: &[u8],
) -> Result<Vec<u8>, String> {
    let failed = |e: std::io::Error| format!("the change could not be read: {e}");
    let mut command = git_guard::command_in(worktree).await.map_err(failed)?;
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
        // The copy stands alone, and its files are looked at anew.
        command.args(["-c", "core.splitIndex=false", "-c", "core.fsmonitor=false"]);
        // Not a reason to stop: nothing is committed.
        command.args(["-c", "core.safecrlf=false"]);
    }
    command.args(args).kill_on_drop(true);
    command.stdin(Stdio::piped());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(failed)?;
    let stdin = child.stdin.take();
    // At the same time, or both could wait for the other with a full pipe.
    let write = async {
        if let Some(mut stdin) = stdin {
            // Git may end early, and then its own message says why.
            let _ = stdin.write_all(input).await;
        }
    };
    let ((), output) = tokio::join!(write, child.wait_with_output());
    let output = output.map_err(failed)?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let message = String::from_utf8_lossy(&output.stderr);
    let message = message.lines().next().unwrap_or_default();
    Err(if output.status.code() == Some(UNKNOWN_OPTION) {
        format!(
            "the change could not be read: this needs git 2.41 or newer, and the git installed \
             here said {message:?}"
        )
    } else {
        format!("the change could not be read: {message}")
    })
}

fn text(path: &[u8]) -> Result<String, String> {
    String::from_utf8(path.to_vec()).map_err(|_| {
        let shown = String::from_utf8_lossy(path);
        format!("the name of the changed file {shown:?} is not UTF-8")
    })
}

/// Read `git diff --raw --numstat -z`: first a record for each file, which
/// begins with a colon, and then the line counts of each. A submodule gets
/// none: git counts the line that names its commit.
fn parse_tracked(output: &[u8]) -> Result<Vec<ChangedFile>, String> {
    let unreadable = || "git described the change in a form that cannot be read".to_string();
    let mut fields = output.split(|b| *b == 0);
    let mut files: Vec<ChangedFile> = Vec::new();
    // Where each is in `files`, and whether its lines can be counted.
    let mut by_path: HashMap<String, (usize, bool)> = HashMap::new();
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
            let modes = field[1..].split(|b| *b == b' ').take(2);
            let countable = { modes }.all(|mode| mode != SUBMODULE);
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
            by_path.insert(path.clone(), (files.len(), countable));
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
            let (at, countable) = *by_path.get(&name).ok_or_else(unreadable)?;
            let count = |digits: &[u8]| match digits {
                b"-" => Ok(None),
                _ => std::str::from_utf8(digits)
                    .ok()
                    .and_then(|d| d.parse().ok())
                    .map(Some)
                    .ok_or_else(unreadable),
            };
            let (added, removed) = (count(added)?, count(removed)?);
            if countable {
                (files[at].lines_added, files[at].lines_removed) = (added, removed);
            }
        }
    }
    Ok(files)
}

fn read_untracked(root: &Path, paths: Vec<String>) -> Result<Vec<ChangedFile>, String> {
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
fn count_lines(path: &Path, left: &mut u64) -> std::io::Result<Option<u32>> {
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
