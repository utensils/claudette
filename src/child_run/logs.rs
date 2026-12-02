//! Cleanup of run logs (`<data dir>/child-runs/<id>.log`).
//!
//! Rows go away by FK cascade when their chat's workspace or repository is
//! deleted; their log files have to be removed separately. Every path here
//! is built from the log directory plus a run id that parses as a UUID (the
//! only ids the host assigns), never from the stored `log_path` column or
//! anything a client sent. The log directory itself must be a real
//! directory, not a symlink, and only regular files are removed, so nothing
//! outside the directory is ever reached.
//!
//! The launcher creates its log only after `child_run.start` returned, which
//! is after the row was committed. [`sweep_orphan_logs`] therefore lists the
//! directory *before* it reads the row ids: a file it saw always has its row
//! in the id set unless that row is really gone.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::db::Database;

const LOG_SUFFIX: &str = ".log";

/// The run id a log file name belongs to, if it is exactly `<uuid>.log`.
fn run_id_of(file_name: &str) -> Option<&str> {
    let id = file_name.strip_suffix(LOG_SUFFIX)?;
    uuid::Uuid::parse_str(id).ok()?;
    // `parse_str` also takes braced, urn and simple forms; the host only
    // writes the hyphenated one.
    (id.len() == 36).then_some(id)
}

/// True when `dir` exists as a real directory (not a symlink to one).
fn is_real_dir(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_dir())
}

/// Remove one file if it is a regular file. Missing is fine. Errors (an
/// open file on Windows, permissions) are logged and left for the next
/// startup sweep.
fn remove_regular_file(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => match std::fs::remove_file(path) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "could not remove child run log");
                false
            }
        },
        _ => false,
    }
}

/// Remove the logs of the given runs. Ids that are not host-assigned UUIDs
/// are skipped. Returns how many files were removed.
pub fn remove_run_logs<'a>(log_dir: &Path, run_ids: impl IntoIterator<Item = &'a str>) -> usize {
    if !is_real_dir(log_dir) {
        return 0;
    }
    run_ids
        .into_iter()
        .filter_map(|id| {
            let name = format!("{id}{LOG_SUFFIX}");
            run_id_of(&name)?;
            Some(log_dir.join(name))
        })
        .filter(|path| remove_regular_file(path))
        .count()
}

/// Remove every `<uuid>.log` in `log_dir` whose run no longer has a row.
/// Anything else in the directory (other names, sub-directories, symlinks)
/// is left alone. If the run ids can't be read, nothing is removed: a
/// failed query must never look like "no runs". Returns how many files were
/// removed.
pub fn sweep_orphan_logs(db: &Database, log_dir: &Path) -> rusqlite::Result<usize> {
    if !is_real_dir(log_dir) {
        return Ok(0);
    }
    let entries = match std::fs::read_dir(log_dir) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(%error, "could not list child run logs");
            return Ok(0);
        }
    };
    // List first, then read ids (see the module docs).
    let candidates: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let id = run_id_of(&name)?.to_owned();
            Some((id, log_dir.join(name)))
        })
        .collect();
    if candidates.is_empty() {
        return Ok(0);
    }
    let known: HashSet<String> = db.child_run_ids()?.into_iter().collect();
    Ok(candidates
        .into_iter()
        .filter(|(id, _)| !known.contains(id))
        .filter(|(_, path)| remove_regular_file(path))
        .count())
}

/// [`sweep_orphan_logs`] for callers that just deleted rows and must not
/// fail because of housekeeping: logs and swallows errors.
pub fn sweep_orphan_logs_best_effort(db: &Database, log_dir: &Path) {
    match sweep_orphan_logs(db, log_dir) {
        Ok(0) => {}
        Ok(removed) => tracing::debug!(removed, "removed orphaned child run logs"),
        Err(error) => tracing::warn!(%error, "child run log sweep skipped"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::NewChildRun;
    use crate::db::test_support::{make_repo, make_workspace};

    const SECOND_ID: &str = "00000000-0000-4000-8000-000000000002";

    /// A file-backed database (so delete paths can find the log dir) with
    /// one repository, workspace and chat, plus its log directory.
    struct Fixture {
        _tmp: tempfile::TempDir,
        db: Database,
        log_dir: PathBuf,
        session: String,
    }

    impl Fixture {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let db_path = tmp.path().join("claudette.db");
            let db = Database::open(&db_path).unwrap();
            db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
                .unwrap();
            db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
                .unwrap();
            let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
            let log_dir = crate::child_run::log_dir_for_db(&db_path);
            std::fs::create_dir_all(&log_dir).unwrap();
            Self {
                _tmp: tmp,
                db,
                log_dir,
                session,
            }
        }

        /// Insert a run and write its log, as the launcher would.
        fn run_with_log(&self, session: &str) -> (String, PathBuf) {
            let id = uuid::Uuid::new_v4().to_string();
            let path = self.log_dir.join(format!("{id}.log"));
            self.db
                .insert_child_run(&NewChildRun {
                    id: &id,
                    session_id: session,
                    observer_id: "app-run",
                    name: None,
                    command: "make review",
                    harness: None,
                    pid: 4242,
                    log_path: &path.to_string_lossy(),
                })
                .unwrap();
            std::fs::write(&path, "output").unwrap();
            (id, path)
        }
    }

    #[test]
    fn child_run_sweep_removes_only_logs_without_a_row() {
        let f = Fixture::new();
        let (_, kept) = f.run_with_log(&f.session);
        let orphan = f.log_dir.join(format!("{SECOND_ID}.log"));
        std::fs::write(&orphan, "x").unwrap();
        // Not ours: other names, other forms of a UUID, directories.
        let unrelated = [
            f.log_dir.join("notes.txt"),
            f.log_dir.join("not-a-uuid.log"),
            f.log_dir
                .join(format!("{}.log", SECOND_ID.replace('-', ""))),
            f.log_dir.join(format!("{SECOND_ID}.log.1")),
            // UUID-shaped but not a UUID.
            f.log_dir.join("zzzzzzzz-zzzz-zzzz-zzzz-zzzzzzzzzzzz.log"),
        ];
        for path in &unrelated {
            std::fs::write(path, "x").unwrap();
        }
        let dir_named_like_a_log = f.log_dir.join("00000000-0000-4000-8000-000000000003.log");
        std::fs::create_dir(&dir_named_like_a_log).unwrap();

        assert_eq!(sweep_orphan_logs(&f.db, &f.log_dir).unwrap(), 1);
        assert!(!orphan.exists());
        assert!(kept.exists());
        for path in &unrelated {
            assert!(path.exists(), "{}", path.display());
        }
        assert!(dir_named_like_a_log.is_dir());
        assert_eq!(sweep_orphan_logs(&f.db, &f.log_dir).unwrap(), 0);
    }

    #[test]
    fn child_run_sweep_removes_nothing_when_run_ids_cannot_be_read() {
        let f = Fixture::new();
        let (_, log) = f.run_with_log(&f.session);
        f.db.conn().execute_batch("DROP TABLE child_runs").unwrap();
        assert!(sweep_orphan_logs(&f.db, &f.log_dir).is_err());
        assert!(log.exists());
    }

    #[test]
    fn child_run_log_removal_ignores_ids_that_are_not_run_ids() {
        let f = Fixture::new();
        let (id, log) = f.run_with_log(&f.session);
        let outside = f._tmp.path().join("claudette.db");
        // 36 characters, like a run id, but a path out of the directory.
        let traversal = "../../../../../../../../claudette.db";
        assert_eq!(traversal.len(), 36);
        assert_eq!(
            remove_run_logs(
                &f.log_dir,
                [
                    "../claudette",
                    "../claudette.db",
                    "",
                    traversal,
                    "../claudette.db"
                ]
            ),
            0
        );
        assert!(outside.exists());
        assert_eq!(remove_run_logs(&f.log_dir, [id.as_str()]), 1);
        assert!(!log.exists());
        // Already gone: fine.
        assert_eq!(remove_run_logs(&f.log_dir, [id.as_str()]), 0);
    }

    #[cfg(unix)]
    #[test]
    fn child_run_log_cleanup_never_follows_symlinks_out_of_the_log_dir() {
        let f = Fixture::new();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("victim.txt");
        std::fs::write(&target, "keep").unwrap();

        // A log name that is a symlink to a file elsewhere is left alone.
        let link = f.log_dir.join(format!("{SECOND_ID}.log"));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(sweep_orphan_logs(&f.db, &f.log_dir).unwrap(), 0);
        assert_eq!(remove_run_logs(&f.log_dir, [SECOND_ID]), 0);
        assert!(target.exists());
        assert!(link.symlink_metadata().is_ok());

        // A log dir that is itself a symlink is not entered.
        let elsewhere = outside.path().join("logs");
        std::fs::create_dir(&elsewhere).unwrap();
        let victim_log = elsewhere.join(format!("{SECOND_ID}.log"));
        std::fs::write(&victim_log, "keep").unwrap();
        let linked_dir = f._tmp.path().join("linked-logs");
        std::os::unix::fs::symlink(&elsewhere, &linked_dir).unwrap();
        assert_eq!(sweep_orphan_logs(&f.db, &linked_dir).unwrap(), 0);
        assert_eq!(remove_run_logs(&linked_dir, [SECOND_ID]), 0);
        assert!(victim_log.exists());
    }

    #[test]
    fn child_run_logs_follow_their_rows_when_a_workspace_is_deleted() {
        let f = Fixture::new();
        let (_, first) = f.run_with_log(&f.session);
        let other_session = f.db.create_chat_session("w1").unwrap().id;
        let (_, second) = f.run_with_log(&other_session);
        f.db.insert_workspace(&make_workspace("w2", "r1", "other"))
            .unwrap();
        let w2_session =
            f.db.default_session_id_for_workspace("w2")
                .unwrap()
                .unwrap();
        let (_, survivor) = f.run_with_log(&w2_session);

        f.db.delete_workspace("w1").unwrap();
        assert!(!first.exists());
        assert!(!second.exists());
        assert!(survivor.exists());

        f.db.delete_repository_with_summaries("r1").unwrap();
        assert!(!survivor.exists());
    }

    #[test]
    fn child_run_logs_follow_their_rows_on_every_delete_path() {
        type Delete = fn(&Database);
        let paths: [(&str, Delete); 5] = [
            ("delete_workspace", |db| db.delete_workspace("w1").unwrap()),
            ("delete_workspace_with_summary", |db| {
                db.delete_workspace_with_summary("w1").unwrap()
            }),
            ("delete_repository", |db| {
                db.delete_repository("r1").unwrap()
            }),
            ("delete_repository_with_summaries", |db| {
                db.delete_repository_with_summaries("r1").unwrap()
            }),
            ("try_delete_archived_workspace + housekeeping", |db| {
                db.conn()
                    .execute("UPDATE workspaces SET status='archived' WHERE id='w1'", [])
                    .unwrap();
                let work = db
                    .try_delete_archived_workspace_deferring_housekeeping("w1")
                    .unwrap()
                    .unwrap();
                db.run_post_delete_housekeeping(work);
            }),
        ];
        for (name, delete) in paths {
            let f = Fixture::new();
            let (_, log) = f.run_with_log(&f.session);
            delete(&f.db);
            assert!(!log.exists(), "{name} left the log behind");
        }
    }
}
