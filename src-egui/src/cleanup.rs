//! Selection, sizing and progress for BulkCleanupArchivedModal.
//! Keep a snapshot for progress rows after the sidebar removes them.

mod dialog;
pub use dialog::show;

use crate::backend::{
    Command, ToastKind,
    cleanup::{Outcome, Report, Request, Update},
};
use crate::i18n::{t, tf};
use crate::state::AppState;
use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

fn next_token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn tr(key: &'static str) -> &'static str {
    t("modals", key)
}

fn timestamp(s: &str) -> Option<i64> {
    if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) {
        return s.parse().ok();
    }
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| d.timestamp())
        .ok()
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(&s.replace('T', " "), "%Y-%m-%d %H:%M:%S%.f")
                .ok()
                .map(|d| d.and_utc().timestamp())
        })
}

struct Row {
    id: String,
    repo: String,
    name: String,
    branch: String,
    created: Option<i64>,
    pending: bool,
}

struct Run {
    token: u64,
    cancel: Arc<AtomicBool>,
    progress: HashMap<String, Outcome>,
}

#[derive(Default)]
pub struct State {
    repo: Option<String>,
    now: i64,
    days: i64,
    rows: Vec<Row>,
    selected: HashSet<String>,
    scan_token: u64,
    sizes: Option<HashMap<String, u64>>,
    estimate_token: u64,
    estimate: Option<u64>,
    requested: Vec<String>,
    errors: HashMap<String, String>,
    run: Option<Run>,
    body_height: f32,
}

pub fn open(s: &mut AppState, repo: Option<String>) {
    if s.cleanup.is_some() {
        return;
    }
    let mut modal = State {
        repo,
        now: chrono::Utc::now().timestamp(),
        ..Default::default()
    };
    modal.reload(s);
    s.cleanup = Some(Box::new(modal));
}

impl State {
    fn reload(&mut self, s: &mut AppState) {
        self.rows.clear();
        let mut by_repo = HashMap::new();
        for (index, repo) in s.repos.iter().enumerate() {
            if self.repo.as_ref().is_none_or(|r| r == &repo.id) {
                by_repo.insert(&repo.id, index);
            }
        }
        for w in s
            .archived_workspaces()
            .filter(|w| by_repo.contains_key(&w.repository_id))
        {
            self.rows.push(Row {
                id: w.id.clone(),
                repo: w.repository_id.clone(),
                name: w.name.clone(),
                branch: w.branch_name.clone(),
                created: timestamp(&w.created_at),
                pending: s.ws_ops.in_flight(&w.id),
            });
        }
        self.rows
            .sort_by_key(|r| (by_repo[&r.repo], std::cmp::Reverse(r.created)));
        self.scan_token = next_token();
        self.sizes = None;
        self.requested.clear();
        self.estimate = None;
        let ids = self.rows.iter().map(|r| r.id.clone()).collect();
        s.send(Command::Cleanup(Request::Scan {
            token: self.scan_token,
            ids,
        }));
    }

    fn visible(&self, row: &Row) -> bool {
        self.days == 0
            || row
                .created
                .is_some_and(|c| c < self.now - self.days * 86_400)
    }

    fn eligible(&self, row: &Row) -> bool {
        !row.pending
            && self
                .sizes
                .as_ref()
                .is_some_and(|sizes| sizes.contains_key(&row.id))
    }

    fn selection(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter(|r| self.visible(r) && self.eligible(r) && self.selected.contains(&r.id))
            .map(|r| r.id.clone())
            .collect()
    }

    fn refresh(&mut self, s: &mut AppState) {
        if self.run.is_some() {
            return;
        }
        let archived: HashSet<_> = s
            .archived_workspaces()
            .filter(|w| {
                self.repo
                    .as_ref()
                    .is_none_or(|scope| scope == &w.repository_id)
                    && s.repo(&w.repository_id).is_some()
            })
            .map(|w| &w.id)
            .collect();
        if self.rows.len() != archived.len()
            || self
                .rows
                .iter()
                .any(|r| !archived.contains(&r.id) || r.pending != s.ws_ops.in_flight(&r.id))
        {
            self.reload(s);
        }
        let ids = self.selection();
        if self.requested != ids {
            self.estimate = None;
            self.estimate_token = next_token();
            self.requested = ids.clone();
            if !ids.is_empty() {
                s.send(Command::Cleanup(Request::Estimate {
                    token: self.estimate_token,
                    ids,
                }));
            }
        }
    }

    fn start(&mut self, s: &mut AppState) {
        if self.run.is_some() {
            return;
        }
        let ids = self.selection();
        if ids.is_empty() {
            return;
        }
        let token = next_token();
        let cancel = Arc::new(AtomicBool::new(false));
        self.run = Some(Run {
            token,
            cancel: cancel.clone(),
            progress: HashMap::new(),
        });
        self.errors.clear();
        let selected: HashSet<_> = ids.iter().collect();
        self.rows.retain(|r| selected.contains(&r.id));
        s.send(Command::Cleanup(Request::Delete { token, ids, cancel }));
    }
    fn cancel(&self) {
        if let Some(r) = &self.run {
            r.cancel.store(true, Ordering::Relaxed);
        }
    }
}

fn complete(s: &mut AppState, report: &Report) {
    let success = report.deleted.len();
    let failed = report.failed.len();
    let skipped = report.cancelled.len();
    let (kind, key) = match (failed, skipped) {
        (0, 0) if success == 1 => (ToastKind::Success, "bulk_cleanup_success_singular"),
        (0, 0) => (ToastKind::Success, "bulk_cleanup_success_plural"),
        (0, _) => (ToastKind::Info, "bulk_cleanup_cancelled_toast"),
        (_, 0) => (ToastKind::Error, "bulk_cleanup_partial"),
        _ => (ToastKind::Error, "bulk_cleanup_partial_with_cancelled"),
    };
    s.toasts.push(
        kind,
        tf(
            "modals",
            key,
            &[
                ("count", &success),
                ("succeeded", &success),
                ("failed", &failed),
                ("cancelled", &skipped),
            ],
        ),
    );
    if success > 0 && s.settings_ui.workspace.storage.stats.is_some() {
        crate::views::settings::sections::workspace::storage::rescan(s);
    }
}

pub fn apply(s: &mut AppState, update: Update) {
    let Some(mut m) = s.cleanup.take() else {
        if let Update::Finished(_, Ok(result)) = update {
            complete(s, &result);
        }
        return;
    };
    match update {
        Update::Scan(token, result) if m.scan_token == token => match result {
            Ok(sizes) => m.sizes = Some(sizes),
            Err(error) => {
                s.toasts.push(
                    ToastKind::Error,
                    tf("modals", "bulk_cleanup_failed", &[("error", &error)]),
                );
                return;
            }
        },
        Update::Estimate(token, result) if token == m.estimate_token => m.estimate = result.ok(),
        Update::Progress(token, id, status) => {
            if let Some(run) = m.run.as_mut().filter(|r| r.token == token) {
                run.progress.insert(id, status);
            }
        }
        Update::Finished(token, result) => {
            let active = m.run.as_ref().is_some_and(|r| r.token == token);
            if active {
                m.run = None;
            }
            match result {
                Ok(report) => {
                    complete(s, &report);
                    if active {
                        if report.failed.is_empty() {
                            return;
                        }
                        m.errors = report.failed.into_iter().map(|f| (f.id, f.error)).collect();
                        m.selected = m.errors.keys().cloned().collect();
                        m.reload(s);
                    }
                }
                Err(error) => {
                    s.toasts.push(
                        ToastKind::Error,
                        tf("modals", "bulk_cleanup_failed", &[("error", &error)]),
                    );
                    if active {
                        m.reload(s);
                    }
                }
            }
        }
        _ => {}
    }
    s.cleanup = Some(m);
}

#[cfg(test)]
mod tests;
