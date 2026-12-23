//! File tab I/O. Only an explicit, successful revert can replace unsaved edits.
use super::{AppState, Command, Doc, DocStatus, SaveError, ToastKind, fingerprint, key};
use crate::backend::viewer::{Content, MISSING};
use crate::i18n::{t as tr, tf};

#[derive(Default)]
pub(super) struct ReadState {
    pending: Option<Read>,
    follow_up: bool,
}

struct Read {
    request: u64,
    discard_version: Option<u64>,
}

pub fn open(s: &mut AppState, ws: &str, path: &str, worktree: String) {
    s.docs
        .entry(key(ws, path))
        .or_insert_with(|| Doc::new(ws, path));
    if let Some(doc) = s.docs.get_mut(&key(ws, path))
        && matches!(&doc.status, DocStatus::Image { .. } | DocStatus::Large(_))
    {
        doc.last_edit = std::time::Instant::now();
    }
    read(s, ws, path, worktree, false);
}

fn read(s: &mut AppState, ws: &str, path: &str, worktree: String, discard: bool) {
    let Some(d) = s.docs.get_mut(&key(ws, path)) else {
        return;
    };
    if d.saving.is_some() || (!discard && d.disk.pending.is_some()) {
        // At most one catch-up read for a burst of filesystem events.
        d.disk.follow_up = true;
        return;
    }
    s.next_request += 1;
    let request = s.next_request;
    d.disk.pending = Some(Read {
        request,
        discard_version: discard.then_some(d.version),
    });
    d.disk.follow_up = false;
    let known = match &d.status {
        DocStatus::Image { bytes, .. } if !discard => d.disk_hash.map(|hash| (hash, *bytes)),
        DocStatus::Large(text) if !discard => Some((text.hash, text.size)),
        _ => None,
    };
    s.send(Command::ReadFile {
        known,
        workspace_id: ws.into(),
        path: path.into(),
        worktree,
        request,
    });
}

pub fn refresh(s: &mut AppState, ws: &str, path: &str) {
    if let Some(tree) = s.workspace(ws).and_then(|w| w.worktree_path.clone()) {
        read(s, ws, path, tree, false);
    }
}

/// File → Revert to Saved and the external-change ring on a file tab.
pub fn revert(s: &mut AppState, ws: &str, path: &str) {
    if let Some(tree) = s.workspace(ws).and_then(|w| w.worktree_path.clone()) {
        read(s, ws, path, tree, true);
    }
}

pub fn on_content(
    s: &mut AppState,
    ws: &str,
    path: &str,
    request: u64,
    result: Result<Content, String>,
) {
    let Some(d) = s.docs.get_mut(&key(ws, path)) else {
        return;
    };
    let Some(read) = d.disk.pending.take_if(|r| r.request == request) else {
        return;
    };
    let follow_up = std::mem::take(&mut d.disk.follow_up);
    match result {
        Ok(Content::Unchanged) => {}
        Ok(Content::Source { text, symlink })
            if d.status != DocStatus::Ready || read.discard_version == Some(d.version) =>
        {
            d.symlink = symlink;
            d.load(&text);
            d.externally_changed = false;
            if let Some(jump) = d.pending_jump.take() {
                d.jump(jump);
            }
        }
        Ok(Content::Source { text, symlink }) => {
            if d.symlink != symlink {
                d.symlink = symlink;
                d.gutter = Default::default();
            }
            let changed = d.disk_hash != Some(fingerprint(text.as_bytes()));
            d.externally_changed = changed && d.is_dirty();
            if d.externally_changed && d.disk_hash.is_none() {
                // Someone else made this file meanwhile: ask before saving.
                d.disk_hash = Some(fingerprint(b""));
            }
            if changed && !d.is_dirty() {
                d.reload_external(&text);
            }
        }
        Ok(_) if d.is_dirty() && read.discard_version != Some(d.version) => {
            d.externally_changed = true
        }
        Ok(Content::Large(ref new))
            if matches!(&d.status,DocStatus::Large(old) if new.hash == old.hash
                && new.size == old.size && new.agent == old.agent && new.truncated == old.truncated) =>
            {}
        Ok(content) => {
            let mut next = Doc::new(ws, path);
            next.version = claudette::lsp::next_version();
            next.origin = d.origin.take();
            next.status = match content {
                Content::Image { image, bytes, hash } => {
                    next.disk_hash = Some(hash);
                    DocStatus::Image { image, bytes }
                }
                Content::Large(large) => {
                    next.disk_hash = Some(large.hash);
                    next.preview = d.preview && large.agent.is_some() && !large.truncated;
                    next.buf = super::Buffer::indexed(large.clone());
                    next.sel = super::Selection::caret(next.buf.clamp(d.sel.head));
                    DocStatus::Large(large)
                }
                Content::Source { .. } | Content::Unchanged => unreachable!(),
            };
            if let Some(jump) = d.pending_jump
                && next.source_visible()
            {
                next.jump(jump);
            }
            *d = next;
        }
        // A link to a file that is gone, or not written yet: saving makes it.
        Err(e) if e == MISSING && d.status != DocStatus::Ready => {
            d.load("");
            d.disk_hash = None;
            d.pending_jump = None;
        }
        Err(e) if e == MISSING && d.disk_hash.is_none() => {}
        Err(e) if d.status != DocStatus::Ready => {
            // Do not expose a previously authorized note through Copy after
            // a recheck fails, e.g. when a plan became a symlink.
            *d = Doc::new(ws, path);
            d.status = DocStatus::Failed(e);
        }
        Err(e) if read.discard_version.is_some() => s
            .toasts
            .push(ToastKind::Error, format!("Reload failed: {e}")),
        Err(_) => d.externally_changed = d.is_dirty(),
    }
    let large_preview = matches!(&d.status, DocStatus::Large(_) | DocStatus::Image { .. });
    if follow_up {
        refresh(s, ws, path);
    }
    if large_preview {
        trim_previews(s, 96 * 1024 * 1024);
    }
}

/// Closed and inactive tabs can share very large assets. Drop only clean,
/// reconstructible previews, leaving the tab order and every draft alone.
/// Opening an evicted file takes the usual background read path.
fn trim_previews(s: &mut AppState, budget: usize) {
    let active = s
        .selected_workspace
        .as_deref()
        .and_then(|ws| match s.pane(ws) {
            crate::state::Pane::File { path } => Some(key(ws, path)),
            _ => None,
        });
    let mut bytes = 0usize;
    let mut inactive = Vec::new();
    for (k, d) in &s.docs {
        let size = match &d.status {
            DocStatus::Image { image, .. } => image.texture.byte_size(),
            DocStatus::Large(text) => {
                text.text.capacity()
                    + text.rows.capacity() * 4
                    + d.pages.as_ref().map_or(0, |g| g.allocated_bytes())
            }
            _ => continue,
        };
        bytes += size;
        if Some(k) != active.as_ref() && d.disk.pending.is_none() {
            inactive.push((d.last_edit, k.clone(), size));
        }
    }
    if bytes > budget {
        inactive.sort_unstable_by_key(|(last, _, _)| *last);
        for (_, k, size) in inactive {
            if bytes <= budget {
                break;
            }
            s.docs.remove(&k);
            bytes -= size;
        }
    }
}

/// Refresh open files after an agent turn, a checkpoint restore, or a discard.
/// Clean buffers follow, dirty buffers get conflict markers.
pub fn reload_clean(s: &mut AppState, ws: &str) {
    if let Some(Ok(files)) = s.changes.get(ws).and_then(|c| c.files.as_ref()) {
        let paths = files.iter().map(|f| f.path.clone()).collect();
        s.language.on_disk(ws, paths);
    }
    let paths: Vec<_> = s
        .docs
        .values_mut()
        .filter(|d| d.workspace_id == ws)
        .map(|d| {
            d.gutter.revision = None;
            d.path.clone()
        })
        .collect();
    for path in paths {
        refresh(s, ws, &path);
    }
}

/// Cmd+S: write the buffer through the backend (`write_worktree_file`),
/// unless the file changed on disk since it was loaded (then ask:
/// `guards::SaveConflict`).
pub fn save(s: &mut AppState, workspace_id: &str, path: &str) {
    write(s, workspace_id, path, false);
}

/// Save even though the disk changed ("Overwrite" in the conflict prompt).
pub fn save_forced(s: &mut AppState, workspace_id: &str, path: &str) {
    write(s, workspace_id, path, true);
}

fn write(s: &mut AppState, workspace_id: &str, path: &str, force: bool) {
    if s.explorer.changing(workspace_id, path) {
        s.toasts
            .push(ToastKind::Info, "Wait for the file operation to finish");
        return;
    }
    let Some(worktree) = s
        .workspace(workspace_id)
        .and_then(|w| w.worktree_path.clone())
    else {
        return;
    };
    let Some(d) = s.docs.get_mut(&key(workspace_id, path)) else {
        return;
    };
    if d.status != DocStatus::Ready
        || d.saving.is_some()
        || std::path::Path::new(path).is_absolute()
    {
        return;
    }
    d.history.seal();
    s.next_request += 1;
    let request = s.next_request;
    d.saving = Some(request);
    // A read started before the write cannot describe its outcome.
    d.disk.follow_up |= d.disk.pending.take().is_some();
    let content = d.text();
    let content_id = d.content_id;
    let expected = if force { None } else { d.disk_hash };
    s.send(Command::WriteFile {
        workspace_id: workspace_id.to_string(),
        worktree,
        path: path.to_string(),
        content,
        content_id,
        request,
        expected,
    });
}

/// Someone else writes this file for the tab: until [`release`] with the same
/// `request` it is not saved or read again.
pub(super) fn hold(d: &mut Doc, request: u64) {
    d.history.seal();
    d.saving = Some(request);
    d.disk.follow_up |= d.disk.pending.take().is_some();
}

/// `now`: what was written. `None`: the file is as it was.
pub(super) fn release(s: &mut AppState, ws: &str, path: &str, request: u64, now: Option<&str>) {
    let d = s.docs.get_mut(&key(ws, path));
    let Some(d) = d.filter(|d| d.saving == Some(request)) else {
        return;
    };
    d.saving = None;
    let follow_up = std::mem::take(&mut d.disk.follow_up);
    if let Some(now) = now {
        d.disk_hash = Some(fingerprint(now.as_bytes()));
        d.externally_changed = false;
        if d.text() == now {
            d.saved_id = d.content_id;
        }
        s.language.on_saved(ws, path);
    }
    if follow_up {
        refresh(s, ws, path);
    }
}

/// `Event::FileSaved`: `Ok` carries the written content's fingerprint.
pub fn on_saved(
    s: &mut AppState,
    workspace_id: &str,
    path: &str,
    content_id: u64,
    request: u64,
    result: Result<u64, SaveError>,
) {
    let Some(d) = s
        .docs
        .get_mut(&key(workspace_id, path))
        .filter(|d| d.saving == Some(request))
    else {
        // The originating tab closed. A new buffer may share its path.
        refresh(s, workspace_id, path);
        return;
    };
    d.saving = None;
    if let Ok(hash) = &result {
        d.saved_id = content_id;
        d.disk_hash = Some(*hash);
        d.externally_changed = false;
    } else if matches!(result, Err(SaveError::Conflict { .. })) {
        d.externally_changed = true;
    }
    if std::mem::take(&mut d.disk.follow_up) {
        refresh(s, workspace_id, path);
    }
    match result {
        Ok(_) => {
            s.language.on_saved(workspace_id, path);
            s.toasts
                .push(ToastKind::Success, tr("chat", "file_save_success"));
            s.refresh_changes(workspace_id);
            if let Some(tree) = s
                .workspace(workspace_id)
                .and_then(|w| w.worktree_path.clone())
            {
                crate::workspace_refresh::request_files(s, workspace_id, tree);
            }
        }
        Err(SaveError::Conflict { deleted }) => {
            s.guards.conflict = Some(crate::guards::SaveConflict {
                workspace_id: workspace_id.to_string(),
                path: path.to_string(),
                deleted,
            });
        }
        Err(SaveError::Failed(e)) => s.toasts.push(
            ToastKind::Error,
            tf("chat", "file_save_failed", &[("error", &e)]),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::Content;
    use crate::state::tests_support::workspace;

    #[test]
    fn agent_tab_can_preview_and_find_but_never_edit_or_save_and_is_revalidated() {
        use crate::backend::viewer::LargeText;
        use claudette::agent_files::AgentFileKind::Plan;
        let mut s = AppState::default();
        s.workspaces.push(workspace("w"));
        let path = "/tmp/plans/resize.md";
        let k = key("w", path);
        let mut data = LargeText::new("# Resizing".into(), 10, false);
        data.agent = Some(Plan);
        let data = Arc::new(data);
        let mut version = 0;
        for i in 1..=2 {
            open(&mut s, "w", path, "/tmp/x".into());
            let req = s.next_request;
            on_content(&mut s, "w", path, req, Ok(Content::Large(data.clone())));
            let d = s.docs.get_mut(&k).unwrap();
            assert_eq!(d.agent_kind(), Some(Plan));
            assert_ne!(d.version, 0);
            assert!(i == 1 || d.version == version, "it is the same text");
            version = d.version;
            assert_eq!(d.preview, i == 2);
            d.select_all();
            assert_eq!(d.selected_text(), "# Resizing");
            d.insert("delete", false);
            d.open_find(true);
            assert!(!d.find.as_ref().unwrap().replace_open);
            assert!(!d.is_dirty());
            assert_eq!(d.text(), "# Resizing");
            d.preview = true;
            save(&mut s, "w", path);
            save_forced(&mut s, "w", path);
            assert_eq!(s.next_request, req);
        }
        refresh(&mut s, "w", path);
        let req = s.next_request;
        on_content(&mut s, "w", path, req, Err("permission denied".into()));
        assert!(s.docs[&k].text().is_empty());
        assert!(s.docs[&k].agent_kind().is_none());
    }

    fn dirty_editor() -> AppState {
        let mut s = AppState::default();
        s.workspaces.push(workspace("w"));
        let mut doc = Doc::new("w", "a.rs");
        doc.load("original");
        doc.insert("local ", false);
        s.docs.insert(key("w", "a.rs"), doc);
        s
    }

    #[test]
    fn rechecking_a_large_file_preserves_pending_changes_and_trimming_never_evicts_an_edit() {
        use crate::backend::viewer::LargeText;
        let mut s = dirty_editor();
        s.selected_workspace = Some("w".into());
        s.panes.insert(
            "w".into(),
            crate::state::Pane::File {
                path: "visible.txt".into(),
            },
        );
        let data = std::sync::Arc::new(LargeText::new("abc".into(), 100, false));
        for path in ["hidden.txt", "visible.txt"] {
            open(&mut s, "w", path, "/tmp/x".into());
            let req = s.next_request;
            refresh(&mut s, "w", path);
            on_content(&mut s, "w", path, req, Ok(Content::Large(data.clone())));
            let version = s.docs[&key("w", path)].version;
            assert_ne!(version, 0);
            assert_eq!(s.next_request, req + 1);
            assert!(
                matches!(s.outbox.last(),Some(Command::ReadFile{known:Some((hash,100)),..}) if *hash==data.hash)
            );
            on_content(&mut s, "w", path, req + 1, Ok(Content::Unchanged));
            assert_eq!(s.docs[&key("w", path)].version, version);
        }
        super::trim_previews(&mut s, 0);
        assert!(s.docs[&key("w", "a.rs")].is_dirty());
        assert!(s.docs.contains_key(&key("w", "visible.txt")));
        assert!(!s.docs.contains_key(&key("w", "hidden.txt")));
    }

    #[test]
    fn large_replacement_preserves_a_draft_and_read_only_tabs_cannot_save() {
        let mut s = dirty_editor();
        let k = key("w", "a.rs");
        let large = std::sync::Arc::new(crate::backend::viewer::LargeText::new(
            "large".into(),
            20_000_000,
            true,
        ));
        refresh(&mut s, "w", "a.rs");
        on_content(&mut s, "w", "a.rs", 1, Ok(Content::Large(large.clone())));
        assert_eq!(s.docs[&k].text(), "local original");
        assert!(s.docs[&k].externally_changed);
        revert(&mut s, "w", "a.rs");
        on_content(&mut s, "w", "a.rs", 2, Ok(Content::Large(large)));
        assert!(matches!(s.docs[&k].status, DocStatus::Large(_)));
        save_forced(&mut s, "w", "a.rs");
        assert!(s.docs[&k].saving.is_none());
        assert!(
            s.outbox
                .iter()
                .all(|cmd| !matches!(cmd, Command::WriteFile { .. }))
        );
    }

    #[test]
    fn undo_to_an_outdated_baseline_shows_disk_and_redo_restores_the_edit() {
        let mut s = dirty_editor();
        let k = key("w", "a.rs");
        refresh(&mut s, "w", "a.rs");
        result(&mut s, 1, "new disk");
        let d = s.docs.get_mut(&k).unwrap();
        d.insert("more ", false);
        d.undo();
        d.undo();
        refresh(&mut s, "w", "a.rs");
        result(&mut s, 2, "new disk");
        let d = s.docs.get_mut(&k).unwrap();
        assert_eq!(d.text(), "new disk");
        assert!(!d.is_dirty());
        d.redo();
        assert_eq!(d.text(), "local original");
        d.redo();
        assert_eq!(d.text(), "local more original");
        assert!(d.is_dirty());
        d.undo();
        d.undo();
        assert_eq!(d.text(), "new disk");
        assert!(!d.is_dirty());
        d.undo();
        assert_eq!(d.text(), "original");
    }

    #[test]
    fn failed_revert_keeps_edited_buffer_open_and_dirty() {
        let mut s = dirty_editor();
        revert(&mut s, "w", "a.rs");
        let id = s.next_request;
        on_content(&mut s, "w", "a.rs", id, Err("file removed".into()));
        let doc = &s.docs[&key("w", "a.rs")];
        assert!(doc.is_dirty());
        assert_eq!(doc.text(), "local original");
    }

    fn result(s: &mut AppState, request: u64, text: &str) {
        on_content(
            s,
            "w",
            "a.rs",
            request,
            Ok(Content::Source {
                text: text.into(),
                symlink: false,
            }),
        );
    }

    #[test]
    fn clean_follows_with_undo_but_external_writes_preserve_edits_and_baseline() {
        let mut s = dirty_editor();
        let k = key("w", "a.rs");
        s.docs.get_mut(&k).unwrap().undo();
        refresh(&mut s, "w", "a.rs");
        result(&mut s, 1, "new baseline");
        assert!(!s.docs[&k].is_dirty());
        assert_eq!(s.docs[&k].text(), "new baseline");
        s.docs.get_mut(&k).unwrap().undo();
        assert!(s.docs[&k].is_dirty());
        assert_eq!(s.docs[&k].text(), "original");
        let baseline = s.docs[&k].disk_hash;
        refresh(&mut s, "w", "a.rs");
        result(&mut s, 2, "updated again");
        assert!(s.docs[&k].externally_changed);
        assert_eq!(s.docs[&k].text(), "original");
        assert_eq!(s.docs[&k].disk_hash, baseline);
        refresh(&mut s, "w", "a.rs");
        result(&mut s, 3, "new baseline");
        assert!(!s.docs[&k].externally_changed);
        assert!(s.docs[&k].is_dirty());
    }

    #[test]
    fn late_events_cannot_replace_a_reopened_file_or_trigger_a_false_conflict() {
        let mut s = dirty_editor();
        let k = key("w", "a.rs");
        revert(&mut s, "w", "a.rs");
        s.docs.remove(&k);
        open(&mut s, "w", "a.rs", "/tmp/x".into());
        result(&mut s, 1, "stale");
        assert_eq!(s.docs[&k].status, DocStatus::Loading);
        result(&mut s, 2, "current");
        refresh(&mut s, "w", "a.rs");
        save(&mut s, "w", "a.rs");
        let saved_id = s.docs[&k].content_id;
        for _ in 0..50 {
            refresh(&mut s, "w", "a.rs");
        }
        assert_eq!(s.next_request, 4);
        result(&mut s, 3, "stale");
        s.docs.get_mut(&k).unwrap().insert("more ", false);
        on_saved(
            &mut s,
            "w",
            "a.rs",
            saved_id,
            4,
            Ok(fingerprint(b"current")),
        );
        assert_eq!(s.next_request, 5);
        result(&mut s, 5, "current");
        assert_eq!(s.docs[&k].text(), "more current");
        assert!(s.docs[&k].is_dirty());
        assert!(!s.docs[&k].externally_changed);
    }

    #[test]
    fn typing_while_reverting_and_old_save_replies_cannot_discard_new_edits() {
        let mut s = dirty_editor();
        let k = key("w", "a.rs");
        revert(&mut s, "w", "a.rs");
        s.docs.get_mut(&k).unwrap().insert("new ", false);
        result(&mut s, 1, "external");
        assert_eq!(s.docs[&k].text(), "local new original");
        assert!(s.docs[&k].externally_changed);
        save_forced(&mut s, "w", "a.rs");
        s.docs.remove(&k);
        open(&mut s, "w", "a.rs", "/tmp/x".into());
        result(&mut s, 3, "external");
        s.docs.get_mut(&k).unwrap().insert("kept ", false);
        on_saved(&mut s, "w", "a.rs", 2, 2, Ok(0));
        result(&mut s, 4, "local new original");
        assert_eq!(s.docs[&k].text(), "kept external");
        assert!(s.docs[&k].is_dirty());
        revert(&mut s, "w", "a.rs");
        result(&mut s, 5, "newest");
        assert_eq!(s.docs[&k].text(), "newest");
        assert!(!s.docs[&k].is_dirty());
        assert!(!s.docs[&k].externally_changed);
    }

    #[test]
    fn a_missing_file_opens_empty_and_asks_only_if_someone_else_made_it() {
        let mut s = AppState {
            workspaces: vec![workspace("w")],
            ..Default::default()
        };
        super::open(&mut s, "w", "new.rs", "/tree".into());
        let k = key("w", "new.rs");
        let request = |s: &AppState| s.docs[&k].disk.pending.as_ref().unwrap().request;
        let id = request(&s);
        on_content(&mut s, "w", "new.rs", id, Err(super::MISSING.into()));
        assert_eq!(s.docs[&k].status, DocStatus::Ready);
        assert!(!s.docs[&k].is_dirty());
        s.docs.get_mut(&k).unwrap().insert("mine", false);
        s.outbox.clear();
        save(&mut s, "w", "new.rs");
        let expected = |s: &AppState| match s.outbox.last() {
            Some(Command::WriteFile { expected, .. }) => *expected,
            _ => panic!("no save"),
        };
        assert_eq!(expected(&s), None);
        s.docs.get_mut(&k).unwrap().saving = None;
        refresh(&mut s, "w", "new.rs");
        let id = request(&s);
        let theirs = Content::Source {
            text: "theirs".into(),
            symlink: false,
        };
        on_content(&mut s, "w", "new.rs", id, Ok(theirs));
        assert!(s.docs[&k].externally_changed);
        save(&mut s, "w", "new.rs");
        assert!(expected(&s).is_some());
    }
}
