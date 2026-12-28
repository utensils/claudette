//! The factory supervisor: one background task started at app setup.
//!
//! On start it reconciles runs against the live sessions (after a restart
//! no agent is live, so every worker and reviewer run that was mid-turn is
//! settled `failed`/`session_gone`; lead runs are left alone, D23) and
//! re-triggers delivery of any pending lead wake. Then every 30 s, if any
//! factory is active or paused: each session's last activity is flushed to
//! its run, overdue runs are settled `timed_out` and their agents stopped,
//! attention flags are synced from the live sessions, reconcile runs again,
//! silent runs are found (`stall.rs`), member prompts the lead left
//! unanswered escalate to the owner (`prompt_escalation.rs`), and pending
//! wakes are re-triggered. A separate background loop archives the
//! workspaces of finished tasks (`done_workers.rs`) so slow worktree cleanup
//! never starves the 30 s tick.
//!
//! It touches no microphone or other permission-prompting API, and never
//! holds a DB connection across an await. Its only sound is an escalated
//! prompt's attention notification, never at launch (`startup` does not
//! escalate, and a restart leaves no session waiting).

use std::time::Duration;

use chrono::{DateTime, Utc};
use tauri::{AppHandle, Manager};

use claudette::factory::orchestration as orch;
use claudette::factory::runs::{self, LiveSessions, RunOutcome};
use claudette::model::{FactoryStatus, RoleKind, RunStatus};

use super::host::{Host, TauriHost};
use super::orchestrator::{OrchResult, db_ok, open, settle_and_stop};
use super::wake;

/// How often the supervisor checks deadlines and reconciles.
pub(crate) const TICK: Duration = Duration::from_secs(30);

/// Every this many ticks (about 2 minutes) the membership is re-read, so a
/// factory another process wrote is picked up: one DB open and three index
/// reads.
pub(crate) const MEMBERSHIP_REFRESH_TICKS: u64 = 4;

/// Start the supervisor. Call once from app setup.
pub(crate) fn start(app: &AppHandle) {
    let host = TauriHost::for_app(app);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        load_membership(&host);
        startup(&host, Utc::now()).await;
        // Archive finished worker workspaces on an independent loop so a
        // backlog of slow worktree removals never starves the 30 s tick.
        start_done_worker_sweeper(app, host.clone());
        loop {
            tokio::time::sleep(TICK).await;
            tick(&host, Utc::now()).await;
        }
    });
}

fn start_done_worker_sweeper(app: AppHandle, host: Host) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(TICK).await;
            if !host.runtime().membership.may_be_open() {
                continue;
            }
            let state = app.state::<crate::state::AppState>();
            let manager = super::manage::TauriHost {
                app: &app,
                state: &state,
            };
            super::done_workers::sweep(&manager, &host).await;
        }
    });
}

/// The work done once at launch.
pub(crate) async fn startup(host: &Host, now: DateTime<Utc>) {
    log(
        super::waiting_sends::recover(host),
        "waiting prompts at startup",
    );
    // Once, over every factory: a group whose last member settled before a
    // restart merges now, and one left open when its factory ended resolves
    // without a merge. Members the reconcile below settles enqueue a wake,
    // which resolves their group.
    super::review::resolve_all_groups(host, true).await;
    if !has_open_factories(host) {
        return;
    }
    log(reconcile_now(host, now).await, "reconcile at startup");
    log(
        super::waiting_sends::resume(host),
        "waiting prompts at startup",
    );
    log(retrigger_wakes(host), "wake re-trigger at startup");
}

/// Load which sessions may be in a factory (see `FactoryRuntime::membership`).
/// On failure it stays unloaded, and every hook keeps its database path.
pub(crate) fn load_membership(host: &Host) {
    let loaded = open(host).and_then(|db| Ok(host.runtime().membership.load(&db)?));
    log(loaded, "membership load");
}

/// One periodic pass. With no factory active or paused (known from
/// memory), it returns at once.
pub(crate) async fn tick(host: &Host, now: DateTime<Utc>) {
    let runtime = host.runtime();
    let n = runtime
        .ticks
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        + 1;
    if n % MEMBERSHIP_REFRESH_TICKS == 0 {
        let refreshed = open(host).and_then(|db| Ok(runtime.membership.refresh(&db)?));
        log(refreshed, "membership refresh");
    }
    if !runtime.membership.may_be_open() || !has_open_factories(host) {
        return;
    }
    log(super::stall::flush_activity(host), "activity flush");
    log(time_out_overdue(host, now).await, "deadline check");
    log(sync_attention(host).await, "attention sync");
    log(super::waiting_sends::recover(host), "waiting prompts");
    log(reconcile_now(host, now).await, "reconcile");
    log(super::waiting_sends::resume(host), "waiting prompts");
    super::review::resolve_all_groups(host, false).await;
    super::state_machine::advance_all(host).await;
    log(
        super::stall::watch_silence(host, now).await,
        "silence check",
    );
    log(
        super::prompt_escalation::watch(host, now).await,
        "prompt escalation",
    );
    log(retrigger_wakes(host), "wake re-trigger");
}

fn log(result: OrchResult<()>, what: &str) {
    if let Err(e) = result {
        tracing::warn!(target: "claudette::factory", error = %e, "factory supervisor: {what} failed");
    }
}

/// Any factory that is active or paused: the only ones with runs to watch.
fn has_open_factories(host: &Host) -> bool {
    open(host)
        .and_then(|db| db_ok(db.list_factories()))
        .map(|all| {
            all.iter()
                .any(|f| matches!(f.status, FactoryStatus::Active | FactoryStatus::Paused))
        })
        .unwrap_or(false)
}

/// Settle every overdue worker and reviewer run `timed_out` and stop its
/// agent. Lead runs have no deadline and are never timed out (D23).
pub(crate) async fn time_out_overdue(host: &Host, now: DateTime<Utc>) -> OrchResult<()> {
    let overdue = runs::overdue_runs(&open(host)?, now)?;
    for run in overdue
        .into_iter()
        .filter(|r| r.role_kind != RoleKind::Lead)
    {
        // One run that fails to settle must not keep the others running.
        log(
            settle_and_stop(host, &run.id, RunOutcome::TimedOut)
                .await
                .map(drop),
            "timing out a run",
        );
    }
    Ok(())
}

/// Reconcile with the sessions that have a live agent right now. The
/// capture time is taken first, then the spawning set, then the live
/// sessions: a run leaves the spawning set only after its session is live,
/// so it is always in one of the two. A run whose prompt waits for a bot counts
/// as spawning.
pub(crate) async fn reconcile_now(host: &Host, now: DateTime<Utc>) -> OrchResult<()> {
    let captured_at = now;
    let mut spawning_run_ids = host.runtime().spawning_snapshot();
    // A run whose prompt waits for a bot has no live session yet. Read after
    // the spawning set, which it leaves only once its prompt is kept, and
    // before the live sessions, where it is once the prompt was sent.
    let waiting = claudette::factory::waiting_sends::waiting_or_sending_runs(&open(host)?)?;
    spawning_run_ids.extend(waiting);
    let live = host.live_sessions().await;
    host.runtime().stall.set_live(live.clone());
    let session_ids = live.into_keys().collect();
    let settled = runs::reconcile(
        &open(host)?,
        &LiveSessions {
            session_ids,
            captured_at,
            spawning_run_ids,
        },
        now,
    )?;
    for run in settled {
        host.emit_factory_updated(&run.factory_id);
        wake::enqueue_with(host, &run.factory_id);
    }
    Ok(())
}

/// Bring each running run's attention flag in line with its session's, for
/// prompts the stream hook did not see (say, an approval that never ends
/// the turn).
pub(crate) async fn sync_attention(host: &Host) -> OrchResult<()> {
    let live = host.live_sessions().await;
    let candidates: Vec<_> = {
        let db = open(host)?;
        let mut out = Vec::new();
        for factory in db_ok(db.list_factories())? {
            if !matches!(
                factory.status,
                FactoryStatus::Active | FactoryStatus::Paused
            ) {
                continue;
            }
            out.extend(runs::list_runs(&db, &factory.id)?.into_iter().filter(|r| {
                r.role_kind != RoleKind::Lead
                    && matches!(r.status, RunStatus::Running | RunStatus::NeedsAttention)
            }));
        }
        out
    };
    let spawning = host.runtime().spawning_snapshot();
    for run in candidates {
        let Some(session) = run.chat_session_id.as_deref().and_then(|s| live.get(s)) else {
            continue;
        };
        if spawning.contains(&run.id) {
            continue;
        }
        let wants = session.needs_attention;
        let has = run.status == RunStatus::NeedsAttention;
        if wants == has {
            continue;
        }
        match open(host).and_then(|db| Ok(orch::set_attention(&db, &run.id, wants)?)) {
            Ok(Some(_)) => {
                host.emit_factory_updated(&run.factory_id);
                wake::enqueue_with(host, &run.factory_id);
            }
            Ok(None) => {}
            // One run's failure must not skip the rest.
            Err(e) => log(Err(e), "syncing a run's attention"),
        }
    }
    Ok(())
}

/// Schedule delivery for every factory whose lead has pending items.
pub(crate) fn retrigger_wakes(host: &Host) -> OrchResult<()> {
    let pending: Vec<String> = {
        let db = open(host)?;
        let mut out = Vec::new();
        for factory in db_ok(db.list_factories())? {
            if orch::wake_allowed(&factory) && orch::pending_wake(&db, &factory.id)?.is_some() {
                out.push(factory.id);
            }
        }
        out
    };
    for factory_id in pending {
        wake::enqueue_with(host, &factory_id);
    }
    Ok(())
}
