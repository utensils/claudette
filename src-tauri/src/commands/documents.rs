//! Thin commands over `claudette::documents` for the library, the pane and
//! the review view. Each one opens a fresh connection, calls the core and
//! maps the result; the rules live in the core crate. Restore, pin, archive
//! and metadata edits are user actions and are not gated by the publish
//! toggle (D19); each emits `document-changed` once.

use std::path::PathBuf;

use tauri::{AppHandle, State};

use claudette::agent_mcp::documents::{DocumentChange, DocumentChangeKind};
use claudette::db::Database;
use claudette::documents::export::{ExportedDocument, clear_temp_dir};
use claudette::documents::store::DocumentStore;
use claudette::model::{
    DiffKind, Document, DocumentDiff, DocumentMetaResult, DocumentMetaUpdate, DocumentSearch,
    DocumentSearchHit, DocumentVersion, DocumentVersionContent, DocumentWriteResult,
};

use crate::document_events::{DocumentChangedPayload, emit_document_changed};
use crate::state::AppState;

/// Open a connection and run `f` against the default document store on a
/// blocking thread, so a large HTML read never stalls the async runtime.
async fn with_store<T, F>(state: &State<'_, AppState>, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&DocumentStore<'_>) -> Result<T, claudette::documents::error::DocumentError>
        + Send
        + 'static,
{
    let db_path = state.db_path.clone();
    tokio::task::spawn_blocking(move || {
        let db = Database::open(&db_path).map_err(|e| e.to_string())?;
        f(&DocumentStore::open_default(&db)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn changed(app: &AppHandle, document_id: &str, version: u32, kind: DocumentChangeKind) {
    emit_document_changed(
        app,
        &DocumentChangedPayload::from_user(DocumentChange {
            document_id: document_id.to_string(),
            version,
            kind,
        }),
    );
}

#[tauri::command]
pub async fn documents_search(
    query: DocumentSearch,
    state: State<'_, AppState>,
) -> Result<Vec<DocumentSearchHit>, String> {
    with_store(&state, move |s| s.search(&query)).await
}

/// How many documents `documents_search` would find with no limit.
#[tauri::command]
pub async fn documents_count(
    query: DocumentSearch,
    state: State<'_, AppState>,
) -> Result<u64, String> {
    with_store(&state, move |s| s.count(&query)).await
}

#[tauri::command]
pub async fn documents_get(id: String, state: State<'_, AppState>) -> Result<Document, String> {
    with_store(&state, move |s| s.get(&id)).await
}

/// One version with its HTML and text; `number: None` is the current one.
#[tauri::command]
pub async fn documents_get_version(
    id: String,
    number: Option<u32>,
    state: State<'_, AppState>,
) -> Result<DocumentVersionContent, String> {
    with_store(&state, move |s| s.get_version(&id, number)).await
}

/// Every version, newest first, without HTML.
#[tauri::command]
pub async fn documents_versions(
    id: String,
    state: State<'_, AppState>,
) -> Result<Vec<DocumentVersion>, String> {
    with_store(&state, move |s| s.list_versions(&id)).await
}

#[tauri::command]
pub async fn documents_diff(
    id: String,
    from: u32,
    to: u32,
    kind: DiffKind,
    state: State<'_, AppState>,
) -> Result<DocumentDiff, String> {
    with_store(&state, move |s| s.diff(&id, from, to, kind)).await
}

/// Copy version `number` into a new current version (source `restore`,
/// authored by the user). `base_version` is the version the user saw as
/// current; a stale one fails with a conflict.
#[tauri::command]
pub async fn documents_restore(
    id: String,
    number: u32,
    base_version: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DocumentWriteResult, String> {
    let r = with_store(&state, move |s| s.restore(&id, number, base_version)).await?;
    changed(
        &app,
        &r.document.id,
        r.version.number,
        DocumentChangeKind::Restored,
    );
    Ok(r)
}

#[tauri::command]
pub async fn documents_set_pinned(
    id: String,
    pinned: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DocumentMetaResult, String> {
    let r = with_store(&state, move |s| s.set_pinned(&id, pinned)).await?;
    changed(
        &app,
        &r.document.id,
        r.document.current_version,
        DocumentChangeKind::Meta,
    );
    Ok(r)
}

#[tauri::command]
pub async fn documents_set_archived(
    id: String,
    archived: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DocumentMetaResult, String> {
    let r = with_store(&state, move |s| s.set_archived(&id, archived)).await?;
    changed(
        &app,
        &r.document.id,
        r.document.current_version,
        DocumentChangeKind::Meta,
    );
    Ok(r)
}

/// Title, description or tags (`tags` replaces the list). Creates no version.
#[tauri::command]
pub async fn documents_update_meta(
    id: String,
    update: DocumentMetaUpdate,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DocumentMetaResult, String> {
    let r = with_store(&state, move |s| s.update_meta(&id, &update)).await?;
    changed(
        &app,
        &r.document.id,
        r.document.current_version,
        DocumentChangeKind::Meta,
    );
    Ok(r)
}

/// The file name the export dialog should offer, e.g. `weekly-report-v3.html`.
#[tauri::command]
pub async fn documents_export_file_name(
    id: String,
    number: Option<u32>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    with_store(&state, move |s| {
        s.export_html(&id, number)
            .map(|e: ExportedDocument| e.file_name)
    })
    .await
}

/// Write the version, with the meta CSP of D10, to `path` (chosen by the
/// user in a save dialog).
#[tauri::command]
pub async fn documents_export_html(
    id: String,
    number: Option<u32>,
    path: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let exported = with_store(&state, move |s| s.export_html(&id, number)).await?;
    tokio::fs::write(&path, exported.html)
        .await
        .map_err(|e| format!("Could not write {path}: {e}"))
}

/// Write the version, with the meta CSP, to a private temp file and open it
/// in the default browser. The folder is emptied at the next app start.
#[tauri::command]
pub async fn documents_open_in_browser(
    id: String,
    number: Option<u32>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let dir = temp_dir();
    let path = with_store(&state, move |s| s.write_temp_export(&id, number, &dir)).await?;
    super::shell::opener::open(&path.to_string_lossy())
        .map_err(|e| format!("Could not open {}: {e}", path.display()))
}

fn temp_dir() -> PathBuf {
    std::env::temp_dir().join("claudette-documents")
}

/// At app start, off the main thread: remove files no committed row points
/// at (D21) and the temp files "Open in browser" left behind. Failures are
/// logged and never fatal. Touches only the documents folder and the temp
/// folder, so it cannot trigger a macOS permission prompt.
pub fn spawn_startup_sweep(db_path: PathBuf) {
    std::thread::spawn(move || {
        match Database::open(&db_path) {
            Ok(db) => match DocumentStore::open_default(&db).sweep_orphans() {
                Ok(0) => {}
                Ok(n) => {
                    tracing::info!(target: "claudette::documents", removed = n, "swept orphaned document files")
                }
                Err(e) => {
                    tracing::warn!(target: "claudette::documents", error = %e, "orphaned document sweep failed")
                }
            },
            Err(e) => {
                tracing::warn!(target: "claudette::documents", error = %e, "orphaned document sweep could not open the database")
            }
        }
        if let Err(e) = clear_temp_dir(&temp_dir()) {
            tracing::warn!(target: "claudette::documents", error = %e, "could not clear exported temp files");
        }
    });
}
