//! What only the window knows and would lose, reported by it and kept in
//! memory: the workspaces with a queued message, and whether an editor has
//! unsaved changes.
//!
//! A new page starts with none of it, so what an old page reported is forgotten
//! when a new one is loaded ([`WindowWork::page_loads`]).

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::state::AppState;

/// How long a workspace still counts after its last message left the queue: it
/// is on its way from there to its agent, and seen in neither place.
const ON_ITS_WAY: Duration = Duration::from_secs(30);

/// Everything the window has, each time any of it changes.
#[derive(Debug, Default, Deserialize)]
pub struct Report {
    /// Workspaces with a message that waits to be sent.
    queued_workspaces: HashSet<String>,
    /// An editor has changes that are nowhere else.
    unsaved_changes: bool,
}

#[derive(Default)]
struct Known {
    report: Report,
    /// When a workspace was last reported with a message.
    left_queue: HashMap<String, Instant>,
}

#[derive(Default)]
pub struct WindowWork(Mutex<Known>);

impl WindowWork {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn report(&self, report: Report, now: Instant) {
        let mut known = self.known();
        let before = std::mem::replace(&mut known.report, report);
        known
            .left_queue
            .retain(|_, left| now.duration_since(*left) < ON_ITS_WAY);
        for workspace in before.queued_workspaces {
            if !known.report.queued_workspaces.contains(&workspace) {
                known.left_queue.insert(workspace, now);
            }
        }
    }

    /// A new page replaces the one that reported.
    pub fn page_loads(&self) {
        self.known().report = Report::default();
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.known().report.unsaved_changes
    }

    pub fn has_queued_message(&self, workspace_id: &str, now: Instant) -> bool {
        let known = self.known();
        known.report.queued_workspaces.contains(workspace_id)
            || known
                .left_queue
                .get(workspace_id)
                .is_some_and(|left| now.duration_since(*left) < ON_ITS_WAY)
    }
}

/// Not async, so that reports are taken in the order they were made.
#[tauri::command]
pub fn report_window_work(report: Report, state: tauri::State<'_, AppState>) {
    state.window_work.report(report, Instant::now());
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn queued(workspaces: &[&str]) -> Report {
        Report {
            queued_workspaces: workspaces.iter().map(|w| w.to_string()).collect(),
            unsaved_changes: false,
        }
    }

    pub(crate) fn unsaved() -> Report {
        Report {
            unsaved_changes: true,
            ..Report::default()
        }
    }

    #[test]
    fn a_queued_message_counts_until_its_agent_can_have_it() {
        let work = WindowWork::default();
        let start = Instant::now();
        assert!(!work.has_queued_message("w", start));
        work.report(queued(&["w"]), start);
        // For as long as it waits.
        assert!(work.has_queued_message("w", start + ON_ITS_WAY * 100));
        assert!(!work.has_queued_message("other", start));
        let left = start + ON_ITS_WAY * 100;
        work.report(queued(&["other"]), left);
        work.report(queued(&[]), left);
        assert!(work.has_queued_message("w", left + ON_ITS_WAY / 2));
        assert!(work.has_queued_message("other", left + ON_ITS_WAY / 2));
        assert!(!work.has_queued_message("w", left + ON_ITS_WAY));
    }

    #[test]
    fn a_new_page_has_nothing_yet() {
        let work = WindowWork::default();
        work.report(queued(&["w"]), Instant::now());
        work.page_loads();
        assert!(!work.has_queued_message("w", Instant::now()));
        work.report(unsaved(), Instant::now());
        assert!(work.has_unsaved_changes());
        work.page_loads();
        assert!(!work.has_unsaved_changes());
        // The main window's pages say so, before their scripts run.
        let main = include_str!("main.rs");
        let load = &main[main.find(".on_page_load(").unwrap()..];
        let load = &load[..load.find(".page_loads()").unwrap()];
        assert!(load.contains("PageLoadEvent::Started") && load.len() < 400);
    }
}
