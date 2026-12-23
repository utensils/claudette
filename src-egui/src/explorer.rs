//! Operations and undo for the workspace Files panel. Bound to workspace
//! identity, independent of the active chat and of a document's text undo.
mod buffers;
use std::collections::HashMap;

use crate::backend::{
    Command, ToastKind,
    file_ops::{Completion, Done, Op, Request, name_error},
};
use crate::i18n::{t, tf};
use crate::state::{Action, AppState, RightTab, View};

#[derive(Debug, Clone)]
pub enum Intent {
    Create {
        ws: String,
        parent: String,
    },
    Rename {
        ws: String,
        path: String,
    },
    Submit(String),
    /// A rename typed somewhere else than the tree (the file's tab).
    RenameTo {
        ws: String,
        from: String,
        to: String,
    },
    Trash {
        ws: String,
        path: String,
        dir: bool,
    },
    ConfirmTrash {
        ws: String,
        path: String,
        undo: bool,
    },
    Undo(String),
    Inspect {
        ws: String,
        op: Op,
    },
}

#[derive(Default)]
pub struct Explorer {
    pub edit: Option<Edit>,
    pub focus: Option<String>,
    /// Folders opened or closed by hand under the current filter.
    filtered: Option<(String, String, HashMap<String, bool>)>,
    /// The open file each workspace's tree last scrolled to.
    followed: HashMap<String, String>,
    /// The last press was in the file viewer, outside the editor.
    pub viewer: bool,
    /// The text of a queued copy and the `modals` key that reports it.
    copy_notice: Option<(String, &'static str)>,
    pending: HashMap<String, Request>,
    undo: HashMap<String, Vec<Undo>>,
}

#[derive(Debug, Clone)]
pub struct Edit {
    pub ws: String,
    pub parent: String,
    pub original: Option<String>,
    pub name: String,
    pub focus: bool,
    pub error: Option<String>,
}

struct Undo {
    op: Op,
    removed: Option<buffers::Removed>,
}

impl Explorer {
    /// The toast for copying `text`: the one its caller asked for, if any.
    pub fn copied_message(&mut self, text: &str) -> &'static str {
        match self.copy_notice.take_if(|(queued, _)| queued == text) {
            Some((_, key)) => t("modals", key),
            None => "Copied",
        }
    }

    pub fn expect_copy(&mut self, text: &str, key: &'static str) {
        self.copy_notice = Some((text.into(), key));
    }

    /// What the user changed under this filter; a new query starts over.
    pub fn filter_edits(&self, ws: &str, query: &str) -> Option<&HashMap<String, bool>> {
        let (w, q, edits) = self.filtered.as_ref()?;
        (w == ws && q == query).then_some(edits)
    }

    pub fn set_filtered(&mut self, ws: &str, query: &str, dir: String, open: bool) {
        if self.filter_edits(ws, query).is_none() {
            self.filtered = Some((ws.into(), query.into(), HashMap::new()));
        }
        if let Some((.., edits)) = &mut self.filtered {
            edits.insert(dir, open);
        }
    }

    /// Whether the tree has yet to scroll to `path`.
    pub fn unseen(&self, ws: &str, path: &str) -> bool {
        self.followed.get(ws).is_none_or(|p| p != path)
    }

    pub fn saw(&mut self, ws: &str, path: &str) {
        self.followed.insert(ws.into(), path.into());
    }

    pub fn remove(&mut self, ws: &str) {
        self.followed.remove(ws);
        self.pending.remove(ws);
        self.undo.remove(ws);
        if self.edit.as_ref().is_some_and(|e| e.ws == ws) {
            self.edit = None;
        }
        if self.focus.as_deref() == Some(ws) {
            self.focus = None;
        }
    }
    pub fn undo_depth(&self, ws: &str) -> usize {
        self.undo.get(ws).map_or(0, Vec::len)
    }

    pub fn busy(&self, ws: &str) -> bool {
        self.pending.contains_key(ws)
    }
    pub fn changing(&self, ws: &str, path: &str) -> bool {
        match self.pending.get(ws).map(|r| &r.op) {
            Some(Op::Rename { from, to }) => under(path, from) || under(path, to),
            Some(Op::Create(p) | Op::Trash(p) | Op::Restore { path: p, .. }) => under(path, p),
            _ => false,
        }
    }
}

/// The "Reveal active file in tree" setting.
pub fn follows(s: &AppState) -> bool {
    let value = s.settings.get("editor_reveal_active_file_in_tree");
    value.is_none_or(|v| v != "false")
}

/// Open every folder above `path` and select it in the Files tree.
pub fn reveal(s: &mut AppState, ws: &str, path: &str) {
    if std::path::Path::new(path).is_absolute() {
        return;
    }
    let dirs = s.expanded_dirs.entry(ws.to_string()).or_default();
    let mut dir = parent(path);
    while !dir.is_empty() {
        dirs.insert(dir.to_owned());
        dir = parent(dir);
    }
    s.selected_file.insert(ws.to_string(), path.to_string());
}

fn under(path: &str, parent: &str) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}

pub fn start(s: &mut AppState, ws: String, parent: String, original: Option<String>) {
    if s.explorer.busy(&ws) {
        return;
    }
    s.right_open = true;
    s.right_tab = RightTab::Files;
    s.file_filter.remove(&ws);
    let mut dir = parent.as_str();
    while !dir.is_empty() {
        s.expanded_dirs
            .entry(ws.clone())
            .or_default()
            .insert(dir.to_owned());
        dir = self::parent(dir);
    }
    let name = original
        .as_deref()
        .and_then(|p| p.rsplit('/').next())
        .unwrap_or("")
        .to_string();
    s.explorer.edit = Some(Edit {
        ws,
        parent,
        original,
        name,
        focus: true,
        error: None,
    });
}

fn submit(s: &mut AppState, ws: &str) {
    if s.explorer.busy(ws) {
        return;
    }
    let Some(e) = s.explorer.edit.as_mut().filter(|e| e.ws == ws) else {
        return;
    };
    let name = e.name.trim();
    let dest = if e.parent.is_empty() {
        name.to_string()
    } else {
        format!("{}/{name}", e.parent)
    };
    if e.original.as_deref() == Some(&dest) || e.original.is_none() && name.is_empty() {
        s.explorer.edit = None;
        s.explorer.focus = Some(ws.to_owned());
        return;
    }
    if let Some(key) = name_error(name) {
        let error = t("modals", key);
        e.error = Some(error.into());
        s.toasts.push(ToastKind::Error, error);
        e.focus = true;
        return;
    }
    let op = match &e.original {
        Some(p) => Op::Rename {
            from: p.clone(),
            to: dest,
        },
        None => Op::Create(dest),
    };
    issue(s, ws, op, false);
}

fn confirm(s: &mut AppState, ws: String, path: String, dir: bool, undo: bool) {
    let count = s
        .docs
        .values()
        .filter(|d| d.workspace_id == ws && d.is_dirty() && under(&d.path, &path))
        .count();
    let template = t("modals", "files_delete_message")
        .replace("<strong>", "")
        .replace("</strong>", "");
    let mut body = crate::i18n::interpolate(&template, &[("name", &path)]);
    if count > 0 {
        body.push(' ');
        body.push_str(&tf("modals", "files_delete_dirty", &[("count", &count)]));
    }
    let title = if dir {
        "files_delete_title_folder"
    } else {
        "files_delete_title_file"
    };
    s.confirm = Some(crate::ui::modal::Confirm {
        title: t("modals", title).into(),
        body,
        confirm: t("common", "delete").into(),
        danger: true,
        action: Action::Explorer(Intent::ConfirmTrash { ws, path, undo }),
    });
}

pub fn apply(s: &mut AppState, intent: Intent) {
    match intent {
        Intent::Create { ws, parent } => start(s, ws, parent, None),
        Intent::Rename { ws, path } => start(s, ws, parent(&path).to_owned(), Some(path)),
        Intent::Submit(ws) => submit(s, &ws),
        Intent::RenameTo { ws, from, to } => issue(s, &ws, Op::Rename { from, to }, false),
        Intent::Trash { ws, path, dir } => confirm(s, ws, path, dir, false),
        Intent::ConfirmTrash { ws, path, undo } => issue(s, &ws, Op::Trash(path), undo),
        Intent::Inspect { ws, op } => issue(s, &ws, op, false),
        Intent::Undo(ws) => {
            let Some(op) = s
                .explorer
                .undo
                .get(&ws)
                .and_then(|list| list.last())
                .map(|u| u.op.clone())
            else {
                s.toasts
                    .push(ToastKind::Info, t("modals", "files_toast_nothing_to_undo"));
                return;
            };
            if let Op::Trash(path) = op {
                // A file can acquire real content between creation and Undo.
                confirm(s, ws, path, false, true);
            } else {
                issue(s, &ws, op, true);
            }
        }
    }
}

fn issue(s: &mut AppState, ws: &str, op: Op, undo: bool) {
    if s.explorer.busy(ws) {
        return;
    }
    let Some(root) = s
        .workspace(ws)
        .filter(|w| !w.sleeping)
        .and_then(|w| w.worktree_path.clone())
    else {
        return;
    };
    let conflict = |path: &str| {
        s.docs
            .values()
            .any(|d| d.workspace_id == ws && under(&d.path, path) && d.saving.is_some())
    };
    let destination = match &op {
        Op::Rename { to, .. } | Op::Restore { path: to, .. } | Op::Create(to) => Some(to),
        _ => None,
    };
    if destination.is_some_and(|to| {
        s.docs
            .values()
            .any(|d| d.workspace_id == ws && under(&d.path, to) && d.is_dirty())
    }) {
        fail(
            s,
            ws,
            "An edited tab already uses the destination path".into(),
        );
        return;
    }
    if matches!(&op,Op::Rename{from,..}|Op::Trash(from) if conflict(from))
        || destination.is_some_and(|to| conflict(to))
    {
        fail(s, ws, "Wait for the current save to finish".into());
        return;
    }
    s.next_request += 1;
    let req = Request {
        ws: ws.into(),
        op,
        root,
        id: s.next_request,
        undo,
    };
    s.explorer.pending.insert(ws.into(), req.clone());
    s.send(Command::FileOp(req));
}

/// Queue a copy that reports what was copied.
pub fn copy(s: &mut AppState, text: String, key: &'static str) {
    s.explorer.expect_copy(&text, key);
    s.act(Action::Copy(text));
}

fn fail(s: &mut AppState, ws: &str, error: String) {
    let toast = error.clone();
    fail_with(s, ws, error, toast);
}

/// `fail` when the toast says more than the line under the field.
fn fail_with(s: &mut AppState, ws: &str, error: String, toast: String) {
    if let Some(e) = s.explorer.edit.as_mut().filter(|e| e.ws == ws) {
        e.error = Some(error.clone());
        e.focus = true;
    } else if s.selected_workspace.as_deref() == Some(ws)
        && s.right_open
        && s.right_tab == RightTab::Files
    {
        s.explorer.focus = Some(ws.into());
    }
    s.toasts.push(ToastKind::Error, toast);
}

pub fn complete(s: &mut AppState, c: Completion) {
    let Request {
        ws,
        root,
        op,
        id,
        undo,
    } = c.req;
    if s.explorer.pending.get(&ws).is_none_or(|r| r.id != id) {
        return;
    }
    s.explorer.pending.remove(&ws);
    if s.workspace(&ws).and_then(|w| w.worktree_path.as_ref()) != Some(&root) {
        return;
    }
    let done = match c.result {
        Ok(done) => done,
        Err(error) => {
            if undo {
                let error = tf("modals", "files_toast_undo_failed", &[("error", &error)]);
                fail(s, &ws, error);
                return;
            }
            let prefixed = match op {
                Op::Create(_) => Some("files_create_failed"),
                Op::Rename { .. } => Some("files_rename_failed"),
                _ => None,
            };
            let toast = prefixed.map_or_else(
                || error.clone(),
                |key| tf("modals", key, &[("error", &error)]),
            );
            fail_with(s, &ws, error, toast);
            return;
        }
    };
    let current = s.view == View::Workspace && s.selected_workspace.as_ref() == Some(&ws);
    let mut previous = if undo {
        s.explorer.undo.get_mut(&ws).and_then(Vec::pop)
    } else {
        None
    };
    let (key, inverse) = match (op, done) {
        (_, Done::Opened) => return,
        (_, Done::Path(path)) => {
            copy(s, path, "files_toast_copied_path");
            return;
        }
        (Op::Create(path), Done::Created) => {
            if current {
                s.act(Action::OpenFile {
                    workspace_id: ws.clone(),
                    path: path.clone(),
                });
            }
            (
                "files_toast_created",
                Some(Undo {
                    op: Op::Trash(path),
                    removed: None,
                }),
            )
        }
        (Op::Rename { from, to }, Done::Renamed) => {
            buffers::rename(s, &ws, &from, &to);
            (
                "files_toast_renamed",
                Some(Undo {
                    op: Op::Rename { from: to, to: from },
                    removed: None,
                }),
            )
        }
        (Op::Trash(path), Done::Trashed(token)) => {
            let removed = buffers::remove(s, &ws, &path);
            if token.is_none() && !undo {
                s.toasts
                    .push(ToastKind::Info, "Restore this item from the system Trash");
            }
            (
                "files_toast_trashed",
                token.map(|token| Undo {
                    op: Op::Restore { path, token },
                    removed: Some(removed),
                }),
            )
        }
        (Op::Restore { .. }, Done::Restored) => {
            if let Some(snapshot) = previous.as_mut().and_then(|u| u.removed.take()) {
                snapshot.restore(s, &ws);
            }
            ("files_toast_undone", None)
        }
        _ => return,
    };
    if !undo && let Some(item) = inverse {
        let stack = s.explorer.undo.entry(ws.clone()).or_default();
        stack.push(item);
        if stack.len() > 50 {
            stack.remove(0);
        }
    }
    if current {
        s.explorer.focus = Some(ws.clone());
    }
    if s.explorer.edit.as_ref().is_some_and(|e| e.ws == ws) {
        s.explorer.edit = None;
    }
    crate::workspace_tabs::update_selection(s, &ws);
    crate::workspace_tabs::save(s, &ws);
    // Discard an earlier poll racing the mutation, keep the old tree visible until the new results arrive.
    if let Some(list) = s.file_lists.get_mut(&ws) {
        list.pending = None;
    }
    crate::workspace_refresh::request_files(s, &ws, root);
    s.refresh_changes(&ws);
    s.toasts.push(
        ToastKind::Success,
        t("modals", if undo { "files_toast_undone" } else { key }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        editor::{Doc, key},
        state::{Pane, tests_support::workspace},
        workspace_tabs::{DiffTab, Tab},
    };

    fn fixture() -> AppState {
        let mut s = AppState {
            selected_workspace: Some("w".into()),
            view: View::Workspace,
            workspaces: vec![workspace("w"), workspace("other")],
            ..Default::default()
        };
        for path in ["src/file.rs", "src/sub/next.rs", "src-old/other.rs"] {
            let mut d = Doc::new("w", path);
            d.load("before");
            d.insert("edited ", false);
            s.docs.insert(key("w", path), d);
            s.open_file_tab("w", path);
            s.tabs
                .entry("w".into())
                .or_default()
                .order
                .push(Tab::File { path: path.into() });
        }
        s.panes.insert(
            "w".into(),
            Pane::File {
                path: "src/file.rs".into(),
            },
        );
        s.tabs.get_mut("w").unwrap().diffs.push(DiffTab {
            path: "src/file.rs".into(),
            layer: None,
        });
        s
    }

    #[test]
    fn moving_a_folder_tracks_all_its_open_tabs_but_not_a_similar_prefix() {
        let mut s = fixture();
        buffers::rename(&mut s, "w", "src", "lib");
        assert_eq!(
            s.file_tabs["w"],
            ["lib/file.rs", "lib/sub/next.rs", "src-old/other.rs"]
        );
        assert_eq!(s.tabs["w"].diffs[0].path, "lib/file.rs");
        assert!(matches!(s.pane("w"),Pane::File{path} if path=="lib/file.rs"));
        assert!(s.expanded_dirs["w"].contains("lib/sub"));
        assert_eq!(s.docs[&key("w", "lib/file.rs")].text(), "edited before");
        buffers::rename(&mut s, "w", "lib/file.rs", "lib/guide.md");
        let doc = s.docs.get_mut(&key("w", "lib/guide.md")).unwrap();
        assert_eq!(doc.lang, crate::ui::syntax::Lang::Markdown);
        assert!(doc.is_dirty());
        doc.undo();
        assert_eq!(doc.text(), "before");
    }

    #[test]
    fn folder_trash_warns_for_two_drafts_and_restore_recovers_them_in_order() {
        let mut s = fixture();
        confirm(&mut s, "w".into(), "src".into(), true, false);
        let prompt = s.confirm.take().unwrap();
        assert!(prompt.danger);
        assert!(prompt.body.contains("2 files"));
        let saved = buffers::remove(&mut s, "w", "src");
        assert_eq!(s.docs.len(), 1);
        assert_eq!(s.file_tabs["w"], ["src-old/other.rs"]);
        assert!(s.tabs["w"].diffs.is_empty());
        saved.restore(&mut s, "w");
        assert_eq!(
            s.file_tabs["w"],
            ["src/file.rs", "src/sub/next.rs", "src-old/other.rs"]
        );
        assert_eq!(s.tabs["w"].diffs[0].path, "src/file.rs");
        assert_eq!(s.docs.len(), 3);
        assert!(s.docs.values().all(|d| d.is_dirty()));
    }

    #[test]
    fn stale_completion_and_failed_undo_leave_the_recovery_entry_available() {
        let mut s = fixture();
        let op = Op::Rename {
            from: "src".into(),
            to: "lib".into(),
        };
        s.explorer.undo.entry("w".into()).or_default().push(Undo {
            op: op.clone(),
            removed: None,
        });
        apply(&mut s, Intent::Undo("w".into()));
        let req = s.explorer.pending["w"].clone();
        let mut stale = req.clone();
        stale.id += 1;
        complete(
            &mut s,
            Completion {
                req: stale,
                result: Ok(Done::Renamed),
            },
        );
        assert!(s.explorer.busy("w"));
        complete(
            &mut s,
            Completion {
                req,
                result: Err("exists".into()),
            },
        );
        assert!(!s.explorer.busy("w"));
        assert_eq!(s.explorer.undo["w"].len(), 1);
        assert!(s.docs.contains_key(&key("w", "src/file.rs")));
    }

    #[test]
    fn pending_file_operations_and_saves_exclude_one_another() {
        let mut s = fixture();
        let k = key("w", "src/file.rs");
        let dest = "lib".to_string();
        let op = Op::Rename {
            from: "src".into(),
            to: dest.clone(),
        };
        s.docs.get_mut(&k).unwrap().saving = Some(3);
        issue(&mut s, "w", op.clone(), false);
        assert!(!s.explorer.busy("w"));
        s.docs.get_mut(&k).unwrap().saving = None;
        issue(&mut s, "w", op, false);
        assert!(s.explorer.changing("w", "src/file.rs"));
        assert!(s.explorer.changing("w", "lib/file.rs"));
        assert!(!s.explorer.changing("w", "src-old/other.rs"));
        crate::editor::save_forced(&mut s, "w", "src/file.rs");
        assert_eq!(s.docs[&k].saving, None);
        s.explorer.pending.clear();
        issue(&mut s, "w", Op::Create("src/file.rs".into()), false);
        assert!(!s.explorer.busy("w"));
        issue(&mut s, "w", Op::Create(dest), false);
        assert!(s.explorer.changing("w", "lib"));
        assert!(!s.explorer.changing("other", "lib"));
    }

    fn messages(s: &mut AppState) -> Vec<String> {
        let mut out = Vec::new();
        s.toasts.each_message(|m| out.push(m.clone()));
        out
    }

    #[test]
    fn failed_create_and_rename_say_what_failed() {
        let mut s = fixture();
        for (op, key) in [
            (Op::Create("new.rs".into()), "files_create_failed"),
            (
                Op::Rename {
                    from: "src".into(),
                    to: "lib".into(),
                },
                "files_rename_failed",
            ),
        ] {
            issue(&mut s, "w", op, false);
            let req = s.explorer.pending["w"].clone();
            complete(
                &mut s,
                Completion {
                    req,
                    result: Err("exists".into()),
                },
            );
            let want = tf("modals", key, &[("error", &"exists")]);
            assert!(messages(&mut s).contains(&want), "{want}");
        }
    }

    #[test]
    fn a_copy_reports_what_was_copied_once() {
        let mut s = AppState::default();
        copy(&mut s, "a/b".into(), "files_toast_copied_path");
        assert_eq!(s.explorer.copied_message("other"), "Copied");
        assert_eq!(s.explorer.copied_message("a/b"), "Copied path");
        assert_eq!(s.explorer.copied_message("a/b"), "Copied");
    }

    #[test]
    fn finishing_after_a_workspace_switch_keeps_the_right_selection() {
        let mut s = fixture();
        crate::workspace_tabs::sync_selection(&mut s);
        issue(
            &mut s,
            "w",
            Op::Rename {
                from: "src".into(),
                to: "lib".into(),
            },
            false,
        );
        let req = s.explorer.pending["w"].clone();
        s.selected_workspace = Some("other".into());
        complete(
            &mut s,
            Completion {
                req,
                result: Ok(Done::Renamed),
            },
        );
        assert_eq!(s.selected_workspace.as_deref(), Some("other"));
        assert!(s.explorer.focus.is_none());
        let layout: serde_json::Value = serde_json::from_str(&s.settings["view:state"]).unwrap();
        assert_eq!(layout["activeFileTabByWorkspace"]["w"], "lib/file.rs");
        assert!(layout["activeFileTabByWorkspace"]["other"].is_null());
    }

    #[test]
    fn new_tab_in_a_file_opens_the_explorer_even_if_it_was_hidden() {
        let mut s = fixture();
        s.right_open = false;
        s.right_tab = RightTab::Changes;
        crate::os::run_shell(&mut s, crate::keymap::ShellCmd::NewTab, 13.0);
        let Action::Explorer(intent) = s.actions.pop().unwrap() else {
            panic!("expected a file operation")
        };
        apply(&mut s, intent);
        assert!(s.right_open);
        assert_eq!(s.right_tab, RightTab::Files);
        assert_eq!(s.explorer.edit.as_ref().unwrap().parent, "");
        s.explorer.edit.as_mut().unwrap().name = "../invalid".into();
        submit(&mut s, "w");
        assert!(s.explorer.edit.unwrap().error.is_some());
        assert!(s.explorer.pending.is_empty());
    }
}
