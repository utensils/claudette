//! Cross-platform filesystem watcher for the file viewer's open buffers.
//!
//! When the user opens a file in the in-app editor we want the buffer to
//! follow disk: an agent edit, an external `git checkout`, or a manual
//! save in another editor should appear in the editor automatically. The
//! [`FileWatcher`] is the transport layer for that — the frontend
//! subscribes the workspace's open file paths, this watcher fires a
//! callback per change, and the app turns the callback into a
//! file-changed event for the UI.
//!
//! Modeled directly on [`crate::env_provider::EnvWatcher`] — same
//! `notify::RecommendedWatcher` (FSEvents on macOS, inotify on Linux,
//! ReadDirectoryChangesW on Windows), same per-path dedupe via a
//! `subscribers` index, same retry-on-next-register strategy for paths
//! that weren't watchable at first registration. Keeping the two close
//! in shape means future improvements (e.g. debounce, glob patterns)
//! land in both places easily.
//!
//! # Lifetime model
//!
//! The watcher is keyed by `(workspace_id, path)`. The frontend re-asserts
//! the full path set for the active workspace whenever the user opens or
//! closes a file tab, so the watcher is fundamentally idempotent: the
//! caller passes a desired set, and we install / uninstall OS watches to
//! converge. Closing the last subscriber to a path drops the OS watch.
//!
//! # Deliberate non-features
//!
//! - **No event payload semantics.** We treat any kind we consider
//!   "interesting" as a hint that the file may have changed; the caller
//!   re-reads the file and decides via content equality whether anything
//!   actually moved. This avoids leaning on backend-specific event-kind
//!   guarantees that differ across FSEvents / inotify / RDCW.
//! - **No debounce.** Editors commonly do save-swap-rename dances that
//!   produce 2–3 events per save; the frontend re-reads the file
//!   on each event and bails out if the content matches the current
//!   baseline. The redundant reads are cheap and cleaner than a debounce
//!   that risks dropping a real change behind a quick second one.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notify::event::{EventKind, ModifyKind, RemoveKind};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

/// Identifier of a single subscriber: `(workspace_id, relative_path)`. The
/// callback receives both so the app can route the event back to
/// the right UI state without an extra lookup.
type Key = (String, String);

/// Callback fired per `(workspace_id, path)` subscriber whose watch path
/// matches a filesystem event. Must be `Send + Sync + 'static` because
/// events arrive on `notify`'s background thread.
pub type OnChange = Arc<dyn Fn(&str, &str) + Send + Sync + 'static>;

/// Cross-platform filesystem watcher for open file-viewer buffers.
///
/// Cloning via `Arc` is the intended shared-ownership pattern, mirroring
/// [`crate::env_provider::EnvWatcher`].
pub struct FileWatcher {
    inner: Arc<Inner>,
}

struct Inner {
    /// Routing state shared with the background notify task. Plain
    /// `Mutex` (not tokio's) because notify fires events off an OS
    /// thread, not an async context. Never held while a watch is added or
    /// removed: that waits for the thread that delivers the events.
    state: Arc<Mutex<WatcherState>>,
    watches: Mutex<Watches>,
}

struct Watches {
    /// Dropping it stops the backend thread.
    watcher: RecommendedWatcher,
    /// The folders we have a live OS watch on: those of the subscribed files.
    /// A watch on the file itself follows its inode on Linux, and is lost as
    /// soon as somebody puts a new file in its place, as git, many editors and
    /// the editor's own renames across files do. While a folder is not there,
    /// for example because another branch is checked out, the nearest one
    /// above it is watched until it is back.
    on: HashSet<PathBuf>,
}

/// Internal routing state. Separated from [`FileWatcher`] so the notify
/// event handler closure can hold an `Arc<Mutex<WatcherState>>` without
/// also pinning the `Watcher` (whose `&mut self` API would conflict).
struct WatcherState {
    /// Absolute path → set of `(workspace_id, relative_path)` subscribers
    /// that care about it.
    subscribers: HashMap<PathBuf, HashSet<Key>>,
    /// Reverse index: `(workspace_id, relative_path)` → absolute path it
    /// subscribes to. Lets unregister run in O(1) instead of O(total).
    /// Each subscriber maps to exactly one absolute path because file
    /// tabs are per-file — no need for the env-watcher's set-valued
    /// reverse map.
    key_paths: HashMap<Key, PathBuf>,
    /// Per-workspace ids for fast workspace-wide unsubscribe (closing a
    /// workspace, switching to a different one, etc.).
    workspace_keys: HashMap<String, HashSet<Key>>,
    /// The worktree of each workspace. Nothing above it is watched.
    roots: HashMap<String, PathBuf>,
    on_change: OnChange,
}

impl WatcherState {
    /// The files that an event about `path` is for.
    fn keys_of(&self, path: &Path) -> Vec<Key> {
        // Every file in the folder is heard of. Only ask the disk about one
        // that could be ours.
        let name = path.file_name();
        if !self.subscribers.keys().any(|p| p.file_name() == name) {
            return Vec::new();
        }
        // Backends report paths in their canonical form (FSEvents
        // resolves /var → /private/var on macOS) but inotify and
        // RDCW report whatever was registered. Look up both.
        let canon = canonicalize_or_keep(path);
        let found = [path, &canon].map(|p| self.subscribers.get(p));
        found.into_iter().flatten().flatten().cloned().collect()
    }

    /// Whether a folder of ours is this one, or below it.
    fn leads_to_ours(&self, path: &Path) -> bool {
        self.subscribers
            .keys()
            .any(|p| folder_of(p).starts_with(path))
    }

    /// The folders of the files, each with the worktree it is in.
    fn folders(&self) -> HashSet<(PathBuf, Option<PathBuf>)> {
        let one = |(key, path): (&Key, &PathBuf)| {
            let root = self.roots.get(&key.0).cloned();
            (folder_of(path).to_path_buf(), root)
        };
        self.key_paths.iter().map(one).collect()
    }
}

fn folder_of(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

/// The folder(s) to watch for a subscribed file's directory: on Linux and
/// Windows, the nearest existing directory up to `root` (keeping inotify /
/// RDCW watch count minimal). On macOS, `notify`'s `FsEventWatcher` does not
/// set `kFSEventStreamCreateFlagWatchRoot`, so removing or renaming a watched
/// folder emits nothing on that folder's own stream entry; watching every
/// existing ancestor from `root` down (`NonRecursive`, all on one shared
/// `FSEventStream`) lets the parent deliver the removal/rename without
/// receiving recursive noise from unrelated subtrees like `target/`.
fn watched_for((folder, root): (PathBuf, Option<PathBuf>)) -> Vec<PathBuf> {
    let root = root.filter(|root| folder.starts_with(root));
    let root = root.unwrap_or_else(|| folder.clone());
    let up = folder.ancestors().take_while(|f| f.starts_with(&root));
    if cfg!(target_os = "macos") {
        up.filter(|f| f.is_dir()).map(Path::to_path_buf).collect()
    } else {
        up.filter(|f| f.is_dir())
            .take(1)
            .map(Path::to_path_buf)
            .collect()
    }
}

/// What has to be done about the watches after an event.
enum Moved {
    /// A folder came, or perhaps one went.
    Look,
    /// These went. What was watched below them is not any more.
    Gone(Vec<PathBuf>),
}

/// Runs on the thread of the backend.
fn on_event(state: &Mutex<WatcherState>, moved: &Sender<Moved>, event: &notify::Event) {
    let lost = event.need_rescan();
    if !lost && !is_interesting(&event.kind) {
        return;
    }
    let state = state.lock().unwrap_or_else(|e| e.into_inner());
    let fired: HashSet<Key> = if lost {
        // Events were dropped: it could have been any of them.
        state.key_paths.keys().cloned().collect()
    } else {
        event.paths.iter().flat_map(|p| state.keys_of(p)).collect()
    };
    let goes = matches!(
        event.kind,
        EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    );
    let ours = event.paths.iter().filter(|p| state.leads_to_ours(p));
    let ours: Vec<PathBuf> = ours.cloned().collect();
    if goes && !ours.is_empty() {
        let _ = moved.send(Moved::Gone(ours));
    } else if lost || !ours.is_empty() {
        let _ = moved.send(Moved::Look);
    }
    let cb = Arc::clone(&state.on_change);
    // Drop the lock before invoking user code — the callback
    // may synchronously call back into the app (emit) and we
    // don't want to hold the routing lock across that.
    drop(state);
    for (workspace_id, path) in fired {
        cb(&workspace_id, &path);
    }
}

impl Inner {
    fn state(&self) -> std::sync::MutexGuard<'_, WatcherState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Watch what should be watched now. `gone`: folders that were moved or
    /// deleted, whose watches are worth nothing even if they are back. True if
    /// a watch was added.
    fn settle(&self, mut gone: Vec<PathBuf>) -> bool {
        let mut watches = self.watches.lock().unwrap_or_else(|e| e.into_inner());
        let mut added = false;
        // A folder can come while the one above it is not watched yet.
        for _ in 0..8 {
            let folders = self.state().folders();
            let wanted: HashSet<PathBuf> = folders.into_iter().flat_map(watched_for).collect();
            let stale = |f: &PathBuf| gone.iter().any(|g| f.starts_with(g));
            let old = watches
                .on
                .iter()
                .filter(|f| !wanted.contains(*f) || stale(f));
            for folder in old.cloned().collect::<Vec<_>>() {
                let _ = watches.watcher.unwatch(&folder);
                watches.on.remove(&folder);
            }
            gone.clear();
            let mut again = false;
            for folder in wanted {
                if watches.on.contains(&folder) {
                    continue;
                }
                match watches.watcher.watch(&folder, RecursiveMode::NonRecursive) {
                    Ok(()) => {
                        watches.on.insert(folder);
                        again = true;
                        added = true;
                    }
                    // It went in this moment, and nothing else would tell us.
                    // Other errors (permission denied, OS watch limit) are
                    // louder.
                    Err(err) if is_path_not_found(&err) => again = true,
                    Err(err) => tracing::warn!(
                        target: "claudette::file-watcher",
                        path = %folder.display(),
                        error = %err,
                        "failed to watch path"
                    ),
                }
            }
            if !again {
                break;
            }
        }
        added
    }

    /// Call back for every file.
    fn all_changed(&self) {
        let state = self.state();
        let keys: Vec<Key> = state.key_paths.keys().cloned().collect();
        let cb = Arc::clone(&state.on_change);
        drop(state);
        for (workspace_id, path) in keys {
            cb(&workspace_id, &path);
        }
    }
}

impl FileWatcher {
    /// Build a watcher. The callback fires per `(workspace_id,
    /// relative_path)` subscriber whose registered path is touched.
    /// Typical implementation: emit an event for the frontend to
    /// pick up.
    ///
    /// ```ignore
    /// FileWatcher::new(Arc::new(move |workspace_id, path| {
    ///     let _ = app_handle.emit(
    ///         "workspace-file-changed",
    ///         WorkspaceFileChangedPayload {
    ///             workspace_id: workspace_id.to_string(),
    ///             path: path.to_string(),
    ///         },
    ///     );
    /// }))
    /// ```
    pub fn new(on_change: OnChange) -> notify::Result<Self> {
        let state = Arc::new(Mutex::new(WatcherState {
            subscribers: HashMap::new(),
            key_paths: HashMap::new(),
            workspace_keys: HashMap::new(),
            roots: HashMap::new(),
            on_change,
        }));

        let state_for_handler = Arc::clone(&state);
        let (moved, moves) = std::sync::mpsc::channel();
        let handler = move |res: notify::Result<notify::Event>| {
            // Transient backend errors: don't log spam. Events that were
            // lost come as one that asks to look again.
            if let Ok(event) = res {
                on_event(&state_for_handler, &moved, &event);
            }
        };

        // The poll-interval only applies to the polling-fallback
        // watcher; on macOS / Linux / Windows, RecommendedWatcher uses
        // FSEvents / inotify / RDCW respectively and ignores it. Keep
        // it set to a reasonable default for hosts where the fallback
        // does activate (rare — usually exotic filesystems).
        let config = notify::Config::default().with_poll_interval(Duration::from_millis(300));
        let watcher = notify::recommended_watcher(handler).and_then(|mut w| {
            w.configure(config)?;
            Ok(w)
        })?;

        let inner = Arc::new(Inner {
            state,
            watches: Mutex::new(Watches {
                watcher,
                on: HashSet::new(),
            }),
        });
        // The thread that delivers the events can't change the watches. This
        // one sleeps until a folder comes or goes, and ends with the watcher.
        let weak = Arc::downgrade(&inner);
        let follow = move || {
            while let Ok(first) = moves.recv() {
                let Some(inner) = weak.upgrade() else { return };
                let mut gone = Vec::new();
                for moved in std::iter::once(first).chain(moves.try_iter()) {
                    if let Moved::Gone(paths) = moved {
                        gone.extend(paths);
                    }
                }
                // What was written before the watch was there made no event.
                if inner.settle(gone) {
                    inner.all_changed();
                }
            }
        };
        std::thread::Builder::new()
            .name("file-watches".into())
            .spawn(follow)
            .map_err(notify::Error::io)?;
        Ok(Self { inner })
    }

    /// Replace the watch set for `workspace_id` with the given relative
    /// paths, resolved against `worktree_root`. Idempotent — callers can
    /// re-assert the full set on every tab open/close.
    ///
    /// Paths are canonicalized so events from FSEvents (which reports
    /// canonical forms) match the subscriber lookup. A canonicalize
    /// failure (broken symlink, file gone) falls back to the original
    /// path — the subscriber is still tracked, and a future register
    /// pass retries the OS watch install.
    pub fn register(&self, workspace_id: &str, worktree_root: &Path, relative_paths: &[String]) {
        // Build the desired key→path map for this workspace, capturing
        // both the canonical absolute path (for OS watch + event lookup)
        // and the relative path (for callback round-trip to the
        // frontend, which doesn't know our worktree layout).
        let root = canonicalize_or_keep(worktree_root);
        let desired: HashMap<Key, PathBuf> = relative_paths
            .iter()
            .map(|rel| {
                let abs = root.join(rel);
                let canon = canonicalize_or_keep(&abs);
                ((workspace_id.to_string(), rel.clone()), canon)
            })
            .collect();

        {
            let mut state = self.inner.state();
            state.roots.insert(workspace_id.to_string(), root);

            // Compute prior keys for this workspace and figure out
            // which subscribers are gone after this register call.
            let prior_keys = state
                .workspace_keys
                .remove(workspace_id)
                .unwrap_or_default();
            let desired_keys: HashSet<Key> = desired.keys().cloned().collect();
            let stale_keys = prior_keys
                .difference(&desired_keys)
                .cloned()
                .collect::<Vec<_>>();

            // Drop stale subscriber entries.
            for key in stale_keys {
                if let Some(path) = state.key_paths.remove(&key)
                    && let Some(subs) = state.subscribers.get_mut(&path)
                {
                    subs.remove(&key);
                    if subs.is_empty() {
                        state.subscribers.remove(&path);
                    }
                }
            }

            // Add new subscribers; record the workspace's full set. If
            // a key was already registered against a *different*
            // canonical path (e.g. canonicalize fell back to the raw
            // path on the first register because the file didn't exist,
            // and now resolves to its real location through a symlink),
            // we have to drop the key from the old path's subscriber
            // set first — otherwise that entry leaks: subsequent
            // events on the old path still fire the callback, and
            // `unregister_workspace` walks `key_paths` (which only
            // holds the new path) so it can't reach the orphan.
            for (key, path) in &desired {
                if let Some(prior_path) = state.key_paths.get(key).cloned()
                    && prior_path != *path
                    && let Some(subs) = state.subscribers.get_mut(&prior_path)
                {
                    subs.remove(key);
                    if subs.is_empty() {
                        state.subscribers.remove(&prior_path);
                    }
                }
                state
                    .subscribers
                    .entry(path.clone())
                    .or_default()
                    .insert(key.clone());
                state.key_paths.insert(key.clone(), path.clone());
            }
            state
                .workspace_keys
                .insert(workspace_id.to_string(), desired_keys);
        }
        // A folder that is not there yet is tried again with the next call,
        // or when it comes.
        self.inner.settle(Vec::new());
    }

    /// Drop every watch belonging to `workspace_id`. Called on
    /// workspace deletion or when the user navigates away from an
    /// active workspace whose file-viewer tabs we no longer need to
    /// follow.
    pub fn unregister_workspace(&self, workspace_id: &str) {
        {
            let mut state = self.inner.state();
            state.roots.remove(workspace_id);
            let keys = state
                .workspace_keys
                .remove(workspace_id)
                .unwrap_or_default();
            for key in keys {
                if let Some(path) = state.key_paths.remove(&key)
                    && let Some(subs) = state.subscribers.get_mut(&path)
                {
                    subs.remove(&key);
                    if subs.is_empty() {
                        state.subscribers.remove(&path);
                    }
                }
            }
        }
        self.inner.settle(Vec::new());
    }

    #[cfg(test)]
    pub fn watched_path_count(&self) -> usize {
        self.inner.state().subscribers.len()
    }

    #[cfg(test)]
    pub fn registered_key_count(&self) -> usize {
        self.inner.state().key_paths.len()
    }
}

fn is_path_not_found(err: &notify::Error) -> bool {
    use notify::ErrorKind;
    match &err.kind {
        ErrorKind::PathNotFound => true,
        ErrorKind::Io(io) => io.kind() == std::io::ErrorKind::NotFound,
        _ => false,
    }
}

fn canonicalize_or_keep(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// True for event kinds that imply file content may have changed.
/// Filters out access-only events (reads, opens, attribute changes
/// without data) — those would force redundant reads. The set mirrors
/// [`crate::env_provider::watcher`]'s filter to keep behavior
/// consistent across the two watchers.
fn is_interesting(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Create(_)
            | EventKind::Modify(ModifyKind::Data(_))
            | EventKind::Modify(ModifyKind::Name(_))
            | EventKind::Modify(ModifyKind::Any)
            | EventKind::Remove(RemoveKind::File)
            | EventKind::Remove(RemoveKind::Folder)
            | EventKind::Remove(RemoveKind::Any)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    fn wait_for(timeout: Duration, predicate: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if predicate() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        predicate()
    }

    #[test]
    fn register_then_modify_fires_callback() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("foo.ts");
        std::fs::write(&file, "old").unwrap();

        let hits: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let hits_cb = Arc::clone(&hits);
        let watcher = FileWatcher::new(Arc::new(move |ws, p| {
            hits_cb
                .lock()
                .unwrap()
                .push((ws.to_string(), p.to_string()));
        }))
        .unwrap();

        watcher.register("ws-1", tmp.path(), &["foo.ts".to_string()]);

        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(&file, "new").unwrap();

        assert!(
            wait_for(Duration::from_secs(3), || !hits.lock().unwrap().is_empty()),
            "callback did not fire within 3s"
        );
        let observed = hits.lock().unwrap().clone();
        assert!(
            observed.iter().any(|(ws, p)| ws == "ws-1" && p == "foo.ts"),
            "expected (ws-1, foo.ts) hit in {observed:?}"
        );
    }

    /// `git checkout`, an agent's edit and a rename across files put a new file
    /// in the place of the old one.
    #[test]
    fn a_file_that_was_replaced_is_still_watched() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("foo.ts");
        std::fs::write(&file, "one").unwrap();
        let hits = Arc::new(Mutex::new(Vec::new()));
        let hits_cb = Arc::clone(&hits);
        let watcher = FileWatcher::new(Arc::new(move |_, p| {
            hits_cb.lock().unwrap().push(p.to_string());
        }))
        .unwrap();
        watcher.register("ws-1", tmp.path(), &["foo.ts".to_string()]);
        std::thread::sleep(Duration::from_millis(50));
        for round in 0..3 {
            hits.lock().unwrap().clear();
            match round {
                // Another file in the folder is nobody's business.
                0 => {
                    std::fs::write(tmp.path().join("new"), "two").unwrap();
                    std::thread::sleep(Duration::from_millis(300));
                    assert!(hits.lock().unwrap().is_empty());
                    std::fs::rename(tmp.path().join("new"), &file).unwrap();
                }
                1 => {
                    std::fs::remove_file(&file).unwrap();
                    std::fs::write(&file, "three").unwrap();
                }
                _ => std::fs::write(&file, "four").unwrap(),
            }
            let heard = || !hits.lock().unwrap().is_empty();
            assert!(wait_for(Duration::from_secs(3), heard), "round {round}");
            assert!(hits.lock().unwrap().iter().all(|p| p == "foo.ts"));
            // Events of this round don't count for the next.
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    type Hits = Arc<Mutex<Vec<String>>>;

    fn watcher() -> (FileWatcher, Hits) {
        let hits = Hits::default();
        let heard = hits.clone();
        let on = move |_: &str, p: &str| heard.lock().unwrap().push(p.to_string());
        (FileWatcher::new(Arc::new(on)).unwrap(), hits)
    }

    /// Another branch without the folder is checked out, and the first one
    /// again.
    #[test]
    fn a_folder_that_comes_back_is_watched_again() {
        for how in ["remove", "rename"] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let (top, dir) = (root.join("src"), root.join("src/deep"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("a"), "1").unwrap();
            let (watcher, hits) = watcher();
            watcher.register("w", &root, &["src/deep/a".to_string()]);
            std::thread::sleep(Duration::from_millis(100));
            let on = |dir: &Path| {
                let on = watcher.inner.watches.lock().unwrap().on.clone();
                let expected: HashSet<PathBuf> =
                    watched_for((dir.to_path_buf(), Some(root.clone())))
                        .into_iter()
                        .collect();
                on == expected
            };
            assert!(on(&dir));
            for _ in 0..2 {
                if how == "remove" {
                    std::fs::remove_dir_all(&top).unwrap();
                    assert!(wait_for(Duration::from_secs(3), || on(&root)));
                } else {
                    // Only the folder itself is told that it moved.
                    std::fs::rename(&dir, root.join("old")).unwrap();
                    assert!(wait_for(Duration::from_secs(3), || on(&top)));
                    std::fs::remove_dir_all(root.join("old")).unwrap();
                }
                std::thread::sleep(Duration::from_millis(100));
                hits.lock().unwrap().clear();
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("a"), "2").unwrap();
                let heard = || !hits.lock().unwrap().is_empty();
                assert!(wait_for(Duration::from_secs(3), heard), "{how}: back");
                assert!(wait_for(Duration::from_secs(3), || on(&dir)));
                std::thread::sleep(Duration::from_millis(100));
                hits.lock().unwrap().clear();
                std::fs::write(dir.join("a"), "3").unwrap();
                assert!(wait_for(Duration::from_secs(3), heard), "{how}: later");
            }
        }
    }

    #[test]
    fn events_that_were_lost_can_be_about_every_file() {
        let tmp = tempfile::tempdir().unwrap();
        let (watcher, hits) = watcher();
        let paths = ["a".to_string(), "b".to_string()];
        watcher.register("w", tmp.path(), &paths);
        let (moved, moves) = std::sync::mpsc::channel();
        let lost = notify::Event::new(EventKind::Other);
        on_event(&watcher.inner.state, &moved, &lost);
        assert!(hits.lock().unwrap().is_empty());
        let lost = lost.set_flag(notify::event::Flag::Rescan);
        on_event(&watcher.inner.state, &moved, &lost);
        let mut heard = hits.lock().unwrap().clone();
        heard.sort_unstable();
        assert_eq!(heard, paths);
        assert!(moves.try_recv().is_ok(), "a folder could be new");
    }

    #[test]
    fn re_register_drops_stale_paths() {
        // The frontend re-asserts the full open-tab list on every
        // open/close. Closing one tab should stop firing for that
        // path even though the workspace still has other tabs open.
        let tmp = tempfile::tempdir().unwrap();
        let kept = tmp.path().join("kept.ts");
        let dropped = tmp.path().join("dropped.ts");
        std::fs::write(&kept, "x").unwrap();
        std::fs::write(&dropped, "x").unwrap();

        let hits: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
        let hits_cb = Arc::clone(&hits);
        let watcher = FileWatcher::new(Arc::new(move |_, p| {
            hits_cb.lock().unwrap().insert(p.to_string());
        }))
        .unwrap();

        watcher.register(
            "ws-1",
            tmp.path(),
            &["kept.ts".to_string(), "dropped.ts".to_string()],
        );
        assert_eq!(watcher.watched_path_count(), 2);

        // User closes the dropped.ts tab → frontend re-registers with
        // just kept.ts. The watcher should release dropped.ts.
        watcher.register("ws-1", tmp.path(), &["kept.ts".to_string()]);
        assert_eq!(watcher.watched_path_count(), 1);
        assert_eq!(watcher.registered_key_count(), 1);

        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(&dropped, "should-not-fire").unwrap();
        std::fs::write(&kept, "should-fire").unwrap();

        assert!(wait_for(Duration::from_secs(3), || hits
            .lock()
            .unwrap()
            .contains("kept.ts")));
        assert!(
            !hits.lock().unwrap().contains("dropped.ts"),
            "dropped path should not have fired"
        );
    }

    #[test]
    fn two_workspaces_share_path_dedupe() {
        // Two workspaces in the same git checkout layout (worktrees
        // pointing to overlapping files) should each get notified on a
        // single write and share the underlying OS watch.
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("shared.ts");
        std::fs::write(&file, "x").unwrap();

        let hits: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
        let hits_cb = Arc::clone(&hits);
        let watcher = FileWatcher::new(Arc::new(move |ws, _| {
            hits_cb.lock().unwrap().insert(ws.to_string());
        }))
        .unwrap();

        watcher.register("ws-1", tmp.path(), &["shared.ts".to_string()]);
        watcher.register("ws-2", tmp.path(), &["shared.ts".to_string()]);

        // One OS-level watch, two subscribers.
        assert_eq!(watcher.watched_path_count(), 1);
        assert_eq!(watcher.registered_key_count(), 2);

        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(&file, "y").unwrap();

        assert!(wait_for(Duration::from_secs(3), || {
            let h = hits.lock().unwrap();
            h.contains("ws-1") && h.contains("ws-2")
        }));
    }

    #[test]
    fn unregister_workspace_stops_callbacks() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("foo.ts");
        std::fs::write(&file, "x").unwrap();

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = Arc::clone(&hits);
        let watcher = FileWatcher::new(Arc::new(move |_, _| {
            hits_cb.fetch_add(1, Ordering::SeqCst);
        }))
        .unwrap();

        watcher.register("ws-1", tmp.path(), &["foo.ts".to_string()]);
        watcher.unregister_workspace("ws-1");

        assert_eq!(watcher.watched_path_count(), 0);
        assert_eq!(watcher.registered_key_count(), 0);

        std::fs::write(&file, "y").unwrap();
        // Generous slack — must NOT fire after unregister.
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn missing_path_does_not_crash_register() {
        let tmp = tempfile::tempdir().unwrap();
        let watcher = FileWatcher::new(Arc::new(|_, _| {})).unwrap();

        // Path doesn't exist on disk yet; register must not panic and
        // should still record the subscriber so a later create+register
        // can install the watch.
        watcher.register("ws-1", tmp.path(), &["never-created.ts".to_string()]);
        assert_eq!(watcher.registered_key_count(), 1);
    }

    #[test]
    fn re_register_after_canonical_path_shifts_drops_old_subscriber() {
        // Regression for the Copilot finding on `register`: when the
        // first registration happens before the file exists, the
        // canonical fallback is the raw worktree-relative path.
        // Creating the file later (via a real or simulated symlink
        // shift) causes `canonicalize` to resolve to a different
        // absolute path on re-register. Without the prior-path cleanup,
        // the old fallback path stays in `subscribers` and the
        // workspace-wide `unregister_workspace` walk can't find it.
        let tmp = tempfile::tempdir().unwrap();
        let real_dir = tmp.path().join("real");
        std::fs::create_dir(&real_dir).unwrap();
        let real_file = real_dir.join("foo.ts");
        std::fs::write(&real_file, "x").unwrap();

        // Register against a relative path that doesn't exist yet —
        // canonicalize_or_keep falls back to the raw worktree-join.
        let watcher = FileWatcher::new(Arc::new(|_, _| {})).unwrap();
        watcher.register("ws-1", tmp.path(), &["foo.ts".to_string()]);
        assert_eq!(watcher.watched_path_count(), 1);

        // Now make the relative path resolve to a different canonical
        // path: place a symlink at `tmp/foo.ts` → `real/foo.ts`. On
        // re-register, the canonical path shifts. The old path entry
        // must be released so unregister can see it.
        #[cfg(unix)]
        {
            let symlink = tmp.path().join("foo.ts");
            std::os::unix::fs::symlink(&real_file, &symlink).unwrap();
            watcher.register("ws-1", tmp.path(), &["foo.ts".to_string()]);

            // Still exactly one subscriber path — the old fallback
            // entry was released, the new canonical entry took its
            // place. Without the fix this would be 2.
            assert_eq!(
                watcher.watched_path_count(),
                1,
                "expected the prior canonical path to be released",
            );

            // unregister_workspace must clear the live subscriber. If
            // the leak were present, the orphan would survive.
            watcher.unregister_workspace("ws-1");
            assert_eq!(watcher.watched_path_count(), 0);
            assert_eq!(watcher.registered_key_count(), 0);
        }
    }
}
