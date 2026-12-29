//! Thin commands over `claudette::documents` for the library, the pane and
//! the review view. Each one opens a fresh connection, calls the core and
//! maps the result; the rules live in the core crate. Restore, pin, archive
//! and metadata edits are user actions and are not gated by the publish
//! toggle (D19); each emits `document-changed` once.

use std::path::PathBuf;

use tauri::{AppHandle, State};

use claudette::agent_mcp::documents::{DocumentChange, DocumentChangeKind};
use claudette::db::Database;
use claudette::documents::error::DocumentError;
use claudette::documents::export::{ExportedDocument, clear_temp_dir, export_dir};
use claudette::documents::store::DocumentStore;
use claudette::model::{
    DecisionFilter, DiffKind, Document, DocumentAcceptResult, DocumentDecision, DocumentDiff,
    DocumentFacets, DocumentMetaResult, DocumentMetaUpdate, DocumentSearch, DocumentSearchHit,
    DocumentVersion, DocumentVersionContent, DocumentWriteResult,
};

use crate::document_events::{DocumentChangedPayload, emit_document_changed};
use crate::state::AppState;

/// Open a connection and run `f` against the default document store on a
/// blocking thread, so a large HTML read never stalls the async runtime.
async fn with_store<T, F>(state: &State<'_, AppState>, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&DocumentStore<'_>) -> Result<T, DocumentError> + Send + 'static,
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

/// The values the library's filters offer: only those the shown documents
/// have (archived ones when `archived`, the rest otherwise).
#[tauri::command]
pub async fn documents_facets(
    archived: Option<bool>,
    state: State<'_, AppState>,
) -> Result<DocumentFacets, String> {
    with_store(&state, move |s| s.facets(archived.unwrap_or(false))).await
}

/// The decisions of every document's current version, newest first, for
/// the Decisions view.
#[tauri::command]
pub async fn documents_decisions(
    filter: DecisionFilter,
    state: State<'_, AppState>,
) -> Result<Vec<DocumentDecision>, String> {
    with_store(&state, move |s| s.decisions(&filter)).await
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

/// Restore, then announce it once through `emit` (and not at all when the
/// restore fails). The command passes the real emitter; tests count calls.
fn restore_and_notify(
    store: &DocumentStore<'_>,
    id: &str,
    number: u32,
    base_version: u32,
    emit: impl FnOnce(DocumentChangedPayload),
) -> Result<DocumentWriteResult, DocumentError> {
    let r = store.restore(id, number, base_version)?;
    emit(DocumentChangedPayload::from_user(DocumentChange {
        document_id: r.document.id.clone(),
        version: r.version.number,
        kind: DocumentChangeKind::Restored,
    }));
    Ok(r)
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
    with_store(&state, move |s| {
        restore_and_notify(s, &id, number, base_version, |p| {
            emit_document_changed(&app, &p)
        })
    })
    .await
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

/// Accept, then announce the accepted document and the one it superseded
/// (if any) through `emit`; nothing when the accept fails.
fn accept_and_notify(
    store: &DocumentStore<'_>,
    id: &str,
    expected_version: u32,
    mut emit: impl FnMut(DocumentChangedPayload),
) -> Result<DocumentAcceptResult, DocumentError> {
    let r = store.accept(id, expected_version)?;
    for d in std::iter::once(&r.document).chain(r.superseded.as_ref()) {
        emit(DocumentChangedPayload::from_user(DocumentChange {
            document_id: d.id.clone(),
            version: d.current_version,
            kind: DocumentChangeKind::Meta,
        }));
    }
    Ok(r)
}

/// The user accepts a document (D5). `expected_version` is the version the
/// user is viewing; a newer current version fails with a version conflict.
/// GUI only: there is no agent tool, IPC method or remote route for this, so
/// an agent can only propose it.
#[tauri::command]
pub async fn documents_accept(
    id: String,
    expected_version: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DocumentAcceptResult, String> {
    with_store(&state, move |s| {
        accept_and_notify(s, &id, expected_version, |p| {
            emit_document_changed(&app, &p)
        })
    })
    .await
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
    let exported = with_store(&state, move |s| {
        s.export_html_with_kit(&id, number, crate::doc_kit::kit_js().as_deref())
    })
    .await?;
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
    let path = with_store(&state, move |s| {
        s.write_temp_export_with_kit(
            &id,
            number,
            &export_dir(),
            crate::doc_kit::kit_js().as_deref(),
        )
    })
    .await?;
    super::shell::opener::open(&path.to_string_lossy())
        .map_err(|e| format!("Could not open {}: {e}", path.display()))
}

/// Once boot is confirmed (like the checkpoint maintenance, so a slow disk
/// never delays the rollback window), on a blocking thread: remove files no
/// committed row points at (D21) and the files "Open in browser" left in the
/// export folder, then index the decisions of documents written before the
/// decisions index existed (#1221; reads do it too, this only gets ahead). The orphan walk keeps the store's write lock, which the
/// blob rules rely on. Failures are logged and never fatal. Touches only the
/// app's own data folder, so it cannot trigger a macOS permission prompt.
pub fn spawn_startup_sweep(
    db_path: PathBuf,
    boot: std::sync::Arc<crate::boot_probation::BootProbationState>,
) {
    tauri::async_runtime::spawn(async move {
        boot.wait_until_acknowledged().await;
        let _ = tokio::task::spawn_blocking(move || {
            match Database::open(&db_path) {
                Ok(db) => {
                    let store = DocumentStore::open_default(&db);
                    match store.sweep_orphans() {
                        Ok(0) => {}
                        Ok(n) => tracing::info!(target: "claudette::documents", removed = n, "swept orphaned document files"),
                        Err(e) => tracing::warn!(target: "claudette::documents", error = %e, "orphaned document sweep failed"),
                    }
                    match store.index_pending_decisions() {
                        Ok(o) if o.indexed == 0 && o.failed == 0 => {}
                        Ok(o) => tracing::info!(target: "claudette::documents", indexed = o.indexed, failed = o.failed, "indexed document decisions"),
                        Err(e) => tracing::warn!(target: "claudette::documents", error = %e, "indexing document decisions failed"),
                    }
                }
                Err(e) => tracing::warn!(target: "claudette::documents", error = %e, "orphaned document sweep could not open the database"),
            }
            if let Err(e) = clear_temp_dir(&export_dir()) {
                tracing::warn!(target: "claudette::documents", error = %e, "could not clear exported files");
            }
        })
        .await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::model::{
        DocumentAuthor, DocumentEdit, DocumentSource, NewDocument, WriteOrigin, WriteSource,
    };

    fn agent() -> WriteOrigin {
        WriteOrigin {
            source: WriteSource::Mcp,
            author: DocumentAuthor {
                harness: Some("claude_code".into()),
                chat_session_id: Some("s1".into()),
                ..Default::default()
            },
        }
    }

    #[test]
    fn restore_is_a_user_authored_restore_version_with_one_restored_change() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("claudette.db")).unwrap();
        let store = DocumentStore::new(&db, dir.path().join("documents"));
        let created = store
            .create(
                &NewDocument {
                    title: Some("Report".into()),
                    html: "<p>one</p>".into(),
                    ..Default::default()
                },
                &agent(),
            )
            .unwrap();
        let id = created.document.id;
        store
            .edit(
                &id,
                1,
                &[DocumentEdit {
                    old_string: "one".into(),
                    new_string: "two".into(),
                }],
                None,
                &agent(),
            )
            .unwrap();

        let mut emitted = Vec::new();
        let r = restore_and_notify(&store, &id, 1, 2, |p| emitted.push(p)).unwrap();

        assert_eq!(r.version.number, 3);
        assert_eq!(r.version.source, DocumentSource::Restore);
        assert_eq!(r.version.restored_from, Some(1));
        // Authored by the user: no harness, workspace or chat link.
        assert_eq!(r.version.author.harness, None);
        assert_eq!(r.version.author.chat_session_id, None);
        assert_eq!(store.get_version(&id, None).unwrap().html, "<p>one</p>");
        // Exactly one event, for the new version.
        assert_eq!(
            emitted,
            vec![DocumentChangedPayload::from_user(DocumentChange {
                document_id: id.clone(),
                version: 3,
                kind: DocumentChangeKind::Restored,
            })]
        );
        // A stale base is refused and emits nothing.
        let mut refused = Vec::new();
        assert!(restore_and_notify(&store, &id, 1, 2, |p| refused.push(p)).is_err());
        assert!(refused.is_empty());
    }

    /// Accepting a document that supersedes another announces both, once
    /// each; a refused accept announces nothing.
    #[test]
    fn accept_announces_both_documents() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("claudette.db")).unwrap();
        let store = DocumentStore::new(&db, dir.path().join("documents"));
        let create = |title: &str| {
            store
                .create(
                    &NewDocument {
                        title: Some(title.into()),
                        html: "<p>x</p>".into(),
                        ..Default::default()
                    },
                    &agent(),
                )
                .unwrap()
                .document
                .id
        };
        let old = create("Old");
        let new = create("New");
        store
            .update_meta(
                &new,
                &DocumentMetaUpdate {
                    supersedes: Some(old.clone()),
                    ..Default::default()
                },
            )
            .unwrap();

        let mut emitted = Vec::new();
        let r = accept_and_notify(&store, &new, 1, |p| emitted.push(p)).unwrap();
        assert_eq!(r.superseded.unwrap().id, old);
        let ids: Vec<&str> = emitted.iter().map(|p| p.document_id.as_str()).collect();
        assert_eq!(ids, vec![new.as_str(), old.as_str()]);
        assert!(emitted.iter().all(|p| p.kind == DocumentChangeKind::Meta));

        let mut refused = Vec::new();
        assert!(accept_and_notify(&store, &new, 1, |p| refused.push(p)).is_err());
        assert!(refused.is_empty());
    }
}
