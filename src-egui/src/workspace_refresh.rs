//! Keep the visible Files or Changes list in sync with external tools.
//! Completed requests wake the UI, so
//! there is no polling loop while a slow worktree is still loading.
use std::time::{Duration, Instant};

use crate::backend::Command;
use crate::state::{AppState, DirNode, RightTab};

pub fn request_files(s: &mut AppState, id: &str, worktree: String) {
    let entry = s.file_lists.entry(id.to_owned()).or_default();
    if entry.pending.is_some() {
        return;
    }
    let started = Instant::now();
    entry.pending = Some(started);
    s.send(Command::LoadFileList {
        workspace_id: id.to_owned(),
        worktree,
        started,
    });
}

pub fn apply_files(
    s: &mut AppState,
    id: &str,
    started: Instant,
    files: Result<crate::backend::listing::Listing, String>,
) {
    // Ignore results after eviction, archive or a new load of the same workspace.
    let Some(list) = s
        .file_lists
        .get_mut(id)
        .filter(|l| l.pending == Some(started))
    else {
        return;
    };
    list.pending = None;
    list.refreshed = Some(Instant::now());
    list.refresh_error = None;
    if let Err(error) = &files
        && matches!(list.files, Some(Ok(_)))
    {
        list.refresh_error = Some(error.clone());
        return;
    }
    if let Ok(new) = &files {
        // Before the lists are replaced: a file can be gone from either.
        let old = list.files.as_ref().and_then(|f| f.as_ref().ok());
        let changed = old.is_some_and(|old| *old != new.paths);
        let old = old.filter(|_| changed).map(|old| &old[..]);
        let git = list.badges.files.keys().chain(new.statuses.keys());
        s.language.on_listing(id, git, old, &new.paths);
    }
    let files = files.map(|listing| {
        if list.badges.files != listing.statuses {
            list.badges = crate::file_tree::Badges::new(listing.statuses);
        }
        listing.paths
    });
    if list.files.as_ref() != Some(&files) {
        list.tree = files
            .as_ref()
            .map(|paths| DirNode::build(paths))
            .unwrap_or_default();
        list.files = Some(files);
    }
}

pub fn poll(ctx: &egui::Context, s: &mut AppState, id: &str) {
    if ctx.input(|i| i.viewport().minimized == Some(true)) {
        return;
    }
    if let Some(wait) = refresh(s, id, Instant::now()) {
        ctx.request_repaint_after(wait);
    }
}

fn refresh(s: &mut AppState, id: &str, now: Instant) -> Option<Duration> {
    let ws = s.workspace(id)?;
    if ws.sleeping {
        return None;
    }
    let worktree = ws.worktree_path.as_ref()?;
    let (last, active_secs) = match s.right_tab {
        RightTab::Files => {
            let files = s.file_lists.get(id)?;
            if files.pending.is_some() {
                return None;
            }
            (files.refreshed?, 5)
        }
        RightTab::Changes => {
            let changes = s.changes.get(id)?;
            if changes.loading || changes.git_busy {
                return None;
            }
            (changes.refreshed?, 3)
        }
        RightTab::Agents => return None,
    };
    let running = s.live.values().any(|turn| turn.workspace_id == id);
    let interval = Duration::from_secs(if running { active_secs } else { 10 });
    let wait = interval.saturating_sub(now.saturating_duration_since(last));
    if !wait.is_zero() {
        return Some(wait);
    }
    if s.right_tab == RightTab::Files {
        request_files(s, id, worktree.clone());
    } else {
        s.refresh_changes(id);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{LiveTurn, tests_support::workspace};

    #[test]
    fn file_poll_deduplicates_and_preserves_the_tree_on_failure() {
        let mut s = AppState::default();
        s.workspaces.push(workspace("w"));
        request_files(&mut s, "w", "/tmp/x".into());
        let first = s.file_lists["w"].pending.unwrap();
        apply_files(
            &mut s,
            "w",
            first,
            Ok(crate::backend::listing::Listing {
                paths: std::sync::Arc::new(crate::file_links::Index::new(vec!["example".into()])),
                ..Default::default()
            }),
        );
        let loaded = s.file_lists["w"].refreshed.unwrap();
        assert_eq!(refresh(&mut s, "w", loaded), Some(Duration::from_secs(10)));
        s.live.insert("cs".into(), LiveTurn::new("w".into()));
        assert_eq!(refresh(&mut s, "w", loaded), Some(Duration::from_secs(5)));
        let later = loaded + Duration::from_secs(11);
        refresh(&mut s, "w", later);
        refresh(&mut s, "w", later);
        assert_eq!(s.outbox.len(), 2);
        let second = s.file_lists["w"].pending.unwrap();
        apply_files(&mut s, "w", second, Err("offline".into()));
        assert_eq!(s.file_lists["w"].tree.files[0].1, "example");
        assert_eq!(s.file_lists["w"].refresh_error.as_deref(), Some("offline"));
        s.file_lists.remove("w");
        apply_files(&mut s, "w", second, Ok(Default::default()));
        assert!(!s.file_lists.contains_key("w"));
    }

    #[test]
    fn changes_poll_only_when_visible_and_ready() {
        let mut s = AppState::default();
        s.workspaces.push(workspace("w"));
        s.live.insert("cs".into(), LiveTurn::new("w".into()));
        let now = Instant::now();
        s.changes.entry("w".into()).or_default().refreshed = Some(now);
        s.right_tab = RightTab::Agents;
        refresh(&mut s, "w", now + Duration::from_secs(30));
        assert!(s.outbox.is_empty());
        s.right_tab = RightTab::Changes;
        assert_eq!(refresh(&mut s, "w", now), Some(Duration::from_secs(3)));
        for _ in 0..2 {
            refresh(&mut s, "w", now + Duration::from_secs(3));
        }
        assert_eq!(s.outbox.len(), 1);
    }
}
