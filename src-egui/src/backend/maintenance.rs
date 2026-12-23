//! Disk housekeeping for the instance that owns the data dir: the desktop's
//! one-shot checkpoint storage passes (`main.rs`) and its orphaned-document
//! sweep (`commands/documents.rs`).

use std::path::PathBuf;
use std::time::Duration;

use claudette::checkpoint_backfill as backfill;
use claudette::db::Database;
use claudette::documents::store::DocumentStore;

/// Waits for `ready` (the boot acknowledgement): a VACUUM can hold the database
/// long enough for the updater to roll a healthy upgrade back.
pub async fn run(db_path: PathBuf, documents: PathBuf, ready: impl Fn() -> bool) {
    while !ready() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let path = db_path.clone();
    let _ = tokio::task::spawn_blocking(move || sweep_documents(&path, documents)).await;
    if let Err(e) = backfill::run_backfill(&db_path).await {
        tracing::warn!(target: "claudette::db", error = %e,
            "checkpoint blob backfill failed; will retry on next launch");
        return;
    }
    // Before the reclaim, so one VACUUM returns both sets of pages.
    if let Err(e) = backfill::run_archived_checkpoint_sweep(&db_path).await {
        tracing::warn!(target: "claudette::db", error = %e,
            "archived-workspace checkpoint sweep failed; will retry on next launch");
    }
    if let Err(e) = backfill::run_post_backfill_space_reclaim(&db_path).await {
        tracing::warn!(target: "claudette::db", error = %e,
            "checkpoint space reclaim failed; will retry on next launch");
    }
}

fn sweep_documents(db_path: &std::path::Path, root: PathBuf) {
    let db = match Database::open(db_path) {
        Ok(db) => db,
        Err(e) => {
            tracing::warn!(target: "claudette::documents", error = %e, "orphaned document sweep could not open the database");
            return;
        }
    };
    let store = DocumentStore::new(&db, root);
    if let Err(e) = store.sweep_orphans() {
        tracing::warn!(target: "claudette::documents", error = %e, "orphaned document sweep failed");
    }
    // Decisions of documents written before the index existed (#1221).
    if let Err(e) = store.index_pending_decisions() {
        tracing::warn!(target: "claudette::documents", error = %e, "indexing document decisions failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_the_one_shot_passes_and_removes_orphaned_documents() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let db = Database::open(&db_path).unwrap();
        let documents = dir.path().join("documents");
        let orphan = documents.join("00000000-0000-4000-8000-000000000000");
        std::fs::create_dir_all(&orphan).unwrap();
        run(db_path, documents, || true).await;
        assert!(!orphan.exists());
        for marker in [
            "checkpoint_blob_backfill_done",
            "checkpoint_archived_sweep_done",
        ] {
            let value = db.get_app_setting(marker).unwrap();
            assert_eq!(value.as_deref(), Some("true"), "{marker}");
        }
    }
}
