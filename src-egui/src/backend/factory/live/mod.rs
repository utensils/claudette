//! The live Software Factory orchestrator: starting factories, spawning
//! worker, fix and reviewer runs, review loops, the lead's wakes, stall
//! nudges, the factory MCP tools and the `factory_*` IPC methods.
//!
//! Every
//! sequence here is written against two seams, `host::FactoryHost` (runs,
//! sessions, sends) and `manage::FactoryHost` (factory creation and
//! lifecycle); the modules here keep those seams and their tests,
//! and [`egui_host`] implements both over the egui [`Worker`]: core ops with
//! the shell's hooks for workspaces, `backend::turn` for sends, the agent
//! runtime for liveness and prompts. Policy stays in `claudette::factory`.
//!
//! `AppHandle` is the worker here.

pub(crate) mod agent_calls;
pub(crate) mod agent_tools;
mod done_workers;
pub(crate) mod egui_host;
pub(crate) mod host;
pub(crate) mod insights;
pub(crate) mod ipc;
mod lead_ceiling;
pub(crate) mod lead_ops;
pub(crate) mod manage;
pub(crate) mod notifications;
pub(crate) mod orchestrator;
mod prompt_escalation;
pub(crate) mod proposals;
pub(crate) mod recipes;
pub(crate) mod review;
pub(crate) mod review_loop;
mod run_identity;
pub(crate) mod stall;
pub(crate) mod start;
pub(crate) mod state_machine;
pub(crate) mod subagent_prompts;
pub(crate) mod supervisor;
pub(crate) mod task_restart;
pub(crate) mod wake;

use std::future::Future;
use std::path::PathBuf;
use std::sync::OnceLock;

use crate::backend::Worker;

/// The app handle the factory entry points take: the egui worker.
pub(crate) type AppHandle = Worker;

/// The app state the factory code reads.
pub(crate) struct AppState {
    pub db_path: PathBuf,
}

impl AppState {
    pub fn of(app: &AppHandle) -> Self {
        Self {
            db_path: app.db_path.clone(),
        }
    }
}

/// The factory's newest events, or with `task_id` that task's newest.
#[cfg(test)]
fn list_factory_events_in(
    db: &claudette::db::Database,
    factory_id: &str,
    task_id: Option<&str>,
) -> Result<Vec<claudette::model::FactoryEvent>, String> {
    match task_id {
        Some(task) => manage::list_factory_task_events_page_in(
            db,
            factory_id,
            task,
            None,
            Some(manage::EVENTS_PAGE_MAX),
        )
        .map_err(|e| e.to_string()),
        None => db
            .list_factory_events(factory_id)
            .map_err(|e| e.to_string()),
    }
}

static RUNTIME: OnceLock<tokio::runtime::Handle> = OnceLock::new();
static DB_PATH: OnceLock<PathBuf> = OnceLock::new();

/// The database the running orchestrator drives (`None` before it starts).
pub(crate) fn db_path() -> Option<PathBuf> {
    DB_PATH.get().cloned()
}

/// Remember the worker runtime, so [`spawn`] works from plain threads (the
/// UI thread, a blocking IPC handler).
pub(crate) fn set_runtime(handle: tokio::runtime::Handle) {
    let _ = RUNTIME.set(handle);
}

/// Spawn on the current runtime, else on the
/// worker's. Dropped (and logged) only before the backend started.
pub(crate) fn spawn<F>(fut: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    spawn_boxed(Box::pin(fut));
}

/// One non-generic spawn for every orchestrator task, so each caller does not
/// get its own copy of tokio's task machinery.
fn spawn_boxed(fut: crate::backend::BoxTask) {
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        h.spawn(fut);
    } else if let Some(h) = RUNTIME.get() {
        h.spawn(fut);
    } else {
        tracing::warn!(target: "claudette::factory", "no runtime yet; factory task dropped");
    }
}

/// Start the orchestrator for the life of the backend: load the factory
/// membership, settle what a previous run left behind, and tick.
pub(crate) fn start(w: &Worker) {
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        set_runtime(h);
    }
    let _ = DB_PATH.set(w.db_path.clone());
    // Never supervise factories against another live instance's database
    // (`os::data_lock`), nor under `--no-background`.
    if crate::os::background::enabled() {
        supervisor::start(w);
    } else {
        tracing::info!(target: "claudette::factory", "factory supervisor is off");
    }
}

#[cfg(test)]
#[path = "egui_tests.rs"]
mod egui_tests;
