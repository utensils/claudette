//! One-time checkpoint-storage maintenance that runs as a post-boot
//! background task:
//!
//! - **Legacy blob backfill** ([`run_backfill`]) migrates legacy
//!   `checkpoint_files.content` rows into the content-addressed
//!   `checkpoint_blobs` table. Closes #940 / #942 for users whose DB filled
//!   up before dedupe shipped.
//! - **Archived-workspace sweep** ([`run_archived_checkpoint_sweep`]) purges
//!   checkpoint file snapshots for workspaces that were already archived
//!   before the per-archive purge shipped. Closes #1002 for existing DB
//!   bloat — the per-archive path (`ops::workspace::archive`) only reclaims
//!   on the `Active -> Archived` transition, so pre-existing archived rows
//!   need this retroactive one-shot.
//! - **Space reclaim** ([`run_post_backfill_space_reclaim`]) returns the
//!   freelist pages both of the above freed back to the OS with a single
//!   post-boot VACUUM.
//!
//! The backfill runs as a background tokio task after migrations complete —
//! it opens its own connection (not `Send`), batches work into small
//! transactions, and never holds the write lock long enough to starve the
//! foreground app. Progress is gated by `app_settings.checkpoint_blob_backfill_done`
//! so the task is a no-op on subsequent boots.
//!
//! Sizing: each batch loads at most `BATCH_ROW_COUNT` rows or
//! `BATCH_BYTE_BUDGET` of content bytes, whichever comes first. The byte
//! cap matters more than the row cap — a single 5 MB legacy row would
//! otherwise force loading hundreds of MB at once on a 39 GB install
//! (#942). Each batch is its own transaction so a long-running backfill
//! can't lose progress on shutdown.

use std::fmt;
use std::path::Path;

use crate::db::{Database, SQLITE_AUTO_VACUUM_FULL, SQLITE_AUTO_VACUUM_INCREMENTAL};

const BATCH_ROW_COUNT: usize = 64;
const BATCH_BYTE_BUDGET: usize = 16 * 1024 * 1024;
const BACKFILL_DONE_KEY: &str = "checkpoint_blob_backfill_done";
const SPACE_RECLAIM_DONE_KEY: &str = "checkpoint_blob_space_reclaim_done";
/// One-shot marker for the #1002 retroactive sweep of already-archived
/// workspaces. Absent/`"false"` means the sweep still needs to run.
const ARCHIVED_SWEEP_DONE_KEY: &str = "checkpoint_archived_sweep_done";
const SMALL_FREELIST_INCREMENTAL_VACUUM_PAGES: i64 = 16 * 1024;

/// Failure modes for the backfill task. Kept distinct from `rusqlite::Error`
/// so a `JoinError` from a panicked / cancelled worker doesn't masquerade
/// as a SQL conversion failure in logs and telemetry.
#[derive(Debug)]
pub enum BackfillError {
    /// A SQL operation against `checkpoint_files` / `checkpoint_blobs` /
    /// `app_settings` failed.
    Sql(rusqlite::Error),
    /// The `spawn_blocking` worker panicked or was cancelled before
    /// returning. Almost always indicates a bug or a process shutdown.
    JoinFailed(tokio::task::JoinError),
}

impl fmt::Display for BackfillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sql(e) => write!(f, "checkpoint backfill SQL error: {e}"),
            Self::JoinFailed(e) => write!(f, "checkpoint backfill worker failed: {e}"),
        }
    }
}

impl std::error::Error for BackfillError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sql(e) => Some(e),
            Self::JoinFailed(e) => Some(e),
        }
    }
}

impl From<rusqlite::Error> for BackfillError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}

impl From<tokio::task::JoinError> for BackfillError {
    fn from(e: tokio::task::JoinError) -> Self {
        Self::JoinFailed(e)
    }
}

/// Drive the backfill loop to completion. Returns once every legacy row
/// has been migrated or there are no legacy rows to begin with.
///
/// The entire loop runs inside a single `spawn_blocking` worker that owns
/// one `Database` connection — opening a fresh DB per batch (as an
/// earlier version did) cost a migration scan, pragma reapply, and
/// busy-timeout setup tens of thousands of times on a multi-GB legacy
/// install. Each batch is still its own transaction, so the SQLite write
/// lock is only held for the duration of a single batch's writes —
/// foreground commands queued on `busy_timeout` get to interleave between
/// our commits.
pub async fn run_backfill(db_path: &Path) -> Result<(), BackfillError> {
    let path = db_path.to_path_buf();
    tokio::task::spawn_blocking(move || run_backfill_blocking(&path))
        .await
        .map_err(BackfillError::JoinFailed)?
}

/// Reclaim the SQLite freelist left behind by the #940 legacy checkpoint
/// backfill after the frontend has acknowledged a healthy boot.
///
/// This intentionally stays separate from [`run_backfill`]. The backfill
/// itself is many tiny transactions; reclaiming gigabytes of free pages can
/// block SQLite writers long enough to trip the updater's boot probation if
/// it starts before `boot_ok`. The Tauri shell owns that lifecycle signal and
/// calls this only after boot is acknowledged.
pub async fn run_post_backfill_space_reclaim(db_path: &Path) -> Result<(), BackfillError> {
    let path = db_path.to_path_buf();
    tokio::task::spawn_blocking(move || run_post_backfill_space_reclaim_blocking(&path))
        .await
        .map_err(BackfillError::JoinFailed)?
}

/// One-time retroactive purge of checkpoint file snapshots for workspaces
/// that were already `archived` when the #1002 per-archive purge shipped.
///
/// Run this AFTER [`run_backfill`] and BEFORE
/// [`run_post_backfill_space_reclaim`]: when the sweep actually deletes
/// rows it re-arms the shared space-reclaim marker, so the single post-boot
/// VACUUM downstream reclaims the freelist this purge creates in the same
/// pass as any #940 dedup freelist — no second file rewrite. Gated by
/// `app_settings.checkpoint_archived_sweep_done` so it's a no-op on every
/// subsequent boot.
pub async fn run_archived_checkpoint_sweep(db_path: &Path) -> Result<(), BackfillError> {
    let path = db_path.to_path_buf();
    tokio::task::spawn_blocking(move || run_archived_checkpoint_sweep_blocking(&path))
        .await
        .map_err(BackfillError::JoinFailed)?
}

fn run_backfill_blocking(db_path: &Path) -> Result<(), BackfillError> {
    let db = Database::open(db_path)?;

    let total_legacy = db.count_legacy_checkpoint_file_rows()?;
    if total_legacy == 0 {
        db.set_app_setting(BACKFILL_DONE_KEY, "true")?;
        return Ok(());
    }

    if db
        .get_app_setting(BACKFILL_DONE_KEY)?
        .is_some_and(|v| v == "true")
    {
        tracing::warn!(
            target: "claudette::db",
            issue = 940,
            legacy_rows = total_legacy,
            "checkpoint blob backfill marker was stale; resuming legacy row migration"
        );
    }

    tracing::info!(
        target: "claudette::db",
        legacy_rows = total_legacy,
        "starting checkpoint blob backfill"
    );

    let mut migrated_total: usize = 0;
    loop {
        let migrated =
            db.migrate_legacy_checkpoint_file_batch(BATCH_ROW_COUNT, BATCH_BYTE_BUDGET)?;
        if migrated == 0 {
            break;
        }
        migrated_total += migrated;
    }
    db.set_app_setting(BACKFILL_DONE_KEY, "true")?;
    if migrated_total > 0 {
        db.set_app_setting(SPACE_RECLAIM_DONE_KEY, "false")?;
    }
    tracing::info!(
        target: "claudette::db",
        migrated_rows = migrated_total,
        "checkpoint blob backfill complete"
    );
    Ok(())
}

fn run_post_backfill_space_reclaim_blocking(db_path: &Path) -> Result<(), BackfillError> {
    let db = Database::open(db_path)?;

    if db
        .get_app_setting(SPACE_RECLAIM_DONE_KEY)?
        .is_some_and(|v| v == "true")
    {
        return Ok(());
    }

    if db
        .get_app_setting(BACKFILL_DONE_KEY)?
        .is_none_or(|v| v != "true")
    {
        return Ok(());
    }

    let initial_freelist = db.freelist_page_count()?;
    let mode = db.auto_vacuum_mode()?;
    if initial_freelist <= 0 {
        db.set_app_setting(SPACE_RECLAIM_DONE_KEY, "true")?;
        return Ok(());
    }

    tracing::info!(
        target: "claudette::db",
        issue = 940,
        auto_vacuum = mode,
        freelist_pages = initial_freelist,
        "starting post-backfill checkpoint space reclaim"
    );

    if mode == SQLITE_AUTO_VACUUM_FULL {
        db.set_app_setting(SPACE_RECLAIM_DONE_KEY, "true")?;
        tracing::info!(
            target: "claudette::db",
            issue = 940,
            freelist_pages = initial_freelist,
            "checkpoint space reclaim skipped because FULL auto-vacuum is already active"
        );
        return Ok(());
    }

    if mode != SQLITE_AUTO_VACUUM_INCREMENTAL {
        // Legacy DBs that predate auto-vacuum support need one full VACUUM
        // to rewrite the file with pointer-map pages. Do this only after
        // `boot_ok`; running it from Database::open can trip the 20s upgrade
        // guard on the exact multi-GB #940 databases this feature repairs.
        let converted = db.ensure_incremental_auto_vacuum()?;
        db.set_app_setting(SPACE_RECLAIM_DONE_KEY, "true")?;
        tracing::info!(
            target: "claudette::db",
            issue = 940,
            converted,
            "checkpoint space reclaim complete after auto-vacuum conversion"
        );
        return Ok(());
    }

    if initial_freelist <= SMALL_FREELIST_INCREMENTAL_VACUUM_PAGES {
        let mut reclaimed_pages = 0;
        let mut chunks = 0;
        loop {
            let before = db.freelist_page_count()?;
            if before == 0 {
                break;
            }
            let reclaimed =
                db.incremental_vacuum_for_space_reclaim(SMALL_FREELIST_INCREMENTAL_VACUUM_PAGES)?;
            chunks += 1;
            reclaimed_pages += reclaimed;
            if reclaimed == 0 {
                break;
            }
        }
        let remaining_pages = db.freelist_page_count()?;
        if remaining_pages == 0 {
            db.set_app_setting(SPACE_RECLAIM_DONE_KEY, "true")?;
        }
        tracing::info!(
            target: "claudette::db",
            issue = 940,
            initial_pages = initial_freelist,
            chunks,
            reclaimed_pages,
            remaining_pages,
            "checkpoint space reclaim complete after incremental vacuum"
        );
        return Ok(());
    }

    // `PRAGMA incremental_vacuum(N)` is excellent for small steady-state
    // deletes, but on the real #940 DB the large freed-page set was so
    // fragmented that each invocation only truncated one tail page regardless
    // of N. For large post-backfill freelists, a post-boot full VACUUM is the
    // practical maintenance operation: it rewrites the file once, compacts
    // the fragmented freelist, and leaves incremental auto-vacuum active for
    // future steady-state cleanup.
    db.vacuum_for_space_reclaim()?;
    let remaining_pages = db.freelist_page_count()?;
    if remaining_pages == 0 {
        db.set_app_setting(SPACE_RECLAIM_DONE_KEY, "true")?;
    }
    tracing::info!(
        target: "claudette::db",
        issue = 940,
        initial_pages = initial_freelist,
        remaining_pages,
        "checkpoint space reclaim complete after post-boot VACUUM"
    );
    Ok(())
}

fn run_archived_checkpoint_sweep_blocking(db_path: &Path) -> Result<(), BackfillError> {
    let db = Database::open(db_path)?;

    if db
        .get_app_setting(ARCHIVED_SWEEP_DONE_KEY)?
        .is_some_and(|v| v == "true")
    {
        return Ok(());
    }

    let purged = db.purge_archived_workspaces_checkpoint_files()?;
    db.set_app_setting(ARCHIVED_SWEEP_DONE_KEY, "true")?;

    if purged > 0 {
        // Re-arm the shared reclaim marker so the downstream post-boot VACUUM
        // returns the pages this purge just freed. Mirrors `run_backfill`
        // resetting the same marker after a dedup migration — a single
        // reclaim pass then covers both freelists.
        db.set_app_setting(SPACE_RECLAIM_DONE_KEY, "false")?;
    }

    tracing::info!(
        target: "claudette::db",
        issue = 1002,
        purged_rows = purged,
        "archived-workspace checkpoint sweep complete"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CheckpointFile;
    use tempfile::tempdir;

    const SEED_SQL: &str = "\
        INSERT INTO repositories (id, name, path) VALUES ('r1', 'r', '/tmp/r'); \
        INSERT INTO workspaces (id, repository_id, name, branch_name, status) \
        VALUES ('ws1', 'r1', 'w', 'main', 'active'); \
        INSERT INTO chat_sessions (id, workspace_id, name, sort_order, status) \
        VALUES ('s1', 'ws1', 'Main', 0, 'active'); \
        INSERT INTO conversation_checkpoints (id, workspace_id, chat_session_id, message_id, turn_index, message_count) \
        VALUES ('cp1', 'ws1', 's1', 'm1', 0, 0);";

    /// Seed two legacy rows with the same content (no dedupe done yet),
    /// run the backfill, and verify they collapse to one blob.
    #[tokio::test]
    async fn backfill_dedupes_identical_legacy_rows() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");

        // Seed legacy rows directly via raw INSERTs into checkpoint_files —
        // skipping the dedupe path so we end up with content-bearing,
        // blob_sha256=NULL rows that look like pre-fix data.
        {
            let db = Database::open(&db_path).unwrap();
            db.execute_batch(SEED_SQL).unwrap();
            db.execute_batch(
                "INSERT INTO checkpoint_files
                   (id, checkpoint_id, file_path, content, blob_sha256, file_mode)
                 VALUES
                   ('f1', 'cp1', 'a.txt', x'68656c6c6f', NULL, 33188),
                   ('f2', 'cp1', 'b.txt', x'68656c6c6f', NULL, 33188),
                   ('f3', 'cp1', 'c.bin', x'00010203', NULL, 33188);",
            )
            .unwrap();
        }

        run_backfill(&db_path).await.unwrap();

        let db = Database::open(&db_path).unwrap();
        // Two unique blobs: "hello" and 0x00010203.
        let blob_count: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM checkpoint_blobs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(blob_count, 2);
        // All legacy rows have been migrated to references.
        assert_eq!(db.count_legacy_checkpoint_file_rows().unwrap(), 0);
        // And the read path materializes the same bytes back.
        let files = db.get_checkpoint_files("cp1").unwrap();
        assert_eq!(files.len(), 3);
        for f in &files {
            assert!(f.blob_sha256.is_some());
            assert!(f.content.is_some());
        }
        // Backfill marker is set.
        let done = db.get_app_setting(BACKFILL_DONE_KEY).unwrap();
        assert_eq!(done.as_deref(), Some("true"));
    }

    /// Re-running the backfill on a clean DB is a cheap no-op (just reads
    /// the marker).
    #[tokio::test]
    async fn backfill_is_idempotent() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        {
            let db = Database::open(&db_path).unwrap();
            db.execute_batch(SEED_SQL).unwrap();
        }

        run_backfill(&db_path).await.unwrap();
        run_backfill(&db_path).await.unwrap();
    }

    /// The completion marker is an optimization, not the source of truth.
    /// A second process running an older build can write legacy rows after
    /// the marker was set; the next pass must resume rather than trusting
    /// the stale flag.
    #[tokio::test]
    async fn backfill_resumes_when_done_marker_is_stale() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");

        {
            let db = Database::open(&db_path).unwrap();
            db.execute_batch(SEED_SQL).unwrap();
            db.set_app_setting(BACKFILL_DONE_KEY, "true").unwrap();
            db.set_app_setting(SPACE_RECLAIM_DONE_KEY, "true").unwrap();
            db.execute_batch(
                "INSERT INTO checkpoint_files
                   (id, checkpoint_id, file_path, content, blob_sha256, file_mode)
                 VALUES
                   ('late-f1', 'cp1', 'late.txt', x'68656c6c6f', NULL, 33188);",
            )
            .unwrap();
            assert_eq!(db.count_legacy_checkpoint_file_rows().unwrap(), 1);
        }

        run_backfill(&db_path).await.unwrap();

        let db = Database::open(&db_path).unwrap();
        assert_eq!(db.count_legacy_checkpoint_file_rows().unwrap(), 0);
        let files = db.get_checkpoint_files("cp1").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].content.as_deref(), Some(b"hello".as_slice()));
        assert!(files[0].blob_sha256.is_some());
        assert_eq!(
            db.get_app_setting(SPACE_RECLAIM_DONE_KEY)
                .unwrap()
                .as_deref(),
            Some("false")
        );
    }

    /// Fresh writes via the dedupe path don't need backfilling at all —
    /// `content` is already NULL'd and `blob_sha256` is set. The backfill
    /// should ignore them and only touch true legacy rows.
    #[tokio::test]
    async fn backfill_ignores_already_deduped_rows() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");

        {
            let db = Database::open(&db_path).unwrap();
            db.execute_batch(SEED_SQL).unwrap();
            db.insert_checkpoint_files(&[CheckpointFile {
                id: "f1".into(),
                checkpoint_id: "cp1".into(),
                file_path: "a.txt".into(),
                content: Some(b"hello".to_vec()),
                blob_sha256: None,
                file_mode: 33188,
            }])
            .unwrap();
            assert_eq!(db.count_legacy_checkpoint_file_rows().unwrap(), 0);
        }

        run_backfill(&db_path).await.unwrap();
        let db = Database::open(&db_path).unwrap();
        let blob_count: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM checkpoint_blobs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(blob_count, 1);
    }

    #[tokio::test]
    async fn post_backfill_space_reclaim_waits_for_backfill_done_marker() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        {
            let db = Database::open(&db_path).unwrap();
            db.execute_batch(
                "CREATE TABLE reclaim_probe (id INTEGER PRIMARY KEY, payload BLOB);
                 INSERT INTO reclaim_probe (payload) VALUES (zeroblob(1048576));
                 DELETE FROM reclaim_probe;",
            )
            .unwrap();
            assert!(db.freelist_page_count().unwrap() > 0);
        }

        run_post_backfill_space_reclaim(&db_path).await.unwrap();

        let db = Database::open(&db_path).unwrap();
        assert!(
            db.get_app_setting(SPACE_RECLAIM_DONE_KEY)
                .unwrap()
                .is_none(),
            "space reclaim must not mark done before the #940 backfill marker exists"
        );
        assert!(
            db.freelist_page_count().unwrap() > 0,
            "space reclaim should not run before backfill completion"
        );
    }

    #[tokio::test]
    async fn post_backfill_space_reclaim_drains_incremental_freelist() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        {
            let db = Database::open(&db_path).unwrap();
            db.execute_batch(
                "CREATE TABLE reclaim_probe (id INTEGER PRIMARY KEY, payload BLOB);
                 INSERT INTO reclaim_probe (payload) VALUES (zeroblob(1048576));
                 DELETE FROM reclaim_probe;",
            )
            .unwrap();
            assert!(db.freelist_page_count().unwrap() > 0);
            db.set_app_setting(BACKFILL_DONE_KEY, "true").unwrap();
        }

        run_post_backfill_space_reclaim(&db_path).await.unwrap();

        let db = Database::open(&db_path).unwrap();
        assert_eq!(db.freelist_page_count().unwrap(), 0);
        assert_eq!(
            db.get_app_setting(SPACE_RECLAIM_DONE_KEY)
                .unwrap()
                .as_deref(),
            Some("true")
        );
    }

    #[tokio::test]
    async fn post_backfill_space_reclaim_converts_legacy_none_auto_vacuum_db() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("legacy.db");
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "PRAGMA auto_vacuum=NONE;
                 CREATE TABLE preexisting_table (id INTEGER PRIMARY KEY, payload BLOB);
                 INSERT INTO preexisting_table (payload) VALUES (zeroblob(4194304));
                 DELETE FROM preexisting_table;",
            )
            .unwrap();
        }
        {
            let db = Database::open(&db_path).unwrap();
            assert_ne!(
                db.auto_vacuum_mode().unwrap(),
                SQLITE_AUTO_VACUUM_INCREMENTAL
            );
            // The migrations build their tables from the freed pages. Without
            // any left there is nothing to reclaim, and nothing is converted.
            assert!(db.freelist_page_count().unwrap() > 0);
            db.set_app_setting(BACKFILL_DONE_KEY, "true").unwrap();
        }

        run_post_backfill_space_reclaim(&db_path).await.unwrap();

        let db = Database::open(&db_path).unwrap();
        assert_eq!(
            db.auto_vacuum_mode().unwrap(),
            SQLITE_AUTO_VACUUM_INCREMENTAL
        );
        assert_eq!(
            db.get_app_setting(SPACE_RECLAIM_DONE_KEY)
                .unwrap()
                .as_deref(),
            Some("true")
        );
    }

    // --- #1002 archived-workspace sweep ---

    /// Seeds one active and one archived workspace, each with one checkpoint.
    const SWEEP_SEED_SQL: &str = "\
        INSERT INTO repositories (id, name, path) VALUES ('r1', 'r', '/tmp/r'); \
        INSERT INTO workspaces (id, repository_id, name, branch_name, status) \
        VALUES ('active-ws', 'r1', 'a', 'main', 'active'), \
               ('arch-ws', 'r1', 'b', 'feat', 'archived'); \
        INSERT INTO chat_sessions (id, workspace_id, name, sort_order, status) \
        VALUES ('s-a', 'active-ws', 'A', 0, 'active'), \
               ('s-b', 'arch-ws', 'B', 0, 'active'); \
        INSERT INTO conversation_checkpoints (id, workspace_id, chat_session_id, message_id, turn_index, message_count) \
        VALUES ('cp-a', 'active-ws', 's-a', 'm1', 0, 0), \
               ('cp-b', 'arch-ws', 's-b', 'm2', 0, 0);";

    fn file_row(id: &str, cp: &str, path: &str, bytes: &[u8]) -> CheckpointFile {
        CheckpointFile {
            id: id.into(),
            checkpoint_id: cp.into(),
            file_path: path.into(),
            content: Some(bytes.to_vec()),
            blob_sha256: None,
            file_mode: 33188,
        }
    }

    fn blob_count(db: &Database) -> i64 {
        db.conn()
            .query_row("SELECT COUNT(*) FROM checkpoint_blobs", [], |r| r.get(0))
            .unwrap()
    }

    /// The retroactive sweep purges the archived workspace's checkpoint
    /// files (and its now-orphan blob), keeps the active workspace's
    /// snapshot, sets its done marker, and re-arms the shared space-reclaim
    /// marker so the downstream VACUUM drains the pages it freed.
    #[tokio::test]
    async fn archived_sweep_purges_archived_keeps_active() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        {
            let db = Database::open(&db_path).unwrap();
            db.execute_batch(SWEEP_SEED_SQL).unwrap();
            db.insert_checkpoint_files(&[
                file_row("fa", "cp-a", "a.bin", b"active-bytes"),
                file_row("fb", "cp-b", "b.bin", b"archived-bytes"),
            ])
            .unwrap();
            assert_eq!(blob_count(&db), 2);
        }

        run_archived_checkpoint_sweep(&db_path).await.unwrap();

        let db = Database::open(&db_path).unwrap();
        // Active workspace keeps its snapshot; archived is purged.
        assert_eq!(db.get_checkpoint_files("cp-a").unwrap().len(), 1);
        assert!(db.get_checkpoint_files("cp-b").unwrap().is_empty());
        // The archived-only blob is GC'd; the active one survives.
        assert_eq!(blob_count(&db), 1);
        // Archived checkpoint metadata survives (chat history intact).
        assert_eq!(db.list_checkpoints("arch-ws").unwrap().len(), 1);
        // Done marker set; reclaim re-armed because rows were purged.
        assert_eq!(
            db.get_app_setting(ARCHIVED_SWEEP_DONE_KEY)
                .unwrap()
                .as_deref(),
            Some("true")
        );
        assert_eq!(
            db.get_app_setting(SPACE_RECLAIM_DONE_KEY)
                .unwrap()
                .as_deref(),
            Some("false")
        );
    }

    /// The done marker gates the sweep: a DB that already ran it (or a
    /// second run) leaves archived snapshots untouched and doesn't re-arm
    /// the reclaim marker.
    #[tokio::test]
    async fn archived_sweep_is_marker_gated() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        {
            let db = Database::open(&db_path).unwrap();
            db.execute_batch(SWEEP_SEED_SQL).unwrap();
            db.insert_checkpoint_files(&[file_row("fb", "cp-b", "b.bin", b"archived-bytes")])
                .unwrap();
            db.set_app_setting(ARCHIVED_SWEEP_DONE_KEY, "true").unwrap();
        }

        run_archived_checkpoint_sweep(&db_path).await.unwrap();

        let db = Database::open(&db_path).unwrap();
        assert_eq!(
            db.get_checkpoint_files("cp-b").unwrap().len(),
            1,
            "a set done-marker must make the sweep a no-op"
        );
        assert!(
            db.get_app_setting(SPACE_RECLAIM_DONE_KEY)
                .unwrap()
                .is_none(),
            "a no-op sweep must not re-arm space reclaim"
        );
    }
}
