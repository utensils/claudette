//! Per-session additional directories (`/add-dir` / `@add-dir`).
//!
//! Stores extra directories granted to a single chat session in `app_settings`
//! under `session_additional_dirs:<chat_session_id>` as a JSON array of
//! canonical directory paths. Every harness consumes these directories using
//! its native mechanism (Claude Code `--add-dir`, Codex `writableRoots` +
//! developer instructions, Antigravity ACP `--add-dir`, generic ACP system
//! instructions).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::db::Database;

pub const SETTING_KEY_PREFIX: &str = "session_additional_dirs:";

pub fn setting_key(session_id: &str) -> String {
    format!("{SETTING_KEY_PREFIX}{session_id}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddSessionDirResult {
    pub path: String,
    pub already_present: bool,
    pub is_worktree_root: bool,
    pub dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveSessionDirResult {
    pub removed: Option<String>,
    pub dirs: Vec<String>,
}

/// Strip matching surrounding single or double quotes and trim whitespace.
fn strip_quotes(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

/// Expand leading `~` or `~/` (and `~\` on Windows) against `dirs::home_dir()`.
fn expand_tilde(path_str: &str) -> Result<PathBuf, String> {
    if path_str == "~" {
        return dirs::home_dir()
            .ok_or_else(|| "Could not determine home directory for `~`".to_string());
    }
    if let Some(rest) = path_str
        .strip_prefix("~/")
        .or_else(|| path_str.strip_prefix("~\\"))
    {
        let home = dirs::home_dir()
            .ok_or_else(|| "Could not determine home directory for `~`".to_string())?;
        return Ok(home.join(rest));
    }
    Ok(PathBuf::from(path_str))
}

/// Strip the Windows `\\?\` verbatim prefix from canonicalized paths when
/// safe, so CLI flags and UI chips display clean drive paths (`C:\...`).
fn normalize_canonical_path(path: PathBuf) -> String {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{stripped}");
        }
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            return stripped.to_string();
        }
        s.into_owned()
    }
    #[cfg(not(windows))]
    {
        path.to_string_lossy().into_owned()
    }
}

fn paths_equal(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        a.eq_ignore_ascii_case(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// Resolve and validate a user-supplied directory path.
///
/// Supports absolute paths, `~`-prefixed home paths, and relative paths
/// resolved against `worktree_path`. Verifies that the target exists and is a
/// directory, then returns its normalized canonical path.
pub fn resolve_and_validate_dir(
    raw_path: &str,
    worktree_path: Option<&Path>,
) -> Result<String, String> {
    let cleaned = strip_quotes(raw_path);
    if cleaned.is_empty() {
        return Err("Directory path cannot be empty".to_string());
    }

    let expanded = expand_tilde(cleaned)?;
    let candidate = if expanded.is_absolute() {
        expanded
    } else {
        let base = worktree_path.ok_or_else(|| {
            format!(
                "Cannot resolve relative path `{cleaned}` without an active workspace directory"
            )
        })?;
        base.join(expanded)
    };

    let metadata = std::fs::metadata(&candidate).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            format!("Directory not found: {}", candidate.display())
        } else {
            format!("Cannot access directory `{}`: {err}", candidate.display())
        }
    })?;
    if !metadata.is_dir() {
        return Err(format!("Path is not a directory: {}", candidate.display()));
    }

    let canonical = std::fs::canonicalize(&candidate).map_err(|err| {
        format!(
            "Failed to resolve directory `{}`: {err}",
            candidate.display()
        )
    })?;
    Ok(normalize_canonical_path(canonical))
}

/// Load the saved additional directories for a chat session.
pub fn list_session_dirs(db: &Database, session_id: &str) -> Result<Vec<String>, String> {
    let key = setting_key(session_id);
    let Some(raw) = db
        .get_app_setting(&key)
        .map_err(|e| format!("Failed to read session directories: {e}"))?
    else {
        return Ok(Vec::new());
    };

    let parsed: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
    let mut deduped: Vec<String> = Vec::with_capacity(parsed.len());
    for entry in parsed {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !deduped
            .iter()
            .any(|existing| paths_equal(existing, trimmed))
        {
            deduped.push(trimmed.to_string());
        }
    }
    Ok(deduped)
}

fn save_session_dirs(db: &Database, session_id: &str, dirs: &[String]) -> Result<(), String> {
    let key = setting_key(session_id);
    if dirs.is_empty() {
        db.delete_app_setting(&key)
            .map_err(|e| format!("Failed to clear session directories: {e}"))
    } else {
        let json = serde_json::to_string(dirs)
            .map_err(|e| format!("Failed to serialize session directories: {e}"))?;
        db.set_app_setting(&key, &json)
            .map_err(|e| format!("Failed to save session directories: {e}"))
    }
}

/// Validate and add a directory to a chat session's additional directory list.
pub fn add_session_dir(
    db: &Database,
    session_id: &str,
    raw_path: &str,
    worktree_path: Option<&Path>,
) -> Result<AddSessionDirResult, String> {
    let resolved = resolve_and_validate_dir(raw_path, worktree_path)?;
    let mut dirs = list_session_dirs(db, session_id)?;

    if let Some(wt) = worktree_path
        && let Ok(wt_canonical) = std::fs::canonicalize(wt)
        && paths_equal(&resolved, &normalize_canonical_path(wt_canonical))
    {
        return Ok(AddSessionDirResult {
            path: resolved,
            already_present: true,
            is_worktree_root: true,
            dirs,
        });
    }

    if dirs.iter().any(|existing| paths_equal(existing, &resolved)) {
        return Ok(AddSessionDirResult {
            path: resolved,
            already_present: true,
            is_worktree_root: false,
            dirs,
        });
    }

    dirs.push(resolved.clone());
    save_session_dirs(db, session_id, &dirs)?;
    Ok(AddSessionDirResult {
        path: resolved,
        already_present: false,
        is_worktree_root: false,
        dirs,
    })
}

/// Remove a directory from a chat session's additional directory list.
///
/// Matches against the stored path directly, against the canonicalized input
/// path (if it still exists on disk), or against a unique directory basename.
pub fn remove_session_dir(
    db: &Database,
    session_id: &str,
    raw_path: &str,
    worktree_path: Option<&Path>,
) -> Result<RemoveSessionDirResult, String> {
    let cleaned = strip_quotes(raw_path);
    if cleaned.is_empty() {
        return Err("Directory path cannot be empty".to_string());
    }

    let mut dirs = list_session_dirs(db, session_id)?;
    let canonical_candidate = resolve_and_validate_dir(cleaned, worktree_path).ok();
    let expanded_candidate = expand_tilde(cleaned)
        .ok()
        .map(|p| p.to_string_lossy().into_owned());

    let match_idx = dirs
        .iter()
        .position(|existing| {
            paths_equal(existing, cleaned)
                || canonical_candidate
                    .as_deref()
                    .is_some_and(|c| paths_equal(existing, c))
                || expanded_candidate
                    .as_deref()
                    .is_some_and(|e| paths_equal(existing, e))
        })
        .or_else(|| {
            // Fall back to unique basename match (e.g. `/add-dir remove other-repo`).
            let matches: Vec<usize> = dirs
                .iter()
                .enumerate()
                .filter_map(|(i, existing)| {
                    Path::new(existing)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|name| paths_equal(name, cleaned))
                        .map(|_| i)
                })
                .collect();
            (matches.len() == 1).then(|| matches[0])
        });

    let removed = match_idx.map(|idx| dirs.remove(idx));
    if removed.is_some() {
        save_session_dirs(db, session_id, &dirs)?;
    }

    Ok(RemoveSessionDirResult { removed, dirs })
}

/// Remove all additional directories for a chat session. Returns the count removed.
pub fn clear_session_dirs(db: &Database, session_id: &str) -> Result<usize, String> {
    let dirs = list_session_dirs(db, session_id)?;
    let count = dirs.len();
    if count > 0 {
        save_session_dirs(db, session_id, &[])?;
    }
    Ok(count)
}

/// Format an instruction block listing the session's additional directories
/// for harnesses that rely on developer/system instructions alongside sandbox
/// or CLI flags (Codex, Antigravity ACP, generic ACP).
pub fn format_additional_dirs_instructions(dirs: &[String]) -> Option<String> {
    if dirs.is_empty() {
        return None;
    }
    let mut lines = Vec::with_capacity(dirs.len() + 3);
    lines.push("Additional directories added to this session context:".to_string());
    for dir in dirs {
        lines.push(format!("- {dir}"));
    }
    lines.push(String::new());
    lines.push(
        "You have access to these directories in addition to the primary workspace directory."
            .to_string(),
    );
    Some(lines.join("\n"))
}

/// Append the formatted additional-directories instruction block onto an
/// existing optional instruction string.
pub fn append_additional_dirs_instructions(base: Option<&str>, dirs: &[String]) -> Option<String> {
    let extra = format_additional_dirs_instructions(dirs);
    match (base.map(str::trim).filter(|s| !s.is_empty()), extra) {
        (Some(b), Some(e)) => Some(format!("{b}\n\n{e}")),
        (Some(b), None) => Some(b.to_string()),
        (None, Some(e)) => Some(e),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn add_list_remove_clear_round_trip() {
        let (_tmp, db) = test_db();
        let root = tempfile::tempdir().unwrap();
        let wt = root.path().join("worktree");
        let extra_a = root.path().join("extra-a");
        let extra_b = root.path().join("extra b");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(&extra_a).unwrap();
        std::fs::create_dir_all(&extra_b).unwrap();

        assert!(list_session_dirs(&db, "s1").unwrap().is_empty());

        // Relative path resolves against worktree.
        let added_a = add_session_dir(&db, "s1", "../extra-a", Some(&wt)).unwrap();
        assert!(!added_a.already_present);
        assert!(!added_a.is_worktree_root);
        assert_eq!(added_a.dirs.len(), 1);

        // Quoted absolute path with spaces works.
        let quoted_b = format!("\"{}\"", extra_b.display());
        let added_b = add_session_dir(&db, "s1", &quoted_b, Some(&wt)).unwrap();
        assert!(!added_b.already_present);
        assert_eq!(added_b.dirs.len(), 2);

        // Duplicate add is idempotent.
        let dup = add_session_dir(&db, "s1", &extra_a.to_string_lossy(), Some(&wt)).unwrap();
        assert!(dup.already_present);
        assert!(!dup.is_worktree_root);
        assert_eq!(dup.dirs.len(), 2);

        // Worktree root itself is recognized without adding.
        let self_wt = add_session_dir(&db, "s1", ".", Some(&wt)).unwrap();
        assert!(self_wt.already_present);
        assert!(self_wt.is_worktree_root);
        assert_eq!(self_wt.dirs.len(), 2);

        // Sessions are isolated.
        assert!(list_session_dirs(&db, "s2").unwrap().is_empty());

        // Remove by unique basename.
        let removed_a = remove_session_dir(&db, "s1", "extra-a", Some(&wt)).unwrap();
        assert_eq!(removed_a.removed.as_deref(), Some(added_a.path.as_str()));
        assert_eq!(removed_a.dirs.len(), 1);

        // Clear remaining.
        let cleared = clear_session_dirs(&db, "s1").unwrap();
        assert_eq!(cleared, 1);
        assert!(list_session_dirs(&db, "s1").unwrap().is_empty());
    }

    #[test]
    fn rejects_missing_path_and_regular_file() {
        let (_tmp, db) = test_db();
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("README.md");
        std::fs::write(&file, "hi").unwrap();

        let missing_err = add_session_dir(
            &db,
            "s1",
            &root.path().join("does-not-exist").to_string_lossy(),
            Some(root.path()),
        )
        .unwrap_err();
        assert!(missing_err.contains("Directory not found"), "{missing_err}");

        let file_err =
            add_session_dir(&db, "s1", &file.to_string_lossy(), Some(root.path())).unwrap_err();
        assert!(file_err.contains("not a directory"), "{file_err}");
    }

    #[test]
    fn append_additional_dirs_instructions_formats_cleanly() {
        assert_eq!(append_additional_dirs_instructions(None, &[]), None);
        assert_eq!(
            append_additional_dirs_instructions(Some("base"), &[]),
            Some("base".to_string())
        );
        let dirs = vec!["/tmp/a".to_string(), "/tmp/b".to_string()];
        let combined = append_additional_dirs_instructions(Some("base"), &dirs).unwrap();
        assert!(combined.starts_with("base\n\nAdditional directories"));
        assert!(combined.contains("- /tmp/a"));
        assert!(combined.contains("- /tmp/b"));
    }
}
