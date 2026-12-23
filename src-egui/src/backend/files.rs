//! Editor, diff-viewer and checkpoint operations: save a buffer, fetch the
//! git-gutter base blob and classify lines, load per-layer and checkpoint
//! diffs, stage/unstage/discard a file, and list/preview/restore
//! checkpoints. All of it goes through `claudette` core APIs.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use claudette::model::diff::{DiffFile, FileDiff, FileStatus};

use super::{Event, ToastKind, Worker, with_db};
use crate::views::diff_model;

/// Which `git diff` a Changes row shows (`file_diff_for_layer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layer {
    Committed,
    Staged,
    Unstaged,
    Untracked,
}

impl Layer {
    pub fn as_str(self) -> &'static str {
        match self {
            Layer::Committed => "committed",
            Layer::Staged => "staged",
            Layer::Unstaged => "unstaged",
            Layer::Untracked => "untracked",
        }
    }
}

/// Where a diff pane's diff comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffSource {
    /// The workspace vs its merge base, optionally one git layer.
    Worktree { layer: Option<Layer> },
    /// A single committed patch, distinct from the whole branch.
    Commit { hash: String },
    /// Current worktree vs a conversation checkpoint.
    Checkpoint { id: String, turn: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitOp {
    Stage,
    Unstage,
    Discard { untracked: bool },
}

/// One editor save.
#[derive(Debug, Clone)]
pub struct WriteRequest {
    pub worktree: String,
    pub path: String,
    pub content: String,
    /// See `Command::WriteFile::expected`.
    pub expected: Option<u64>,
}

/// `write_workspace_file` (`claudette::file_expand::write_worktree_file`),
/// refusing to clobber a file that changed on disk since the buffer read it.
pub async fn write_file(
    w: &Worker,
    workspace_id: String,
    req: WriteRequest,
    content_id: u64,
    request: u64,
) {
    let path = req.path.clone();
    let result = save(req).await;
    w.emitter.emit(Event::FileSaved {
        request,
        workspace_id,
        path,
        content_id,
        result,
    });
}

/// The conflict check, then the write.
pub async fn save(req: WriteRequest) -> Result<u64, crate::editor::SaveError> {
    use crate::editor::{SaveError, fingerprint};
    let root = Path::new(&req.worktree);
    let candidate = root.join(&req.path);
    // Reject dangling or external symlinks even on forced save, while still
    // permitting valid in-worktree symlinks such as `CLAUDE.md -> AGENTS.md`.
    if let Ok(meta) = tokio::fs::symlink_metadata(&candidate).await
        && meta.file_type().is_symlink()
    {
        let root_canon = tokio::fs::canonicalize(root)
            .await
            .map_err(|e| SaveError::Failed(format!("canonicalize worktree: {e}")))?;
        let target_canon = tokio::fs::canonicalize(&candidate)
            .await
            .map_err(|_| SaveError::Failed("dangling symlink cannot be written".into()))?;
        if !target_canon.starts_with(&root_canon) {
            return Err(SaveError::Failed("path escapes worktree".into()));
        }
    }
    if let Some(expected) = req.expected {
        // Reading through the same guard as the editor (no traversal).
        const CAP: usize = super::viewer::TEXT_BYTES;
        match claudette::file_expand::read_worktree_file_bytes(root, &req.path, CAP).await {
            Some(read) if read.truncated || fingerprint(&read.bytes) != expected => {
                return Err(SaveError::Conflict { deleted: false });
            }
            Some(_) => {}
            None if tokio::fs::symlink_metadata(&candidate).await.is_err() => {
                return Err(SaveError::Conflict { deleted: true });
            }
            None if tokio::fs::metadata(&candidate)
                .await
                .is_ok_and(|m| m.len() as usize > CAP) =>
            {
                return Err(SaveError::Conflict { deleted: false });
            }
            None => return Err(SaveError::Failed("path escapes worktree".into())),
        }
    }
    claudette::file_expand::write_worktree_file(root, &req.path, &req.content)
        .await
        .map_err(SaveError::Failed)?;
    Ok(fingerprint(req.content.as_bytes()))
}

/// `read_workspace_file_at_revision`: `Ok(None)` when the file doesn't
/// exist at the revision (every line then reads as added).
pub async fn load_gutter_base(
    w: &Worker,
    workspace_id: String,
    worktree: String,
    path: String,
    revision: String,
) {
    let result = claudette::git::read_blob_at_revision(&worktree, &path, &revision)
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| match (r.exists_at_revision, r.content) {
            (false, _) => Ok(None),
            (true, Some(c)) => Ok(Some(c)),
            // Binary or oversized at the revision: no gutter.
            (true, None) => Err("not text at revision".to_string()),
        });
    w.emitter.emit(Event::GutterBase {
        workspace_id,
        path,
        revision,
        result,
    });
}

/// Line classification off the UI thread.
pub async fn compute_gutter(
    w: &Worker,
    workspace_id: String,
    path: String,
    version: u64,
    base: Arc<String>,
    text: String,
) {
    let marks = crate::backend::blocking(move || crate::editor::gutter::compute(&base, &text))
        .await
        .unwrap_or_default();
    w.emitter.emit(Event::GutterMarks {
        workspace_id,
        path,
        version,
        marks,
    });
}

/// Keep immutable commit lists across the Changes poll. A different merge
/// base matters even if the tip did not move (e.g. switching base branch).
#[derive(Debug)]
pub struct History {
    head: String,
    base: String,
    pub commits: Vec<claudette::model::diff::CommitEntry>,
}

impl History {
    /// A paired machine's list. It has no revisions to compare locally.
    pub fn remote(commits: Vec<claudette::model::diff::CommitEntry>) -> Self {
        Self {
            head: String::new(),
            base: String::new(),
            commits,
        }
    }

    pub async fn load(
        worktree: &str,
        base: &str,
        previous: Option<Arc<Self>>,
    ) -> Option<Arc<Self>> {
        let head = claudette::git::head_commit(worktree).await.ok()?;
        if let Some(history) = previous
            && history.head == head
            && history.base == base
        {
            return Some(history);
        }
        let commits = if head == base {
            vec![]
        } else {
            claudette::diff::commits_in_range(worktree, base)
                .await
                .ok()?
        };
        Some(Arc::new(Self {
            head,
            base: base.into(),
            commits,
        }))
    }
}

pub async fn diff_text(
    worktree: &str,
    path: &str,
    revision: Option<&str>,
    preview: bool,
) -> Result<(String, Option<u64>), String> {
    match revision {
        None if preview => super::viewer::start_of(Path::new(worktree), path).await,
        None => super::data::read_worktree_file(Path::new(worktree), path)
            .await
            .map(|text| (text, None)),
        Some(rev) => claudette::git::read_blob_at_revision(worktree, path, rev)
            .await
            .map_err(|e| e.to_string())?
            .content
            .map(|text| (text, None))
            .ok_or_else(|| "No text at this revision".to_string()),
    }
}

pub async fn load_diff(
    w: &Worker,
    workspace_id: String,
    worktree: String,
    merge_base: String,
    path: String,
    request: u64,
    source: DiffSource,
) {
    let result = match source {
        DiffSource::Worktree { layer } => claudette::diff::file_diff_for_layer(
            &worktree,
            &merge_base,
            &path,
            layer.map(Layer::as_str),
        )
        .await
        .map(|raw| claudette::diff::parse_unified_diff(&raw, &path))
        .map_err(|e| e.to_string()),
        DiffSource::Commit { hash } => claudette::diff::commit_file_diff(&worktree, &hash, &path)
            .await
            .map(|raw| claudette::diff::parse_unified_diff(&raw, &path))
            .map_err(|e| e.to_string()),
        DiffSource::Checkpoint { id, .. } => checkpoint_file_diff(w, &worktree, &id, &path).await,
    };
    w.emitter.emit(Event::FileDiff {
        workspace_id,
        request,
        result: result.map(Into::into),
    });
}

/// The new side's full text for expanding hidden context.
pub async fn load_context(
    w: &Worker,
    workspace_id: String,
    worktree: String,
    path: String,
    request: u64,
) {
    let result = super::data::read_worktree_file(Path::new(&worktree), &path)
        .await
        .map(|t| {
            let mut v: Vec<String> = t
                .split('\n')
                .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
                .collect();
            if v.last().is_some_and(String::is_empty) {
                v.pop();
            }
            v
        });
    w.emitter.emit(Event::DiffContext {
        workspace_id,
        request,
        result,
    });
}

pub async fn git_op(
    w: &Worker,
    workspace_id: String,
    worktree: String,
    paths: Vec<String>,
    op: GitOp,
) {
    let result = match op {
        GitOp::Stage => claudette::diff::stage_files(&worktree, &paths).await,
        GitOp::Unstage => claudette::diff::unstage_files(&worktree, &paths).await,
        GitOp::Discard { untracked: false } => {
            claudette::diff::discard_files(&worktree, &paths, &[]).await
        }
        // Only individual untracked rows offer Delete.
        GitOp::Discard { untracked: true } => match paths.as_slice() {
            [path] => claudette::diff::discard_file(&worktree, path, true).await,
            _ => Err(claudette::diff::DiffError::CommandFailed(
                "Select one untracked file".into(),
            )),
        },
    }
    .map_err(|e| e.to_string());
    if let Err(e) = &result {
        let verb = match op {
            GitOp::Stage => "stage",
            GitOp::Unstage => "unstage",
            GitOp::Discard { untracked: true } => "delete",
            GitOp::Discard { .. } => "discard",
        };
        let target = match paths.as_slice() {
            [one] => one.clone(),
            _ => format!("{} files", paths.len()),
        };
        w.emitter
            .toast(ToastKind::Error, format!("Failed to {verb} {target}: {e}"));
    }
    w.emitter.emit(Event::GitOpDone {
        workspace_id,
        paths,
        op,
        ok: result.is_ok(),
    });
}

pub async fn load_checkpoints(w: &Worker, workspace_id: String, chat_session_id: Option<String>) {
    let (id, cs) = (workspace_id.clone(), chat_session_id.clone());
    let result = with_db(w, move |db| {
        db.list_checkpoints(&id)
            .map(|list| super::rollback::scope_to_session(list, cs.as_deref()))
            .map_err(|e| e.to_string())
    })
    .await;
    w.emitter.emit(Event::Checkpoints {
        workspace_id,
        chat_session_id,
        result,
    });
}

/// Snapshot rows → `path → Some(bytes)` (`None`: tombstone).
async fn snapshot_files(
    w: &Worker,
    checkpoint_id: &str,
) -> Result<HashMap<String, Option<Vec<u8>>>, String> {
    let id = checkpoint_id.to_string();
    with_db(w, move |db| {
        let files = db.get_checkpoint_files(&id).map_err(|e| e.to_string())?;
        Ok(files
            .into_iter()
            .map(|f| (f.file_path, f.content))
            .collect())
    })
    .await
}

async fn checkpoint_meta(
    w: &Worker,
    checkpoint_id: &str,
) -> Result<claudette::model::ConversationCheckpoint, String> {
    let id = checkpoint_id.to_string();
    with_db(w, move |db| {
        db.get_checkpoint(&id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Checkpoint not found".to_string())
    })
    .await
}

/// Files that differ between the checkpoint and the worktree now, with
/// `status`/counts read as "checkpoint → now".
pub async fn checkpoint_summary(
    w: &Worker,
    workspace_id: String,
    worktree: String,
    checkpoint_id: String,
) {
    let result = summary_for(w, &worktree, &checkpoint_id).await;
    w.emitter.emit(Event::CheckpointSummary {
        workspace_id,
        checkpoint_id,
        result,
    });
}

async fn summary_for(
    w: &Worker,
    worktree: &str,
    checkpoint_id: &str,
) -> Result<Vec<DiffFile>, String> {
    let cp = checkpoint_meta(w, checkpoint_id).await?;
    if !cp.has_file_state {
        // Legacy checkpoints point at a commit: diff it against the worktree.
        let commit = cp
            .commit_hash
            .ok_or("This checkpoint has no saved file state")?;
        return claudette::diff::changed_files(worktree, &commit)
            .await
            .map_err(|e| e.to_string());
    }
    let snap = snapshot_files(w, checkpoint_id).await?;
    let current = super::data::list_worktree_paths(worktree).await?;
    let root = Path::new(worktree).to_path_buf();
    crate::backend::blocking(move || summarize(&root, &snap, &current))
        .await
        .map_err(|e| e.to_string())
}

/// Pure-ish core of the summary (reads the worktree files it compares).
pub fn summarize(
    root: &Path,
    snap: &HashMap<String, Option<Vec<u8>>>,
    current: &[String],
) -> Vec<DiffFile> {
    const MAX: u64 = 10 * 1024 * 1024;
    let Ok(canon_root) = std::fs::canonicalize(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let read = |rel: &str| -> Option<Vec<u8>> {
        let rel_path = Path::new(rel);
        if rel_path.is_absolute()
            || rel_path.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return None;
        }
        let p = root.join(rel_path);
        let canon = std::fs::canonicalize(&p).ok()?;
        if !canon.starts_with(&canon_root) {
            return None;
        }
        let meta = std::fs::metadata(&canon).ok()?;
        if !meta.is_file() || meta.len() > MAX {
            return None;
        }
        std::fs::read(canon).ok()
    };
    let counts = |old: &[u8], new: &[u8]| -> (Option<u32>, Option<u32>) {
        if old.contains(&0) || new.contains(&0) {
            return (None, None);
        }
        let d = diff_model::unified_from_texts(
            "",
            &String::from_utf8_lossy(old),
            &String::from_utf8_lossy(new),
        );
        let (a, r) = diff_model::churn(&d);
        (Some(a), Some(r))
    };
    for (path, old) in snap {
        let p = Path::new(path);
        if p.is_absolute()
            || p.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            continue;
        }
        let now = read(path);
        match (old, now) {
            (Some(old), Some(now)) if *old != now => {
                let (a, d) = counts(old, &now);
                out.push(DiffFile {
                    path: path.clone(),
                    status: FileStatus::Modified,
                    additions: a,
                    deletions: d,
                });
            }
            (Some(old), None) if !root.join(path).exists() => {
                let (a, d) = counts(old, b"");
                out.push(DiffFile {
                    path: path.clone(),
                    status: FileStatus::Deleted,
                    additions: a,
                    deletions: d,
                });
            }
            (None, Some(now)) => {
                let (a, d) = counts(b"", &now);
                out.push(DiffFile {
                    path: path.clone(),
                    status: FileStatus::Added,
                    additions: a,
                    deletions: d,
                });
            }
            _ => {}
        }
    }
    let known: HashSet<&str> = snap.keys().map(String::as_str).collect();
    for path in current {
        if known.contains(path.as_str()) {
            continue;
        }
        // Restore deletes these (unless they're files a snapshot skips).
        if let Some(now) = read(path) {
            let (a, d) = counts(b"", &now);
            out.push(DiffFile {
                path: path.clone(),
                status: FileStatus::Added,
                additions: a,
                deletions: d,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

async fn checkpoint_file_diff(
    w: &Worker,
    worktree: &str,
    checkpoint_id: &str,
    path: &str,
) -> Result<FileDiff, String> {
    let cp = checkpoint_meta(w, checkpoint_id).await?;
    if !cp.has_file_state {
        let commit = cp
            .commit_hash
            .ok_or("This checkpoint has no saved file state")?;
        let raw = claudette::diff::file_diff(worktree, &commit, path)
            .await
            .map_err(|e| e.to_string())?;
        return Ok(claudette::diff::parse_unified_diff(&raw, path));
    }
    let snap = snapshot_files(w, checkpoint_id).await?;
    let old = snap.get(path).cloned().flatten().unwrap_or_default();
    let new = super::data::read_worktree_file(Path::new(worktree), path)
        .await
        .unwrap_or_default();
    if old.contains(&0) {
        return Ok(FileDiff {
            path: path.to_string(),
            hunks: Vec::new(),
            is_binary: true,
        });
    }
    Ok(diff_model::unified_from_texts(
        path,
        &String::from_utf8_lossy(&old),
        &new,
    ))
}

/// Files-only restore: snapshot (or legacy commit) back into the worktree.
/// Conversation rollback needs the agent runtime (Phase 4), so the chat
/// is left as is.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_reads_checkpoint_to_now() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("same.txt"), "a\n").unwrap();
        std::fs::write(root.join("changed.txt"), "one\nTWO\n").unwrap();
        std::fs::write(root.join("new.txt"), "x\ny\n").unwrap();
        std::fs::write(root.join("revived.txt"), "z\n").unwrap();
        let snap: HashMap<String, Option<Vec<u8>>> = [
            ("same.txt", Some(b"a\n".to_vec())),
            ("changed.txt", Some(b"one\ntwo\n".to_vec())),
            ("gone.txt", Some(b"bye\n".to_vec())),
            ("revived.txt", None),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let current: Vec<String> = ["same.txt", "changed.txt", "new.txt", "revived.txt"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let got = summarize(root, &snap, &current);
        let view: Vec<(&str, &FileStatus, Option<u32>, Option<u32>)> = got
            .iter()
            .map(|f| (f.path.as_str(), &f.status, f.additions, f.deletions))
            .collect();
        assert_eq!(
            view,
            vec![
                ("changed.txt", &FileStatus::Modified, Some(1), Some(1)),
                ("gone.txt", &FileStatus::Deleted, Some(0), Some(1)),
                ("new.txt", &FileStatus::Added, Some(2), Some(0)),
                ("revived.txt", &FileStatus::Added, Some(1), Some(0)),
            ]
        );
    }

    #[tokio::test]
    async fn save_refuses_to_clobber_external_edits() {
        use crate::editor::{SaveError, fingerprint};
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().to_string_lossy().into_owned();
        std::fs::write(dir.path().join("a.txt"), "loaded\n").unwrap();
        let req = |content: &str, expected: Option<u64>| WriteRequest {
            worktree: wt.clone(),
            path: "a.txt".into(),
            content: content.into(),
            expected,
        };
        let loaded = fingerprint(b"loaded\n");

        // Unchanged on disk: the write lands and reports its fingerprint.
        assert_eq!(
            save(req("mine\n", Some(loaded))).await,
            Ok(fingerprint(b"mine\n"))
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "mine\n"
        );

        // Someone else wrote since: refused, their text survives.
        std::fs::write(dir.path().join("a.txt"), "theirs\n").unwrap();
        assert_eq!(
            save(req("mine again\n", Some(fingerprint(b"mine\n")))).await,
            Err(SaveError::Conflict { deleted: false })
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "theirs\n"
        );

        // Overwrite (no expectation) wins.
        assert!(save(req("forced\n", None)).await.is_ok());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "forced\n"
        );

        // Deleted on disk.
        std::fs::remove_file(dir.path().join("a.txt")).unwrap();
        assert_eq!(
            save(req("x", Some(loaded))).await,
            Err(SaveError::Conflict { deleted: true })
        );
        assert!(!dir.path().join("a.txt").exists());
        // A brand-new file with no expectation is created.
        assert!(save(req("new", None)).await.is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn save_allows_in_worktree_symlink_and_rejects_dangling_or_external() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let wt = dir.path().to_string_lossy().into_owned();

        // Valid in-worktree symlink (e.g. CLAUDE.md -> AGENTS.md) must succeed.
        std::fs::write(dir.path().join("AGENTS.md"), "v1\n").unwrap();
        std::os::unix::fs::symlink("AGENTS.md", dir.path().join("CLAUDE.md")).unwrap();
        let ok = save(WriteRequest {
            worktree: wt.clone(),
            path: "CLAUDE.md".into(),
            content: "v2\n".into(),
            expected: None,
        })
        .await;
        assert!(
            ok.is_ok(),
            "in-worktree symlink save should succeed: {ok:?}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("AGENTS.md")).unwrap(),
            "v2\n"
        );

        // Dangling symlink pointing outside must be rejected.
        let dangling_target = outside.path().join("never_created.txt");
        std::os::unix::fs::symlink(&dangling_target, dir.path().join("dangling.md")).unwrap();
        assert!(
            save(WriteRequest {
                worktree: wt.clone(),
                path: "dangling.md".into(),
                content: "bad\n".into(),
                expected: None,
            })
            .await
            .is_err()
        );
        assert!(!dangling_target.exists());

        // External symlink pointing to an existing file outside must be rejected.
        let ext_target = outside.path().join("secret.txt");
        std::fs::write(&ext_target, "keep\n").unwrap();
        std::os::unix::fs::symlink(&ext_target, dir.path().join("ext.md")).unwrap();
        assert!(
            save(WriteRequest {
                worktree: wt,
                path: "ext.md".into(),
                content: "overwrite\n".into(),
                expected: None,
            })
            .await
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(&ext_target).unwrap(), "keep\n");
    }

    #[test]
    fn layer_names_match_core() {
        assert_eq!(Layer::Staged.as_str(), "staged");
        assert_eq!(Layer::Untracked.as_str(), "untracked");
    }
}
