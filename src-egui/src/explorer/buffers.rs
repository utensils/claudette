//! Move open tabs as a unit with their editor state. A Trash operation keeps
//! affected tabs in the undo entry, independent of the visible workspace.
use super::under;
use crate::editor::{Doc, key};
use crate::state::{AppState, Pane};
use crate::workspace_tabs::{DiffTab, Tab};

fn remap(path: &mut String, from: &str, to: &str) {
    if under(path, from) {
        path.replace_range(..from.len(), to);
    }
}

fn tab_path(tab: &Tab) -> Option<&str> {
    match tab {
        Tab::File { path } | Tab::Diff(DiffTab { path, .. }) => Some(path),
        _ => None,
    }
}

pub(super) fn rename(s: &mut AppState, ws: &str, from: &str, to: &str) {
    let mut moved = Vec::new();
    if let Some(files) = s.file_tabs.get_mut(ws) {
        for path in &mut *files {
            if !under(path, from) {
                continue;
            }
            let doc = s.docs.remove(&key(ws, path));
            remap(path, from, to);
            if let Some(mut doc) = doc {
                doc.move_to_path(path);
                s.docs.insert(key(ws, path), doc);
                moved.push(path.clone());
            }
        }
        let mut seen = std::collections::HashSet::new();
        files.retain(|p| seen.insert(p.clone()));
    }
    for path in moved {
        crate::editor::refresh(s, ws, &path);
    }
    if let Some(dirs) = s.expanded_dirs.get_mut(ws) {
        *dirs = dirs
            .drain()
            .map(|mut p| {
                remap(&mut p, from, to);
                p
            })
            .collect();
    }
    if let Some(p) = s.selected_file.get_mut(ws) {
        remap(p, from, to);
    }
    if let Some(tabs) = s.tabs.get_mut(ws) {
        for t in &mut tabs.diffs {
            remap(&mut t.path, from, to);
        }
        for tab in &mut tabs.order {
            if let Tab::File { path } | Tab::Diff(DiffTab { path, .. }) = tab {
                remap(path, from, to);
            }
        }
        let mut seen = std::collections::HashSet::new();
        tabs.order.retain(|t| seen.insert(t.clone()));
        let mut diffs = std::collections::HashSet::new();
        tabs.diffs.retain(|d| diffs.insert(d.clone()));
    }
    match s.panes.get_mut(ws) {
        Some(Pane::File { path }) => remap(path, from, to),
        Some(Pane::Diff(d)) if under(&d.path, from) => {
            remap(&mut d.path, from, to);
            d.file.path.clone_from(&d.path);
            crate::views::review::reload_diff(s, ws);
        }
        _ => {}
    }
}

#[derive(Default)]
pub(super) struct Removed {
    files: Vec<(usize, String, Option<Box<Doc>>)>,
    diffs: Vec<(usize, DiffTab)>,
    order: Vec<(usize, Tab)>,
    dirs: Vec<String>,
    active: Option<Tab>,
    selected: Option<String>,
}

fn take<T>(v: &mut Vec<T>, matching: impl Fn(&T) -> bool) -> Vec<(usize, T)> {
    let mut taken = Vec::new();
    for (i, t) in std::mem::take(v).into_iter().enumerate() {
        if matching(&t) {
            taken.push((i, t));
        } else {
            v.push(t);
        }
    }
    taken
}

fn put<T: PartialEq>(v: &mut Vec<T>, items: Vec<(usize, T)>) {
    for (i, t) in items {
        if !v.contains(&t) {
            v.insert(i.min(v.len()), t);
        }
    }
}

pub(super) fn remove(s: &mut AppState, ws: &str, path: &str) -> Removed {
    let mut r = Removed::default();
    if let Some(files) = s.file_tabs.get_mut(ws) {
        for (idx, p) in take(files, |p| under(p, path)) {
            let doc = s.docs.remove(&key(ws, &p)).map(Box::new);
            r.files.push((idx, p, doc));
        }
    }
    if let Some(dirs) = s.expanded_dirs.get_mut(ws) {
        dirs.retain(|d| {
            if under(d, path) {
                r.dirs.push(d.clone());
                false
            } else {
                true
            }
        });
    }
    if s.selected_file.get(ws).is_some_and(|p| under(p, path)) {
        r.selected = s.selected_file.remove(ws);
    }
    if let Some(tabs) = s.tabs.get_mut(ws) {
        r.diffs = take(&mut tabs.diffs, |d| under(&d.path, path));
        r.order = take(&mut tabs.order, |t| {
            tab_path(t).is_some_and(|p| under(p, path))
        });
    }
    r.active = match s.pane(ws) {
        Pane::File { path: p } if under(p, path) => Some(Tab::File { path: p.clone() }),
        Pane::Diff(d) if under(&d.path, path) => {
            crate::workspace_tabs::current_diff(s, ws).map(Tab::Diff)
        }
        _ => None,
    };
    if r.active.is_some() {
        s.panes.insert(ws.into(), Pane::Chat);
        let index = r.files.first().map_or(0, |v| v.0);
        if let Some(neighbor) = s
            .file_tabs
            .get(ws)
            .and_then(|v| v.get(index).or(v.last()))
            .cloned()
        {
            Tab::File { path: neighbor }.select(s, ws);
        }
    }
    r
}

impl Removed {
    pub fn restore(self, s: &mut AppState, ws: &str) {
        let tabs = s.tabs.entry(ws.into()).or_default();
        put(&mut tabs.diffs, self.diffs);
        put(&mut tabs.order, self.order);
        s.expanded_dirs
            .entry(ws.into())
            .or_default()
            .extend(self.dirs);
        let files = s.file_tabs.entry(ws.into()).or_default();
        for (i, p, doc) in self.files {
            if !files.contains(&p) {
                files.insert(i.min(files.len()), p.clone());
            }
            if let Some(mut doc) = doc {
                doc.move_to_path(&p);
                s.docs.insert(key(ws, &p), *doc);
            }
        }
        if let Some(p) = self.selected {
            s.selected_file.insert(ws.into(), p);
        }
        if let Some(tab) = self.active {
            tab.select(s, ws);
        }
    }
}
