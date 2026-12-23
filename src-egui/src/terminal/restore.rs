//! Persist only revealed tab ids in the same v1 layout that installed releases use.
//! A restored tab has a reserved pane id, but no process until selected.
use super::{TabState, pane_tree::PaneNode};
use crate::state::AppState;
use claudette::model::{TerminalTab, TerminalTabKind};
use serde_json::{Value, json};

use crate::view_state::layout;

pub fn enabled(s: &AppState) -> bool {
    s.settings
        .get("claudette_terminal_enabled")
        .is_none_or(|v| v != "false")
}

pub fn hydrate(s: &mut AppState, ws: &str, tabs: &[TerminalTab]) {
    let Some(layout) = layout(s) else { return };
    let Some(ids) = layout
        .get("revealedTerminalTabIds")
        .and_then(|v| v.get(ws))
        .and_then(Value::as_array)
    else {
        return;
    };
    for id in ids.iter().filter_map(Value::as_i64).filter(|id| *id > 0) {
        let Some(tab) = tabs.iter().find(|t| t.id == id && t.workspace_id == ws) else {
            continue;
        };
        if s.terminals.tab(ws, id).is_some()
            || (tab.kind == TerminalTabKind::AgentTask && !enabled(s))
        {
            continue;
        }
        let split = crate::view_state::saved::split_of(&layout, id, || s.terminals.next_id());
        let (tree, active_pane) = split.unwrap_or_else(|| {
            let pane = s.terminals.next_id();
            (PaneNode::leaf(pane), pane)
        });
        s.terminals
            .tabs
            .entry(ws.into())
            .or_default()
            .push(TabState {
                tab: tab.clone(),
                tree,
                active_pane,
            });
    }
}

/// The mixed tab strip lists only revealed terminals. Keep hidden PTYs
/// in their existing slots and leave the shared task transcript alone.
pub fn save_order(s: &mut AppState, ws: &str) {
    save(s, ws);
    let visible = s
        .terminals
        .workspace_tabs(ws)
        .iter()
        .filter(|t| t.tab.kind == TerminalTabKind::Pty)
        .map(|t| t.tab.id)
        .collect::<Vec<_>>();
    let Some(rows) = s.terminals.db_tabs.get_mut(ws) else {
        return;
    };
    let slots: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, tab)| visible.contains(&tab.id))
        .map(|(i, _)| i)
        .collect();
    if slots.len() != visible.len()
        || slots
            .iter()
            .map(|i| rows[*i].id)
            .eq(visible.iter().copied())
    {
        return;
    }
    for (to, id) in slots.into_iter().zip(visible) {
        if let Some(from) = rows.iter().position(|t| t.id == id) {
            rows.swap(from, to);
        }
    }
    for (index, tab) in rows.iter_mut().enumerate() {
        tab.sort_order = index as i32;
    }
    let tab_ids = rows.iter().map(|t| t.id).collect();
    s.send(crate::backend::Command::ReorderTerminalTabs {
        workspace_id: ws.into(),
        tab_ids,
    });
}

pub fn save(s: &mut AppState, ws: &str) {
    if crate::backend::remote::ids::is_remote(ws) {
        return;
    }
    let Some(mut layout) = layout(s) else { return };
    let Some(map) = layout.as_object_mut().and_then(|o| {
        o.entry("revealedTerminalTabIds")
            .or_insert_with(|| json!({}))
            .as_object_mut()
    }) else {
        return;
    };
    let ids: Vec<_> = s
        .terminals
        .workspace_tabs(ws)
        .iter()
        .map(|tab| tab.tab.id)
        .collect();
    if ids.is_empty() {
        map.remove(ws);
    } else {
        map.insert(ws.into(), json!(ids));
    }
    s.set_setting("view:state", layout.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dragging_terminals_reorders_the_shared_list_without_revealing_hidden_tabs() {
        let mut s = AppState::default();
        s.settings.insert(
            "view:state".into(),
            json!({"version":1,"revealedTerminalTabIds":{"w":[1,3,4]}}).to_string(),
        );
        let mut tabs: Vec<_> = (1..=4)
            .map(|id| super::super::tests::tab(id, "w"))
            .collect();
        tabs[3].kind = TerminalTabKind::AgentTask;
        hydrate(&mut s, "w", &tabs);
        s.terminals.set_db_tabs("w", tabs);
        crate::workspace_tabs::reorder(
            &mut s,
            "w",
            [3, 4, 1]
                .map(|terminal_tab_id| crate::workspace_tabs::Tab::Terminal { terminal_tab_id })
                .to_vec(),
        );
        assert_eq!(
            layout(&s).unwrap()["revealedTerminalTabIds"]["w"],
            json!([3, 4, 1])
        );
        let shared = &s.terminals.db_tabs["w"];
        assert!(s.outbox.iter().any(|cmd|matches!(cmd,crate::backend::Command::ReorderTerminalTabs{workspace_id,tab_ids} if workspace_id=="w" && tab_ids==&[3,2,1])));
        assert_eq!(
            shared.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
        assert!(s.terminals.panes.is_empty());
    }
    #[test]
    fn only_revealed_rows_return_without_starting_shells() {
        let mut s = AppState::default();
        let saved = json!({
            "version":1,
            "sidebarWidth":245,
            "revealedTerminalTabIds":{"w":[4,4,3,-1,"2",1],"other":[8]}
        });
        s.settings.insert("view:state".into(), saved.to_string());
        let tabs: Vec<_> = (1..=4)
            .map(|id| super::super::tests::tab(id, if id == 3 { "other" } else { "w" }))
            .collect();
        hydrate(&mut s, "w", &tabs);
        assert!(s.terminals.panes.is_empty());
        assert!(s.terminals.active_tab_id("w").is_none());
        assert_eq!(s.terminals.workspace_tabs("w").len(), 2);
        assert_eq!(s.terminals.workspace_tabs("w")[0].tab.id, 4);
        s.terminals.remove_tab("w", 4);
        save(&mut s, "w");
        let v = layout(&s).unwrap();
        assert_eq!(v["sidebarWidth"], 245);
        assert_eq!(v["revealedTerminalTabIds"], json!({"w":[1],"other":[8]}));
        s.settings
            .insert("view:state".into(), r#"{"version":2}"#.into());
        save(&mut s, "w");
        assert_eq!(s.settings["view:state"], r#"{"version":2}"#);
    }
}
