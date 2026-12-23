//! Caller provenance (`not_the_owner` / `by_the_owner`), lead wake-hold
//! policy, turn-end observation (`TurnObserver`), membership helpers, and
//! per-session factory environment / scheduling refusal checks extracted from
//! `orchestrator.rs`.

use std::path::Path;

use claudette::agent::{AgentEvent, StreamEvent};
use claudette::db::Database;
use claudette::factory::{FactoryError, orchestration as orch, state as fstate};
use claudette::model::{Factory, RoleKind};

use super::super::host::{EguiHost, FactoryRuntime, Host};
use crate::backend::review::turn::ReviewTurn;

use super::{AppHandle, OrchResult, db_ok, on_turn_end_with, open};
use orch::TurnEnd;

tokio::task_local! {
    /// Set while a send or stop that is not the owner's own runs: one the
    /// app makes (scheduler, Monitor, the factory's wake and reminders),
    /// or one from an agent's shell (the D34 caller hint).
    static NOT_THE_OWNER: ();
}

/// Run `fut` (a send or a stop) as not the owner's: it neither releases
/// nor starts a hold on the lead's wakes. Every `dispatch_prompt_with`
/// send and the orchestrator's own stops run inside it.
pub(crate) async fn not_the_owner<F: std::future::Future>(fut: F) -> F::Output {
    NOT_THE_OWNER.scope((), fut).await
}

/// [`not_the_owner`] for an IPC call that carries the D34 caller hint
/// (`caller_session_id`, set by the CLI in an agent's shell); without it,
/// the call is the owner's (their terminal or paired device).
#[cfg(test)]
pub(crate) async fn as_ipc_caller<F: std::future::Future>(
    params: &serde_json::Value,
    fut: F,
) -> F::Output {
    let from_an_agent = params
        .get(super::super::ipc::CALLER_PARAM)
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if from_an_agent {
        not_the_owner(fut).await
    } else {
        fut.await
    }
}

/// Whether the send or stop running now is the owner's own.
pub(crate) fn by_the_owner() -> bool {
    NOT_THE_OWNER.try_with(|_| ()).is_err()
}

/// A Stop in a lead's session holds the factory's wakes until the owner
/// next messages the lead or resumes the factory (`lead_hold`). Other
/// sessions, and a factory that has ended, are left alone. Errors are
/// logged: a Stop never fails for this.
pub(super) fn hold_lead_wakes(host: &Host, chat_session_id: &str) {
    if !by_the_owner() {
        return;
    }
    let held = open(host).and_then(|db| {
        let Some(factory) = lead_factory(&db, chat_session_id)? else {
            return Ok(None);
        };
        Ok(claudette::factory::lead_hold::hold_wakes(&db, &factory)?.then_some(factory.id))
    });
    match held {
        Ok(Some(factory_id)) => host.emit_factory_updated(&factory_id),
        Ok(None) => {}
        Err(e) => tracing::warn!(
            target: "claudette::factory",
            chat_session_id = %chat_session_id,
            error = %e,
            "could not hold the lead's wakes after a stop"
        ),
    }
}

/// The active or paused factory whose lead runs in `chat_session_id`.
fn lead_factory(db: &Database, chat_session_id: &str) -> OrchResult<Option<Factory>> {
    let info = db_ok(orch::session_info(db, chat_session_id))?;
    lead_factory_of(db, &info)
}

fn lead_factory_of(db: &Database, info: &orch::SessionFactoryInfo) -> OrchResult<Option<Factory>> {
    let Some(run) = info
        .active_run
        .as_ref()
        .filter(|r| r.role_kind == RoleKind::Lead)
    else {
        return Ok(None);
    };
    let factory = fstate::get_factory(db, &run.factory_id)?;
    Ok(matches!(
        factory.status,
        claudette::model::FactoryStatus::Active | claudette::model::FactoryStatus::Paused
    )
    .then_some(factory))
}

/// [`on_owner_send`]'s decision: the factory whose held wakes were
/// released, if any.
pub(crate) fn release_on_owner_send(
    db: &Database,
    info: &orch::SessionFactoryInfo,
    scheduled: bool,
) -> OrchResult<Option<String>> {
    if scheduled || !by_the_owner() {
        return Ok(None);
    }
    let Some(factory) = lead_factory_of(db, info)? else {
        return Ok(None);
    };
    Ok(
        claudette::factory::lead_hold::release_wakes(db, &factory, "message")?
            .then_some(factory.id),
    )
}

/// Watches one chat turn's events and calls [`on_turn_end`] once when the
/// turn's event stream closes: a turn can emit a `Result` and then exit,
/// and two calls would look like two turn ends.
///
/// Bound to its session ([`Self::for_session`]), it also records the
/// session's last activity in memory for stall detection: no database work
/// on the stream path, and none at all for a session in no factory.
#[derive(Debug, Default)]
pub(crate) struct TurnObserver {
    result_ok: Option<bool>,
    session: Option<String>,
    /// When this turn last recorded activity, to record at most once per
    /// [`super::super::stall::ACTIVITY_EVERY`].
    last_noted: Option<std::time::Instant>,
    /// The pull request review this turn carries out.
    review: Option<ReviewTurn>,
}

impl TurnObserver {
    /// An observer for a turn in `chat_session_id`. The turn starting is
    /// activity: a turn whose first event is slow is not silent.
    pub(crate) fn for_session(chat_session_id: &str) -> Self {
        Self::for_session_in(
            super::super::host::app_runtime(),
            chat_session_id,
            chrono::Utc::now(),
        )
        .reviewing(chat_session_id)
    }

    fn reviewing(mut self, chat_session_id: &str) -> Self {
        self.review = ReviewTurn::claim(chat_session_id);
        self
    }

    /// The turn's stream closed. Call while its unanswered prompts are still
    /// known: a review that asked something has only paused, unless the agent
    /// is `gone` and its question with it.
    pub(crate) fn finish_review(&mut self, app: &AppHandle, gone: bool) {
        if let Some(review) = self.review.take() {
            review.finish(app, gone);
        }
    }

    /// [`Self::for_session`] against `runtime` at `now` (tests).
    pub(crate) fn for_session_in(
        runtime: &FactoryRuntime,
        chat_session_id: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Self {
        if is_member(runtime, chat_session_id) {
            runtime.stall.note_activity(chat_session_id, now);
        }
        Self {
            session: Some(chat_session_id.to_string()),
            ..Default::default()
        }
    }

    pub(crate) fn observe(&mut self, event: &AgentEvent) {
        if let Some(review) = self.review.as_mut() {
            review.observe(event);
        }
        self.observe_in(super::super::host::app_runtime(), event, chrono::Utc::now());
    }

    /// [`Self::observe`] against `runtime` at `now` (tests).
    pub(crate) fn observe_in(
        &mut self,
        runtime: &FactoryRuntime,
        event: &AgentEvent,
        now: chrono::DateTime<chrono::Utc>,
    ) {
        if let AgentEvent::Stream(StreamEvent::Result { subtype, .. }) = event
            && self.result_ok.is_none()
        {
            self.result_ok = Some(subtype == "success");
        }
        if let Some(session) = self.session.as_deref()
            && self
                .last_noted
                .is_none_or(|t| t.elapsed() >= super::super::stall::ACTIVITY_EVERY)
        {
            self.last_noted = Some(std::time::Instant::now());
            if is_member(runtime, session) {
                runtime.stall.note_activity(session, now);
            }
        }
    }

    /// The turn end this observer saw. A stream that closed without a
    /// `Result` (the process exited mid-turn) ended in an error.
    pub(crate) fn turn_end(&self, needs_attention: bool) -> TurnEnd {
        TurnEnd {
            completed_ok: self.result_ok.unwrap_or(false),
            stopped_by_user: false,
            needs_attention,
        }
    }

    /// Report the turn end in the background; never blocks the stream. A
    /// session in no factory spawns nothing.
    pub(crate) fn finish(self, app: &AppHandle, chat_session_id: &str) {
        if !is_member(super::super::host::app_runtime(), chat_session_id) {
            return;
        }
        let host = EguiHost::for_app(app);
        let session = chat_session_id.to_string();
        super::super::spawn(async move {
            self.finish_with(&host, &session).await;
        });
    }

    /// Report the turn end, reading whether the session waits on a person.
    pub(crate) async fn finish_with(self, host: &Host, chat_session_id: &str) {
        let needs_attention = host
            .session(chat_session_id)
            .await
            .is_some_and(|s| s.needs_attention);
        on_turn_end_with(host, chat_session_id, self.turn_end(needs_attention)).await;
    }
}

/// Whether `chat_session_id` may have an unsettled factory run, from
/// memory: `false` only once the membership is loaded and the session was
/// never bound to a run (then every factory hook is a no-op for it).
pub(crate) fn is_member(runtime: &FactoryRuntime, chat_session_id: &str) -> bool {
    runtime.membership.may_have_run(chat_session_id)
}

/// Fast path for checks that care about any session that is or has ever been
/// in a factory (e.g., the review approval ceiling): `false` only once
/// membership has loaded and no factory run has ever existed.
#[allow(dead_code)]
pub(crate) fn may_have_factory_session(chat_session_id: &str) -> bool {
    let runtime = super::super::host::app_runtime();
    runtime.membership.may_have_any_run() || is_member(runtime, chat_session_id)
}

/// A send's factory read found an unsettled run in this session: make it a
/// member, so a run another process wrote gets its hooks from this send on.
/// One call line in `send_chat_message`; no extra read.
pub(crate) fn note_factory_session(info: &orch::SessionFactoryInfo, chat_session_id: &str) {
    note_factory_session_in(
        &super::super::host::app_runtime().membership,
        info,
        chat_session_id,
    );
}

pub(crate) fn note_factory_session_in(
    membership: &claudette::factory::membership::Membership,
    info: &orch::SessionFactoryInfo,
    chat_session_id: &str,
) {
    if info.active_run.is_some() {
        membership.bind(chat_session_id);
    }
}

// ----- environment -----

/// What `send_chat_message` needs to know about the session it sends into,
/// from one indexed read: the level ceiling (D31: a session that has had a
/// review run is capped at `review` for every send, from anyone) and the
/// run for the environment. A failed read fails the send rather than risk
/// an uncapped reviewer.
#[cfg(test)]
pub(crate) fn factory_session(
    db: &Database,
    chat_session_id: &str,
) -> Result<orch::SessionFactoryInfo, String> {
    orch::session_info(db, chat_session_id).map_err(|e| e.to_string())
}

/// The level a send into the session runs at: the requested one (`full`
/// when none), except in a session that has had a review run, where it is
/// `review` (or `readonly` if asked) whatever was requested (D31).
#[cfg(test)]
pub(crate) fn effective_level<'a>(
    info: &orch::SessionFactoryInfo,
    requested: Option<&'a str>,
) -> &'a str {
    info.effective_level(requested)
}

/// [`effective_level`] for a send that does not go through
/// `send_chat_message` (Claude Remote Control's own launch): one indexed
/// read, failing closed.
#[cfg(test)]
pub(crate) fn session_level(
    db_path: &Path,
    chat_session_id: &str,
    requested: Option<&str>,
) -> Result<String, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let info = factory_session(&db, chat_session_id)?;
    Ok(effective_level(&info, requested).to_string())
}

/// The error for an agent's scheduling tool call (`ScheduleWakeup`,
/// `Cron*`) in a reviewer's session, or `None` to handle it. Any other
/// payload is `None`. A failed read refuses (fail closed, like the cap).
pub(crate) fn scheduling_refusal(
    payload: &claudette::agent_mcp::protocol::BridgePayload,
    db_path: &Path,
    chat_session_id: &str,
) -> Option<String> {
    use claudette::agent_mcp::protocol::BridgePayload as P;
    if !matches!(
        payload,
        P::ScheduleWakeup { .. } | P::CronCreate { .. } | P::CronList | P::CronDelete { .. }
    ) {
        return None;
    }
    match Database::open(db_path)
        .map_err(FactoryError::from)
        .and_then(|db| orch::scheduling_refusal(&db, chat_session_id))
    {
        Ok(refusal) => refusal.map(String::from),
        Err(e) => Some(format!(
            "could not check whether this session may schedule: {e}"
        )),
    }
}

/// The per-session `CLAUDETTE_*` variables for an agent spawned in
/// `chat_session_id`: `CLAUDETTE_SESSION_ID` always, and for a session with
/// an unsettled factory run `CLAUDETTE_FACTORY_ID`, `CLAUDETTE_FACTORY_RUN_ID`
/// and `CLAUDETTE_FACTORY_ROLE` (the recipe role id). They are fixed when
/// the agent process starts: a fix round sent into a running process keeps
/// the parent run's values, so tools key on the session id.
pub(crate) fn session_env_vars(
    info: &orch::SessionFactoryInfo,
    chat_session_id: &str,
) -> Vec<(&'static str, String)> {
    let mut vars = vec![("CLAUDETTE_SESSION_ID", chat_session_id.to_string())];
    if let Some(run) = &info.active_run {
        vars.push(("CLAUDETTE_FACTORY_ID", run.factory_id.clone()));
        vars.push(("CLAUDETTE_FACTORY_RUN_ID", run.id.clone()));
        vars.push(("CLAUDETTE_FACTORY_ROLE", run.role.clone()));
    }
    vars
}
