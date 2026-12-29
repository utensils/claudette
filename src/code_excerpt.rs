//! Code excerpts for the `code` rich block: lines of a workspace file at a
//! commit, whether those lines differ at HEAD, and optionally their diff
//! against an earlier commit.
//!
//! Every input is checked before it reaches git:
//! - the path is workspace-relative (no absolute path, `~`, drive prefix,
//!   NUL or `..` segment), normalized the way the block schema's check
//!   normalizes it;
//! - a commit is 7 to 40 hex digits, so no flag, ref name or range syntax
//!   reaches the argv. It is resolved through `git rev-parse --disambiguate`
//!   (object ids only, never refs) and confirmed with
//!   `git rev-parse --verify <sha>^{commit}`.
//!
//! Content is read from git objects only, never the working tree, and a
//! symlink or submodule entry is refused, so a path cannot follow a link out
//! of the worktree. Every git spawn drops `GIT_DIR`-style overrides from the
//! user's environment and sets `GIT_NO_LAZY_FETCH`, so a read never touches
//! another repository or the network.

use std::fmt;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

use crate::git::{self, GitError};
use crate::model::code_excerpt::{
    CodeExcerpt, ExcerptDiff, ExcerptDiffKind, ExcerptDiffLine, ExcerptLine,
};

/// Most lines one excerpt may span.
pub const MAX_EXCERPT_LINES: u32 = 200;

const MIN_COMMIT_HEX: usize = 7;
const MAX_COMMIT_HEX: usize = 40;

/// Past this many objects sharing a prefix, the prefix is reported as
/// ambiguous without checking each object's type.
const MAX_DISAMBIGUATION_CANDIDATES: usize = 32;

/// Upper bound on Myers time; past it `similar` returns a coarser but still
/// correct diff.
const DIFF_DEADLINE: Duration = Duration::from_secs(1);

/// What to read. `commit` and `diff_from` are 7 to 40 hex digits; an absent
/// `commit` means HEAD. `from` and `to` are 1-based and inclusive.
#[derive(Debug, Clone, Copy)]
pub struct CodeExcerptRequest<'a> {
    pub relative_path: &'a str,
    pub commit: Option<&'a str>,
    pub from: u32,
    pub to: u32,
    pub diff_from: Option<&'a str>,
}

/// Why an excerpt could not be read. Every variant but [`Self::Git`]
/// displays as `CODE_EXCERPT_<KIND>: <detail>` so callers across IPC can
/// branch on the prefix; `Git` keeps the underlying [`GitError`] text (which
/// preserves the missing-CLI sentinel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeExcerptError {
    InvalidPath(String),
    InvalidCommit(String),
    InvalidRange(String),
    UnknownCommit(String),
    AmbiguousCommit(String),
    /// The path at the commit is binary, over 1 MiB, a symlink, a submodule
    /// or a directory.
    NotText(String),
    Git(String),
}

impl CodeExcerptError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidPath(_) => "CODE_EXCERPT_INVALID_PATH",
            Self::InvalidCommit(_) => "CODE_EXCERPT_INVALID_COMMIT",
            Self::InvalidRange(_) => "CODE_EXCERPT_INVALID_RANGE",
            Self::UnknownCommit(_) => "CODE_EXCERPT_UNKNOWN_COMMIT",
            Self::AmbiguousCommit(_) => "CODE_EXCERPT_AMBIGUOUS_COMMIT",
            Self::NotText(_) => "CODE_EXCERPT_NOT_TEXT",
            Self::Git(_) => "CODE_EXCERPT_GIT",
        }
    }
}

impl fmt::Display for CodeExcerptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Git(msg) => write!(f, "{msg}"),
            Self::InvalidPath(d)
            | Self::InvalidCommit(d)
            | Self::InvalidRange(d)
            | Self::UnknownCommit(d)
            | Self::AmbiguousCommit(d)
            | Self::NotText(d) => write!(f, "{}: {d}", self.code()),
        }
    }
}

impl std::error::Error for CodeExcerptError {}

impl From<GitError> for CodeExcerptError {
    fn from(e: GitError) -> Self {
        Self::Git(e.to_string())
    }
}

/// Read lines `from..=to` of `relative_path` at `commit` (HEAD when absent).
///
/// - A range that runs past the end of the file is clamped; one that starts
///   past it returns no lines. `total_lines` says how long the file is.
/// - A file missing at the commit returns `exists_at_commit = false` and no
///   lines; it is not an error.
/// - `changed_at_head` follows the lines, not their numbers: lines inserted
///   or removed above the range leave it `false`. `head_lines` carries the
///   range as it is at HEAD, numbered as at HEAD, when it changed. A file
///   that exists on one side only counts as changed.
/// - Lines that differ only in line ending (CRLF vs LF) compare equal, so a
///   line-ending change alone reports unchanged.
/// - `head_lines` holds at most [`MAX_EXCERPT_LINES`] lines, and `diff.lines`
///   at most that many lines from each side, however large the change.
/// - `diff_from` adds the diff from that commit to `commit`, limited to the
///   same range.
pub async fn read_code_excerpt(
    worktree_path: &str,
    req: &CodeExcerptRequest<'_>,
) -> Result<CodeExcerpt, CodeExcerptError> {
    let path = normalize_relative_path(req.relative_path)?;
    let path = path.as_str();
    validate_range(req.from, req.to)?;
    let commit_hex = req.commit.map(validate_commit_hex).transpose()?;
    let diff_from_hex = req.diff_from.map(validate_commit_hex).transpose()?;

    let head_commit = git_ok(worktree_path, &["rev-parse", "--verify", "HEAD^{commit}"])
        .await?
        .trim()
        .to_string();
    let commit = match commit_hex {
        Some(hex) => resolve_commit(worktree_path, &hex).await?,
        None => head_commit.clone(),
    };
    let diff_from = match diff_from_hex {
        Some(hex) => Some(resolve_commit(worktree_path, &hex).await?),
        None => None,
    };

    let at_commit = match read_side(worktree_path, path, &commit).await? {
        Side::NotText(why) => {
            return Err(CodeExcerptError::NotText(format!(
                "{path} is {why} at {commit}"
            )));
        }
        Side::Missing => None,
        Side::Text(text) => Some(text),
    };
    let commit_lines: Vec<&str> = at_commit.as_deref().map(split_lines).unwrap_or_default();
    let total_lines = count(commit_lines.len());
    let window_to = req.to.min(total_lines);
    let lines = slice(&commit_lines, req.from, window_to);

    let (changed_at_head, head_lines, exists_at_head) = if commit == head_commit {
        (false, None, at_commit.is_some())
    } else {
        let at_head = read_side(worktree_path, path, &head_commit).await?;
        let exists_at_head = !matches!(at_head, Side::Missing);
        match (&at_commit, at_head) {
            (None, Side::Missing) => (false, None, false),
            (None, Side::Text(head)) => {
                let head_lines = split_lines(&head);
                let to = req.to.min(count(head_lines.len()));
                (true, Some(slice(&head_lines, req.from, to)), true)
            }
            (None, Side::NotText(_)) | (Some(_), Side::Missing | Side::NotText(_)) => {
                (true, Some(Vec::new()), exists_at_head)
            }
            (Some(_), Side::Text(head)) => {
                let head_lines = split_lines(&head);
                let rows = diff_rows(&commit_lines, &head_lines);
                let window = window(&rows, RangeSide::Old, req.from, window_to);
                let changed = window.iter().any(|r| r.kind != ExcerptDiffKind::Context);
                let head_lines = changed.then(|| {
                    window
                        .iter()
                        .filter_map(|r| r.new.map(|n| line(&head_lines, n)))
                        .take(MAX_EXCERPT_LINES as usize)
                        .collect()
                });
                (changed, head_lines, true)
            }
        }
    };

    let diff = match diff_from {
        Some(from_sha) => {
            let old = match read_side(worktree_path, path, &from_sha).await? {
                Side::NotText(why) => {
                    return Err(CodeExcerptError::NotText(format!(
                        "{path} is {why} at {from_sha}"
                    )));
                }
                Side::Missing => None,
                Side::Text(text) => Some(text),
            };
            let old_lines: Vec<&str> = old.as_deref().map(split_lines).unwrap_or_default();
            let rows = diff_rows(&old_lines, &commit_lines);
            let lines = window(&rows, RangeSide::New, req.from, window_to)
                .into_iter()
                .map(|r| ExcerptDiffLine {
                    kind: r.kind,
                    old_n: r.old,
                    new_n: r.new,
                    text: match r.new {
                        Some(n) => commit_lines[n as usize - 1].to_string(),
                        None => old_lines[r.old.unwrap_or(1) as usize - 1].to_string(),
                    },
                })
                .collect();
            Some(ExcerptDiff {
                from: from_sha,
                lines,
            })
        }
        None => None,
    };

    Ok(CodeExcerpt {
        commit,
        head_commit,
        lines,
        total_lines,
        changed_at_head,
        head_lines,
        exists_at_commit: at_commit.is_some(),
        exists_at_head,
        diff,
    })
}

/// Apply the workspace-relative path rules of the frontend's
/// `sourcePathProblem` and return the path git should see. Like that check,
/// it trims and treats `\` as `/`, then refuses an empty path, NUL, an
/// absolute, home or drive-prefixed path, and any `..` segment. Empty and
/// `.` segments are dropped, so `./src//a.rs` reads `src/a.rs`.
fn normalize_relative_path(path: &str) -> Result<String, CodeExcerptError> {
    let bad = |why: &str| Err(CodeExcerptError::InvalidPath(format!("{path:?} {why}")));
    let normalized = path.trim().replace('\\', "/");
    if normalized.contains('\0') {
        return bad("contains a NUL byte");
    }
    let bytes = normalized.as_bytes();
    if normalized.starts_with('/')
        || normalized.starts_with('~')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    {
        return bad("is absolute; use a path relative to the workspace");
    }
    let mut segments = Vec::new();
    for segment in normalized.split('/') {
        match segment {
            "" | "." => {}
            ".." => return bad("leaves the workspace (\"..\")"),
            s => segments.push(s),
        }
    }
    if segments.is_empty() {
        return bad("is empty");
    }
    Ok(segments.join("/"))
}

fn validate_range(from: u32, to: u32) -> Result<(), CodeExcerptError> {
    if from == 0 || to < from {
        return Err(CodeExcerptError::InvalidRange(format!(
            "lines [{from}, {to}] must be 1-based with from <= to"
        )));
    }
    if to - from >= MAX_EXCERPT_LINES {
        return Err(CodeExcerptError::InvalidRange(format!(
            "lines [{from}, {to}] span more than {MAX_EXCERPT_LINES} lines"
        )));
    }
    Ok(())
}

/// 7 to 40 hex digits, lowercased. Anything else (`HEAD`, a branch name, a
/// flag, `a..b`) is refused before git sees it.
fn validate_commit_hex(commit: &str) -> Result<String, CodeExcerptError> {
    if (MIN_COMMIT_HEX..=MAX_COMMIT_HEX).contains(&commit.len())
        && commit.bytes().all(|b| b.is_ascii_hexdigit())
    {
        Ok(commit.to_ascii_lowercase())
    } else {
        Err(CodeExcerptError::InvalidCommit(format!(
            "{commit:?} is not 7 to 40 hex digits"
        )))
    }
}

/// Resolve validated hex to the one commit it names. `--disambiguate` lists
/// objects by id only, so a branch or tag that happens to be named like the
/// hex is never consulted (plain `rev-parse --verify` would prefer it).
async fn resolve_commit(worktree_path: &str, hex: &str) -> Result<String, CodeExcerptError> {
    let listed = git_ok(
        worktree_path,
        &["rev-parse", &format!("--disambiguate={hex}")],
    )
    .await?;
    let candidates: Vec<&str> = listed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if candidates.len() > MAX_DISAMBIGUATION_CANDIDATES {
        return Err(CodeExcerptError::AmbiguousCommit(format!(
            "{hex} matches {} objects",
            candidates.len()
        )));
    }
    let mut commits = Vec::new();
    for candidate in candidates {
        let out = git_output(
            worktree_path,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{candidate}^{{commit}}"),
            ],
        )
        .await?;
        // The peeled id must be the candidate itself: a tag object whose id
        // matches the prefix peels to a different commit and does not count.
        if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == candidate {
            commits.push(candidate.to_string());
        }
    }
    match commits.len() {
        0 => Err(CodeExcerptError::UnknownCommit(format!(
            "no commit matches {hex}"
        ))),
        1 => Ok(commits.remove(0)),
        n => Err(CodeExcerptError::AmbiguousCommit(format!(
            "{hex} matches {n} commits"
        ))),
    }
}

enum Side {
    Missing,
    Text(String),
    NotText(&'static str),
}

/// The file at `sha` (a resolved 40-hex id). Only regular files are read; a
/// symlink, submodule or directory entry is reported as not text.
async fn read_side(worktree_path: &str, path: &str, sha: &str) -> Result<Side, CodeExcerptError> {
    let out = git_output(
        worktree_path,
        &["ls-tree", "-z", "-l", "--full-tree", sha, "--", path],
    )
    .await?;
    if !out.status.success() {
        return Err(CodeExcerptError::Git(stderr_of(&out)));
    }
    // `<mode> SP <type> SP <id> SP+ <size> TAB <path>` per NUL-terminated
    // entry (size is `-` for trees and submodules). Match the path exactly:
    // a path through a symlinked directory has no entry.
    let entry = out
        .stdout
        .split(|b| *b == 0)
        .filter_map(|entry| {
            let entry = std::str::from_utf8(entry).ok()?;
            let (meta, entry_path) = entry.split_once('\t')?;
            if entry_path != path {
                return None;
            }
            let mut fields = meta.split_whitespace();
            let mode = fields.next()?.to_string();
            let _kind = fields.next()?;
            let id = fields.next()?.to_string();
            let size = fields.next()?.parse::<u64>().ok();
            Some((mode, id, size))
        })
        .next();
    let Some((mode, id, size)) = entry else {
        return Ok(Side::Missing);
    };
    match mode.as_str() {
        "100644" | "100755" => {}
        "120000" => return Ok(Side::NotText("a symlink")),
        "160000" => return Ok(Side::NotText("a submodule")),
        _ => return Ok(Side::NotText("a directory")),
    }
    if size.is_none_or(|size| size > git::MAX_BLOB_AT_REVISION_BYTES) {
        return Ok(Side::NotText("binary or larger than 1 MiB"));
    }
    let out = git_output(worktree_path, &["cat-file", "blob", &id]).await?;
    if !out.status.success() {
        return Err(CodeExcerptError::Git(stderr_of(&out)));
    }
    let raw = out.stdout;
    if raw[..raw.len().min(8192)].contains(&0) {
        return Ok(Side::NotText("binary or larger than 1 MiB"));
    }
    Ok(Side::Text(String::from_utf8_lossy(&raw).into_owned()))
}

async fn git_output(
    worktree_path: &str,
    args: &[&str],
) -> Result<std::process::Output, CodeExcerptError> {
    let mut cmd = crate::code_trust::git_guard::command_in(worktree_path)
        .await
        .map_err(GitError::from_spawn_io)?;
    crate::env::enriched_env().apply(&mut cmd);
    // A value exported in the user's shell must not point git at another
    // repository or object store: reads stay in this worktree's repo.
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
    ] {
        cmd.env_remove(var);
    }
    // Never reach the network: a partial clone must not fetch a missing
    // object from its promisor remote (git 2.44+; older git ignores it).
    // Stable English messages and literal paths, whatever the user exports.
    cmd.env("GIT_NO_LAZY_FETCH", "1")
        .env("LC_ALL", "C")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .args(args);
    cmd.output()
        .await
        .map_err(|e| GitError::from_spawn_io(e).into())
}

async fn git_ok(worktree_path: &str, args: &[&str]) -> Result<String, CodeExcerptError> {
    let out = git_output(worktree_path, args).await?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(CodeExcerptError::Git(stderr_of(&out)))
    }
}

fn stderr_of(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).trim().to_string()
}

fn split_lines(text: &str) -> Vec<&str> {
    text.lines().collect()
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn line(lines: &[&str], n: u32) -> ExcerptLine {
    ExcerptLine {
        n,
        text: lines[n as usize - 1].to_string(),
    }
}

/// Lines `from..=to` (1-based); empty when `from > to`.
fn slice(lines: &[&str], from: u32, to: u32) -> Vec<ExcerptLine> {
    (from..=to).map(|n| line(lines, n)).collect()
}

/// Where a row with no line number on one side sits on that side.
#[derive(Debug, Clone, Copy)]
enum Anchor {
    /// An equal line: numbered on both sides.
    None,
    /// A pure insert or delete, between lines `pos` and `pos + 1`.
    Between(u32),
    /// Line `offset` (0-based) of one side of a replacement of lines
    /// `lo..=hi` on the other side.
    Replacing { lo: u32, hi: u32, offset: u32 },
}

#[derive(Debug, Clone, Copy)]
struct Row {
    kind: ExcerptDiffKind,
    old: Option<u32>,
    new: Option<u32>,
    anchor: Anchor,
}

/// The line diff from `old` to `new`, one row per line, 1-based numbers.
fn diff_rows(old: &[&str], new: &[&str]) -> Vec<Row> {
    let ops = capture_diff_slices_deadline(
        Algorithm::Myers,
        old,
        new,
        Some(Instant::now() + DIFF_DEADLINE),
    );
    let n = |i: usize| count(i + 1);
    let mut rows = Vec::new();
    for op in ops {
        match op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => rows.extend((0..len).map(|i| Row {
                kind: ExcerptDiffKind::Context,
                old: Some(n(old_index + i)),
                new: Some(n(new_index + i)),
                anchor: Anchor::None,
            })),
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => rows.extend((0..old_len).map(|i| Row {
                kind: ExcerptDiffKind::Remove,
                old: Some(n(old_index + i)),
                new: None,
                anchor: Anchor::Between(count(new_index)),
            })),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => rows.extend((0..new_len).map(|i| Row {
                kind: ExcerptDiffKind::Add,
                old: None,
                new: Some(n(new_index + i)),
                anchor: Anchor::Between(count(old_index)),
            })),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let (new_lo, new_hi) = (n(new_index), count(new_index + new_len));
                let (old_lo, old_hi) = (n(old_index), count(old_index + old_len));
                rows.extend((0..old_len).map(|i| Row {
                    kind: ExcerptDiffKind::Remove,
                    old: Some(n(old_index + i)),
                    new: None,
                    anchor: Anchor::Replacing {
                        lo: new_lo,
                        hi: new_hi,
                        offset: count(i),
                    },
                }));
                rows.extend((0..new_len).map(|i| Row {
                    kind: ExcerptDiffKind::Add,
                    old: None,
                    new: Some(n(new_index + i)),
                    anchor: Anchor::Replacing {
                        lo: old_lo,
                        hi: old_hi,
                        offset: count(i),
                    },
                }));
            }
        }
    }
    rows
}

#[derive(Debug, Clone, Copy)]
enum RangeSide {
    Old,
    New,
}

/// The rows that belong to lines `from..=to` on `side`:
/// - rows numbered inside the range;
/// - inserts or deletes strictly between two lines of the range;
/// - lines of a replacement aligned with a cited line (same offset from the
///   replacement's start), plus the surplus lines of the longer side when the
///   range covers the replacement's last line.
///
/// Rows not numbered on `side` stop at [`MAX_EXCERPT_LINES`], so a
/// whole-file rewrite or a large insert cannot grow the output past the cap.
fn window(rows: &[Row], side: RangeSide, from: u32, to: u32) -> Vec<Row> {
    let in_range = |n: u32| (from..=to).contains(&n);
    let mut unnumbered = 0u32;
    rows.iter()
        .filter(|row| {
            let numbered = match side {
                RangeSide::Old => row.old,
                RangeSide::New => row.new,
            };
            let keep = match (numbered, row.anchor) {
                (Some(n), _) => return in_range(n),
                (None, Anchor::Between(pos)) => from <= pos && pos < to,
                (None, Anchor::Replacing { lo, hi, offset }) => match lo.checked_add(offset) {
                    Some(aligned) if aligned <= hi => in_range(aligned),
                    _ => in_range(hi),
                },
                (None, Anchor::None) => false,
            };
            if keep && unnumbered < MAX_EXCERPT_LINES {
                unnumbered += 1;
                true
            } else {
                false
            }
        })
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use tempfile::tempdir;

    const AUTHOR_ENV: [(&str, &str); 6] = [
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@t"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@t"),
        ("GIT_AUTHOR_DATE", "1700000000 +0000"),
        ("GIT_COMMITTER_DATE", "1700000000 +0000"),
    ];

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = crate::process::std_command("git")
            .current_dir(dir)
            .envs(AUTHOR_ENV)
            .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn init(dir: &Path) {
        git(dir, &["init", "-q", "-b", "main", "--object-format=sha1"]);
    }

    /// Write `content` to `path` and commit it; returns the new HEAD.
    fn commit_file(dir: &Path, path: &str, content: &str) -> String {
        let full = dir.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", &format!("write {path}")]);
        git(dir, &["rev-parse", "HEAD"])
    }

    fn numbered(from: u32, to: u32) -> String {
        (from..=to).map(|i| format!("line {i}\n")).collect()
    }

    fn req<'a>(
        path: &'a str,
        commit: Option<&'a str>,
        from: u32,
        to: u32,
    ) -> CodeExcerptRequest<'a> {
        CodeExcerptRequest {
            relative_path: path,
            commit,
            from,
            to,
            diff_from: None,
        }
    }

    async fn read(dir: &Path, r: CodeExcerptRequest<'_>) -> Result<CodeExcerpt, CodeExcerptError> {
        read_code_excerpt(dir.to_str().unwrap(), &r).await
    }

    fn texts(lines: &[ExcerptLine]) -> Vec<(u32, &str)> {
        lines.iter().map(|l| (l.n, l.text.as_str())).collect()
    }

    #[tokio::test]
    async fn full_sha_reads_the_range_at_that_commit() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        let first = commit_file(tmp.path(), "src/a.rs", &numbered(1, 10));
        commit_file(tmp.path(), "src/a.rs", "rewritten\n");

        let ex = read(tmp.path(), req("src/a.rs", Some(&first), 3, 4))
            .await
            .unwrap();
        assert_eq!(ex.commit, first);
        assert_eq!(texts(&ex.lines), vec![(3, "line 3"), (4, "line 4")]);
        assert_eq!(ex.total_lines, 10);
        assert!(ex.exists_at_commit && ex.exists_at_head);
    }

    #[tokio::test]
    async fn short_sha_resolves_to_the_full_commit() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        let sha = commit_file(tmp.path(), "a.txt", &numbered(1, 3));

        let ex = read(
            tmp.path(),
            req("a.txt", Some(&sha[..7].to_uppercase()), 1, 1),
        )
        .await
        .unwrap();
        assert_eq!(ex.commit, sha);
    }

    #[tokio::test]
    async fn absent_commit_reads_head() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        commit_file(tmp.path(), "a.txt", &numbered(1, 3));
        let head = commit_file(tmp.path(), "a.txt", &numbered(1, 5));

        let ex = read(tmp.path(), req("a.txt", None, 5, 5)).await.unwrap();
        assert_eq!(ex.commit, head);
        assert_eq!(ex.head_commit, head);
        assert_eq!(texts(&ex.lines), vec![(5, "line 5")]);
        assert!(!ex.changed_at_head);
        assert_eq!(ex.head_lines, None);
    }

    #[tokio::test]
    async fn ambiguous_short_hash_is_a_typed_error() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        commit_file(tmp.path(), "a.txt", "x\n");
        // With the pinned author, committer and dates in AUTHOR_ENV, these two
        // parentless commits of the empty tree share the prefix 66a50de
        // (found offline by hashing candidate messages).
        // Git knows the empty tree without it being written.
        let empty_tree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
        let a = git(
            tmp.path(),
            &["commit-tree", "--no-gpg-sign", empty_tree, "-m", "m3725"],
        );
        let b = git(
            tmp.path(),
            &["commit-tree", "--no-gpg-sign", empty_tree, "-m", "m36315"],
        );
        assert_eq!(
            &a[..7],
            "66a50de",
            "precondition: fixture commit ids changed"
        );
        assert_eq!(
            &b[..7],
            "66a50de",
            "precondition: fixture commit ids changed"
        );

        let err = read(tmp.path(), req("a.txt", Some("66a50de"), 1, 1))
            .await
            .unwrap_err();
        assert!(
            matches!(err, CodeExcerptError::AmbiguousCommit(_)),
            "{err:?}"
        );
        // One more digit picks one of them.
        let ex = read(tmp.path(), req("a.txt", Some("66a50de9"), 1, 1))
            .await
            .unwrap();
        assert_eq!(ex.commit, a);
    }

    #[tokio::test]
    async fn unknown_hash_is_a_typed_error() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        let sha = commit_file(tmp.path(), "a.txt", "x\n");
        let missing = if sha.starts_with("0000000") {
            "1111111"
        } else {
            "0000000"
        };

        for commit in [missing.to_string(), format!("{missing}{}", &sha[7..])] {
            let err = read(tmp.path(), req("a.txt", Some(&commit), 1, 1))
                .await
                .unwrap_err();
            assert!(
                matches!(err, CodeExcerptError::UnknownCommit(_)),
                "{commit}: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn id_of_a_tree_blob_or_tag_is_not_a_commit() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        commit_file(tmp.path(), "a.txt", "x\n");
        git(tmp.path(), &["tag", "-a", "-m", "annotated", "v1"]);

        for rev in ["HEAD^{tree}", "HEAD:a.txt", "v1"] {
            let id = git(tmp.path(), &["rev-parse", rev]);
            let err = read(tmp.path(), req("a.txt", Some(&id), 1, 1))
                .await
                .unwrap_err();
            assert!(
                matches!(err, CodeExcerptError::UnknownCommit(_)),
                "{rev}: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn branch_named_like_hex_is_not_resolved() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        let sha = commit_file(tmp.path(), "a.txt", "x\n");
        let name = if sha.starts_with("deadbee") {
            "cafebab"
        } else {
            "deadbee"
        };
        git(tmp.path(), &["branch", name]);

        let err = read(tmp.path(), req("a.txt", Some(name), 1, 1))
            .await
            .unwrap_err();
        assert!(matches!(err, CodeExcerptError::UnknownCommit(_)), "{err:?}");
    }

    #[tokio::test]
    async fn range_past_end_of_file_is_clamped() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        commit_file(tmp.path(), "a.txt", &numbered(1, 5));

        let ex = read(tmp.path(), req("a.txt", None, 4, 50)).await.unwrap();
        assert_eq!(texts(&ex.lines), vec![(4, "line 4"), (5, "line 5")]);
        assert_eq!(ex.total_lines, 5);

        let ex = read(tmp.path(), req("a.txt", None, 9, 12)).await.unwrap();
        assert!(ex.lines.is_empty());
        assert_eq!(ex.total_lines, 5);
    }

    #[tokio::test]
    async fn file_missing_at_commit_is_not_an_error() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        let before = commit_file(tmp.path(), "other.txt", "x\n");
        commit_file(tmp.path(), "a.txt", &numbered(1, 3));

        let ex = read(tmp.path(), req("a.txt", Some(&before), 1, 2))
            .await
            .unwrap();
        assert!(!ex.exists_at_commit);
        assert!(ex.exists_at_head);
        assert!(ex.lines.is_empty());
        assert_eq!(ex.total_lines, 0);
        assert!(ex.changed_at_head);
        assert_eq!(
            texts(ex.head_lines.as_deref().unwrap()),
            vec![(1, "line 1"), (2, "line 2")]
        );
    }

    #[tokio::test]
    async fn lines_changed_at_head_report_the_head_lines() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        let old = commit_file(tmp.path(), "a.txt", &numbered(1, 6));
        commit_file(
            tmp.path(),
            "a.txt",
            &numbered(1, 6).replace("line 4\n", "line four\n"),
        );

        // Line 4 is the last line of the range, so this also pins that a
        // replacement at the range's edge carries its new text.
        let ex = read(tmp.path(), req("a.txt", Some(&old), 3, 4))
            .await
            .unwrap();
        assert!(ex.changed_at_head);
        assert_eq!(
            texts(ex.head_lines.as_deref().unwrap()),
            vec![(3, "line 3"), (4, "line four")]
        );
    }

    #[tokio::test]
    async fn change_outside_the_range_reports_unchanged() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        let old = commit_file(tmp.path(), "a.txt", &numbered(1, 6));
        // Two lines inserted above the range shift it down; a line-number
        // comparison would call it changed.
        commit_file(
            tmp.path(),
            "a.txt",
            &format!(
                "new a\nnew b\n{}",
                numbered(1, 6).replace("line 6\n", "edited\n")
            ),
        );

        let ex = read(tmp.path(), req("a.txt", Some(&old), 3, 4))
            .await
            .unwrap();
        assert!(!ex.changed_at_head, "{ex:?}");
        assert_eq!(ex.head_lines, None);
    }

    #[tokio::test]
    async fn insert_inside_the_range_is_a_change_and_at_its_edges_is_not() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        let old = commit_file(tmp.path(), "a.txt", &numbered(1, 6));
        let insert_after =
            |n: u32| numbered(1, 6).replace(&format!("line {n}\n"), &format!("line {n}\nnew\n"));

        // Range [3, 4]. Directly above line 3 and directly below line 4: unchanged.
        for edge in [2, 4] {
            commit_file(tmp.path(), "a.txt", &insert_after(edge));
            let ex = read(tmp.path(), req("a.txt", Some(&old), 3, 4))
                .await
                .unwrap();
            assert!(!ex.changed_at_head, "insert after line {edge}: {ex:?}");
        }
        // Between lines 3 and 4: changed, and HEAD shows the new line.
        commit_file(tmp.path(), "a.txt", &insert_after(3));
        let ex = read(tmp.path(), req("a.txt", Some(&old), 3, 4))
            .await
            .unwrap();
        assert!(ex.changed_at_head);
        assert_eq!(
            texts(ex.head_lines.as_deref().unwrap()),
            vec![(3, "line 3"), (4, "new"), (5, "line 4")]
        );
    }

    #[tokio::test]
    async fn large_rewrite_or_insert_stays_within_the_line_cap() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        let original = numbered(1, 5000);
        let old = commit_file(tmp.path(), "a.txt", &original);
        // Reindent every line: one replacement spanning the whole file.
        let reindented: String = original.lines().map(|l| format!("    {l}\n")).collect();
        let rewritten = commit_file(tmp.path(), "a.txt", &reindented);

        let ex = read(tmp.path(), req("a.txt", Some(&old), 10, 12))
            .await
            .unwrap();
        assert!(ex.changed_at_head);
        let head_lines = ex.head_lines.unwrap();
        assert!(
            head_lines.len() <= MAX_EXCERPT_LINES as usize,
            "{}",
            head_lines.len()
        );
        assert_eq!(
            texts(&head_lines),
            vec![
                (10, "    line 10"),
                (11, "    line 11"),
                (12, "    line 12")
            ]
        );

        let ex = read_code_excerpt(
            tmp.path().to_str().unwrap(),
            &CodeExcerptRequest {
                diff_from: Some(&old),
                ..req("a.txt", Some(&rewritten), 10, 12)
            },
        )
        .await
        .unwrap();
        let diff = ex.diff.unwrap().lines;
        assert!(diff.len() <= MAX_EXCERPT_LINES as usize, "{}", diff.len());
        assert_eq!(diff.len(), 6, "three removes and three adds: {diff:?}");

        // 1,000 lines inserted between two cited lines.
        let inserted =
            numbered(1, 10).replace("line 5\n", &format!("line 5\n{}", "new\n".repeat(1000)));
        let small = commit_file(tmp.path(), "b.txt", &numbered(1, 10));
        commit_file(tmp.path(), "b.txt", &inserted);
        let ex = read(tmp.path(), req("b.txt", Some(&small), 4, 6))
            .await
            .unwrap();
        assert!(ex.changed_at_head);
        assert!(ex.head_lines.unwrap().len() <= MAX_EXCERPT_LINES as usize);
    }

    #[tokio::test]
    async fn diff_from_returns_the_range_as_add_remove_context() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        let base = commit_file(tmp.path(), "a.txt", &numbered(1, 6));
        let tip = commit_file(
            tmp.path(),
            "a.txt",
            &numbered(1, 6)
                .replace("line 3\n", "line three\n")
                .replace("line 5\n", ""),
        );

        let ex = read_code_excerpt(
            tmp.path().to_str().unwrap(),
            &CodeExcerptRequest {
                diff_from: Some(&base[..10]),
                ..req("a.txt", Some(&tip), 2, 4)
            },
        )
        .await
        .unwrap();
        let diff = ex.diff.unwrap();
        assert_eq!(diff.from, base);
        let got: Vec<(ExcerptDiffKind, Option<u32>, Option<u32>, &str)> = diff
            .lines
            .iter()
            .map(|l| (l.kind, l.old_n, l.new_n, l.text.as_str()))
            .collect();
        use ExcerptDiffKind::*;
        assert_eq!(
            got,
            vec![
                (Context, Some(2), Some(2), "line 2"),
                (Remove, Some(3), None, "line 3"),
                (Add, None, Some(3), "line three"),
                (Context, Some(4), Some(4), "line 4"),
            ]
        );
    }

    #[tokio::test]
    async fn path_outside_the_workspace_is_refused() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        commit_file(tmp.path(), "a.txt", "x\n");

        for path in [
            "../a.txt",
            "dir/../../a.txt",
            "/etc/passwd",
            "~/a.txt",
            "C:/a.txt",
            "C:\\a.txt",
            "..\\a.txt",
            "",
            " ./ ",
        ] {
            let err = read(tmp.path(), req(path, None, 1, 1)).await.unwrap_err();
            assert!(
                matches!(err, CodeExcerptError::InvalidPath(_)),
                "{path:?}: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn path_forms_the_block_schema_accepts_are_normalized() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        commit_file(tmp.path(), "src/a.rs", "x\n");

        for path in ["./src/a.rs", "src//a.rs", " src/a.rs ", "src\\a.rs"] {
            let ex = read(tmp.path(), req(path, None, 1, 1)).await.unwrap();
            assert_eq!(texts(&ex.lines), vec![(1, "x")], "{path:?}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlink_out_of_the_worktree_is_not_followed() {
        let outside = tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "secret\n").unwrap();
        let tmp = tempdir().unwrap();
        init(tmp.path());
        std::os::unix::fs::symlink(outside.path(), tmp.path().join("out")).unwrap();
        commit_file(tmp.path(), "a.txt", "x\n");

        let ex = read(tmp.path(), req("out/secret.txt", None, 1, 1))
            .await
            .unwrap();
        assert!(!ex.exists_at_commit && ex.lines.is_empty());
        let err = read(tmp.path(), req("out", None, 1, 1)).await.unwrap_err();
        assert!(matches!(err, CodeExcerptError::NotText(_)), "{err:?}");
    }

    #[tokio::test]
    async fn submodule_entry_is_not_read() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        let sha = commit_file(tmp.path(), "a.txt", "x\n");
        // A gitlink entry, as a submodule leaves in the tree.
        git(
            tmp.path(),
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{sha},sub"),
            ],
        );
        git(tmp.path(), &["commit", "-q", "-m", "add submodule"]);

        let err = read(tmp.path(), req("sub", None, 1, 1)).await.unwrap_err();
        assert!(matches!(err, CodeExcerptError::NotText(_)), "{err:?}");
    }

    #[tokio::test]
    async fn commit_that_is_not_hex_never_reaches_git() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        commit_file(tmp.path(), "a.txt", "x\n");

        for commit in [
            "--output=/tmp/x",
            "-abcdef1",
            "HEAD",
            "main",
            "abc12",
            "abc1234..def5678",
            &"a".repeat(41),
        ] {
            let err = read(tmp.path(), req("a.txt", Some(commit), 1, 1))
                .await
                .unwrap_err();
            assert!(
                matches!(err, CodeExcerptError::InvalidCommit(_)),
                "{commit:?}: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn range_must_be_one_based_and_at_most_200_lines() {
        let tmp = tempdir().unwrap();
        init(tmp.path());
        commit_file(tmp.path(), "a.txt", "x\n");

        for (from, to) in [(0, 1), (5, 4), (1, 201)] {
            let err = read(tmp.path(), req("a.txt", None, from, to))
                .await
                .unwrap_err();
            assert!(
                matches!(err, CodeExcerptError::InvalidRange(_)),
                "{from}-{to}: {err:?}"
            );
        }
        assert!(read(tmp.path(), req("a.txt", None, 1, 200)).await.is_ok());
    }
}
