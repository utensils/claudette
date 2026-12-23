//! Documents bridge: the library, the Decisions view and the document
//! pane, each a call into `claudette::documents` on a fresh connection.
//!
//! The reads and user actions are (`documents_search`,
//! `documents_count`, `documents_facets`, `documents_decisions`,
//! `documents_get_version`, `documents_versions`, `documents_diff`,
//! `documents_restore`, `documents_set_pinned`, `documents_set_archived`,
//! `documents_update_meta`, `documents_accept`, `documents_open_in_browser`).
//! The rules (who may set which status, version conflicts) live in the core;
//! nothing here decides them. The sync functions take a [`DocumentStore`] so
//! tests run them against a tempdir database and blob folder.

use claudette::db::Database;
use claudette::documents::export::{clear_temp_dir, export_dir};
use claudette::documents::store::DocumentStore;
use claudette::model::{
    DecisionFilter, DiffKind, Document, DocumentDecision, DocumentDiff, DocumentFacets,
    DocumentMetaUpdate, DocumentSearch, DocumentSearchHit, DocumentStatus, DocumentVersion,
    DocumentVersionContent, SearchScope,
};

use super::documents_failures as failures;
use super::{Event, ToastKind, Worker};

/// Most documents the library lists at once (the core's search cap).
pub const LIBRARY_LIMIT: u32 = 200;
/// Most decisions the Decisions view lists at once (the core's cap).
pub const DECISIONS_LIMIT: u32 = 500;

/// What the library asks for. The filters the library exposes: the search box, the status chips, archived, pinned
/// and the repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryQuery {
    pub query: String,
    pub status: Option<DocumentStatus>,
    pub archived: bool,
    pub pinned_only: bool,
    pub repository_id: Option<String>,
    pub workspace_id: Option<String>,
    pub harness: Option<String>,
    pub tag: Option<String>,
    pub updated_days: Option<u8>,
}

impl LibraryQuery {
    fn search(&self, status: Option<DocumentStatus>, limit: u32) -> DocumentSearch {
        let q = self.query.trim();
        DocumentSearch {
            query: (!q.is_empty()).then(|| q.to_string()),
            repository_id: self.repository_id.clone(),
            workspace_id: self.workspace_id.clone(),
            harness: self.harness.clone(),
            tags: self.tag.iter().cloned().collect(),
            updated_after: self.updated_days.map(|days| {
                (chrono::Utc::now() - chrono::Duration::days(i64::from(days))).to_rfc3339()
            }),
            pinned: self.pinned_only.then_some(true),
            archived: Some(self.archived),
            status,
            limit: Some(limit),
            ..DocumentSearch::default()
        }
    }
}

/// One library load: the shown page, how many match, and the per-status
/// counts the filter chips show (`[all, draft, in-review, accepted,
/// superseded]`, each with the other filters applied).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Library {
    pub hits: Vec<DocumentSearchHit>,
    pub count: u64,
    pub total: u64,
    pub status_counts: [u64; 5],
    pub facets: DocumentFacets,
}

/// The decisions list plus the core's notices (a document that could not
/// be indexed just now).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decisions {
    pub decisions: Vec<DocumentDecision>,
    pub warnings: Vec<String>,
}

/// An open document: its record, every version (newest first), the shown
/// version's HTML and text, and that version's file resources sidecar.
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    pub document: Document,
    pub versions: Vec<DocumentVersion>,
    pub content: DocumentVersionContent,
    pub resources: Option<serde_json::Value>,
    pub preview: std::sync::Arc<crate::views::documents::html_preview::Preview>,
    /// Titles of the documents the header refers to; absent when deleted.
    pub titles: std::collections::HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub enum DocsCmd {
    /// Documents for the composer's `@` picker.
    Mention {
        chat_session_id: String,
        query: String,
    },
    Count {
        request: u64,
    },
    Thumbnail {
        id: String,
        number: u32,
    },
    /// The document a transcript card names.
    Record {
        id: String,
    },
    /// Add a host to the documents CDN allowlist.
    AllowHost {
        host: String,
    },
    LoadLibrary {
        request: u64,
        query: Box<LibraryQuery>,
    },
    LoadDecisions {
        request: u64,
        filter: Box<DecisionFilter>,
    },
    /// Open (or switch the version of) a document; `number: None` is the
    /// current version.
    Open {
        request: u64,
        id: String,
        number: Option<u32>,
    },
    Diff {
        request: u64,
        id: String,
        from: u32,
        to: u32,
        kind: DiffKind,
    },
    /// The status menu. `Accepted` is the user's accept of `expected_version`;
    /// `Draft` / `InReview` go through the metadata rules; `Superseded` is
    /// refused by the core.
    SetStatus {
        id: String,
        status: DocumentStatus,
        expected_version: u32,
    },
    SetPinned {
        id: String,
        pinned: bool,
    },
    SetArchived {
        id: String,
        archived: bool,
    },
    Restore {
        reader_request: u64,
        id: String,
        number: u32,
        base_version: u32,
    },
    Export {
        id: String,
        number: u32,
    },
    SetTags {
        id: String,
        previous: Vec<String>,
        tags: Vec<String>,
    },
    OpenInBrowser {
        id: String,
        number: Option<u32>,
    },
}

#[derive(Debug, Clone)]
pub enum DocsUpdate {
    /// Sent ahead of an empty visible-text diff: whether the HTML differs,
    /// or `None` when that could not be told.
    HtmlChanged {
        request: u64,
        changed: Option<bool>,
    },
    Mentions {
        chat_session_id: String,
        query: String,
        hits: Vec<DocumentSearchHit>,
    },
    Restored {
        id: String,
        reader_request: u64,
    },
    Count {
        request: u64,
        total: Option<u64>,
    },
    Thumbnail {
        id: String,
        number: u32,
        page: crate::views::documents::thumbnail::Page,
    },
    /// `None`: no such document.
    Record {
        id: String,
        document: Option<Box<Document>>,
    },
    HostAllowed {
        host: String,
        result: Result<(), String>,
    },
    Library {
        request: u64,
        result: Result<Box<Library>, String>,
    },
    Decisions {
        request: u64,
        result: Result<Box<Decisions>, String>,
    },
    Opened {
        request: u64,
        id: String,
        result: Result<Box<Opened>, String>,
    },
    Diff {
        request: u64,
        result: Result<Box<DocumentDiff>, String>,
    },
    /// A user action changed these documents: re-read what shows them.
    Changed {
        ids: Vec<String>,
        /// A note the core attached (an accept recorded as a proposal).
        notice: Option<String>,
    },
    /// An action was refused or failed.
    Failed {
        id: String,
        error: String,
    },
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Results fetched before keeping only title matches.
const MENTION_FETCH: u32 = 25;

const STATUS_ORDER: [Option<DocumentStatus>; 5] = [
    None,
    Some(DocumentStatus::Draft),
    Some(DocumentStatus::InReview),
    Some(DocumentStatus::Accepted),
    Some(DocumentStatus::Superseded),
];

pub fn load_library(store: &DocumentStore<'_>, q: &LibraryQuery) -> Result<Library, String> {
    // All counts share the same time boundary as the result page.
    let mut search = q.search(q.status, LIBRARY_LIMIT);
    let hits = store.search(&search).map_err(err)?;
    let mut status_counts = [0u64; 5];
    for (slot, status) in status_counts.iter_mut().zip(STATUS_ORDER) {
        search.status = status;
        *slot = store.count(&search).map_err(err)?;
    }
    let count = status_counts[STATUS_ORDER
        .iter()
        .position(|&status| status == q.status)
        .unwrap_or(0)];
    let facets = store.facets(q.archived).map_err(err)?;
    let total = if *q == LibraryQuery::default() {
        count
    } else {
        store
            .count(&LibraryQuery::default().search(None, LIBRARY_LIMIT))
            .map_err(err)?
    };
    Ok(Library {
        total,
        hits,
        count,
        status_counts,
        facets,
    })
}

pub fn load_decisions(
    store: &DocumentStore<'_>,
    filter: &DecisionFilter,
) -> Result<Decisions, String> {
    let mut f = filter.clone();
    f.limit = Some(f.limit.unwrap_or(DECISIONS_LIMIT).min(DECISIONS_LIMIT));
    let list = store.list_decisions(&f).map_err(err)?;
    Ok(Decisions {
        decisions: list.decisions,
        warnings: list.warnings,
    })
}

pub fn open(store: &DocumentStore<'_>, id: &str, number: Option<u32>) -> Result<Opened, String> {
    let document = store.get(id).map_err(err)?;
    let versions = store.list_versions(id).map_err(err)?;
    let content = store.get_version(id, number).map_err(err)?;
    // A missing or unreadable sidecar only costs the file-backed blocks.
    let resources = store
        .version_resources(id, content.version.number)
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok());
    // Parse off the UI thread together with the blob read.
    let preview = std::sync::Arc::new(
        crate::views::documents::html_preview::Preview::with_resources(
            &content.html,
            resources.as_ref(),
        ),
    );
    let titles = document
        .links
        .iter()
        .filter(|l| l.kind == claudette::model::DocumentLinkKind::Document)
        .map(|l| &l.target)
        .chain(&document.supersedes)
        .chain(&document.superseded_by)
        .filter_map(|id| Some((id.clone(), store.get(id).ok()?.title)))
        .collect();
    Ok(Opened {
        titles,
        document,
        preview,
        versions,
        content,
        resources,
    })
}

pub fn diff(
    store: &DocumentStore<'_>,
    id: &str,
    from: u32,
    to: u32,
    kind: DiffKind,
) -> Result<DocumentDiff, String> {
    store.diff(id, from, to, kind).map_err(err)
}

fn html_changed(html: Option<&DocumentDiff>) -> Option<bool> {
    html.map(|d| d.too_large || !d.hunks.is_empty())
}

/// Apply a status choice; returns the documents that changed and the
/// core's notice, if any.
pub fn set_status(
    store: &DocumentStore<'_>,
    id: &str,
    status: DocumentStatus,
    expected_version: u32,
) -> Result<(Vec<String>, Option<String>), String> {
    if status == DocumentStatus::Accepted {
        let r = store.accept(id, expected_version).map_err(err)?;
        let mut ids = vec![r.document.id];
        ids.extend(r.superseded.map(|d| d.id));
        return Ok((ids, None));
    }
    let r = store
        .update_meta(
            id,
            &DocumentMetaUpdate {
                status: Some(status),
                ..DocumentMetaUpdate::default()
            },
        )
        .map_err(err)?;
    Ok((vec![r.document.id], r.notice))
}

/// The block kit for "Open in browser": embedded (deflated by `build.rs`,
/// about a quarter of its 290 KB) in release builds when
/// `kit/dist/blocks.js` was built (`build.rs` sets `kit_embedded`),
/// read from that path in debug builds. Without it the page still opens;
/// its `cd-*` blocks just stay undrawn.
pub fn kit_js() -> Option<std::borrow::Cow<'static, str>> {
    #[cfg(kit_embedded)]
    {
        use std::io::Read;
        let packed: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/blocks.js.deflate"));
        let mut kit = String::new();
        flate2::read::DeflateDecoder::new(packed)
            .read_to_string(&mut kit)
            .ok()
            .map(|_| std::borrow::Cow::Owned(kit))
    }
    #[cfg(not(kit_embedded))]
    {
        if !cfg!(debug_assertions) {
            return None;
        }
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../kit/dist/blocks.js");
        std::fs::read_to_string(path)
            .ok()
            .filter(|k| !k.trim().is_empty())
            .map(std::borrow::Cow::Owned)
    }
}

/// Write the version (with the meta CSP) to a private temp file under
/// `dir` and return its path. The caller opens it.
pub fn export_for_browser(
    store: &DocumentStore<'_>,
    id: &str,
    number: Option<u32>,
    dir: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    let kit = kit_js();
    store
        .write_temp_export_with_kit(id, number, dir, kit.as_deref())
        .map_err(err)
}

/// Snapshot the selected revision (including resources and the block kit)
/// before showing the picker. A later publish must not change the export.
fn export_page(
    store: &DocumentStore<'_>,
    id: &str,
    number: u32,
) -> Result<claudette::documents::export::ExportedDocument, String> {
    store
        .export_html_with_kit(id, Some(number), kit_js().as_deref())
        .map_err(err)
}

fn save_page(
    page: claudette::documents::export::ExportedDocument,
    choose: impl FnOnce(&str) -> Result<Option<std::path::PathBuf>, String>,
) -> Result<bool, String> {
    let Some(path) = choose(&page.file_name)? else {
        return Ok(false);
    };
    std::fs::write(&path, page.html)
        .map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    Ok(true)
}

fn set_tags(
    store: &DocumentStore<'_>,
    id: &str,
    previous: &[String],
    tags: Vec<String>,
) -> Result<(Vec<String>, Option<String>), String> {
    if store.get(id).map_err(err)?.tags != previous {
        return Err("Tags have changed. Check the refreshed list and try again.".into());
    }
    let r = store
        .update_meta(
            id,
            &DocumentMetaUpdate {
                tags: Some(tags),
                ..Default::default()
            },
        )
        .map_err(err)?;
    Ok((vec![r.document.id], r.notice))
}

/// Decisions filter scoped to one repository (the "This repo" toggle).
pub fn decision_filter(
    status: Option<DocumentStatus>,
    repository_id: Option<String>,
) -> DecisionFilter {
    DecisionFilter {
        status,
        repository_id,
        scope: SearchScope::All,
        limit: Some(DECISIONS_LIMIT),
        ..DecisionFilter::default()
    }
}

// ------------------------------------------------------------- dispatch

fn emit(w: &Worker, u: DocsUpdate) {
    w.emitter.emit(Event::Documents(Box::new(u)));
}

async fn with_store<T, F>(w: &Worker, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&DocumentStore<'_>) -> Result<T, String> + Send + 'static,
{
    super::with_db(w, move |db: &Database| f(&DocumentStore::open_default(db))).await
}

async fn mutate<F>(
    w: &Worker,
    id: String,
    done: Option<&'static str>,
    failed: fn(&str) -> String,
    f: F,
) where
    F: FnOnce(&DocumentStore<'_>) -> Result<(Vec<String>, Option<String>), String> + Send + 'static,
{
    match with_store(w, f).await {
        Ok((ids, notice)) => {
            if let Some(n) = &notice {
                w.emitter.toast(ToastKind::Info, n.clone());
            } else if let Some(msg) = done {
                w.emitter.toast(ToastKind::Success, msg);
            }
            emit(w, DocsUpdate::Changed { ids, notice });
        }
        Err(error) => {
            w.emitter.toast(ToastKind::Error, failed(&error));
            emit(w, DocsUpdate::Failed { id, error });
        }
    }
}

/// Add `host` to the stored allowlist; already there is success.
fn allow_host(db_path: &std::path::Path, host: &str) -> Result<(), String> {
    use claudette::documents::settings as d;
    let db = claudette::db::Database::open(db_path).map_err(err)?;
    let mut hosts = d::cdn_allowlist(&db);
    if hosts.iter().any(|h| h == host) {
        return Ok(());
    }
    hosts.push(host.to_owned());
    d::set_cdn_allowlist(&db, &hosts).map(drop).map_err(err)
}

pub async fn dispatch(w: &Worker, cmd: DocsCmd) {
    match cmd {
        DocsCmd::Mention {
            chat_session_id,
            query,
        } => {
            let search = DocumentSearch {
                query: (!query.is_empty()).then(|| query.clone()),
                scope: SearchScope::All,
                limit: Some(MENTION_FETCH),
                ..DocumentSearch::default()
            };
            let hits = with_store(w, move |s| s.search(&search).map_err(err)).await;
            let update = DocsUpdate::Mentions {
                chat_session_id,
                query,
                hits: hits.unwrap_or_default(),
            };
            emit(w, update);
        }
        DocsCmd::Count { request } => {
            let total = with_store(w, |s| {
                s.count(&LibraryQuery::default().search(None, LIBRARY_LIMIT))
                    .map_err(err)
            })
            .await
            .ok();
            emit(w, DocsUpdate::Count { request, total });
        }
        DocsCmd::Thumbnail { id, number } => {
            let doc = id.clone();
            let page = with_store(w, move |store| {
                let v = store.get_version(&doc, Some(number)).map_err(err)?;
                Ok(crate::views::documents::thumbnail::Page::parse(&v.html))
            })
            .await
            .unwrap_or_default();
            emit(w, DocsUpdate::Thumbnail { id, number, page });
        }
        DocsCmd::Record { id } => {
            let doc = id.clone();
            // Any failure reads as gone; a change to the document asks again.
            let document = with_store(w, move |s| s.get(&doc).map_err(err))
                .await
                .ok()
                .map(Box::new);
            emit(w, DocsUpdate::Record { id, document });
        }
        DocsCmd::AllowHost { host } => {
            let db_path = w.db_path.clone();
            let h = host.clone();
            let result = super::blocking(move || allow_host(&db_path, &h))
                .await
                .unwrap_or_else(|_| Err("Worker task cancelled".to_string()));
            emit(w, DocsUpdate::HostAllowed { host, result });
        }
        DocsCmd::LoadLibrary { request, query } => {
            let result = with_store(w, move |s| load_library(s, &query))
                .await
                .map(Box::new);
            emit(w, DocsUpdate::Library { request, result });
        }
        DocsCmd::LoadDecisions { request, filter } => {
            let result = with_store(w, move |s| load_decisions(s, &filter))
                .await
                .map(Box::new);
            emit(w, DocsUpdate::Decisions { request, result });
        }
        DocsCmd::Open {
            request,
            id,
            number,
        } => {
            let doc = id.clone();
            let result = with_store(w, move |s| open(s, &doc, number))
                .await
                .map(Box::new);
            emit(
                w,
                DocsUpdate::Opened {
                    request,
                    id,
                    result,
                },
            );
        }
        DocsCmd::Diff {
            request,
            id,
            from,
            to,
            kind,
        } => {
            let result = with_store(w, move |s| {
                let shown = diff(s, &id, from, to, kind)?;
                let unchanged = kind == DiffKind::Text && shown.hunks.is_empty();
                let html = unchanged
                    .then(|| html_changed(diff(s, &id, from, to, DiffKind::Html).ok().as_ref()));
                Ok((shown, html))
            })
            .await;
            let result = result.map(|(shown, html)| {
                if let Some(changed) = html {
                    emit(w, DocsUpdate::HtmlChanged { request, changed });
                }
                Box::new(shown)
            });
            emit(w, DocsUpdate::Diff { request, result });
        }
        DocsCmd::SetStatus {
            id,
            status,
            expected_version,
        } => {
            let doc = id.clone();
            let done = match status {
                DocumentStatus::Accepted => Some("Document accepted"),
                _ => Some("Status updated"),
            };
            // The accept refusal already is the sentence to show.
            let failed: fn(&str) -> String = if status == DocumentStatus::Accepted {
                str::to_owned
            } else {
                failures::update
            };
            mutate(w, id, done, failed, move |s| {
                set_status(s, &doc, status, expected_version).map_err(|e| {
                    if status == DocumentStatus::Accepted {
                        failures::accept(s, &doc, expected_version)
                    } else {
                        e
                    }
                })
            })
            .await
        }
        DocsCmd::SetPinned { id, pinned } => {
            let doc = id.clone();
            mutate(w, id, None, failures::update, move |s| {
                s.set_pinned(&doc, pinned)
                    .map(|r| (vec![r.document.id], None))
                    .map_err(err)
            })
            .await
        }
        DocsCmd::SetArchived { id, archived } => {
            let doc = id.clone();
            let done = if archived {
                "Document archived"
            } else {
                "Document restored to the library"
            };
            mutate(w, id, Some(done), failures::update, move |s| {
                s.set_archived(&doc, archived)
                    .map(|r| (vec![r.document.id], None))
                    .map_err(err)
            })
            .await
        }
        DocsCmd::Restore {
            id,
            number,
            base_version,
            reader_request,
        } => {
            let doc = id.clone();
            match with_store(w, move |s| {
                s.restore(&doc, number, base_version)
                    .map(|_| ())
                    .map_err(err)
            })
            .await
            {
                Ok(()) => {
                    w.emitter
                        .toast(ToastKind::Success, "Version restored".to_string());
                    emit(w, DocsUpdate::Restored { id, reader_request });
                }
                Err(error) => {
                    w.emitter.toast(ToastKind::Error, failures::restore(&error));
                    emit(w, DocsUpdate::Failed { id, error });
                }
            }
        }
        DocsCmd::SetTags { id, previous, tags } => {
            let doc = id.clone();
            mutate(w, id, None, failures::tags, move |s| {
                set_tags(s, &doc, &previous, tags)
            })
            .await;
        }
        DocsCmd::Export { id, number } => {
            let result = match with_store(w, move |s| export_page(s, &id, number)).await {
                Ok(page) => {
                    super::blocking(move || save_page(page, super::save_dialog::destination))
                        .await
                        .map_err(err)
                        .and_then(|v| v)
                }
                Err(e) => Err(e),
            };
            match result {
                Ok(true) => w
                    .emitter
                    .toast(ToastKind::Success, format!("Exported version {number}")),
                Ok(false) => {}
                Err(e) => w.emitter.toast(
                    ToastKind::Error,
                    failures::detailed("pane.export_failed", &e),
                ),
            }
        }
        DocsCmd::OpenInBrowser { id, number } => {
            let doc = id.clone();
            let path = with_store(w, move |s| {
                export_for_browser(s, &doc, number, &export_dir())
            })
            .await;
            match path.and_then(|p| open::that_detached(&p).map_err(err)) {
                Ok(()) => {}
                Err(e) => {
                    w.emitter.toast(
                        ToastKind::Error,
                        failures::detailed("pane.open_in_browser_failed", &e),
                    );
                    emit(w, DocsUpdate::Failed { id, error: e });
                }
            }
        }
    }
}

#[cfg(any(test, debug_assertions))]
#[path = "documents_seed.rs"]
pub mod seed;

/// Remove the HTML files "Open in browser" left in the export folder
/// (`clear_temp_dir`): at startup and again on exit.
pub fn clear_exports() {
    match clear_temp_dir(&export_dir()) {
        Ok(0) => {}
        Ok(n) => {
            tracing::debug!(target: "claudette::documents", removed = n, "cleared exported documents")
        }
        Err(e) => {
            tracing::warn!(target: "claudette::documents", error = %e, "could not clear exported files")
        }
    }
}

#[cfg(test)]
#[path = "documents_tests.rs"]
mod tests;
