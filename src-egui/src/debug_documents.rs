//! Documents verbs for the opt-in debug driver (`debug_server.rs`), kept
//! apart like `debug_factory.rs`:
//!
//! - `documents_state`: the library, Decisions, readers and composer pills.
//! - `open_documents` / `open_decisions`: open the library on that tab and
//!   wait for it to load.
//! - `open_document {id?, version?, pane?}`: open a document (the first
//!   library hit without `id`) in the selected workspace's pane when `pane`
//!   is true and a workspace is selected, else in the library's full view;
//!   waits for it to load.
//! - `document_diff {pane?}`: toggle the reader's diff and wait for it.
//! - `document_source {pane?}`: toggle the HTML source view.
//! - `select_document_section {index, pane?}` and `ask_about_document {pane?}`
//!   (adds the selected section, or the whole document, as a composer pill).
//! - `close_document_pane`.
//! - `seed_documents {workspace_id?}` (debug builds only): publishes sample
//!   documents with versions, rich blocks and decisions into the database.

//! - `put_document {document_id, version, html}`, `open_document_probe
//!   {document_id, version}` and `clear_document_probes`: debug-only,
//!   in-memory probes. Each holds up to 512 KiB, at most eight versions.
//! - `probe_document {name, html}` (macOS, not in release builds): publishes a
//!   stub and serves `html` in its place, for `open_document` to show in the
//!   real web view. `CONFIG_ID` and `CONFIG_V` in it become the stub's.
//! - `probe_report`: what the frame posted and the gate made of it, blocked
//!   navigations, the open confirmation and where the page is.
//! - `probe_top_load {id}`: tries to load the document as a view's top level.

#[cfg(debug_assertions)]
pub mod probes;

use serde_json::{Value, json};

use crate::documents_state::{DocsAction, LibraryTab, Target};
use crate::state::{Action, AppState, View};

/// A documents read the driver waits for.
#[derive(Debug, Clone)]
pub enum DocsWait {
    Library,
    Decisions,
    Reader(Target),
    Diff(Target),
}

impl DocsWait {
    pub fn poll(&self, s: &AppState, frames: u64) -> Option<Result<Value, String>> {
        if frames < 2 {
            return None;
        }
        let d = &s.documents;
        match self {
            Self::Library => {
                if d.library.loading {
                    return None;
                }
                match (&d.library.data, &d.library.error) {
                    (_, Some(e)) => Some(Err(e.clone())),
                    (Some(_), None) => Some(Ok(state_json(s))),
                    _ => None,
                }
            }
            Self::Decisions => {
                if d.decisions.loading {
                    return None;
                }
                match (&d.decisions.data, &d.decisions.error) {
                    (_, Some(e)) => Some(Err(e.clone())),
                    (Some(_), None) => Some(Ok(state_json(s))),
                    _ => None,
                }
            }
            Self::Reader(t) => {
                let r = d.reader(t)?;
                if r.opened.loading {
                    return None;
                }
                match (&r.opened.data, &r.opened.error) {
                    (_, Some(e)) => Some(Err(e.clone())),
                    (Some(_), None) => Some(Ok(reader_json(r))),
                    _ => None,
                }
            }
            Self::Diff(t) => {
                let r = d.reader(t)?;
                if !r.show_diff {
                    return Some(Ok(reader_json(r)));
                }
                if r.diff.loading {
                    return None;
                }
                match (&r.diff.data, &r.diff.error) {
                    (_, Some(e)) => Some(Err(e.clone())),
                    (Some(_), None) => Some(Ok(reader_json(r))),
                    _ if r.diff_base().is_none() => Some(Ok(reader_json(r))),
                    _ => None,
                }
            }
        }
    }
}

pub enum Out {
    Reply(Value),
    Frames,
    Wait(DocsWait),
}

fn reader_json(r: &crate::documents_state::Reader) -> Value {
    let o = r.opened.data.as_deref();
    json!({
        "document_id": r.doc_id,
        "workspace_id": r.workspace_id,
        "title": o.map(|o| o.document.title.clone()),
        "status": o.map(|o| o.document.status.as_str()),
        "shown_version": r.shown(),
        "latest_version": r.latest(),
        "versions": o.map(|o| o.versions.len()),
        "sections": r.preview.as_ref().map(|(_, p)| p.nodes.len()),
        "blocks": r.preview.as_ref().map(|(_, p)| p.extraction.blocks.len()),
        "interactive": r.preview.as_ref().map(|(_, p)| p.interactive),
        "selected": r.selected,
        "show_diff": r.show_diff,
        "show_source": r.show_source,
        "diff_summary": r.diff.data.as_ref().map(|d| d.summary.clone()),
        "diff_hunks": r.diff.data.as_ref().map(|d| d.hunks.len()),
    })
}

pub fn state_json(s: &AppState) -> Value {
    let d = &s.documents;
    json!({
        "view_open": s.view == View::Documents,
        "tab": match d.tab { LibraryTab::Documents => "documents", LibraryTab::Decisions => "decisions" },
        "library": d.library.data.as_ref().map(|l| json!({
            "hits": l.hits.iter().map(|h| json!({
                "id": h.document.id, "title": h.document.title,
                "status": h.document.status.as_str(), "version": h.document.current_version,
                "pinned": h.document.pinned, "archived": h.document.archived,
            })).collect::<Vec<_>>(),
            "count": l.count,
            "status_counts": l.status_counts,
        })),
        "status_filter": d.query.status.map(|s| s.as_str()),
        "decisions": d.decisions.data.as_ref().map(|x| x.decisions.iter().map(|dd| json!({
            "document_id": dd.document.id, "decided": dd.decided,
            "status": dd.status.as_str(), "version": dd.version,
        })).collect::<Vec<_>>()),
        "reader": d.reader.as_ref().map(reader_json),
        "pane": d.pane.as_ref().map(reader_json),
        "composer_refs": d.refs.iter().map(|(cs, refs)| (cs.clone(), json!(
            refs.iter().map(crate::doc_refs::pill_label).collect::<Vec<_>>()
        ))).collect::<serde_json::Map<_, _>>(),
    })
}

fn target(p: &Value) -> Target {
    if p.get("pane").and_then(Value::as_bool).unwrap_or(false) {
        Target::Pane
    } else {
        Target::Library
    }
}

/// The reader a verb acts on: the one asked for, else whichever is open.
fn open_target(s: &AppState, p: &Value) -> Option<Target> {
    let asked = target(p);
    if s.documents.reader(&asked).is_some() {
        return Some(asked);
    }
    [Target::Pane, Target::Library]
        .into_iter()
        .find(|t| s.documents.reader(t).is_some())
}

/// Handle a documents verb; `None` when `cmd` is not one.
pub fn dispatch(
    cmd: &str,
    p: &Value,
    s: &mut AppState,
    db_path: &std::path::Path,
) -> Option<Result<Out, String>> {
    let docs = |s: &mut AppState, a: DocsAction| s.act(Action::Documents(a));
    Some(match cmd {
        "documents_state" => Ok(Out::Reply(state_json(s))),
        "open_documents" => {
            docs(s, DocsAction::OpenLibrary(LibraryTab::Documents));
            Ok(Out::Wait(DocsWait::Library))
        }
        "open_decisions" => {
            docs(s, DocsAction::OpenLibrary(LibraryTab::Decisions));
            Ok(Out::Wait(DocsWait::Decisions))
        }
        "open_document" => {
            let id = p
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    s.documents
                        .library
                        .data
                        .as_ref()
                        .and_then(|l| l.hits.first())
                        .map(|h| h.document.id.clone())
                });
            let Some(id) = id else {
                return Some(Err("missing id (and no library hit to default to)".into()));
            };
            let number = p.get("version").and_then(Value::as_u64).map(|n| n as u32);
            let prefer_pane = target(p) == Target::Pane;
            let t = if prefer_pane && s.selected_workspace.is_some() {
                Target::Pane
            } else {
                Target::Library
            };
            docs(
                s,
                DocsAction::Open {
                    id,
                    number,
                    prefer_pane,
                },
            );
            Ok(Out::Wait(DocsWait::Reader(t)))
        }
        "document_diff" => match open_target(s, p) {
            Some(t) => {
                docs(s, DocsAction::ToggleDiff(t.clone()));
                Ok(Out::Wait(DocsWait::Diff(t)))
            }
            None => Err("no document is open".into()),
        },
        "document_source" => match open_target(s, p) {
            Some(t) => {
                docs(s, DocsAction::ToggleSource(t));
                Ok(Out::Frames)
            }
            None => Err("no document is open".into()),
        },
        "select_document_section" => match open_target(s, p) {
            Some(t) => {
                let section = p.get("index").and_then(Value::as_u64).map(|i| i as usize);
                docs(s, DocsAction::Select { target: t, section });
                Ok(Out::Frames)
            }
            None => Err("no document is open".into()),
        },
        "ask_about_document" => {
            let Some(t) = open_target(s, p) else {
                return Some(Err("no document is open".into()));
            };
            let Some(r) = s.documents.reader(&t) else {
                return Some(Err("no document is open".into()));
            };
            let Some(o) = r.opened.data.as_deref() else {
                return Some(Err("the document has not loaded".into()));
            };
            let quote = r
                .selected
                .and_then(|i| r.preview.as_ref().and_then(|(_, p)| p.quote(i)));
            let a = DocsAction::AskAbout {
                doc_id: o.document.id.clone(),
                title: o.document.title.clone(),
                version: o.content.version.number,
                quote,
            };
            docs(s, a);
            Ok(Out::Frames)
        }
        "close_document_pane" => {
            docs(s, DocsAction::Close(Target::Pane));
            Ok(Out::Frames)
        }
        #[cfg(debug_assertions)]
        "put_document" => s.documents.probes.put(p).map(|()| Out::Frames),
        #[cfg(debug_assertions)]
        "open_document_probe" => s.documents.probes.open(p).map(|()| Out::Frames),
        #[cfg(debug_assertions)]
        "clear_document_probes" => {
            s.documents.probes = Default::default();
            Ok(Out::Frames)
        }
        "seed_documents" => seed(p, s, db_path),
        #[cfg(all(target_os = "macos", any(debug_assertions, feature = "debug-server")))]
        "probe_document" => probe_document(p, s, db_path),
        #[cfg(all(target_os = "macos", any(debug_assertions, feature = "debug-server")))]
        "probe_report" => {
            let mut report = crate::webview::probe::report();
            report["confirm"] = json!(s.confirm.as_ref().map(|c| &c.body));
            report["pages"] = json!(crate::webview::macos::shown_pages());
            Ok(Out::Reply(report))
        }
        #[cfg(all(target_os = "macos", any(debug_assertions, feature = "debug-server")))]
        "probe_top_load" => {
            let id = p
                .get("id")
                .and_then(Value::as_str)
                .ok_or("missing id".to_owned());
            id.and_then(|id| crate::webview::macos::load_top(id, 1))
                .map(|()| Out::Frames)
        }
        #[cfg(all(debug_assertions, target_os = "macos"))]
        "native_mouse" => {
            let axis = |k: &str| p.get(k).and_then(Value::as_f64).map(|v| v as f32);
            let at = axis("x").zip(axis("y")).ok_or("missing x, y".to_owned());
            let phase = p.get("phase").and_then(Value::as_str).unwrap_or_default();
            at.and_then(|(x, y)| crate::webview::macos::mouse(phase, egui::pos2(x, y)))
                .map(|()| Out::Frames)
        }
        _ => return None,
    })
}

#[cfg(all(target_os = "macos", any(debug_assertions, feature = "debug-server")))]
fn probe_document(p: &Value, s: &mut AppState, db_path: &std::path::Path) -> Result<Out, String> {
    use claudette::documents::store::DocumentStore;
    use claudette::model::{NewDocument, WriteOrigin, WriteSource};
    let text = |k: &str| {
        p.get(k)
            .and_then(Value::as_str)
            .ok_or(format!("missing {k}"))
    };
    let (name, html) = (text("name")?, text("html")?);
    let db = claudette::db::Database::open(db_path).map_err(|e| e.to_string())?;
    let stub = NewDocument {
        title: Some(format!("Probe {name}")),
        html: "<!doctype html><p>isolation probe</p>".into(),
        description: Some("isolation probe".into()),
        tags: Vec::new(),
        change_summary: None,
    };
    let origin = WriteOrigin {
        source: WriteSource::Mcp,
        author: Default::default(),
    };
    let store = DocumentStore::open_default(&db);
    let written = store.create(&stub, &origin).map_err(|e| e.to_string())?;
    let id = written.document.id;
    let html = html
        .replace("CONFIG_ID", &json!(id).to_string())
        .replace("CONFIG_V", "1");
    crate::webview::probe::put(&id, 1, html);
    s.act(Action::Documents(DocsAction::Refresh));
    Ok(Out::Reply(json!({ "id": id, "version": 1 })))
}

#[cfg(debug_assertions)]
fn seed(p: &Value, s: &mut AppState, db_path: &std::path::Path) -> Result<Out, String> {
    let workspace_id = p
        .get("workspace_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| s.selected_workspace.clone())
        .or_else(|| s.active_workspaces().next().map(|w| w.id.clone()));
    let db = claudette::db::Database::open(db_path).map_err(|e| e.to_string())?;
    let store = claudette::documents::store::DocumentStore::open_default(&db);
    let ids = crate::backend::documents::seed::seed(&store, workspace_id.as_deref())?;
    s.act(Action::Documents(DocsAction::Refresh));
    Ok(Out::Reply(json!({ "documents": ids })))
}

#[cfg(not(debug_assertions))]
fn seed(_: &Value, _: &mut AppState, _: &std::path::Path) -> Result<Out, String> {
    Err("seed_documents is only available in debug builds".into())
}
