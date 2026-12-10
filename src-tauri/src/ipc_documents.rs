//! IPC methods `doc.publish`, `doc.search` (#1092), `doc.meta` (#1215) and
//! `doc.decisions` (#1221):
//! the CLI's way into the document store, under the same rules as the agent
//! tools. There is deliberately no method that accepts a document: only the
//! user does that, from the GUI (D5).
//!
//! Thin on purpose. Limits, warnings, conflicts and the disabled/unavailable
//! gate are the store's (`claudette::documents`); this module parses params,
//! supplies the provenance, and emits `document-changed` after a write.
//!
//! **Local only (D14).** Paired remote devices reach `ipc::dispatch_method`
//! through `remote_host`, so the origin of every call is passed in and
//! [`check_caller`] refuses `doc.*` for remote ones before any handler runs.

use std::path::{Path, PathBuf};

use claudette::agent_mcp::documents::{DocumentChange, DocumentChangeKind};
use claudette::db::Database;
use claudette::documents::error::DocumentError;
use claudette::documents::settings;
use claudette::documents::store::DocumentStore;
use claudette::model::{
    DecisionFilter, DocumentAuthor, DocumentLink, DocumentMetaUpdate, DocumentSearch,
    DocumentStatus, DocumentWriteResult, NewDocument, SearchScope, WriteOrigin, WriteSource,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::AppHandle;

use crate::document_events::{DocumentChangedPayload, emit_document_changed};

pub(crate) const PUBLISH: &str = "doc.publish";
pub(crate) const SEARCH: &str = "doc.search";
pub(crate) const META: &str = "doc.meta";
pub(crate) const DECISIONS: &str = "doc.decisions";
/// Harness label stored on versions the CLI publishes (issue: "CLI").
const CLI_HARNESS: &str = "CLI";

/// Who sent an IPC call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Caller {
    /// The `claudette` CLI on the local socket.
    LocalCli,
    /// A paired remote device, forwarded by `remote_host`.
    PairedRemote,
}

pub(crate) fn is_document_method(method: &str) -> bool {
    method.starts_with("doc.")
}

/// D14: `doc.*` methods are never available to paired remote devices.
pub(crate) fn check_caller(caller: Caller, method: &str) -> Result<(), String> {
    if caller == Caller::PairedRemote && is_document_method(method) {
        return Err(format!(
            "{method} is only available to the local CLI; documents cannot be used from a \
             paired remote device"
        ));
    }
    Ok(())
}

/// Take `doc.*` out of a `capabilities` answer for a paired remote device,
/// which cannot call them.
pub(crate) fn hide_from_remote(capabilities: &mut Value) {
    if let Some(methods) = capabilities
        .get_mut("methods")
        .and_then(Value::as_array_mut)
    {
        methods.retain(|m| !m.as_str().is_some_and(is_document_method));
    }
}

/// Route a `doc.*` method. The caller was already checked.
pub(crate) async fn handle(app: &AppHandle, method: &str, params: Value) -> Result<Value, String> {
    let state = crate::ipc::app_state(app)?;
    let db_path = state.db_path.clone();
    let method = method.to_string();
    let root = claudette::path::documents_dir();
    let (value, announce) = tokio::task::spawn_blocking(move || {
        let db = Database::open(&db_path).map_err(|e| e.to_string())?;
        route(&db, root, &method, params)
    })
    .await
    .map_err(|e| format!("The document call failed: {e}"))??;
    if let Some((change, workspace_id)) = announce {
        emit_document_changed(app, &DocumentChangedPayload::from_cli(change, workspace_id));
    }
    Ok(value)
}

/// A change to announce after a write, and the workspace it came from.
type Announce = Option<(DocumentChange, Option<String>)>;

/// Run one `doc.*` method on `db`. Every `doc.` method the dispatcher gets
/// lands here, so a method that is not listed (an accept, say) is refused
/// as unknown for every caller.
pub(crate) fn route(
    db: &Database,
    root: PathBuf,
    method: &str,
    params: Value,
) -> Result<(Value, Announce), String> {
    match method {
        PUBLISH => publish(db, root, params).map(|p| (p.value, Some((p.change, p.workspace_id)))),
        SEARCH => search(db, root, params).map(|v| (v, None)),
        META => meta(db, root, params).map(|(v, change)| (v, Some((change, None)))),
        DECISIONS => decisions(db, root, params).map(|v| (v, None)),
        other => Err(format!("Unknown method: {other}")),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishParams {
    html: String,
    id: Option<String>,
    title: Option<String>,
    description: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    summary: Option<String>,
    base_version: Option<u32>,
    /// The CLI's working directory. Provenance is resolved from it here;
    /// the caller never names a workspace.
    cwd: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchParams {
    query: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

/// `doc.decisions`: `claudette doc search --decisions`. A method of its own
/// rather than a flag on `doc.search`, whose params deny unknown fields, so
/// plain `doc search` keeps working between a CLI and app a version apart.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionsParams {
    query: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    status: Option<DocumentStatus>,
}

/// `doc.meta`: the lifecycle metadata `claudette doc meta` sets. Status
/// follows the agent rules in the core (an agent can shell out to the CLI).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MetaParams {
    id: String,
    status: Option<DocumentStatus>,
    author: Option<String>,
    #[serde(rename = "for")]
    audience: Option<String>,
    reviewers: Option<Vec<String>>,
    links: Option<Vec<DocumentLink>>,
    supersedes: Option<String>,
}

/// Error text for the CLI: the store's JSON body, so a conflict keeps its
/// structure.
fn body(e: &DocumentError) -> String {
    serde_json::to_string(&e.body()).unwrap_or_else(|_| e.to_string())
}

fn bad_params(e: serde_json::Error) -> String {
    body(&DocumentError::Invalid {
        field: "params",
        message: e.to_string(),
    })
}

/// A successful publish: the result, the change to announce, and the
/// workspace the CLI ran in (if any).
pub(crate) struct Published {
    pub value: Value,
    pub change: DocumentChange,
    pub workspace_id: Option<String>,
}

/// Create (no `id`) or replace (`id`, on `base_version` or on the current
/// version). Returns the result and the change to announce.
pub(crate) fn publish(db: &Database, root: PathBuf, params: Value) -> Result<Published, String> {
    let p: PublishParams = serde_json::from_value(params).map_err(bad_params)?;
    let origin = cli_origin(db, p.cwd.as_deref());
    let store = DocumentStore::new(db, root);
    let (result, kind) = match (&p.id, p.base_version) {
        (None, Some(_)) => {
            return Err(body(&DocumentError::Invalid {
                field: "base_version",
                message: "needs a document id: a new document has no version to base on".into(),
            }));
        }
        (None, None) => (
            store.create(
                &NewDocument {
                    title: p.title,
                    html: p.html,
                    description: p.description,
                    tags: p.tags,
                    change_summary: p.summary,
                },
                &origin,
            ),
            DocumentChangeKind::Created,
        ),
        (Some(id), base) => {
            if p.title.is_some() || p.description.is_some() || !p.tags.is_empty() {
                return Err(body(&DocumentError::Invalid {
                    field: "params",
                    message: "title, description and tags apply to a new document only".into(),
                }));
            }
            let r = match base {
                Some(n) => store.replace(id, n, &p.html, p.summary.as_deref(), &origin),
                None => store.replace_current(id, &p.html, p.summary.as_deref(), &origin),
            };
            (r, DocumentChangeKind::Replaced)
        }
    };
    let r = result.map_err(|e| body(&e))?;
    let change = DocumentChange {
        document_id: r.document.id.clone(),
        version: r.version.number,
        kind,
    };
    Ok(Published {
        value: write_json(&r),
        change,
        workspace_id: r.version.author.workspace_id.clone(),
    })
}

/// The same keys the agent tools return for a write, minus their
/// agent-facing `message`.
fn write_json(r: &DocumentWriteResult) -> Value {
    json!({
        "id": r.document.id,
        "version": r.version.number,
        "url": r.url,
        "title": r.document.title,
        "status": r.document.status,
        "warnings": r.warnings,
        "diff_from_previous": r.diff_from_previous,
        "returned_to_review": r.returned_to_review,
    })
}

/// Set status and lifecycle metadata. Refused while documents are switched
/// off or unavailable, like publish.
pub(crate) fn meta(
    db: &Database,
    root: PathBuf,
    params: Value,
) -> Result<(Value, DocumentChange), String> {
    let p: MetaParams = serde_json::from_value(params).map_err(bad_params)?;
    if !settings::documents_enabled(db) {
        return Err(body(&DocumentError::Disabled {
            reason: settings::unavailable_reason(),
        }));
    }
    let update = DocumentMetaUpdate {
        status: p.status,
        author: p.author,
        audience: p.audience,
        reviewers: p.reviewers,
        links: p.links,
        supersedes: p.supersedes,
        ..Default::default()
    };
    if update.is_empty() {
        return Err(body(&DocumentError::Invalid {
            field: "params",
            message: "nothing to change: pass status, author, for, reviewers, links or \
                      supersedes"
                .into(),
        }));
    }
    let r = DocumentStore::new(db, root)
        .update_meta(&p.id, &update)
        .map_err(|e| body(&e))?;
    let d = &r.document;
    let mut value = json!({
        "id": d.id,
        "version": d.current_version,
        "url": claudette::documents::store::document_url(&d.id, d.current_version),
        "title": d.title,
        "warnings": r.warnings,
        "notice": r.notice,
    });
    if let Some(o) = value.as_object_mut() {
        o.extend(claudette::documents::lifecycle::meta_json(d));
    }
    let change = DocumentChange {
        document_id: d.id.clone(),
        version: d.current_version,
        kind: DocumentChangeKind::Meta,
    };
    Ok((value, change))
}

/// Search every document. Works while publishing is switched off; refused
/// only where documents cannot run at all (D18).
pub(crate) fn search(db: &Database, root: PathBuf, params: Value) -> Result<Value, String> {
    let p: SearchParams = if params.is_null() {
        SearchParams::default()
    } else {
        serde_json::from_value(params).map_err(bad_params)?
    };
    if let Some(reason) = settings::unavailable_reason() {
        return Err(body(&DocumentError::Disabled {
            reason: Some(reason),
        }));
    }
    let hits = DocumentStore::new(db, root)
        .search(&DocumentSearch {
            query: p.query,
            tags: p.tags,
            scope: SearchScope::All,
            ..Default::default()
        })
        .map_err(|e| body(&e))?;
    Ok(claudette::documents::search::results_json(hits, "all"))
}

/// The decisions of every document's current version, newest first. Like
/// `doc.search`, works while publishing is switched off.
pub(crate) fn decisions(db: &Database, root: PathBuf, params: Value) -> Result<Value, String> {
    let p: DecisionsParams = if params.is_null() {
        DecisionsParams::default()
    } else {
        serde_json::from_value(params).map_err(bad_params)?
    };
    if let Some(reason) = settings::unavailable_reason() {
        return Err(body(&DocumentError::Disabled {
            reason: Some(reason),
        }));
    }
    let rows = DocumentStore::new(db, root)
        .list_decisions(&DecisionFilter {
            query: p.query,
            tags: p.tags,
            status: p.status,
            scope: SearchScope::All,
            ..Default::default()
        })
        .map_err(|e| body(&e))?;
    Ok(claudette::documents::decisions::results_json(rows, "all"))
}

/// Source `cli`, harness `CLI`, and the workspace the CLI ran in, if any.
fn cli_origin(db: &Database, cwd: Option<&str>) -> WriteOrigin {
    let workspace_id = cwd.and_then(|cwd| {
        let workspaces = db.list_workspaces().ok()?;
        let dirs: Vec<(&str, &str)> = workspaces
            .iter()
            .filter_map(|w| Some((w.id.as_str(), w.worktree_path.as_deref()?)))
            .collect();
        workspace_for_cwd(&dirs, Path::new(cwd)).map(str::to_string)
    });
    WriteOrigin {
        source: WriteSource::Cli,
        author: DocumentAuthor {
            harness: Some(CLI_HARNESS.into()),
            workspace_id,
            ..Default::default()
        },
    }
}

/// The workspace whose worktree contains `cwd`; the deepest one when
/// worktrees nest. Compares whole path components, so `/w/app` does not
/// contain `/w/app-2`.
fn workspace_for_cwd<'a>(workspaces: &[(&'a str, &str)], cwd: &Path) -> Option<&'a str> {
    let cwd = canonical(cwd);
    workspaces
        .iter()
        .filter_map(|(id, dir)| {
            let dir = canonical(Path::new(dir));
            cwd.starts_with(&dir)
                .then(|| (dir.components().count(), *id))
        })
        .max_by_key(|(depth, _)| *depth)
        .map(|(_, id)| id)
}

/// Resolve symlinks (`/var` vs `/private/var` on macOS) in the part of
/// `path` that exists; a missing tail is kept as written.
fn canonical(path: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut head = path;
    loop {
        if let Ok(real) = head.canonicalize() {
            return tail.iter().rev().fold(real, |p, part| p.join(part));
        }
        match (head.parent(), head.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name);
                head = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

#[cfg(test)]
mod tests;
