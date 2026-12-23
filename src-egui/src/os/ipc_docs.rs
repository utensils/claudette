//! `doc.publish`, `doc.search`, `doc.meta` and `doc.decisions` over the CLI
//! socket: the CLI's way into the
//! document store, under the same rules as the agent tools. There is no
//! method that accepts a document (only the user does that, from the GUI).
//!
//! Thin on purpose: limits, warnings, conflicts and the disabled/unavailable
//! gate are the store's (`claudette::documents`). Every caller on this socket
//! is the local CLI (`Caller::LocalCli`); paired remote devices
//! never reach it.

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

use super::ipc::{Ctx, db};
use crate::backend::Event;
use crate::backend::documents::DocsUpdate;

pub const METHODS: &[&str] = &[PUBLISH, SEARCH, META, DECISIONS];

const PUBLISH: &str = "doc.publish";
const SEARCH: &str = "doc.search";
const META: &str = "doc.meta";
const DECISIONS: &str = "doc.decisions";
/// Harness label stored on versions the CLI publishes.
const CLI_HARNESS: &str = "CLI";

/// A change to announce after a write.
type Announce = Option<DocumentChange>;

pub async fn dispatch(ctx: &Ctx, method: &str, p: &Value) -> Option<Result<Value, String>> {
    if !METHODS.contains(&method) {
        return None;
    }
    let root = claudette::path::documents_dir();
    let (m, params) = (method.to_string(), p.clone());
    let result = db(ctx, move |db| route(db, root, &m, params)).await;
    Some(result.map(|(value, announce)| {
        if let Some(change) = announce {
            ctx.worker
                .emitter
                .emit(Event::Documents(Box::new(DocsUpdate::Changed {
                    ids: vec![change.document_id],
                    notice: None,
                })));
        }
        value
    }))
}

/// Run one `doc.` method on `db`.
fn route(
    db: &Database,
    root: PathBuf,
    method: &str,
    params: Value,
) -> Result<(Value, Announce), String> {
    match method {
        PUBLISH => publish(db, root, params).map(|(v, c)| (v, Some(c))),
        SEARCH => search(db, root, params).map(|v| (v, None)),
        META => meta(db, root, params).map(|(v, c)| (v, Some(c))),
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

/// Create (no `id`) or replace (`id`, on `base_version` or on the current
/// version). Returns the result and the change to announce.
fn publish(db: &Database, root: PathBuf, params: Value) -> Result<(Value, DocumentChange), String> {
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
    Ok((write_json(&r), change))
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
fn meta(db: &Database, root: PathBuf, params: Value) -> Result<(Value, DocumentChange), String> {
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
fn search(db: &Database, root: PathBuf, params: Value) -> Result<Value, String> {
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
fn decisions(db: &Database, root: PathBuf, params: Value) -> Result<Value, String> {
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
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Database, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("claudette.db")).unwrap();
        let root = dir.path().join("documents");
        (dir, db, root)
    }

    fn run(db: &Database, root: &Path, method: &str, params: Value) -> Result<Value, String> {
        route(db, root.to_path_buf(), method, params).map(|(v, _)| v)
    }

    #[test]
    fn publish_search_meta_and_decisions_round_trip() {
        let (_dir, db, root) = fixture();
        let (v, change) = route(
            &db,
            root.clone(),
            PUBLISH,
            json!({"html": "<h1>Plan</h1><p>ship it</p>", "title": "Plan", "tags": ["x"]}),
        )
        .unwrap();
        let id = v["id"].as_str().unwrap().to_string();
        assert_eq!(v["version"], 1);
        assert_eq!(change.unwrap().document_id, id);

        // A replace takes the current version; title applies to new docs only.
        let r = run(&db, &root, PUBLISH, json!({"html": "<p>v2</p>", "id": id})).unwrap();
        assert_eq!(r["version"], 2);
        let e = run(
            &db,
            &root,
            PUBLISH,
            json!({"html": "x", "id": id, "title": "t"}),
        )
        .unwrap_err();
        assert!(e.contains("new document only"), "{e}");
        let e = run(&db, &root, PUBLISH, json!({"html": "x", "base_version": 1})).unwrap_err();
        assert!(e.contains("base_version"), "{e}");

        let found = run(&db, &root, SEARCH, json!({"query": "Plan"})).unwrap();
        assert!(found.to_string().contains(&id));
        assert!(run(&db, &root, SEARCH, Value::Null).is_ok());
        assert!(run(&db, &root, DECISIONS, json!({})).is_ok());

        let m = run(&db, &root, META, json!({"id": id, "author": "jane"})).unwrap();
        assert_eq!(m["id"], id.as_str());
        let e = run(&db, &root, META, json!({"id": id})).unwrap_err();
        assert!(e.contains("nothing to change"), "{e}");
        assert!(run(&db, &root, "doc.accept", json!({})).is_err());
    }
}
