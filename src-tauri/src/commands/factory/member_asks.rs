//! The app side of the lead deciding members' asks (T31). What is held,
//! the hard ceiling, the claim and the notes are decided in
//! `claudette::factory::member_asks`; this module only moves a request
//! between the member's session, the lead and the owner:
//!
//! - [`member_context`] + [`hold`]: at the one hook where every harness's
//!   request becomes a pending permission (`chat::send`), and for the
//!   Claudette MCP `ask_user` (`agent_mcp_sink`), a request the recipe
//!   routes to the lead is held in `pending_permissions` (marked
//!   `routed_to_lead`: no card, no owner attention, no tray).
//! - [`after_hold`]: register the ask, write its note (which wakes the
//!   lead), and start its timeout. A lead that cannot be woken, or a note
//!   that cannot be written, hands it to the owner at once.
//! - [`decide`]: the lead's `ask_decide`. Validated before the claim, so a
//!   bad call leaves the ask pending; the registry's `take` is the claim.
//! - [`escalate`]: the owner's ordinary prompt (`chat::send::prompt_owner`,
//!   or the MCP card), with the needs-you line naming the request. A Claude
//!   reviewer's command has no owner card, so it is refused as before.
//!
//! What cleans up a stuck ask: every remover writes a closing note. The
//! timeout always fires; if the member's request is gone by then (its turn
//! ended, the session was stopped, reset or sent a new message, which
//! denies the session's pending requests, or the run settled), the ask is
//! withdrawn. A dead lead is the timeout. After a restart the registry is
//! empty and the run is failed as gone, so nothing points at the lead.
//! Every failure here falls back to the owner's prompt or a refusal, never
//! to an allow.

use std::path::PathBuf;

use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use claudette::agent_mcp::tools::factory::ToolError;
use claudette::db::Database;
use claudette::factory::member_asks::{
    self as asks, AskAnswer, AskRequest, Decision, DecisionContext, Escalation, EscalationOutcome,
    EscalationTarget, LeadAskCeiling, PendingAsk, Plan, Route, codes,
};
use claudette::factory::orchestration as orch;
use claudette::factory::{lead_hold, runs, state as fstate};
use claudette::model::{FactoryRun, Recipe, SessionStatus};

use super::host::{TauriHost, app_runtime};
use super::orchestrator::is_member;
use crate::state::{AgentSessionState, AppState, AttentionKind, PendingPermission};

/// A member's facts, read before the agents lock is taken.
pub(crate) struct MemberContext {
    run: FactoryRun,
    recipe: Recipe,
    worktree: PathBuf,
}

/// The facts [`hold`] needs, or `None` for a session in no factory, the
/// lead, a recipe at `owner`, or any read error (the ordinary path then
/// runs, exactly as before).
pub(crate) fn member_context(app: &AppHandle, chat_session_id: &str) -> Option<MemberContext> {
    if !is_member(app_runtime(), chat_session_id) {
        return None;
    }
    let db_path = app.state::<AppState>().db_path.clone();
    let read = || -> Result<Option<MemberContext>, String> {
        let db = Database::open(&db_path).map_err(|e| e.to_string())?;
        let Some(run) = runs::run_for_session(&db, chat_session_id).map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        if !asks::run_may_ask(&run) {
            return Ok(None);
        }
        let factory = fstate::get_factory(&db, &run.factory_id).map_err(|e| e.to_string())?;
        if factory.recipe.permission_asks.is_owner() {
            return Ok(None);
        }
        let Some(ws_id) = run.workspace_id.as_deref() else {
            return Ok(None);
        };
        let worktree = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|w| w.id == ws_id)
            .and_then(|w| w.worktree_path);
        Ok(worktree.map(|w| MemberContext {
            run,
            recipe: factory.recipe,
            worktree: PathBuf::from(w),
        }))
    };
    match read() {
        Ok(ctx) => ctx,
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                chat_session_id,
                error = %e,
                "could not read the member's factory; its ask takes the ordinary path"
            );
            None
        }
    }
}

/// The ceiling a Codex or Antigravity reviewer's gate is armed with at
/// spawn: `Some` only for a review or merge-review run, sent at the review
/// level, whose factory's recipe is at `lead`. `None` (any read error
/// included) leaves the gate refusing exactly as before.
pub(crate) fn spawn_ceiling(
    db: &Database,
    info: &orch::SessionFactoryInfo,
    level: &str,
) -> Option<std::sync::Arc<LeadAskCeiling>> {
    use claudette::agent::CodexPermissionLevel;
    use claudette::model::RoleKind;
    let level = CodexPermissionLevel::from_claudette_level(level);
    if !claudette::agent::review_gate::is_review_session(level) {
        return None;
    }
    let run = info.active_run.as_ref()?;
    if !matches!(run.role_kind, RoleKind::Review | RoleKind::MergeReview) || !asks::run_may_ask(run)
    {
        return None;
    }
    match fstate::get_factory(db, &run.factory_id) {
        Ok(factory) => LeadAskCeiling::for_recipe(&factory.recipe).map(std::sync::Arc::new),
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                run_id = %run.id,
                error = %e,
                "could not read the reviewer's factory; its gate refuses as before"
            );
            None
        }
    }
}

/// One request at the hook.
pub(crate) struct Request<'a> {
    pub workspace_id: &'a str,
    pub chat_session_id: &'a str,
    pub request_id: &'a str,
    pub tool_name: &'a str,
    pub tool_use_id: &'a str,
    pub input: &'a Value,
    pub child_owned: bool,
    /// The Claudette MCP `ask_user`: the answer goes to its oneshot.
    pub mcp: bool,
}

/// What [`hold`] did with a request.
pub(crate) enum Held {
    /// Held for the lead.
    Lead(Box<PendingAsk>),
    /// Refused as the review gate would have (an armed session's deferred
    /// request that no longer passes).
    Refused {
        /// `None` when no process is left to reply to: nothing is sent, and
        /// the request still never reaches the owner.
        session: Option<std::sync::Arc<claudette::agent::AgentSession>>,
        request_id: String,
        response: Value,
    },
}

/// Decide, under the agents lock, whether `req` is held for the lead (and
/// hold it) or refused as the gate would have. `None` leaves it to the
/// ordinary path. With no `member` (no context could be read), only an
/// armed gate's deferred command is touched: it is refused, never handed
/// to the owner.
pub(crate) fn hold(
    session: &mut AgentSessionState,
    member: Option<&MemberContext>,
    req: Request<'_>,
) -> Option<Held> {
    let armed: Option<LeadAskCeiling> = session
        .persistent_session
        .as_ref()
        .and_then(|ps| ps.lead_ask_ceiling().cloned());
    let Some(member) = member else {
        return match asks::fallback_route(armed.is_some(), req.tool_name) {
            Route::Refuse => refused(session, &req),
            _ => None,
        };
    };
    let refused_by_default = req.tool_name == "Bash"
        && claudette::chat::build_permission_response(
            &session.session_allowed_tools,
            session.session_plan_mode,
            session.session_exited_plan,
            req.tool_name,
            req.input,
        )
        .get("behavior")
        .and_then(Value::as_str)
            == Some("deny");
    let route = asks::classify(
        &member.recipe,
        &AskRequest {
            role_kind: member.run.role_kind,
            tool_name: req.tool_name,
            input: req.input,
            armed: armed.as_ref(),
            refused_by_default,
        },
        &member.worktree,
    );
    match route {
        Route::Owner => None,
        Route::Refuse => refused(session, &req),
        Route::Lead { kind, subject } => {
            session.pending_permissions.insert(
                req.tool_use_id.to_string(),
                PendingPermission {
                    child_owned: req.child_owned,
                    routed_to_lead: true,
                    request_id: req.request_id.to_string(),
                    tool_name: req.tool_name.to_string(),
                    original_input: req.input.clone(),
                },
            );
            let mut ask = asks::new_ask(
                &member.run,
                req.chat_session_id,
                req.tool_use_id,
                req.request_id,
                req.tool_name,
                kind,
                subject,
            );
            ask.workspace_id = req.workspace_id.to_string();
            ask.mcp = req.mcp;
            Some(Held::Lead(Box::new(ask)))
        }
    }
}

/// The gate's refusal of an armed session's deferred command. Always
/// `Some`: such a command is refused, never handed to the owner's card.
fn refused(session: &AgentSessionState, req: &Request<'_>) -> Option<Held> {
    Some(Held::Refused {
        session: session.persistent_session.clone(),
        request_id: req.request_id.to_string(),
        response: asks::gate_refusal(req.tool_name, req.input),
    })
}

/// Finish what [`hold`] started, outside the agents lock.
pub(crate) async fn after_hold(app: &AppHandle, held: Held) {
    match held {
        Held::Refused {
            session,
            request_id,
            response,
        } => {
            if let Some(session) = session
                && let Err(e) = session.send_control_response(&request_id, response).await
            {
                tracing::warn!(
                    target: "claudette::factory",
                    error = %e,
                    "could not refuse a deferred review request"
                );
            }
        }
        Held::Lead(ask) => raise(app, *ask).await,
    }
}

/// Register a held ask, write its note (which wakes the lead) and start its
/// timeout; hand it to the owner at once when the lead cannot be woken or
/// the note cannot be written.
async fn raise(app: &AppHandle, ask: PendingAsk) {
    let registry = &app_runtime().member_asks;
    registry.insert(ask.clone());
    let db_path = app.state::<AppState>().db_path.clone();
    let recorded = Database::open(&db_path)
        .map_err(|e| e.to_string())
        .and_then(|db| {
            asks::record_raised(&db, &ask).map_err(|e| e.to_string())?;
            let available = lead_available(&db, &ask.factory_id).map_err(|e| e.to_string())?;
            let timeout = asks::lead_ask_timeout(&db).map_err(|e| e.to_string())?;
            Ok((available, timeout))
        });
    let host = TauriHost::for_app(app);
    host.emit_factory_updated(&ask.factory_id);
    let timeout = match recorded {
        Ok((true, timeout)) => timeout,
        Ok((false, _)) | Err(_) => {
            if let Err(e) = &recorded {
                tracing::warn!(
                    target: "claudette::factory",
                    ask_id = %ask.ask_id,
                    error = %e,
                    "could not hold the ask for the lead; asking the owner"
                );
            }
            if let Some(ask) = registry.take(&ask.ask_id) {
                escalate(app, ask, Escalation::LeadUnavailable, None).await;
            }
            return;
        }
    };
    super::wake::enqueue_with(&host, &ask.factory_id);
    let app = app.clone();
    let ask_id = ask.ask_id.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(timeout).await;
        if let Some(ask) = app_runtime().member_asks.take(&ask_id) {
            escalate(&app, ask, Escalation::Timeout, None).await;
        }
    });
}

/// Whether the factory's lead can be woken now: the factory is active with
/// a lead session that is open and not held by the owner's Stop.
fn lead_available(db: &Database, factory_id: &str) -> Result<bool, String> {
    let factory = fstate::get_factory(db, factory_id).map_err(|e| e.to_string())?;
    if !orch::wake_allowed(&factory) {
        return Ok(false);
    }
    let open = match factory.lead_session_id.as_deref() {
        Some(s) => db
            .get_chat_session(s)
            .map_err(|e| e.to_string())?
            .is_some_and(|s| s.status == SessionStatus::Active),
        None => false,
    };
    Ok(open && !lead_hold::wakes_held(db, factory_id).map_err(|e| e.to_string())?)
}

/// The held request of `ask`, if the member is still waiting on it.
fn held_request(session: &AgentSessionState, ask: &PendingAsk) -> Option<PendingPermission> {
    session
        .pending_permissions
        .get(&ask.tool_use_id)
        .filter(|p| p.routed_to_lead && p.request_id == ask.request_id)
        .cloned()
}

fn note_best_effort(app: &AppHandle, ask: &PendingAsk, write: impl FnOnce(&Database)) {
    match Database::open(&app.state::<AppState>().db_path) {
        Ok(db) => write(&db),
        Err(e) => tracing::warn!(
            target: "claudette::factory",
            ask_id = %ask.ask_id,
            error = %e,
            "could not record an ask's outcome"
        ),
    }
    TauriHost::for_app(app).emit_factory_updated(&ask.factory_id);
}

fn log_note<T>(ask: &PendingAsk, result: claudette::factory::Result<T>) {
    if let Err(e) = result {
        tracing::warn!(
            target: "claudette::factory",
            ask_id = %ask.ask_id,
            error = %e,
            "could not record an ask's outcome"
        );
    }
}

/// Hand a claimed ask on, as [`asks::escalation_target`] says: to the
/// owner, or (a Claude reviewer's command, which has no owner card)
/// refused as before. A request the member no longer waits on is
/// withdrawn. Returns what happened.
pub(crate) async fn escalate(
    app: &AppHandle,
    ask: PendingAsk,
    why: Escalation,
    reason: Option<&str>,
) -> EscalationOutcome {
    let state = app.state::<AppState>();
    let target = asks::escalation_target(&ask);
    let held = {
        let mut agents = state.agents.write().await;
        agents.get_mut(&ask.chat_session_id).and_then(|session| {
            let pending = held_request(session, &ask)?;
            match target {
                EscalationTarget::RefuseAsBefore => {
                    session.pending_permissions.remove(&ask.tool_use_id);
                }
                EscalationTarget::Owner => {
                    if let Some(p) = session.pending_permissions.get_mut(&ask.tool_use_id) {
                        p.routed_to_lead = false;
                    }
                }
            }
            session.refresh_pending_attention();
            Some((pending, session.persistent_session.clone()))
        })
    };
    let Some((pending, process)) = held else {
        note_best_effort(app, &ask, |db| {
            log_note(&ask, asks::record_withdrawn(db, &ask))
        });
        return EscalationOutcome::Withdrawn;
    };
    if target == EscalationTarget::RefuseAsBefore {
        if let Some(ps) = process
            && let Err(e) = ps
                .send_control_response(&pending.request_id, asks::refused_as_before("Bash"))
                .await
        {
            tracing::warn!(
                target: "claudette::factory",
                ask_id = %ask.ask_id,
                error = %e,
                "could not refuse a held command"
            );
        }
        note_best_effort(app, &ask, |db| {
            log_note(&ask, asks::record_escalated(db, &ask, why, reason, false))
        });
        return EscalationOutcome::Refused;
    }
    let question = asks::owner_question(&ask);
    super::orchestrator::on_attention_about(app, &ask.chat_session_id, Some(question));
    if ask.mcp {
        crate::agent_mcp_sink::surface_held_prompt(
            app,
            &ask.workspace_id,
            &ask.chat_session_id,
            &ask.tool_use_id,
            &pending.tool_name,
            &pending.original_input,
        );
    } else {
        crate::commands::chat::send::prompt_owner(
            app,
            crate::commands::chat::send::OwnerPrompt {
                workspace_id: &ask.workspace_id,
                chat_session_id: &ask.chat_session_id,
                request_id: &pending.request_id,
                tool_name: &pending.tool_name,
                tool_use_id: &ask.tool_use_id,
                input: &pending.original_input,
                child_owned: pending.child_owned,
                kind: AttentionKind::Ask,
            },
        );
    }
    crate::tray::rebuild_tray(app);
    note_best_effort(app, &ask, |db| {
        log_note(&ask, asks::record_escalated(db, &ask, why, reason, true))
    });
    EscalationOutcome::Owner
}

/// The member's recipe and worktree as they are now, for the decision's
/// re-check. Unlike [`member_context`] this reads whatever the run's
/// status (a run in `needs_attention` may still be waiting on its ask);
/// `None` for anything that cannot be read.
fn decision_facts(app: &AppHandle, chat_session_id: &str) -> (Option<Recipe>, Option<PathBuf>) {
    let db_path = app.state::<AppState>().db_path.clone();
    let read = || -> Result<(Option<Recipe>, Option<PathBuf>), String> {
        let db = Database::open(&db_path).map_err(|e| e.to_string())?;
        let Some(run) = runs::run_for_session(&db, chat_session_id).map_err(|e| e.to_string())?
        else {
            return Ok((None, None));
        };
        let recipe = fstate::get_factory(&db, &run.factory_id)
            .map_err(|e| e.to_string())?
            .recipe;
        let worktree = match run.workspace_id.as_deref() {
            Some(ws_id) => db
                .list_workspaces()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|w| w.id == ws_id)
                .and_then(|w| w.worktree_path)
                .map(PathBuf::from),
            None => None,
        };
        Ok((Some(recipe), worktree))
    };
    read().unwrap_or_else(|e| {
        tracing::warn!(
            target: "claudette::factory",
            chat_session_id,
            error = %e,
            "could not read the member's factory for the lead's decision"
        );
        (None, None)
    })
}

/// The lead's `ask_decide`: gather the facts, let
/// [`asks::plan_decision`] decide, [`asks::claim`] the ask, deliver.
pub(crate) async fn decide(
    app: &AppHandle,
    factory_id: &str,
    ask_id: &str,
    decision: Decision,
    answer: Option<AskAnswer>,
    reason: &str,
) -> Result<Value, ToolError> {
    let err = |e: asks::DecideError| ToolError::new(e.code, e.message);
    let registry = &app_runtime().member_asks;
    let state = app.state::<AppState>();
    let Some(ask) = registry.get(ask_id).filter(|a| a.factory_id == factory_id) else {
        // A closing note in this factory: it was pending once, here.
        let decided = Database::open(&state.db_path)
            .ok()
            .and_then(|db| asks::is_closed(&db, factory_id, ask_id).ok())
            .unwrap_or(false);
        return Err(if decided {
            ToolError::new(
                codes::ASK_ALREADY_DECIDED,
                format!("ask {ask_id} was decided, handed to the owner, or withdrawn already"),
            )
        } else {
            ToolError::new(
                codes::ASK_NOT_FOUND,
                format!("no pending ask {ask_id} in your factory"),
            )
        });
    };

    let (pending, armed) = {
        let agents = state.agents.read().await;
        let session = agents.get(&ask.chat_session_id);
        let pending = session.and_then(|s| held_request(s, &ask));
        let armed = session
            .and_then(|s| s.persistent_session.as_ref())
            .and_then(|ps| ps.lead_ask_ceiling().cloned());
        (pending, armed)
    };
    let Some(pending) = pending else {
        if let Some(ask) = registry.take(ask_id) {
            note_best_effort(app, &ask, |db| {
                log_note(&ask, asks::record_withdrawn(db, &ask))
            });
        }
        return Err(ToolError::new(
            codes::ASK_WITHDRAWN,
            "the member is no longer waiting on this ask",
        ));
    };
    let (recipe, worktree) = if decision == Decision::AllowOnce {
        decision_facts(app, &ask.chat_session_id)
    } else {
        (None, None)
    };
    let plan = asks::plan_decision(
        &DecisionContext {
            ask: &ask,
            tool_name: &pending.tool_name,
            input: &pending.original_input,
            recipe: recipe.as_ref(),
            armed: armed.as_ref(),
            worktree: worktree.as_deref(),
        },
        decision,
        answer.as_ref(),
        reason,
    )
    .map_err(err)?;
    let reply = match plan {
        Plan::AskOwner => None,
        Plan::Reply(reply) => Some(reply),
        Plan::Answers(answers) => Some(if ask.mcp {
            serde_json::to_value(&answers).unwrap_or(Value::Null)
        } else {
            crate::commands::chat::interaction::build_answer_response(&pending, &answers, None)
                .map_err(|e| ToolError::new(codes::ASK_DECISION_INVALID, e))?
        }),
    };

    let ask = asks::claim(registry, ask_id).map_err(err)?;
    let Some(reply) = reply else {
        let outcome = escalate(app, ask.clone(), Escalation::AskOwner, Some(reason)).await;
        return Ok(json!({ "ask_id": ask.ask_id, "decision": decision, "outcome": outcome }));
    };
    let target = {
        let mut agents = state.agents.write().await;
        agents.get_mut(&ask.chat_session_id).and_then(|session| {
            held_request(session, &ask)?;
            session.pending_permissions.remove(&ask.tool_use_id);
            session.refresh_pending_attention();
            Some(session.persistent_session.clone())
        })
    };
    let Some(target) = target else {
        note_best_effort(app, &ask, |db| {
            log_note(&ask, asks::record_withdrawn(db, &ask))
        });
        return Err(ToolError::new(
            codes::ASK_WITHDRAWN,
            "the member stopped waiting before the decision arrived",
        ));
    };
    let delivered = if ask.mcp {
        match state.take_mcp_reply(&ask.tool_use_id).await {
            Some(pending) => pending.reply.send(reply).is_ok(),
            None => false,
        }
    } else {
        match target {
            Some(ps) => ps
                .send_control_response(&pending.request_id, reply)
                .await
                .inspect_err(|e| {
                    tracing::warn!(
                        target: "claudette::factory",
                        ask_id = %ask.ask_id,
                        error = %e,
                        "could not deliver the lead's decision"
                    );
                })
                .is_ok(),
            None => false,
        }
    };
    note_best_effort(app, &ask, |db| {
        log_note(&ask, asks::record_decided(db, &ask, decision, reason))
    });
    if !delivered {
        return Err(ToolError::new(
            codes::ASK_WITHDRAWN,
            "the decision was recorded but the member's session could not take it",
        ));
    }
    Ok(json!({ "ask_id": ask.ask_id, "decision": decision, "delivered": true }))
}

/// Mark the asks held for drained requests (`(tool_use_id, pending)`), so
/// their sessions stop being reported as waiting on the lead. Their
/// timeouts withdraw them. Sync: callers hold the agents lock.
pub(crate) fn note_drained<'a>(
    drained: impl IntoIterator<Item = (&'a str, &'a PendingPermission)>,
) {
    for (tool_use_id, pending) in drained {
        if pending.routed_to_lead {
            app_runtime()
                .member_asks
                .mark_drained(tool_use_id, &pending.request_id);
        }
    }
}

#[cfg(test)]
mod tests;
