//! Shared workspace strip. The v1 layout holds tab identities, never buffers,
//! diff bodies or terminal processes. Rebuild content on first selection.
mod close;
pub use close::CloseTabs;

use std::collections::HashSet;

use claudette::model::diff::DiffFile;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::backend::{Command, DiffSource, Layer, ToastKind};
use crate::state::{Action, AppState, Pane};
use crate::terminal::TermAction;
use crate::view_state::{layout, valid_file_tab_path, valid_tab_path};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct DiffTab {
    pub path: String,
    pub layer: Option<Layer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Tab {
    Session { session_id: String },
    Terminal { terminal_tab_id: i64 },
    Diff(DiffTab),
    File { path: String },
}

impl Tab {
    fn valid(&self) -> bool {
        match self {
            Self::Session { session_id } => !session_id.is_empty(),
            Self::Terminal { terminal_tab_id } => *terminal_tab_id > 0,
            Self::Diff(DiffTab { path, .. }) => valid_tab_path(path),
            Self::File { path } => valid_file_tab_path(path),
        }
    }

    pub fn select(&self, s: &mut AppState, ws: &str) {
        if let Some(tabs) = s.tabs.get_mut(ws) {
            tabs.pending = false;
        }
        let workspace_id = ws.to_string();
        match self {
            Self::Session { session_id } => s.act(Action::SelectSession {
                workspace_id,
                chat_session_id: session_id.clone(),
            }),
            Self::Terminal { terminal_tab_id } => s.act(Action::Terminal(TermAction::Select {
                workspace_id,
                tab_id: *terminal_tab_id,
            })),
            Self::File { path } => s.act(Action::OpenFile {
                workspace_id,
                path: path.clone(),
            }),
            Self::Diff(tab) => {
                if let Some((hash, file)) = tab.commit(s, ws) {
                    s.act(Action::OpenCommit {
                        workspace_id,
                        file: file.clone(),
                        hash: hash.clone(),
                    });
                } else if let Some(file) = tab.file(s, ws) {
                    s.act(Action::OpenDiff {
                        workspace_id,
                        file: file.clone(),
                        layer: tab.layer,
                    });
                } else if s.changes.get(ws).is_some_and(|c| c.loading) {
                    let tabs = s.tabs.entry(workspace_id).or_default();
                    tabs.selected = Some(self.clone());
                    tabs.pending = true;
                } else {
                    s.toasts.push(
                        ToastKind::Info,
                        format!("{} has no changes in this layer.", tab.path),
                    );
                }
            }
        }
    }
}

impl DiffTab {
    fn commit<'a>(&self, s: &'a AppState, ws: &str) -> Option<&'a (String, DiffFile)> {
        if self.layer != Some(Layer::Committed) {
            return None;
        }
        s.changes.get(ws)?.commit_tabs.get(&self.path)
    }
    pub fn file<'a>(&self, s: &'a AppState, ws: &str) -> Option<&'a DiffFile> {
        if let Some((_, file)) = self.commit(s, ws) {
            return Some(file);
        }
        let changes = s.changes.get(ws)?;
        let files = match self.layer {
            None => changes.files.as_ref()?.as_ref().ok()?,
            Some(layer) => {
                let g = changes.staged.as_ref()?;
                match layer {
                    Layer::Staged => &g.staged,
                    Layer::Unstaged => &g.unstaged,
                    Layer::Untracked => &g.untracked,
                    Layer::Committed => &g.committed,
                }
            }
        };
        files.iter().find(|f| f.path == self.path)
    }
}

#[derive(Default)]
pub struct Tabs {
    pub diffs: Vec<DiffTab>,
    pub order: Vec<Tab>,
    selected: Option<Tab>,
    pending: bool,
}

fn unique<T: Clone + Eq + std::hash::Hash>(items: &mut Vec<T>) {
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.clone()));
}

pub fn restore(s: &mut AppState) {
    let Some(raw) = layout(s) else { return };
    for field in [
        "diffTabsByWorkspace",
        "tabOrderByWorkspace",
        "activeFileTabByWorkspace",
        "diffSelectionByWorkspace",
    ] {
        let Some(map) = raw[field].as_object() else {
            continue;
        };
        for (ws, items) in map {
            let tabs = s.tabs.entry(ws.clone()).or_default();
            match field {
                "diffTabsByWorkspace" => {
                    tabs.diffs = items
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|i| serde_json::from_value::<DiffTab>(i.clone()).ok())
                        .filter(|t| valid_tab_path(&t.path))
                        .collect();
                    unique(&mut tabs.diffs);
                }
                "tabOrderByWorkspace" => {
                    tabs.order = items
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|i| serde_json::from_value::<Tab>(i.clone()).ok())
                        .filter(Tab::valid)
                        .collect();
                    unique(&mut tabs.order);
                }
                "activeFileTabByWorkspace" => {
                    if let Some(path) = items.as_str()
                        && s.file_tabs
                            .get(ws)
                            .is_some_and(|list| list.iter().any(|p| p == path))
                    {
                        tabs.selected = Some(Tab::File { path: path.into() });
                    }
                }
                _ => {
                    if tabs.selected.is_none()
                        && let Ok(diff) = serde_json::from_value::<DiffTab>(items.clone())
                        && tabs.diffs.contains(&diff)
                    {
                        tabs.selected = Some(Tab::Diff(diff));
                    }
                }
            }
            tabs.pending = tabs.selected.is_some();
        }
    }
}

pub fn resume(s: &mut AppState, ws: &str) {
    if s.selected_workspace.as_deref() != Some(ws) {
        return;
    }
    let Some(tabs) = s.tabs.get(ws).filter(|t| t.pending) else {
        return;
    };
    let Some(tab) = tabs.selected.clone() else {
        return;
    };
    if matches!(tab, Tab::Diff(_)) && s.changes.get(ws).is_none_or(|c| c.loading) {
        return;
    }
    tab.select(s, ws);
}

pub fn current_diff(s: &AppState, ws: &str) -> Option<DiffTab> {
    let Pane::Diff(d) = s.pane(ws) else {
        return None;
    };
    let layer = match d.source {
        DiffSource::Worktree { layer } => layer,
        DiffSource::Commit { .. } => Some(Layer::Committed),
        DiffSource::Checkpoint { .. } => return None,
    };
    Some(DiffTab {
        path: d.path.clone(),
        layer,
    })
}

pub fn sync_selection(s: &mut AppState) {
    let Some(ws) = s.selected_workspace.clone() else {
        return;
    };
    if update_selection(s, &ws) {
        save(s, &ws);
    }
}

/// Also used for file operations completing after the user changed workspaces.
pub fn update_selection(s: &mut AppState, ws: &str) -> bool {
    if s.tabs.get(ws).is_some_and(|t| t.pending) {
        return false;
    }
    let selected = match s.pane(ws) {
        Pane::File { path } => Some(Tab::File { path: path.clone() }),
        Pane::Diff(_) => current_diff(s, ws).map(Tab::Diff),
        _ => None,
    };
    if selected.as_ref() == s.tabs.get(ws).and_then(|t| t.selected.as_ref()) {
        return false;
    }
    s.tabs.entry(ws.to_owned()).or_default().selected = selected;
    true
}

fn put(raw: &mut Value, field: &str, ws: &str, value: Value) {
    if value.is_null() || value.as_array().is_some_and(Vec::is_empty) {
        if let Some(map) = raw.get_mut(field).and_then(Value::as_object_mut) {
            map.remove(ws);
        }
    } else if raw[field].is_null() || raw[field].is_object() {
        raw[field][ws] = value;
    }
}

pub fn save(s: &mut AppState, ws: &str) {
    if crate::backend::remote::ids::is_remote(ws) {
        return;
    }
    let Some(mut raw) = layout(s) else { return };
    let tabs = s.tabs.get(ws);
    put(
        &mut raw,
        "tabOrderByWorkspace",
        ws,
        json!(tabs.map(|t| &t.order)),
    );
    put(
        &mut raw,
        "diffTabsByWorkspace",
        ws,
        json!(tabs.map(|t| &t.diffs)),
    );
    put(
        &mut raw,
        "fileTabsByWorkspace",
        ws,
        json!(s.file_tabs.get(ws)),
    );
    let (file, diff) = match tabs.and_then(|t| t.selected.as_ref()) {
        Some(Tab::File { path }) => (json!(path), Value::Null),
        Some(Tab::Diff(tab)) => (Value::Null, json!(tab)),
        _ => (Value::Null, Value::Null),
    };
    put(&mut raw, "activeFileTabByWorkspace", ws, file);
    put(&mut raw, "diffSelectionByWorkspace", ws, diff);
    let value = raw.to_string();
    if s.settings.get("view:state") != Some(&value) {
        s.set_setting("view:state", value);
    }
}

pub fn open_diff(s: &mut AppState, ws: &str, path: &str, layer: Option<Layer>) {
    let tabs = s.tabs.entry(ws.into()).or_default();
    let tab = DiffTab {
        path: path.into(),
        layer,
    };
    tabs.pending = false;
    if !tabs.diffs.contains(&tab) {
        tabs.diffs.push(tab);
        save(s, ws);
    }
}

/// Retain one identity if staging moves the active diff onto an existing tab.
pub fn move_diff(s: &mut AppState, ws: &str, layer: Option<Layer>) {
    let Some(previous) = current_diff(s, ws) else {
        return;
    };
    if previous.layer == layer {
        return;
    }
    if let Some(Pane::Diff(d)) = s.panes.get_mut(ws) {
        d.source = DiffSource::Worktree { layer };
    }
    let tabs = s.tabs.entry(ws.into()).or_default();
    let next = DiffTab {
        path: previous.path.clone(),
        layer,
    };
    for tab in &mut tabs.diffs {
        if *tab == previous {
            *tab = next.clone();
        }
    }
    unique(&mut tabs.diffs);
    for tab in &mut tabs.order {
        if matches!(tab,Tab::Diff(t) if *t==previous) {
            *tab = Tab::Diff(next.clone());
        }
    }
    unique(&mut tabs.order);
    tabs.selected = Some(Tab::Diff(next));
    save(s, ws);
}

pub fn close_diff(s: &mut AppState, ws: &str, tab: &DiffTab) {
    if tab.layer == Some(Layer::Committed)
        && let Some(c) = s.changes.get_mut(ws)
    {
        c.commit_tabs.remove(&tab.path);
    }
    if current_diff(s, ws).as_ref() == Some(tab) {
        s.panes.remove(ws);
    }
    if let Some(tabs) = s.tabs.get_mut(ws) {
        tabs.diffs.retain(|d| d != tab);
    }
    forget(s, ws, &Tab::Diff(tab.clone()));
}

pub fn forget(s: &mut AppState, ws: &str, tab: &Tab) {
    if let Some(tabs) = s.tabs.get_mut(ws) {
        let len = tabs.order.len();
        tabs.order.retain(|t| t != tab);
        if tabs.selected.as_ref() == Some(tab) {
            tabs.selected = None;
            tabs.pending = false;
        }
        if len == tabs.order.len() && matches!(tab, Tab::Terminal { .. } | Tab::Session { .. }) {
            return;
        }
    } else if !matches!(tab, Tab::File { .. } | Tab::Diff(_)) {
        return;
    }
    save(s, ws);
}

/// The visual order also determines which adjacent tab is focused on close.
pub fn reorder(s: &mut AppState, ws: &str, order: Vec<Tab>) {
    let positions: std::collections::HashMap<_, _> =
        order.iter().enumerate().map(|(i, t)| (t, i)).collect();
    let rank = |t: &Tab| positions.get(t).copied().unwrap_or(usize::MAX);
    if let Some(files) = s.file_tabs.get_mut(ws) {
        files.sort_by_key(|path| rank(&Tab::File { path: path.clone() }));
    }
    if let Some(terms) = s.terminals.tabs.get_mut(ws) {
        terms.sort_by_key(|tab| {
            rank(&Tab::Terminal {
                terminal_tab_id: tab.tab.id,
            })
        });
        crate::terminal::restore::save_order(s, ws);
    }
    if let Some(chats) = s.sessions.get_mut(ws) {
        let ids = |chats: &[claudette::model::ChatSession]| {
            chats.iter().map(|c| c.id.clone()).collect::<Vec<_>>()
        };
        let before = ids(chats);
        chats.sort_by_key(|chat| {
            rank(&Tab::Session {
                session_id: chat.id.clone(),
            })
        });
        let session_ids = ids(chats);
        if before != session_ids {
            s.send(Command::ReorderSessions {
                workspace_id: ws.into(),
                session_ids,
            });
        }
    }
    let tabs = s.tabs.entry(ws.into()).or_default();
    tabs.diffs.sort_by_key(|t| rank(&Tab::Diff(t.clone())));
    tabs.order = order;
    save(s, ws);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::session;
    use serde_json::json;

    #[test]
    fn restore_agent_notes_only_as_files_and_reauthorize_on_open() {
        let mut s = AppState::default();
        let path = dirs::home_dir()
            .unwrap()
            .join(".gemini/antigravity-cli/brain/test/notes.md")
            .to_string_lossy()
            .into_owned();
        let bad = path.replace("notes.md", "../escape.md");
        let raw = json!({"version":1,
            "fileTabsByWorkspace":{"w":[path,path,bad,"/other/file.txt",format!("{path}\0foo.md")]},
            "activeFileTabByWorkspace":{"w":path},
            "diffTabsByWorkspace":{"w":[{"path": path, "layer":"staged"}]},
            "tabOrderByWorkspace":{"w":[{"kind":"file","path":path},{"kind":"diff","path":path,"layer":"staged"},{"kind":"file","path":bad}]}
        });
        s.settings.insert("view:state".into(), raw.to_string());
        s.apply_view_state();
        assert_eq!(s.file_tabs.get("w"), Some(&vec![path.clone()]));
        assert_eq!(s.tabs["w"].order, [Tab::File { path: path.clone() }]);
        assert!(s.tabs["w"].diffs.is_empty());
        assert!(s.docs.is_empty() && s.actions.is_empty());
        s.selected_workspace = Some("w".into());
        resume(&mut s, "w");
        assert!(matches!(s.actions.as_slice(),[Action::OpenFile{path:target,..}] if *target==path));
    }

    #[test]
    fn restores_valid_unique_mixed_tabs_without_loading_content() {
        let mut s = AppState::default();
        let raw = json!({"version":1,"otherSetting":true,
            "fileTabsByWorkspace":{"w":["new.rs"],"another":["elsewhere"]},
            "activeFileTabByWorkspace":{"w":"new.rs"},
            "diffSelectionByWorkspace":{"w":{"path":"t","layer":"staged"}},
            "diffTabsByWorkspace":{"w":[{"path":"t","layer":"staged"},{"path":"t","layer":"staged"},{"path":"t","layer":"unstaged"},{"path":"../oops","layer":null},{"path":"x","layer":"invalid"}]},
            "tabOrderByWorkspace":{"w":[{"kind":"terminal","terminalTabId":1},{"kind":"session","sessionId":"c"},{"kind":"file","path":"new.rs"},{"kind":"diff","path":"t","layer":"staged"}]}
        });
        s.settings.insert("view:state".into(), raw.to_string());
        s.apply_view_state();
        assert!(s.docs.is_empty());
        assert_eq!(s.tabs["w"].diffs.len(), 2);
        assert_eq!(s.tabs["w"].order.len(), 4);
        assert!(s.actions.is_empty());
        s.selected_workspace = Some("w".into());
        resume(&mut s, "w");
        assert!(matches!(s.actions.as_slice(),[Action::OpenFile{path,..}] if path=="new.rs"));
        save(&mut s, "w");
        let saved = layout(&s).unwrap();
        assert_eq!(saved["tabOrderByWorkspace"], raw["tabOrderByWorkspace"]);
        assert_eq!(saved["otherSetting"], true);
        assert_eq!(
            saved["fileTabsByWorkspace"]["another"],
            json!(["elsewhere"])
        );
        assert_eq!(
            saved["diffTabsByWorkspace"]["w"].as_array().unwrap().len(),
            2
        );
    }

    #[test]
    fn file_and_session_reorders_update_close_neighbours_and_the_db_queue() {
        let mut s = AppState::default();
        s.sessions
            .insert("w".into(), vec![session("c", "w"), session("b", "w")]);
        s.file_tabs.insert("w".into(), vec!["a".into(), "z".into()]);
        let order = vec![
            Tab::Session {
                session_id: "b".into(),
            },
            Tab::File { path: "z".into() },
            Tab::File { path: "a".into() },
            Tab::Session {
                session_id: "c".into(),
            },
        ];
        reorder(&mut s, "w", order.clone());
        assert_eq!(s.file_tabs["w"], ["z", "a"]);
        assert_eq!(s.sessions["w"][0].id, "b");
        assert!(
            matches!(s.outbox.first(),Some(Command::ReorderSessions{session_ids,..}) if session_ids==&["b","c"])
        );
        s.close_file_tab("w", "a");
        assert_eq!(
            s.tabs["w"].order,
            vec![order[0].clone(), order[1].clone(), order[3].clone()]
        );
        assert_eq!(
            s.outbox
                .iter()
                .filter(|c| matches!(c,Command::SaveSetting{key,..} if key=="view:state"))
                .count(),
            1
        );
    }

    #[test]
    fn preserve_unsupported_layout_versions() {
        let mut s = AppState::default();
        s.settings
            .insert("view:state".into(), r#"{"version":9}"#.into());
        s.open_file_tab("w", "main.rs");
        assert_eq!(s.settings["view:state"], r#"{"version":9}"#);
    }
}
