//! Watch the active workspace's open file tabs. No filesystem work on the
//! egui thread. A single consumer applies the latest requested set in order.
use std::path::{Component, Path};
use std::sync::Arc;

use claudette::file_watcher::FileWatcher;
use claudette::model::WorkspaceStatus;
use tokio::sync::watch;

use super::{Backend, Emitter, Event};
use crate::state::{AppState, View};

#[derive(Clone)]
pub(super) struct Tabs {
    ws: String,
    root: String,
    paths: Vec<String>,
    images: Vec<String>,
}

fn selected(s: &AppState) -> Option<(&str, &str, &[String])> {
    let w = s.selected_local()?;
    if s.view != View::Workspace || w.sleeping || w.status != WorkspaceStatus::Active {
        return None;
    }
    let paths = s.file_tabs.get(&w.id)?;
    if paths.is_empty() {
        return None;
    }
    Some((&w.id, w.worktree_path.as_deref()?, paths))
}

impl Backend {
    pub fn sync_file_watches(&self, s: &AppState) {
        let next = selected(s);
        let images = next
            .and_then(|(ws, _, _)| match s.pane(ws) {
                crate::state::Pane::File { path } => s
                    .docs
                    .get(&crate::editor::key(ws, path))
                    .filter(|d| d.preview),
                _ => None,
            })
            .map_or(&[][..], |d| d.preview_images.as_slice());
        self.file_watches.send_if_modified(|old| {
            if old
                .as_ref()
                .map(|t| (t.ws.as_str(), t.root.as_str(), t.paths.as_slice()))
                == next
                && old.as_ref().map_or(&[][..], |t| t.images.as_slice()) == images
            {
                return false;
            }
            *old = next.map(|(ws, root, paths)| Tabs {
                ws: ws.into(),
                root: root.into(),
                paths: paths.to_vec(),
                images: images.to_vec(),
            });
            true
        });
    }
}

pub(super) fn start(runtime: &tokio::runtime::Runtime, tx: Emitter) -> watch::Sender<Option<Tabs>> {
    let (updates, mut rx) = watch::channel(None::<Tabs>);
    runtime.spawn(async move {
        let mut current = None;
        while rx.changed().await.is_ok() {
            let tabs = rx.borrow_and_update().clone();
            let emitter = tx.clone();
            current = tokio::task::spawn_blocking(move || install(current, tabs, emitter))
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!("File watcher stopped: {e}");
                    None
                });
        }
    });
    updates
}

fn allowed(root: &Path, rel: &str) -> bool {
    let path = Path::new(rel);
    path.components().all(|c| matches!(c, Component::Normal(_)))
        && root
            .join(path)
            .canonicalize()
            .is_ok_and(|p| p.starts_with(root) && p.is_file())
}

type Active = (FileWatcher, Tabs);

fn install(current: Option<Active>, desired: Option<Tabs>, tx: Emitter) -> Option<Active> {
    let mut tabs = desired?;
    let root = Path::new(&tabs.root).canonicalize().ok()?;
    for path in &tabs.images {
        if !tabs.paths.contains(path) {
            tabs.paths.push(path.clone());
        }
    }
    tabs.paths.retain(|rel| allowed(&root, rel));
    if tabs.paths.is_empty() {
        return None;
    }
    let same = current.filter(|(_, old)| old.ws == tabs.ws && old.root == tabs.root);
    let (watcher, previous) = if let Some((watcher, previous)) = same {
        (watcher, previous.paths)
    } else {
        let emitter = tx.clone();
        let watcher = FileWatcher::new(Arc::new(move |ws, path| {
            emitter.emit(Event::WorktreeFileChanged {
                workspace_id: ws.into(),
                path: path.into(),
            });
        }))
        .map_err(|e| tracing::warn!("Cannot watch editor tabs: {e}"))
        .ok()?;
        (watcher, Vec::new())
    };
    watcher.register(&tabs.ws, &root, &tabs.paths);
    // Reconcile once after installation. An external process could write
    // between opening the file and registration, or in another workspace.
    let previous: std::collections::HashSet<_> = previous.into_iter().collect();
    for path in &tabs.paths {
        if !previous.contains(path) {
            tx.emit(Event::WorktreeFileChanged {
                workspace_id: tabs.ws.clone(),
                path: path.clone(),
            });
        }
    }
    Some((watcher, tabs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::workspace;

    #[test]
    fn active_workspace_only_and_no_watches_for_a_sleeping_tree() {
        let mut s = AppState::default();
        s.workspaces.push(workspace("w"));
        s.selected_workspace = Some("w".into());
        s.file_tabs.insert("w".into(), vec!["a.txt".into()]);
        assert!(selected(&s).is_none());
        s.view = View::Workspace;
        assert_eq!(selected(&s).unwrap().2, ["a.txt"]);
        s.workspaces[0].sleeping = true;
        assert!(selected(&s).is_none());
        s.workspaces[0].sleeping = false;
        s.file_tabs.clear();
        assert!(selected(&s).is_none());
    }

    #[test]
    fn invalid_and_outside_paths_cannot_be_watched() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("tree");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("ok"), "").unwrap();
        std::fs::write(temp.path().join("private"), "").unwrap();
        assert!(allowed(&root, "ok"));
        assert!(!allowed(&root, "../private"));
        assert!(!allowed(&root, root.join("ok").to_str().unwrap()));
        assert!(!allowed(&root, "."));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../private", root.join("escape")).unwrap();
            assert!(!allowed(&root, "escape"));
        }
    }
}
