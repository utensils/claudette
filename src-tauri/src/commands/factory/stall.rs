//! Stall detection's app side (T22). The causes and actions are decided in
//! `claudette::factory::stall`; this module only records and flushes:
//!
//! - [`StallMemory::note_activity`]: the chat stream's `TurnObserver`
//!   records each factory session's newest event in memory, with no
//!   database work on the stream path.
//! - [`flush_activity`]: every supervisor tick writes each changed entry to
//!   its unsettled run (`runs::touch_activity`, which never moves back) and
//!   forgets sessions with no unsettled run.
//! - [`watch_silence`]: every tick, after the flush, finds the runs that
//!   are silent now. A run that turns silent gets one `run_silent` note per
//!   silence episode, which wakes the lead with one line; a flip either way
//!   emits `factory-updated`. It also keeps the live sessions the snapshot
//!   reads for steerability ([`status_inputs`]).
//! - [`nudge_run_with`]: the owner's (or the lead's) nudge of a silent run,
//!   steered into its running turn, at most once per silence episode.
//! - Thin commands for the owner: nudge, stop and resume a run.
//!
//! Everything here is in memory and rebuilt on demand after a restart: the
//! first tick re-reads the live sessions, and the episode notes keep a wake
//! line or a nudge from repeating.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use tauri::AppHandle;

use claudette::db::Database;
use claudette::factory::stall::{self, StallContext, StallInputs};
use claudette::factory::{FactoryError, runs, waiting_sends};
use claudette::model::{FactoryRun, FactoryStatus, RoleKind, RunStatus};

use super::host::{Host, SessionLiveness, TauriHost};
use super::manage::{CmdResult, CommandError};
use super::orchestrator::{
    self, OrchResult, OrchestratorError, ResumeRunInput, SpawnedRun, codes, db_ok, open,
};
use super::wake;

/// A turn records its session's activity at most this often.
pub(crate) const ACTIVITY_EVERY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy)]
struct Noted {
    at: DateTime<Utc>,
    flushed: bool,
}

/// Stall detection's in-memory state, in `FactoryRuntime::stall`.
#[derive(Default)]
pub(crate) struct StallMemory {
    /// The newest stream event per factory session.
    activity: Mutex<HashMap<String, Noted>>,
    /// Runs seen silent at the last tick, with their factory.
    silent: Mutex<HashMap<String, String>>,
    /// The live sessions as of the last tick.
    live: Mutex<HashMap<String, SessionLiveness>>,
    /// Tests set the time nudges are judged at.
    #[cfg(test)]
    pub clock: Mutex<Option<DateTime<Utc>>>,
}

impl StallMemory {
    /// Record that `chat_session_id` produced output at `at`.
    pub fn note_activity(&self, chat_session_id: &str, at: DateTime<Utc>) {
        let mut map = self.activity.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map
            .entry(chat_session_id.to_string())
            .or_insert(Noted { at, flushed: false });
        if at > entry.at {
            *entry = Noted { at, flushed: false };
        }
    }

    fn unflushed(&self) -> Vec<(String, DateTime<Utc>)> {
        self.activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, n)| !n.flushed)
            .map(|(s, n)| (s.clone(), n.at))
            .collect()
    }

    /// Mark `session` flushed, unless newer activity arrived meanwhile.
    fn flushed(&self, session: &str, at: DateTime<Utc>) {
        if let Some(n) = self
            .activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(session)
            && n.at == at
        {
            n.flushed = true;
        }
    }

    /// The time a nudge is judged at: now (or a test's clock).
    fn now(&self) -> DateTime<Utc> {
        #[cfg(test)]
        if let Some(t) = *self.clock.lock().unwrap_or_else(|e| e.into_inner()) {
            return t;
        }
        Utc::now()
    }

    /// Drop flushed entries for sessions with no unsettled run: their run
    /// settled after its last flush. Unflushed entries wait for the flush.
    fn retain_sessions(&self, keep: &HashSet<String>) {
        self.activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|s, n| !n.flushed || keep.contains(s));
    }

    fn forget(&self, session: &str) {
        self.activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session);
    }

    pub(super) fn set_live(&self, live: HashMap<String, SessionLiveness>) {
        *self.live.lock().unwrap_or_else(|e| e.into_inner()) = live;
    }

    /// The snapshot's inputs: `threshold`, the live sessions as of the
    /// last tick, and each factory session's newest observed activity in
    /// memory (even before the supervisor flushes it to SQLite).
    pub fn inputs(&self, threshold: i64) -> StallInputs {
        let (steerable_sessions, busy_sessions, background_sessions) = {
            let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            let pick = |f: fn(&SessionLiveness) -> bool| {
                live.iter()
                    .filter(|(_, l)| f(l))
                    .map(|(s, _)| s.clone())
                    .collect::<HashSet<_>>()
            };
            (
                pick(|l| l.steerable),
                pick(|l| l.busy),
                pick(|l| l.background),
            )
        };
        let session_activity = self
            .activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(s, n)| (s.clone(), n.at))
            .collect();
        StallInputs {
            silence_threshold_seconds: threshold,
            steerable_sessions,
            busy_sessions,
            background_sessions,
            session_activity,
            ..Default::default()
        }
    }

    /// [`Self::inputs`] with what the database adds: the threshold and the
    /// runs whose prompt waits or is being sent: until it is there, their
    /// silence means nothing.
    pub fn inputs_from(&self, db: &Database) -> Result<StallInputs, FactoryError> {
        Ok(StallInputs {
            waiting_runs: waiting_sends::waiting_or_sending_runs(db)?,
            ..self.inputs(stall::silence_threshold(db)?)
        })
    }

    /// Replace the silent set; return the factories with a run that turned
    /// silent or stopped being silent.
    fn replace_silent(&self, now: HashMap<String, String>) -> HashSet<String> {
        let mut silent = self.silent.lock().unwrap_or_else(|e| e.into_inner());
        let mut flipped = HashSet::new();
        for (run, factory) in now.iter().chain(silent.iter()) {
            if now.contains_key(run) != silent.contains_key(run) {
                flipped.insert(factory.clone());
            }
        }
        *silent = now;
        flipped
    }
}

/// The snapshot's [`StallInputs`] for every entry point (the app, the CLI,
/// a paired client and the lead's `factory_status` all read the snapshot
/// through `manage::get_factory_status_in`).
pub(crate) fn status_inputs(db: &Database) -> Result<StallInputs, FactoryError> {
    super::host::app_runtime().stall.inputs_from(db)
}

/// Write each session's unflushed activity to its unsettled run, and
/// forget sessions that have none.
pub(crate) fn flush_activity(host: &Host) -> OrchResult<()> {
    flush_where(host, |_| true)
}

/// [`flush_activity`] for the entries whose session `pick` accepts.
fn flush_where(host: &Host, pick: impl Fn(&str) -> bool) -> OrchResult<()> {
    let memory = &host.runtime().stall;
    let mut entries = memory.unflushed();
    entries.retain(|(s, _)| pick(s));
    if entries.is_empty() {
        return Ok(());
    }
    let db = open(host)?;
    for (session, at) in entries {
        match runs::run_for_session(&db, &session)? {
            Some(run) if is_unsettled(&run) => {
                runs::touch_activity(&db, &run.id, at)?;
                memory.flushed(&session, at);
            }
            _ => memory.forget(&session),
        }
    }
    Ok(())
}

fn is_unsettled(run: &FactoryRun) -> bool {
    matches!(
        run.status,
        RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
    )
}

/// Find the runs that are silent now (refreshing the live sessions the
/// snapshot reads), note each new silence once per episode for the lead's
/// wake, and announce every flip.
pub(crate) async fn watch_silence(host: &Host, now: DateTime<Utc>) -> OrchResult<()> {
    let live = host.live_sessions().await;
    let memory = &host.runtime().stall;
    memory.set_live(live);
    // Right before judging, so activity noted since the tick began counts.
    flush_activity(host)?;
    let mut silent_now = HashMap::new();
    let mut wake_for = HashSet::new();
    let mut unsettled_sessions = HashSet::new();
    {
        let db = open(host)?;
        let inputs = memory.inputs_from(&db)?;
        for factory in db_ok(db.list_factories())? {
            // Only an open factory has unsettled runs.
            if !matches!(
                factory.status,
                FactoryStatus::Active | FactoryStatus::Paused
            ) {
                continue;
            }
            let ctx = StallContext {
                factory_status: factory.status,
                inputs: &inputs,
                now,
            };
            for run in runs::list_runs(&db, &factory.id)? {
                if is_unsettled(&run)
                    && let Some(s) = &run.chat_session_id
                {
                    unsettled_sessions.insert(s.clone());
                }
                // Only an active factory's runs can be silent.
                let Some(seconds) = stall::silence(&run, &ctx) else {
                    continue;
                };
                silent_now.insert(run.id.clone(), factory.id.clone());
                // The lead is not woken about itself.
                if run.role_kind != RoleKind::Lead
                    && stall::note_run_silent(&db, &run, seconds)?.is_some()
                {
                    wake_for.insert(factory.id.clone());
                }
            }
        }
    }
    memory.retain_sessions(&unsettled_sessions);
    for factory_id in memory.replace_silent(silent_now) {
        host.emit_factory_updated(&factory_id);
    }
    for factory_id in wake_for {
        wake::enqueue_with(host, &factory_id);
    }
    Ok(())
}

// ----- remedies -----

/// What a nudge did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NudgeResult {
    pub run_id: String,
    /// `false` when this silence episode was nudged already: nothing sent.
    pub sent: bool,
}

/// Steer a short check-in into a silent run's turn, at most once per
/// silence episode. Under the session's send lock: re-read the run, check
/// the session can be steered (refused with `run_not_steerable`), flush the
/// session's latest activity, then claim the episode, which refuses a run
/// that is not silent (`run_not_silent`: recent output, a background task
/// still running, or a factory that is not active). Neither refusal spends
/// the episode's nudge. A steer that fails after the claim has spent it;
/// the error says so and the run's session can still be opened.
pub(crate) async fn nudge_run_with(host: &Host, run_id: &str) -> OrchResult<NudgeResult> {
    let session = runs::get_run(&open(host)?, run_id)?
        .chat_session_id
        .ok_or_else(|| not_steerable(run_id, "it has no session yet"))?;
    let lock = host.runtime().send_lock(&session);
    let _sending = lock.lock().await;
    let run = runs::get_run(&open(host)?, run_id)?;
    if run.status != RunStatus::Running {
        return Err(FactoryError::IllegalRunStatus {
            run_id: run.id,
            status: run.status,
            action: "nudge",
        }
        .into());
    }
    let memory = &host.runtime().stall;
    let live = host.live_sessions().await;
    let steerable = live.get(&session).is_some_and(|s| s.steerable);
    memory.set_live(live);
    if !steerable {
        return Err(not_steerable(
            run_id,
            "its session has no running turn in a persistent session that can be steered",
        ));
    }
    // The newest output may still be in memory only.
    flush_where(host, |s| s == session)?;
    let now = memory.now();
    let run = {
        let db = open(host)?;
        let inputs = memory.inputs_from(&db)?;
        if stall::claim_nudge(&db, run_id, &inputs, now)?.is_none() {
            return Ok(NudgeResult {
                run_id: run_id.to_string(),
                sent: false,
            });
        }
        runs::get_run(&db, run_id)?
    };
    let silent = stall::silent_seconds(&run, now).unwrap_or(0);
    host.steer_prompt(&session, &stall::nudge_text(run.role_kind, silent))
        .await
        .map_err(|e| {
            OrchestratorError::new(
                codes::SEND_FAILED,
                format!("the nudge was not delivered ({e}); open the run's session instead"),
            )
        })?;
    host.emit_factory_updated(&run.factory_id);
    Ok(NudgeResult {
        run_id: run_id.to_string(),
        sent: true,
    })
}

fn not_steerable(run_id: &str, why: &str) -> OrchestratorError {
    FactoryError::RunNotSteerable {
        run_id: run_id.to_string(),
        why: why.to_string(),
    }
    .into()
}

fn cmd<T>(result: OrchResult<T>) -> CmdResult<T> {
    result.map_err(|e| CommandError::new(e.code, e.message))
}

/// A run the owner stopped.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoppedRun {
    pub run: FactoryRun,
    /// `false` when it had settled already.
    pub newly_settled: bool,
}

/// The reason recorded when the owner stops a run without giving one.
pub(crate) const OWNER_STOP_REASON: &str = "stopped by the owner";

/// `reason`, or [`OWNER_STOP_REASON`] when it is missing or blank.
fn owner_stop_reason(reason: Option<String>) -> String {
    reason
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| OWNER_STOP_REASON.to_string())
}

#[tauri::command]
pub async fn factory_run_nudge(run_id: String, app: AppHandle) -> CmdResult<NudgeResult> {
    cmd(nudge_run_with(&TauriHost::for_app(&app), &run_id).await)
}

#[tauri::command]
pub async fn factory_run_stop(
    run_id: String,
    reason: Option<String>,
    app: AppHandle,
) -> CmdResult<StoppedRun> {
    cmd(stop_run_by_owner_with(&TauriHost::for_app(&app), &run_id, reason).await)
}

/// Stop a run for the owner, recording `reason` or, when it is missing or
/// blank, [`OWNER_STOP_REASON`].
pub(crate) async fn stop_run_by_owner_with(
    host: &Host,
    run_id: &str,
    reason: Option<String>,
) -> OrchResult<StoppedRun> {
    let settled =
        orchestrator::stop_run_with(host, run_id, Some(owner_stop_reason(reason))).await?;
    Ok(StoppedRun {
        run: settled.run,
        newly_settled: settled.newly_settled,
    })
}

/// Start a fix round on a settled implement or fix run: the owner's
/// `Resume` for a task nobody is working.
#[tauri::command]
pub async fn factory_run_resume(
    run_id: String,
    note: Option<String>,
    app: AppHandle,
) -> CmdResult<SpawnedRun> {
    let input = ResumeRunInput {
        run_id,
        note,
        ..Default::default()
    };
    cmd(crate::commands::remote_work::resume_run(&TauriHost::for_app(&app), input).await)
}

#[cfg(test)]
#[path = "stall_tests.rs"]
mod tests;
