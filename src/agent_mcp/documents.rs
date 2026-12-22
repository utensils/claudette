//! Parent side of the `doc_*` tools (#1089): turns a document
//! [`BridgePayload`] into a store call and the store's answer into a
//! [`BridgeResponse`].
//!
//! Tauri-free, so the app's bridge sink (`src-tauri/src/agent_mcp_sink`) and
//! the tests run the same code. The caller supplies identity in a
//! [`DocCallContext`] built from the sink, never from the payload (D13), and
//! emits the `document-changed` event from the returned [`DocumentChange`].
//!
//! Synchronous rusqlite and file IO: call it from `spawn_blocking`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_backend::AgentBackendRuntimeHarness;
use crate::agent_mcp::protocol::{BridgePayload, BridgeResponse};
use crate::agent_mcp::tools::documents::{
    DEFAULT_GET_BYTES, DocGetArgs, DocScope, DocSearchArgs, DocSearchKind, DocVersionsArgs,
};
use crate::db::Database;
use crate::documents::error::DocumentError;
use crate::documents::store::{DocumentStore, document_url};
use crate::documents::{guide, lifecycle, settings};
use crate::model::{
    DecisionFilter, DocumentAuthor, DocumentMetaResult, DocumentSearch, DocumentWriteResult,
    NewDocument, SearchScope, WriteOrigin, WriteSource,
};

/// Decisions `doc_search` returns per call; the search default for
/// documents, so a reply stays small.
const DECISIONS_PER_SEARCH: u32 = crate::documents::search::DEFAULT_LIMIT;

/// Who is calling, from the bridge sink's own state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocCallContext {
    /// [`harness_label`] of the session's harness.
    pub harness: String,
    pub workspace_id: String,
    pub chat_session_id: String,
    /// The user message that started the turn, when known.
    pub chat_message_id: Option<String>,
}

impl DocCallContext {
    fn origin(&self) -> WriteOrigin {
        WriteOrigin {
            source: WriteSource::Mcp,
            author: DocumentAuthor {
                harness: Some(self.harness.clone()),
                workspace_id: Some(self.workspace_id.clone()),
                repository_id: None,
                chat_session_id: Some(self.chat_session_id.clone()),
                chat_message_id: self.chat_message_id.clone(),
            },
        }
    }
}

/// The harness name stored on versions written through the tools.
pub fn harness_label(harness: AgentBackendRuntimeHarness) -> &'static str {
    match harness {
        AgentBackendRuntimeHarness::ClaudeCode => "claude_code",
        AgentBackendRuntimeHarness::CodexAppServer => "codex",
        AgentBackendRuntimeHarness::AntigravityAcp => "antigravity",
        AgentBackendRuntimeHarness::Acp => "acp",
    }
}

/// What a successful write did, for the `document-changed` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentChangeKind {
    Created,
    Edited,
    Replaced,
    /// Title, description or tags; no new version (D17).
    Meta,
    /// A restore from the library: a new current version copied from an old
    /// one (#1094).
    Restored,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentChange {
    pub document_id: String,
    /// The current version after the write (unchanged for `Meta`).
    pub version: u32,
    pub kind: DocumentChangeKind,
}

pub struct DocOutcome {
    pub response: BridgeResponse,
    /// Set only after a successful write.
    pub change: Option<DocumentChange>,
}

pub fn is_document_payload(payload: &BridgePayload) -> bool {
    matches!(
        payload,
        BridgePayload::DocSearch(_)
            | BridgePayload::DocGuide
            | BridgePayload::DocCreate(_)
            | BridgePayload::DocEdit(_)
            | BridgePayload::DocReplace(_)
            | BridgePayload::DocGet(_)
            | BridgePayload::DocVersions(_)
            | BridgePayload::DocUpdateMeta(_)
    )
}

type Handled = Result<(Value, Option<DocumentChange>), DocumentError>;

/// Handle one document payload for `ctx`, with HTML under `root`. Every
/// call, reads included, is refused unless documents are enabled now.
pub fn handle(
    db: &Database,
    root: PathBuf,
    ctx: &DocCallContext,
    payload: BridgePayload,
) -> DocOutcome {
    if !is_document_payload(&payload) {
        return DocOutcome {
            response: BridgeResponse::err("not a document payload"),
            change: None,
        };
    }
    if !settings::documents_enabled(db) {
        return failure(DocumentError::Disabled {
            reason: settings::unavailable_reason(),
        });
    }
    let store = DocumentStore::new(db, root);
    let result: Handled = match payload {
        BridgePayload::DocSearch(a) => search(db, &store, ctx, a),
        BridgePayload::DocGuide => {
            let b = guide::bundle(&settings::cdn_allowlist(db));
            Ok((
                json!({
                    "guide_markdown": b.guide_markdown,
                    "theme_css": b.theme_css,
                    "cdn_allowlist": b.cdn_allowlist,
                    "blocks": b.blocks,
                    "kit": b.kit,
                    "status": b.status,
                    "warnings": [],
                }),
                None,
            ))
        }
        BridgePayload::DocCreate(a) => store
            .create(
                &NewDocument {
                    title: Some(a.title),
                    html: a.html,
                    description: a.description,
                    tags: a.tags,
                    change_summary: None,
                },
                &ctx.origin(),
            )
            .map(|r| written(r, DocumentChangeKind::Created)),
        BridgePayload::DocEdit(a) => store
            .edit(
                &a.id,
                a.base_version,
                &a.edits,
                Some(&a.change_summary),
                &ctx.origin(),
            )
            .map(|r| written(r, DocumentChangeKind::Edited)),
        BridgePayload::DocReplace(a) => store
            .replace(
                &a.id,
                a.base_version,
                &a.html,
                Some(&a.change_summary),
                &ctx.origin(),
            )
            .map(|r| written(r, DocumentChangeKind::Replaced)),
        BridgePayload::DocGet(a) => get(&store, a),
        BridgePayload::DocVersions(a) => versions(&store, a),
        BridgePayload::DocUpdateMeta(a) => {
            let (id, update) = a.into_update();
            if update.is_empty() {
                Err(DocumentError::Invalid {
                    field: "arguments",
                    message: "nothing to change: pass title, description, tags, status, author, \
                              for, reviewers, links or supersedes"
                        .into(),
                })
            } else {
                store.update_meta(&id, &update).map(meta_written)
            }
        }
        _ => unreachable!("checked by is_document_payload"),
    };
    match result {
        Ok((data, change)) => DocOutcome {
            response: BridgeResponse::data("ok", data),
            change,
        },
        Err(e) => failure(e),
    }
}

fn failure(e: DocumentError) -> DocOutcome {
    if e.code() == "internal" {
        tracing::warn!(target: "claudette::agent_mcp", error = %e, "document tool failed");
    }
    let mut body = e.body();
    // Point the agent at the tools it has, so it can recover in this turn.
    match &e {
        DocumentError::Conflict(c) => {
            body.hint = Some(format!(
                "Call doc_get to read version {n}, check your change still applies, then retry \
                 with base_version {n}.",
                n = c.current_version
            ));
        }
        DocumentError::EditFailed { .. } => {
            body.hint = Some(
                "Copy old_string exactly from doc_get's HTML block, including whitespace, and add \
                 surrounding text until it matches once. Edits apply in order."
                    .into(),
            );
        }
        DocumentError::NotFound { .. } => {
            body.hint = Some("Use doc_search to find the document's id.".into());
        }
        DocumentError::VersionNotFound { .. } => {
            body.hint = Some("Use doc_versions to list the version numbers.".into());
        }
        _ => {}
    }
    let message = body.message.clone();
    let data = serde_json::to_value(&body)
        .unwrap_or_else(|_| json!({ "error": e.code(), "message": message }));
    DocOutcome {
        response: BridgeResponse::err_data(message, data),
        change: None,
    }
}

fn written(r: DocumentWriteResult, kind: DocumentChangeKind) -> (Value, Option<DocumentChange>) {
    let n = r.version.number;
    let mut message =
        format!("Saved version {n}. Use base_version {n} for your next doc_edit or doc_replace.");
    if r.returned_to_review {
        message.push_str(RETURNED_TO_REVIEW);
    }
    let data = json!({
        "id": r.document.id,
        "version": n,
        "url": r.url,
        "title": r.document.title,
        "status": r.document.status,
        "warnings": r.warnings,
        "diff_from_previous": r.diff_from_previous,
        "message": message,
    });
    let change = DocumentChange {
        document_id: r.document.id,
        version: n,
        kind,
    };
    (data, Some(change))
}

/// Appended to a write's message when it moved an accepted document back
/// to review. Shared with the CLI.
pub const RETURNED_TO_REVIEW: &str = " The document was accepted; this change returned it to \
     in-review, and the user must accept it again.";

fn meta_written(r: DocumentMetaResult) -> (Value, Option<DocumentChange>) {
    let d = r.document;
    let n = d.current_version;
    let mut message = format!("Metadata saved; no new version. base_version stays {n}.");
    if let Some(notice) = &r.notice {
        message.push(' ');
        message.push_str(notice);
    }
    let mut data = json!({
        "id": d.id,
        "version": n,
        "url": document_url(&d.id, n),
        "title": d.title,
        "description": d.description,
        "tags": d.tags,
        "warnings": r.warnings,
        "message": message,
    });
    if let Some(o) = data.as_object_mut() {
        o.extend(lifecycle::meta_json(&d));
    }
    let change = DocumentChange {
        document_id: d.id,
        version: n,
        kind: DocumentChangeKind::Meta,
    };
    (data, Some(change))
}

fn search(
    db: &Database,
    store: &DocumentStore<'_>,
    ctx: &DocCallContext,
    a: DocSearchArgs,
) -> Handled {
    let mut used = a.scope.unwrap_or(DocScope::Repo);
    let scope = match used {
        DocScope::All => SearchScope::All,
        DocScope::Session => SearchScope::Session(ctx.chat_session_id.clone()),
        DocScope::Workspace => SearchScope::Workspace(ctx.workspace_id.clone()),
        DocScope::Repo => match db.workspace_repository_id(&ctx.workspace_id)? {
            Some(repo) => SearchScope::Repository(repo),
            None => {
                used = DocScope::Workspace;
                SearchScope::Workspace(ctx.workspace_id.clone())
            }
        },
    };
    if a.kind == Some(DocSearchKind::Decisions) {
        let rows = store.list_decisions(&DecisionFilter {
            query: a.query,
            tags: a.tags,
            status: a.status,
            scope,
            limit: Some(DECISIONS_PER_SEARCH),
            ..Default::default()
        })?;
        return Ok((crate::documents::decisions::results_json(rows, used), None));
    }
    let hits = store.search(&DocumentSearch {
        query: a.query,
        tags: a.tags,
        scope,
        ..Default::default()
    })?;
    Ok((crate::documents::search::results_json(hits, used), None))
}

fn get(store: &DocumentStore<'_>, a: DocGetArgs) -> Handled {
    let offset = a.offset.unwrap_or(0);
    // A later page must come from the version the first page came from, or
    // pages of two versions could be stitched together and saved on top of
    // the newer one without a conflict.
    if offset > 0 && a.version.is_none() {
        return Err(DocumentError::Invalid {
            field: "version",
            message: "is required with an offset: pass the `version` the first page returned, \
                      so every page comes from the same version"
                .into(),
        });
    }
    let document = store.get(&a.id)?;
    let current = document.current_version;
    // Versions are immutable, so reading the number resolved above keeps
    // `version` and `current_version` consistent within this call.
    let shown = a.version.unwrap_or(current);
    let content = store.get_version(&a.id, Some(shown))?;
    let html = content.html;
    let total = html.len();
    if offset >= total {
        return Err(DocumentError::Invalid {
            field: "offset",
            message: format!(
                "{offset} is at or past the end of version {shown} ({total} bytes); \
                 use a next_offset from doc_get"
            ),
        });
    }

    let start = floor_boundary(&html, offset);
    let max = a.max_bytes.unwrap_or(DEFAULT_GET_BYTES);
    let mut end = floor_boundary(&html, start.saturating_add(max).min(total));
    if end == start {
        // `max_bytes` is smaller than the next character: return that one.
        end = ceil_boundary(&html, start + 1);
    }
    let next_offset = (end < total).then_some(end);

    let mut message = if shown == current {
        format!(
            "This is version {shown}, the current version. Use base_version {shown} for changes \
             based on this read."
        )
    } else {
        format!(
            "This is version {shown}; the current version is {current}. A change based on this \
             read would conflict: read version {current} first."
        )
    };
    let next_call =
        next_offset.map(|next| json!({ "id": &a.id, "offset": next, "version": shown }));
    if let Some(next) = next_offset {
        message.push_str(&format!(
            " This is a page: bytes {start} to {end} of {total}. Next call: doc_get with id \
             {id}, offset {next}, version {shown}; keep going until next_offset is null. Edits \
             must match exactly once in the full HTML, not just this page.",
            id = a.id
        ));
    }
    let meta = lifecycle::meta_json(&document);
    let mut data = json!({
            "id": document.id,
            "title": document.title,
            "description": document.description,
            "tags": document.tags,
            "current_version": current,
            "version": shown,
            "url": document_url(&a.id, shown),
            "warnings": content.version.warnings,
            "offset": start,
            "returned_bytes": end - start,
            "total_bytes": total,
            "truncated": start > 0 || end < total,
            "next_offset": next_offset,
            "next_call": next_call,
            "message": message,
            "html": &html[start..end],
    });
    if let Some(o) = data.as_object_mut() {
        o.extend(meta);
    }
    Ok((data, None))
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_boundary(s: &str, mut i: usize) -> usize {
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i.min(s.len())
}

fn versions(store: &DocumentStore<'_>, a: DocVersionsArgs) -> Handled {
    let document = store.get(&a.id)?;
    let versions: Vec<Value> = store
        .list_versions(&a.id)?
        .into_iter()
        .map(|v| {
            json!({
                "number": v.number,
                "source": v.source,
                "restored_from": v.restored_from,
                "change_summary": v.change_summary,
                "harness": v.author.harness,
                "byte_size": v.byte_size,
                "warnings": v.warnings,
                "created_at": v.created_at,
            })
        })
        .collect();
    Ok((
        json!({
            "id": document.id,
            "current_version": document.current_version,
            "versions": versions,
            "warnings": [],
        }),
        None,
    ))
}
