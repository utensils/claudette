//! What a workspace changes, as a decision plugin is told it.
//!
//! The change comes from the code under review, which may try to look smaller
//! than it is. Nothing is left out in silence: what cannot be told in full is an
//! error.
//!
//! **The promise about line counts:** a file has one only if what git stores is
//! ordinary text with lines of ordinary length: no line over [`MAX_LINE`], no
//! carriage return that does not end a line together with a line feed, nothing
//! binary. Minified and many generated files have no count either. A count is a
//! hint about size for the plugin and no proof that a change is harmless. The
//! card shows the owner which bots were chosen and why.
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
//! - **`eol`, `text` and `ident`** still apply when the files are collected, or
//!   a checkout with other line ends would look changed. They hide only what a
//!   commit would not hold either: line ends, and the text git itself puts
//!   inside `$Id$`.
//! - **`filter` and `working-tree-encoding`** make git store something else than
//!   the file: an LFS pointer of three lines, or text read in another encoding.
//!   A tracked file with either has no count.
//! - **A NUL** in a file makes git call it binary. It has no count.
//! - **`.gitignore`** hides untracked files, also from the plugin: a file the
//!   branch ignores is on disk, can be run, and is not listed. It is no part of
//!   what would be committed, and build output would drown the rest. The changed
//!   `.gitignore` is itself listed, and a tracked file always is.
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
//!
//! **Nothing is left behind.** Git has to store the content it compares. It
//! does so in a folder beside the copied index, and reads what the repository
//! already has from there ([`Git::store_apart`]).
//!
//! **The user's `PATH`, and nothing else of their shell.** A filter such as
//! git-lfs is often found only there. Other variables of a shell can point git
//! at another repository, index or config, and `git_guard` would not have seen
//! the drivers such a config names.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};

use crate::code_trust::git_guard;
use crate::diff;
use crate::plugin_runtime::decision::{ChangeStatus, ChangedFile};

/// Most changed files a plugin is given. Their tables take 6 MB of the
/// plugin's memory.
pub const MAX_FILES: usize = 10_000;
/// Most bytes read to look at the lines of the files git tracks, and again of
/// those it does not.
const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// Longest line, in bytes, of a file whose lines are counted. Code written by
/// people stays far below it. Whatever keeps git from seeing the line ends of a
/// large file leaves a longer one.
const MAX_LINE: usize = 4_096;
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
    let index = Index::collect(Git::in_worktree(worktree).await?).await?;
    let mut files = index.compare(&base).await?;
    let untracked = ["ls-files", "--others", "--exclude-standard", "-z"];
    let untracked = index.git(&untracked, b"").await?;
    let mut paths = Vec::new();
    for path in entries(&untracked) {
        paths.push(text(path)?);
    }
    check_count(files.len() + paths.len())?;
    let root = PathBuf::from(worktree);
    files.extend(blocking(move || read_untracked(&root, paths)).await??);
    files.sort_by(|a, b| (&a.path, a.status as u8).cmp(&(&b.path, b.status as u8)));
    Ok(files)
}

fn check_count(files: usize) -> Result<(), String> {
    if files > MAX_FILES {
        return Err(format!(
            "the change has {files} files, and a plugin can be given at most {MAX_FILES}"
        ));
    }
    Ok(())
}

/// Work with files, away from the threads that must not wait.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|e| format!("the change could not be read: {e}"))
}

/// A folder that goes away when dropped, also when reading is given up.
struct Scratch(Option<tempfile::TempDir>);

impl Scratch {
    fn path(&self) -> &Path {
        self.0.as_ref().expect("only drop takes it").path()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // It can hold thousands of files. If the runtime ends before it gets to
        // this, it drops the folder, which removes it as well.
        let dir = self.0.take();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn_blocking(move || drop(dir));
        }
    }
}

/// A copy of the worktree's index that holds every tracked file as it is on
/// disk. Gone when dropped.
struct Index {
    git: Git,
    dir: Scratch,
}

impl Index {
    async fn collect(mut git: Git) -> Result<Self, String> {
        let real = git.path_of("index").await?;
        let objects = git.path_of("objects").await?;
        let made = blocking(move || {
            let dir = tempfile::tempdir()?;
            std::fs::create_dir(dir.path().join("objects"))?;
            copy_index(&real, &dir.path().join("index"))?;
            Ok(Scratch(Some(dir)))
        });
        let dir = made.await?.map_err(failed)?;
        git.store_apart(&dir.path().join("objects"), &objects);
        let index = Self { git, dir };
        index.clear_flags().await?;
        index.git(&["add", "-u", "--sparse"], b"").await?;
        let mut left = index.left().await?;
        if !left.is_empty() {
            // Since 2.54, `git add -u` skips a submodule with `ignore = all`,
            // with `--force` too unless its path is given. This command has no
            // such rule, and takes no path that is not in the index already.
            let update = ["update-index", "-z", "--stdin"];
            index.git(&update, &left).await?;
            left = index.left().await?;
        }
        // Nothing may be left that only the files on disk have.
        match entries(&left).next() {
            None => Ok(index),
            Some(path) => Err(format!(
                "git did not take in the change to {:?}",
                String::from_utf8_lossy(path)
            )),
        }
    }

    /// The tracked paths whose state on disk the index does not have, each
    /// ended by a NUL.
    async fn left(&self) -> Result<Vec<u8>, String> {
        let left = [
            "diff-files",
            "--name-only",
            "-z",
            "--ignore-submodules=dirty",
        ];
        self.git(&left, b"").await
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
            if tag.eq_ignore_ascii_case(&b'S') {
                skipped.push(text(path)?);
            }
        }
        if !skipped.is_empty() {
            let root = PathBuf::from(&self.git.worktree);
            let on_disk = move |path: &String| root.join(path).symlink_metadata().is_ok();
            skipped = blocking(move || skipped.into_iter().filter(on_disk).collect()).await?;
        }
        let skipped = skipped.iter().flat_map(|path| [path.as_bytes(), b"\0"]);
        let skipped = skipped.collect::<Vec<_>>().concat();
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
        let stored = self.git(&["write-tree", "--missing-ok"], b"").await?;
        let stored = text(stored.trim_ascii_end())?;
        // Every option that the repository's or the user's config could change
        // is given.
        let diff = [
            &attributes,
            "diff",
            "--raw",
            "--no-abbrev",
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
            &stored,
            "--",
        ];
        // Not with an index: git would read a file on disk instead of what it
        // stores when the index says that the two are the same.
        let none = self.dir.path().join("none");
        let diff = self.git.run(Some(&none), &diff, b"").await?;
        let mut tracked = parse_tracked(&diff)?;
        // Before the content of each is looked at.
        check_count(tracked.len())?;
        self.drop_converted(&mut tracked).await?;
        self.drop_unordinary(&mut tracked).await?;
        Ok(tracked.into_iter().map(|t| t.file).collect())
    }

    /// Take the count from files that git stores in another form.
    async fn drop_converted(&self, tracked: &mut [Tracked]) -> Result<(), String> {
        const CONVERT: [&str; 2] = ["filter", "working-tree-encoding"];
        let mut paths = Vec::new();
        for Tracked { file, .. } in &*tracked {
            paths.extend_from_slice(file.path.as_bytes());
            paths.push(0);
        }
        // `<path> <attribute> <value>` for each path and attribute, in order.
        let mut check = vec!["check-attr", "-z", "--stdin"];
        check.extend(CONVERT);
        let answers = self.git(&check, &paths).await?;
        let answers: Vec<&[u8]> = answers.split(|b| *b == 0).collect();
        let mut answers = answers.as_chunks::<3>().0.iter();
        for Tracked { file, .. } in tracked {
            for attribute in CONVERT {
                match answers.next() {
                    Some([path, name, value])
                        if *path == file.path.as_bytes() && *name == attribute.as_bytes() =>
                    {
                        if !matches!(*value, b"unspecified" | b"unset") {
                            uncount(file);
                        }
                    }
                    _ => return Err("git did not say which files it converts".into()),
                }
            }
        }
        Ok(())
    }

    /// Take the count from files whose stored new content is not ordinary text.
    async fn drop_unordinary(&self, tracked: &mut [Tracked]) -> Result<(), String> {
        let counted = |t: &&mut Tracked| {
            t.file.status != ChangeStatus::Deleted
                // The same content under another name or mode.
                && !matches!((t.file.lines_added, t.file.lines_removed), (None, _) | (Some(0), Some(0)))
        };
        let mut tracked: Vec<&mut Tracked> = tracked.iter_mut().filter(counted).collect();
        if tracked.is_empty() {
            return Ok(());
        }
        let mut wanted = Vec::new();
        for t in &tracked {
            wanted.extend_from_slice(&t.blob);
            wanted.push(b'\n');
        }
        let index = self.dir.path().join("index");
        let args = ["cat-file", "--batch"];
        let mut child = self.git.start(Some(&index), &args, Stdio::null()).await?;
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        let read = async {
            let mut output = BufReader::new(stdout.ok_or("git has no output")?);
            let mut left = MAX_BYTES;
            for t in &mut tracked {
                // `<hash> blob <size>`, the content, and a line feed.
                let mut header = String::new();
                output.read_line(&mut header).await.map_err(failed)?;
                let size = header.trim_end().rsplit_once(" blob ");
                let size = size.and_then(|(_, size)| size.parse::<u64>().ok());
                let path = &t.file.path;
                let size = size.ok_or_else(|| format!("git could not read the new {path:?}"))?;
                left = left
                    .checked_sub(size)
                    .ok_or_else(|| too_much("changed files"))?;
                let mut lines = Lines::default();
                let mut content = (&mut output).take(size);
                loop {
                    let bytes = content.fill_buf().await.map_err(failed)?;
                    if bytes.is_empty() {
                        break;
                    }
                    lines.add(bytes);
                    let read = bytes.len();
                    content.consume(read);
                }
                if content.limit() > 0 || output.read_u8().await.map_err(failed)? != b'\n' {
                    return Err(format!("git could not read the new {path:?}"));
                }
                if lines.count().is_none() {
                    uncount(&mut t.file);
                }
            }
            Ok(())
        };
        // When reading ends early, so does writing.
        let write = async {
            feed(stdin, &wanted).await;
            Ok(())
        };
        tokio::try_join!(write, read).map(drop)
    }

    async fn git(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>, String> {
        let index = self.dir.path().join("index");
        self.git.run(Some(&index), args, input).await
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

/// A tracked file, and the hash of its new content.
struct Tracked {
    file: ChangedFile,
    blob: Vec<u8>,
}

fn uncount(file: &mut ChangedFile) {
    (file.lines_added, file.lines_removed) = (None, None);
}

fn too_much(what: &str) -> String {
    let limit = MAX_BYTES / (1024 * 1024);
    format!("the {what} are larger than {limit} MB together")
}

fn failed(error: std::io::Error) -> String {
    format!("the change could not be read: {error}")
}

/// How git is run here.
pub(super) struct Git {
    worktree: String,
    vars: Vec<(&'static str, OsString)>,
    config: Vec<OsString>,
}

impl Git {
    pub(super) async fn in_worktree(worktree: &str) -> Result<Self, String> {
        // Just after the start of the app it may not be known yet.
        crate::env::wait_for_shell_env_probe().await;
        let path = blocking(|| absolute_only(&crate::env::enriched_path())).await?;
        Ok(Self {
            worktree: worktree.into(),
            vars: path.map(|path| ("PATH", path)).into_iter().collect(),
            config: Vec::new(),
        })
    }

    /// Where git keeps `name`, which linked worktrees may share.
    async fn path_of(&self, name: &str) -> Result<PathBuf, String> {
        let path = ["rev-parse", "--git-path", name];
        let path = self.run(None, &path, b"").await?;
        let path = text(path.trim_ascii_end())?;
        Ok(Path::new(&self.worktree).join(path))
    }

    /// From here on, write new objects to the folder `to`, and read those in
    /// `from` too. Git follows the alternates that `from` has itself.
    fn store_apart(&mut self, to: &Path, from: &Path) {
        const ALTERNATES: &str = "GIT_ALTERNATE_OBJECT_DIRECTORIES";
        // In quotes, a path may hold what separates it from the next.
        let from = from.to_string_lossy();
        let from = from.replace('\\', "\\\\").replace('"', "\\\"");
        let mut alternates = OsString::from(format!("\"{from}\""));
        if let Some(more) = std::env::var_os(ALTERNATES) {
            alternates.push(if cfg!(windows) { ";" } else { ":" });
            alternates.push(more);
        }
        self.vars.push(("GIT_OBJECT_DIRECTORY", to.into()));
        self.vars.push((ALTERNATES, alternates));
        // git-lfs keeps a copy of each file it is given, in a place of its own.
        let mut storage = OsString::from("lfs.storage=");
        storage.push(to.with_file_name("lfs"));
        self.config = vec!["-c".into(), storage];
    }

    async fn start(
        &self,
        index: Option<&Path>,
        args: &[&str],
        stderr: Stdio,
    ) -> Result<Child, String> {
        let command = git_guard::command_in(&self.worktree).await;
        let mut command = command.map_err(failed)?;
        command.envs(self.vars.iter().map(|(name, value)| (name, value)));
        command.args(&self.config);
        if let Some(index) = index {
            command.env("GIT_INDEX_FILE", index);
            // The copy stands alone, and its files are looked at anew.
            command.args(["-c", "core.splitIndex=false", "-c", "core.fsmonitor=false"]);
            // Not a reason to stop: nothing is committed.
            command.args(["-c", "core.safecrlf=false"]);
        }
        command.args(args).kill_on_drop(true);
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped()).stderr(stderr);
        command.spawn().map_err(failed)
    }

    pub(super) async fn run(
        &self,
        index: Option<&Path>,
        args: &[&str],
        input: &[u8],
    ) -> Result<Vec<u8>, String> {
        let mut child = self.start(index, args, Stdio::piped()).await?;
        let stdin = child.stdin.take();
        // At the same time, or both could wait for the other with a full pipe.
        let ((), output) = tokio::join!(feed(stdin, input), child.wait_with_output());
        let output = output.map_err(failed)?;
        if output.status.success() {
            return Ok(output.stdout);
        }
        let message = String::from_utf8_lossy(&output.stderr);
        let message = message.lines().next().unwrap_or_default();
        Err(if output.status.code() == Some(UNKNOWN_OPTION) {
            format!(
                "the change could not be read: this needs git 2.41 or newer, and the git \
                 installed here said {message:?}"
            )
        } else {
            format!("the change could not be read: {message}")
        })
    }
}

/// `path` without relative entries. Git runs in the worktree, so one of those
/// would let the code under review bring its own `git-lfs`.
fn absolute_only(path: &OsStr) -> Option<OsString> {
    let entries = std::env::split_paths(path).filter(|dir| dir.is_absolute());
    std::env::join_paths(entries).ok()
}

async fn feed(stdin: Option<ChildStdin>, input: &[u8]) {
    if let Some(mut stdin) = stdin {
        // Git may end early, and then its own message says why.
        let _ = stdin.write_all(input).await;
    }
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
fn parse_tracked(output: &[u8]) -> Result<Vec<Tracked>, String> {
    let unreadable = || "git described the change in a form that cannot be read".to_string();
    let mut fields = output.split(|b| *b == 0);
    let mut files: Vec<Tracked> = Vec::new();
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
            let blob = field.split(|b| *b == b' ').nth(3);
            let blob = blob.ok_or_else(unreadable)?.to_vec();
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
            let file = ChangedFile {
                path,
                status,
                previous_path,
                lines_added: None,
                lines_removed: None,
            };
            files.push(Tracked { file, blob });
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
                let file = &mut files[at].file;
                (file.lines_added, file.lines_removed) = (added, removed);
            }
        }
    }
    Ok(files)
}

fn read_untracked(root: &Path, paths: Vec<String>) -> Result<Vec<ChangedFile>, String> {
    let mut left = MAX_BYTES;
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

/// The lines of a file, read piece by piece.
#[derive(Default)]
struct Lines {
    ended: u32,
    /// Bytes in the line that has not ended.
    open: usize,
    size: usize,
    /// The last byte was a carriage return.
    returned: bool,
    /// Something in it is not ordinary text. See the module's promise.
    unordinary: bool,
}

impl Lines {
    fn add(&mut self, bytes: &[u8]) {
        let probe = BINARY_PROBE.saturating_sub(self.size).min(bytes.len());
        self.unordinary |= bytes[..probe].contains(&0);
        self.size = self.size.saturating_add(bytes.len());
        for byte in bytes {
            if self.unordinary {
                return;
            }
            if *byte == b'\n' {
                self.ended = self.ended.saturating_add(1);
                self.open = 0;
            } else {
                self.open += 1;
                self.unordinary = self.returned || self.open > MAX_LINE;
            }
            self.returned = *byte == b'\r';
        }
    }

    /// The lines git counts. A last line without an end counts too.
    fn count(&self) -> Option<u32> {
        let ordinary = !self.unordinary && !self.returned;
        ordinary.then(|| self.ended.saturating_add(u32::from(self.open > 0)))
    }
}

/// The lines git would count if the file were added. `None` when it is not
/// ordinary text, and for a repository inside this one. Spends `left`.
fn count_lines(path: &Path, left: &mut u64) -> std::io::Result<Option<u32>> {
    let kind = std::fs::symlink_metadata(path)?.file_type();
    if kind.is_symlink() {
        // Git stores where it points to, as one line. Never followed.
        return Ok(Some(1));
    }
    if !kind.is_file() {
        return Ok(None);
    }
    let mut file = Read::take(File::open(path)?, *left + 1);
    let mut buffer = vec![0; 64 * 1024];
    let mut lines = Lines::default();
    while !lines.unordinary {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        *left = left
            .checked_sub(read as u64)
            .ok_or_else(|| std::io::Error::other(too_much("files git does not track")))?;
        lines.add(&buffer[..read]);
    }
    Ok(lines.count())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Git cannot be started here, so an answer means that it was not needed.
    #[tokio::test]
    async fn git_is_not_asked_about_lines_when_no_file_has_any() {
        let dir = tempfile::tempdir().unwrap();
        super::super::tests::git(dir.path(), &["init"]);
        crate::code_trust::write_marker(dir.path()).unwrap();
        std::fs::write(dir.path().join(".git/config"), "[broken").unwrap();
        let git = Git::in_worktree(dir.path().to_str().unwrap());
        let index = Index {
            git: git.await.unwrap(),
            dir: Scratch(Some(tempfile::tempdir().unwrap())),
        };
        let tracked = |status, lines| Tracked {
            file: ChangedFile {
                path: "a".into(),
                status,
                previous_path: None,
                lines_added: lines,
                lines_removed: lines,
            },
            blob: b"0".into(),
        };
        let mut none = [
            tracked(ChangeStatus::Deleted, Some(3)),
            tracked(ChangeStatus::Modified, None),
        ];
        assert_eq!(index.drop_unordinary(&mut none).await, Ok(()));
        let mut one = [tracked(ChangeStatus::Modified, Some(3))];
        index.drop_unordinary(&mut one).await.unwrap_err();
    }
}
