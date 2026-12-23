//! Write back what the user arranged: which panels are open, the selected
//! workspace and chat, the file tree and terminal splits, in `view:state`.
//! Keys owned by other modules stay untouched.
use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use super::layout;
use crate::backend::remote::ids::is_remote;
use crate::state::{AppState, View};
use crate::terminal::pane_tree::{MIN_RATIO, PaneId, PaneNode, SplitDirection};

/// The parts written here, as last seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    panels: (bool, bool),
    workspace: Option<String>,
    sessions: HashMap<String, String>,
    dirs: HashMap<String, HashSet<String>>,
    files: HashMap<String, String>,
    splits: Vec<(i64, PaneNode, PaneId)>,
}

impl Saved {
    fn differs(&self, s: &AppState, panels: (bool, bool)) -> bool {
        self.panels != panels
            || self.workspace.as_ref() != selected(s)
            || self.sessions != s.active_session
            || self.dirs != s.expanded_dirs
            || self.files != s.selected_file
            || !self
                .splits
                .iter()
                .map(|(id, tree, at)| (*id, tree, *at))
                .eq(splits(s))
    }

    fn take(s: &AppState, panels: (bool, bool)) -> Self {
        Self {
            panels,
            workspace: selected(s).cloned(),
            sessions: s.active_session.clone(),
            dirs: s.expanded_dirs.clone(),
            files: s.selected_file.clone(),
            splits: splits(s)
                .map(|(id, tree, at)| (id, tree.clone(), at))
                .collect(),
        }
    }
}

fn selected(s: &AppState) -> Option<&String> {
    s.selected_workspace.as_ref().filter(|id| !is_remote(id))
}

/// Every local tab, in a stable order.
fn splits(s: &AppState) -> impl Iterator<Item = (i64, &PaneNode, PaneId)> {
    let mut tabs: Vec<_> = s
        .terminals
        .tabs
        .iter()
        .filter(|(ws, _)| !is_remote(ws))
        .flat_map(|(_, tabs)| tabs)
        .map(|t| (t.tab.id, &t.tree, t.active_pane))
        .collect();
    tabs.sort_by_key(|(id, ..)| *id);
    tabs.into_iter()
}

/// `panels` is what the user asked for, not what fits the window. `dragging`
/// holds the write until the pointer is released.
pub fn sync(s: &mut AppState, panels: (bool, bool), dragging: bool) {
    if !s.hydrated || s.hydrate_error.is_some() || dragging {
        return;
    }
    if s.saved_layout
        .as_ref()
        .is_some_and(|v| !v.differs(s, panels))
    {
        return;
    }
    let Some(mut raw) = layout(s) else { return };
    let before = s.saved_layout.replace(Saved::take(s, panels));
    raw["sidebarVisible"] = json!(panels.0);
    raw["rightSidebarVisible"] = json!(panels.1);
    // Settings and the schedule cover the workspace without leaving it.
    raw["selectedWorkspaceId"] = json!(selected(s));
    for (ws, cs) in s.active_session.iter().filter(|(ws, _)| !is_remote(ws)) {
        put(&mut raw, "selectedSessionIdByWorkspaceId", ws, json!(cs));
    }
    for (ws, dirs) in s.expanded_dirs.iter().filter(|(ws, _)| !is_remote(ws)) {
        let open: Map<_, _> = dirs
            .iter()
            .map(|d| (format!("{d}/"), json!(true)))
            .collect();
        put(
            &mut raw,
            "allFilesExpandedDirsByWorkspace",
            ws,
            Value::Object(open),
        );
    }
    for (ws, path) in s.selected_file.iter().filter(|(ws, _)| !is_remote(ws)) {
        put(&mut raw, "allFilesSelectedPathByWorkspace", ws, json!(path));
    }
    let gone = before
        .iter()
        .flat_map(|b| b.splits.iter().map(|(id, ..)| *id));
    for id in gone {
        put(&mut raw, "terminalPaneTrees", &id.to_string(), Value::Null);
        put(
            &mut raw,
            "activeTerminalPaneId",
            &id.to_string(),
            Value::Null,
        );
    }
    for (id, tree, at) in splits(s) {
        let id = id.to_string();
        let split = matches!(tree, PaneNode::Split { .. });
        let (tree, at) = if split {
            (tree_json(tree), json!(at.to_string()))
        } else {
            (Value::Null, Value::Null)
        };
        put(&mut raw, "terminalPaneTrees", &id, tree);
        put(&mut raw, "activeTerminalPaneId", &id, at);
    }
    let unchanged = s
        .settings
        .get("view:state")
        .and_then(|v| serde_json::from_str::<Value>(v).ok())
        .is_some_and(|v| v == raw);
    if !unchanged {
        s.set_setting("view:state", raw.to_string());
    }
}

/// Set or (null) remove `raw[field][key]`.
fn put(raw: &mut Value, field: &str, key: &str, value: Value) {
    if value.is_null() {
        if let Some(map) = raw.get_mut(field).and_then(Value::as_object_mut) {
            map.remove(key);
        }
        return;
    }
    if !raw[field].is_object() {
        raw[field] = json!({});
    }
    raw[field][key] = value;
}

fn tree_json(tree: &PaneNode) -> Value {
    match tree {
        PaneNode::Leaf { id } => json!({"kind": "leaf", "id": id.to_string()}),
        PaneNode::Split {
            id,
            direction,
            ratio,
            first,
            second,
        } => {
            let first_size = f64::from(*ratio) * 100.;
            json!({
                "kind": "split",
                "id": id.to_string(),
                "direction": match direction {
                    SplitDirection::Horizontal => "horizontal",
                    SplitDirection::Vertical => "vertical",
                },
                "children": [tree_json(first), tree_json(second)],
                "sizes": [first_size, 100. - first_size],
            })
        }
    }
}

/// The saved splits of terminal tab `tab` under fresh pane ids, and which
/// pane was active. `None` for a tab with one pane or a damaged tree.
pub fn split_of(
    layout: &Value,
    tab: i64,
    mut next: impl FnMut() -> PaneId,
) -> Option<(PaneNode, PaneId)> {
    let tab = tab.to_string();
    let saved = layout.get("terminalPaneTrees")?.get(&tab)?;
    let mut leaves = HashMap::new();
    let tree = read_tree(saved, 0, &mut leaves, &mut next)?;
    if !(2..=6).contains(&tree.count_leaves()) {
        return None;
    }
    let at = layout["activeTerminalPaneId"][&tab]
        .as_str()
        .and_then(|id| leaves.get(id).copied())
        .unwrap_or_else(|| tree.leftmost_leaf());
    Some((tree, at))
}

fn read_tree(
    v: &Value,
    depth: usize,
    leaves: &mut HashMap<String, PaneId>,
    next: &mut impl FnMut() -> PaneId,
) -> Option<PaneNode> {
    let saved = v.get("id")?.as_str()?;
    if depth > 6 {
        return None;
    }
    let id = next();
    if v.get("kind")? == "leaf" {
        leaves.insert(saved.into(), id);
        return Some(PaneNode::leaf(id));
    }
    let direction = match v.get("direction")?.as_str()? {
        "horizontal" => SplitDirection::Horizontal,
        "vertical" => SplitDirection::Vertical,
        _ => return None,
    };
    let size = |i: usize| v["sizes"][i].as_f64().filter(|n| *n > 0.);
    let ratio = match (size(0), size(1)) {
        (Some(a), Some(b)) => (a / (a + b)) as f32,
        _ => 0.5,
    };
    let [first, second] = v.get("children")?.as_array()?.as_slice() else {
        return None;
    };
    Some(PaneNode::Split {
        id,
        direction,
        ratio: ratio.clamp(MIN_RATIO, 1. - MIN_RATIO),
        first: Box::new(read_tree(first, depth + 1, leaves, next)?),
        second: Box::new(read_tree(second, depth + 1, leaves, next)?),
    })
}

/// Reopen on the workspace the last run ended in. It is not woken: only a
/// click does that.
pub fn reopen(s: &mut AppState) {
    let Some(v) = layout(s) else { return };
    let sessions = v["selectedSessionIdByWorkspaceId"].as_object();
    for (ws, cs) in sessions.into_iter().flatten() {
        if let Some(cs) = cs.as_str() {
            s.active_session.entry(ws.clone()).or_insert(cs.into());
        }
    }
    let Some(ws) = v["selectedWorkspaceId"].as_str() else {
        return;
    };
    let open = s.workspace(ws).is_some() && !s.is_archived(ws);
    if s.selected_workspace.is_some() || s.view != View::Dashboard || !open {
        return;
    }
    s.selected_workspace = Some(ws.into());
    s.view = View::Workspace;
    s.sidebar.reveal = Some(ws.into());
    s.ensure_workspace_loaded(ws);
    crate::workspace_tabs::resume(s, ws);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::workspace;

    fn state(raw: Value) -> AppState {
        let mut s = AppState {
            hydrated: true,
            workspaces: vec![workspace("w"), workspace("x")],
            ..Default::default()
        };
        s.settings.insert("view:state".into(), raw.to_string());
        s
    }

    #[test]
    fn the_layout_survives_a_restart_and_leaves_other_keys_alone() {
        let mut s = state(json!({"version":1,"sidebarWidth":293,"terminalHeight":300,
            "selectedSessionIdByWorkspaceId":{"x":"other"}}));
        s.selected_workspace = Some("w".into());
        s.active_session.insert("w".into(), "chat-2".into());
        s.expanded_dirs
            .insert("w".into(), HashSet::from(["src".into()]));
        s.selected_file.insert("w".into(), "src/a.rs".into());
        sync(&mut s, (false, true), true);
        assert!(s.saved_layout.is_none(), "not while dragging");
        sync(&mut s, (false, true), false);
        let raw = s.settings["view:state"].clone();
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            (&v["sidebarWidth"], &v["terminalHeight"]),
            (&json!(293), &json!(300))
        );
        assert_eq!(
            v["selectedSessionIdByWorkspaceId"],
            json!({"w":"chat-2","x":"other"})
        );

        let mut next = state(v);
        next.apply_view_state();
        reopen(&mut next);
        assert!(!next.left_open && next.right_open);
        assert_eq!(next.selected_workspace.as_deref(), Some("w"));
        assert_eq!(next.active_session["w"], "chat-2");
        assert!(next.expanded_dirs["w"].contains("src"));
        assert_eq!(next.selected_file["w"], "src/a.rs");
        // Nothing changed, so nothing is written.
        s.outbox.clear();
        sync(&mut s, (false, true), false);
        assert!(s.outbox.is_empty());
    }

    #[test]
    fn a_removed_or_paired_workspace_is_not_reopened_or_saved() {
        let mut s = state(json!({"version":1,"selectedWorkspaceId":"gone"}));
        reopen(&mut s);
        assert_eq!(s.selected_workspace, None);
        assert!(s.view == View::Dashboard);
    }

    #[test]
    fn terminal_splits_round_trip_and_read_the_saved_format() {
        let saved = json!({
            "terminalPaneTrees": {"7": {"kind":"split","id":"s","direction":"vertical",
                "sizes":[30,70],"children":[{"kind":"leaf","id":"a"},{"kind":"leaf","id":"b"}]},
                "8": {"kind":"leaf","id":"only"},
                "9": {"kind":"split","id":"s","direction":"vertical","children":[]}},
            "activeTerminalPaneId": {"7":"b"}
        });
        let mut id = 10;
        let mut next = || {
            id += 1;
            id
        };
        let (tree, at) = split_of(&saved, 7, &mut next).unwrap();
        assert_eq!(tree.leaf_ids().last(), Some(&at));
        let PaneNode::Split {
            ratio, direction, ..
        } = &tree
        else {
            panic!("a split");
        };
        assert!((ratio - 0.3).abs() < 0.001 && *direction == SplitDirection::Vertical);
        assert!(split_of(&saved, 8, &mut next).is_none());
        assert!(split_of(&saved, 9, &mut next).is_none());
        let saved = json!({"terminalPaneTrees": {"7": tree_json(&tree)},
            "activeTerminalPaneId": {"7": at.to_string()}});
        let (again, _) = split_of(&saved, 7, &mut next).unwrap();
        assert_eq!(again.count_leaves(), 2);
    }
}
