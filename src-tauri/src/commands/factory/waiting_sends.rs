//! Sends into a run's session, and the prompts that wait for a bot.
//!
//! While a bot edits files in a workspace nobody else works there, so a send
//! into it is refused. [`send_checked`] then keeps the prompt in the database
//! (`claudette::factory::waiting_sends`) and returns, so the caller lets go of
//! its locks. One loop tries every such prompt again until it goes out or its
//! run settles. A prompt that waits holds no lock and no task.

use std::sync::atomic::Ordering;

use claudette::factory::FactoryError;
use claudette::factory::runs::{self, RunOutcome};
use claudette::factory::waiting_sends::{self as waiting, Standby, WaitingSend};
use claudette::model::{FactoryRun, RunStatus};
use claudette::workflow::workspace_turn::is_workspace_busy;

use super::host::{Host, SendSpec};
use super::orchestrator::{OrchResult, OrchestratorError, codes, not_the_owner, open};
use super::wake;

/// How soon a prompt that met a bot editing files is tried again.
pub(crate) const BUSY_RETRY: std::time::Duration = std::time::Duration::from_secs(2);

/// Send into a run's session if the run is still unsettled. The session's
/// send lock is held from the check until the send returns, so a stop that
/// settles the run meanwhile waits for the agent to start, then stops it.
/// While a bot edits files in the workspace the prompt is put off, which is
/// `Ok` too: it goes out once the bot is done, unless the run settles first.
pub(super) async fn send_checked(
    host: &Host,
    run: &FactoryRun,
    chat_session_id: &str,
    prompt: &str,
    spec: &SendSpec,
) -> OrchResult<()> {
    send_first(host, run, chat_session_id, prompt, spec, None).await
}

/// [`send_checked`] for the first prompt of a run. With `standby`, a prompt
/// that was put off and then cannot be sent goes to the role's fallback agent.
pub(super) async fn send_first(
    host: &Host,
    run: &FactoryRun,
    chat_session_id: &str,
    prompt: &str,
    spec: &SendSpec,
    standby: Option<&Standby>,
) -> OrchResult<()> {
    let lock = host.runtime().send_lock(chat_session_id);
    let _sending = lock.lock().await;
    let earlier = {
        let db = open(host)?;
        let current = runs::get_run(&db, &run.id)?;
        if !is_open(&current) {
            return Err(settled(&current));
        }
        waiting::waiting_or_sending_runs(&db)?.contains(&run.id)
    };
    // Never before a prompt of this run that waits already.
    if !earlier {
        match send(host, chat_session_id, prompt, spec).await {
            Err(e) if is_workspace_busy(&e) => {}
            done => return done.map_err(|e| OrchestratorError::new(codes::SEND_FAILED, e)),
        }
    }
    {
        let db = open(host)?;
        if !waiting::put_off(&db, &run.id, chat_session_id, prompt, spec, standby)? {
            return Err(settled(&runs::get_run(&db, &run.id)?));
        }
    }
    tracing::info!(target: "claudette::factory", run_id = %run.id, "a prompt waits for a bot that edits files");
    start_retrying(host);
    Ok(())
}

async fn send(host: &Host, session: &str, prompt: &str, spec: &SendSpec) -> Result<(), String> {
    super::run_identity::bind_selection(host, session, spec);
    not_the_owner(host.send_prompt(session, prompt, spec)).await
}

fn is_open(run: &FactoryRun) -> bool {
    matches!(run.status, RunStatus::Running | RunStatus::NeedsAttention)
}

fn settled(run: &FactoryRun) -> OrchestratorError {
    FactoryError::IllegalRunStatus {
        run_id: run.id.clone(),
        status: run.status,
        action: "send to",
    }
    .into()
}

/// Whether the run's agent has a prompt coming, so that the end of another
/// turn in its session says nothing about the run.
pub(super) fn is_waiting(host: &Host, run_id: &str) -> OrchResult<bool> {
    Ok(waiting::waiting_runs(&open(host)?)?.contains(run_id))
}

/// When the app starts, before runs are reconciled.
pub(super) fn recover(host: &Host) -> OrchResult<()> {
    let dropped = waiting::recover(&open(host)?)?;
    if dropped > 0 {
        tracing::warn!(target: "claudette::factory", dropped, "dropped prompts that may have been sent before the app ended");
    }
    Ok(())
}

/// Go on with the prompts that wait, such as those from before a restart.
pub(super) fn resume(host: &Host) -> OrchResult<()> {
    if !waiting::waiting_runs(&open(host)?)?.is_empty() {
        start_retrying(host);
    }
    Ok(())
}

/// Start the retry loop unless it runs. It ends when nothing waits.
fn start_retrying(host: &Host) {
    if host.runtime().retrying.swap(true, Ordering::SeqCst) {
        return;
    }
    let host = host.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let pause = *host
                .runtime()
                .busy_retry
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            tokio::time::sleep(pause).await;
            // Not awaited: a slow send must not hold up the others.
            drop(try_all(&host));
            if !anything_waits(&host) {
                host.runtime().retrying.store(false, Ordering::SeqCst);
                // One that was put off just now found the loop running.
                if !anything_waits(&host) || host.runtime().retrying.swap(true, Ordering::SeqCst) {
                    return;
                }
            }
        }
    });
}

/// `true` as well when the database cannot be read: look again later.
fn anything_waits(host: &Host) -> bool {
    open(host)
        .and_then(|db| Ok(!waiting::waiting_or_sending_runs(&db)?.is_empty()))
        .unwrap_or(true)
}

/// Try each run's next prompt once, each on its own task.
fn try_all(host: &Host) -> Vec<tauri::async_runtime::JoinHandle<()>> {
    let due = match open(host).and_then(|db| Ok(waiting::due(&db)?)) {
        Ok(due) => due,
        Err(e) => {
            tracing::warn!(target: "claudette::factory", error = %e, "could not read the prompts that wait for a bot");
            return Vec::new();
        }
    };
    let tries = due.into_iter().map(|next| {
        let host = host.clone();
        tauri::async_runtime::spawn(async move {
            let run_id = next.run_id.clone();
            if let Err(e) = try_one(&host, next).await {
                tracing::warn!(target: "claudette::factory", run_id = %run_id, error = %e, "could not send a prompt that waited for a bot");
            }
        })
    });
    tries.collect()
}

/// [`try_all`], and wait for the sends.
#[cfg(test)]
pub(super) async fn try_all_now(host: &Host) {
    for attempt in try_all(host) {
        attempt.await.unwrap();
    }
}

async fn try_one(host: &Host, next: WaitingSend) -> OrchResult<()> {
    let session = &next.chat_session_id;
    let lock = host.runtime().send_lock(session);
    // Someone sends there now: the next pass looks again.
    let Ok(sending) = lock.try_lock() else {
        return Ok(());
    };
    // Somebody else's turn, or a question, comes first: a send would end it.
    if host
        .session(session)
        .await
        .is_some_and(|s| !s.accepts_wake())
    {
        return Ok(());
    }
    if !waiting::claim(&open(host)?, next.id)? {
        return Ok(());
    }
    let result = match &next.spec {
        Some(spec) => send(host, session, &next.prompt, spec).await,
        None => Err("its settings cannot be read".to_string()),
    };
    match result {
        Err(e) if is_workspace_busy(&e) => waiting::give_back(&open(host)?, next.id)?,
        Ok(()) => {
            let db = open(host)?;
            waiting::sent(&db, next.id)?;
            // Its silence counts from here.
            runs::touch_activity(&db, &next.run_id, chrono::Utc::now())?;
            let run = runs::get_run(&db, &next.run_id)?;
            drop(db);
            host.emit_factory_updated(&run.factory_id);
        }
        Err(e) => {
            drop(sending);
            let e = match fall_back(host, &next, e).await {
                Ok(()) => return Ok(()),
                Err(e) => e,
            };
            // The caller that asked for the send is gone, so the run says it.
            let error = format!(
                "{}: the prompt that waited for a bot was not sent: {e}",
                codes::SEND_FAILED
            );
            let outcome = RunOutcome::Failed { error };
            let result = runs::settle_run(&open(host)?, &next.run_id, outcome)?;
            if result.newly_settled {
                host.emit_factory_updated(&result.run.factory_id);
                wake::enqueue_with(host, &result.run.factory_id);
            }
        }
    }
    Ok(())
}

/// D36 for a prompt that was put off: the reviewer's run moves to the role's
/// fallback agent, and the prompt waits for the next pass there. The claimed
/// row stays until then, so the run is not taken for one without an agent.
/// Gives back why the run fails when there is no such agent.
async fn fall_back(host: &Host, next: &WaitingSend, error: String) -> Result<(), String> {
    let Some(standby) = &next.standby else {
        return Err(error);
    };
    let mut left_behind = None;
    let moved = async {
        let run = runs::get_run(&open(host)?, &next.run_id)?;
        let Some(to) = super::review::move_to_fallback(
            host,
            &run,
            &standby.role,
            &standby.agent,
            run.workspace_id.as_deref().unwrap_or_default(),
            &next.chat_session_id,
            &error,
            &mut super::review::taken_at_start(&run, &standby.role),
            &mut left_behind,
        )
        .await?
        else {
            return Ok(None);
        };
        let prompt = super::review::MemberPrompt {
            text: standby.text.clone(),
            without_commands: standby.without_commands.clone(),
        };
        let prompt = prompt.for_agent(host, &to.agent);
        waiting::hand_over(&open(host)?, next.id, &to.session, prompt, &to.spec)?;
        host.emit_factory_updated(&run.factory_id);
        OrchResult::Ok(Some(()))
    };
    match moved.await {
        Ok(Some(())) => Ok(()),
        Ok(None) => Err(error),
        Err(e) => {
            let left = left_behind
                .map(|what| format!(" ({what} left for inspection)"))
                .unwrap_or_default();
            Err(format!("{error}; its fallback did not start: {e}{left}"))
        }
    }
}
