use std::sync::Arc;

use tauri::{AppHandle, Emitter, State};

use claudette::agent::{
    AgentSession, acp_approval_response_allows,
    build_antigravity_approval_response_payload_with_option,
    build_antigravity_user_input_response_payload, build_codex_approval_response_payload,
    build_codex_user_input_response_payload, check_acp_approval, is_antigravity_acp_control_input,
    is_codex_approval_tool_name,
};

use claudette::remote_access::{Role, check_answer};

use crate::state::{AgentSessionState, AppState, PendingPermission};

/// Notify the tray and (optionally) the factory orchestrator when a session's
/// attention flag has cleared (no pending prompts remain). Factory callers that
/// synchronously update `NeedsAttention -> Running` pass `notify_factory = false`
/// to avoid racing with an async `on_attention_cleared` task.
fn notify_attention_cleared(app: Option<&AppHandle>, chat_session_id: &str, notify_factory: bool) {
    let Some(app) = app else {
        return;
    };
    crate::tray::rebuild_tray(app);
    if notify_factory {
        crate::commands::factory::orchestrator::on_attention_cleared(app, chat_session_id);
    }
}

/// Enforce the read-only permission ceiling for factory review and merge-review
/// sessions, and those of read-only bots, on every approval path (GUI, CLI IPC,
/// remote, and factory lead). Runs before touching `mcp_pending_replies` or
/// `pending_permissions` so a refused approval leaves the pending prompt intact.
/// Always reads the database, whatever this process remembers: another app
/// process may have started the bot or the review.
fn check_review_approval_ceiling(state: &AppState, session_id: &str) -> Result<(), String> {
    let db = claudette::db::Database::open(&state.db_path)
        .map_err(|e| format!("Could not check what this session is allowed to do: {e}"))?;
    match claudette::factory::orchestration::review_approval_refusal(&db, session_id)
        .map_err(|e| format!("Could not check what this session is allowed to do: {e}"))?
    {
        Some(refusal) => {
            if refusal == claudette::factory::orchestration::BOT_APPROVAL_REFUSED {
                crate::commands::workflow::note_bot_session(session_id);
            }
            Err(refusal.to_string())
        }
        None => Ok(()),
    }
}

pub(crate) async fn clear_attention_inner(
    app: &AppHandle,
    state: &AppState,
    chat_session_id: &str,
) -> Result<(), String> {
    let mut agents = state.agents.write().await;
    if let Some(session) = agents.get_mut(chat_session_id)
        && session.needs_attention
    {
        // Full reset (not just `needs_attention = false`) so the next
        // attention cycle on this session can fire its notification —
        // see AgentSessionState::reset_attention.
        session.reset_attention();
        drop(agents);
        notify_attention_cleared(Some(app), chat_session_id, true);
        return Ok(());
    }
    drop(agents);
    crate::commands::factory::orchestrator::on_attention_cleared(app, chat_session_id);
    Ok(())
}

#[tauri::command]
#[tracing::instrument(
    target = "claudette::chat",
    skip(app, state),
    fields(chat_session_id = %session_id),
)]
pub async fn clear_attention(
    session_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    clear_attention_inner(&app, state.inner(), &session_id).await
}

/// Resolve a pending AskUserQuestion `can_use_tool` request with the user's
/// (or factory lead's) answers. Callable from internal callers with `&AppHandle`
/// and `&AppState` without a `tauri::State` wrapper. `option_id` is the ACP
/// option the user pressed, when the client sends it. `remote` is the role of the
/// device that answers, `None` for anyone at this machine
/// (`claudette::remote_access::check_answer`).
pub(crate) async fn submit_agent_answer_inner(
    app: &AppHandle,
    state: &AppState,
    session_id: &str,
    tool_use_id: &str,
    answers: std::collections::HashMap<String, String>,
    annotations: Option<serde_json::Value>,
    option_id: Option<String>,
    remote: Option<Role>,
    notify_factory: bool,
) -> Result<(), String> {
    submit_agent_answer_core(
        Some(app),
        state,
        session_id,
        tool_use_id,
        answers,
        annotations,
        option_id,
        remote,
        notify_factory,
    )
    .await
}

async fn submit_agent_answer_core(
    app: Option<&AppHandle>,
    state: &AppState,
    session_id: &str,
    tool_use_id: &str,
    answers: std::collections::HashMap<String, String>,
    annotations: Option<serde_json::Value>,
    option_id: Option<String>,
    remote: Option<Role>,
    notify_factory: bool,
) -> Result<(), String> {
    // MCP-origin branch: when the question came from the `ask_user` MCP tool
    // the agent is suspended inside its tool call (not on the CLI's stdin), so
    // the answer must be routed to the awaiting oneshot, not a control_response.
    if state.is_mcp_pending(tool_use_id).await {
        // Return the answers map directly (keyed by question text), matching the
        // `ask_user` tool's documented contract. `annotations` is always null on
        // the MCP path (the card never sends it), so there's nothing to carry.
        return submit_mcp_answer(
            app,
            state,
            session_id,
            tool_use_id,
            "AskUserQuestion",
            serde_json::to_value(&answers).unwrap_or(serde_json::Value::Null),
            notify_factory,
        )
        .await;
    }

    // An ACP `interaction_*` "question" is a permission request: an answer
    // that selects a granting option is an approval, so it meets the review
    // ceiling like one. Read the ceiling before any lock (no SQLite under the
    // `agents` write lock); it fails only when the answer grants.
    let ceiling = check_review_approval_ceiling(state, session_id);

    // Validate everything BEFORE removing the pending entry: if the session
    // has been torn down or the entry maps to the wrong tool, the entry must
    // stay so the user (or the correct submit_* command) can still see it.
    let (pending, ps, cleared) = {
        let mut agents = state.agents.write().await;
        let session = agents.get_mut(session_id).ok_or("Session not found")?;
        if let Some(p) = session.pending_permissions.get(tool_use_id)
            && check_answer(remote, &p.original_input, &answers, option_id.as_deref())?.grants()
        {
            ceiling?;
        }
        // 1. Persistent session must be alive — otherwise nobody is reading
        //    stdin and the response would be discarded.
        let ps = session
            .persistent_session
            .clone()
            .ok_or("Agent session is not active")?;
        // 2. Tool kind must match — peek by reference.
        match session.pending_permissions.get(tool_use_id) {
            None => {
                let pending_ids: Vec<String> =
                    session.pending_permissions.keys().cloned().collect();
                return Err(format!(
                    "No pending permission request for tool_use_id {tool_use_id} (pending: {pending_ids:?})"
                ));
            }
            Some(p) if p.tool_name != "AskUserQuestion" => {
                return Err(format!(
                    "Pending tool for {tool_use_id} is {}, not AskUserQuestion",
                    p.tool_name
                ));
            }
            _ => {}
        }
        // 3. All checks passed — now it is safe to remove.
        let pending = session
            .pending_permissions
            .remove(tool_use_id)
            .expect("checked above");
        session.refresh_pending_attention();
        let cleared = !session.needs_attention;
        (pending, ps, cleared)
    };

    // Layer answers (and annotations, if any) onto the original input.
    let mut updated_input = pending.original_input.clone();
    if !updated_input.is_object() {
        updated_input = serde_json::Value::Object(serde_json::Map::new());
    }
    if pending.child_owned {
        claudette::agent::strip_subagent_run_id_in_place(&mut updated_input);
    }
    if let Some(obj) = updated_input.as_object_mut() {
        let answers_value =
            serde_json::to_value(&answers).map_err(|e| format!("Failed to encode answers: {e}"))?;
        obj.insert("answers".to_string(), answers_value);
        if let Some(ann) = annotations {
            obj.insert("annotations".to_string(), ann);
        }
    }

    let response = if is_antigravity_acp_control_input(&pending.original_input) {
        build_antigravity_user_input_response_payload(
            &pending.original_input,
            &answers,
            option_id.as_deref(),
        )?
    } else if pending
        .original_input
        .get("codexMethod")
        .and_then(serde_json::Value::as_str)
        .is_some()
    {
        build_codex_user_input_response_payload(&pending.original_input, &answers)?
    } else {
        serde_json::json!({
            "behavior": "allow",
            "updatedInput": updated_input,
        })
    };
    ps.send_control_response(&pending.request_id, response)
        .await?;
    if cleared {
        notify_attention_cleared(app, session_id, notify_factory);
    }
    Ok(())
}

/// Resolve a pending AskUserQuestion `can_use_tool` request with the user's
/// answers. `answers` is keyed by question text (matching the CLI's
/// `mapToolResultToToolResultBlockParam` expectation) and layered onto the
/// original tool input as `updatedInput`. The CLI then runs the tool's
/// `call(updatedInput)` which produces the real tool_result.
#[tauri::command]
#[tracing::instrument(
    target = "claudette::chat",
    skip(answers, annotations, option_id, app, state),
    fields(chat_session_id = %session_id, tool_use_id = %tool_use_id),
)]
pub async fn submit_agent_answer(
    session_id: String,
    tool_use_id: String,
    answers: std::collections::HashMap<String, String>,
    annotations: Option<serde_json::Value>,
    option_id: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    submit_agent_answer_inner(
        &app,
        state.inner(),
        &session_id,
        &tool_use_id,
        answers,
        annotations,
        option_id,
        None,
        true,
    )
    .await
}

/// Resolve a pending control that originated from a Claudette MCP tool
/// (`ask_user` / `request_review`) by sending `answer` to the awaiting bridge
/// handler's oneshot. Mirrors the validate-before-remove discipline of the CLI
/// path, but there is no `persistent_session` to reply to — the agent is
/// suspended inside its MCP tool call.
pub(crate) async fn submit_mcp_answer(
    app: Option<&AppHandle>,
    state: &AppState,
    session_id: &str,
    tool_use_id: &str,
    expected_tool: &str,
    answer: serde_json::Value,
    notify_factory: bool,
) -> Result<(), String> {
    // Validate before removing anything, against the session the caller
    // named: the pending control must be in that session, be the expected
    // kind, and its reply channel must belong to that same session. A
    // `tool_use_id` is broadcast to every paired device, so without these a
    // caller could name another (or a bogus) session and resolve a prompt
    // of a kind it isn't allowed to answer.
    let (pending, cleared) = {
        let mut agents = state.agents.write().await;
        let session = agents.get_mut(session_id).ok_or("Session not found")?;
        match session.pending_permissions.get(tool_use_id) {
            None => {
                return Err(format!(
                    "No pending MCP interaction for tool_use_id {tool_use_id}"
                ));
            }
            Some(p) if p.tool_name != expected_tool => {
                return Err(format!(
                    "Pending tool for {tool_use_id} is {}, not {expected_tool}",
                    p.tool_name
                ));
            }
            Some(_) => {}
        }
        let Some(pending) = state
            .take_mcp_reply_for_session(session_id, tool_use_id)
            .await
        else {
            return Err(format!(
                "No pending MCP interaction for tool_use_id {tool_use_id} in this session"
            ));
        };
        session.pending_permissions.remove(tool_use_id);
        session.refresh_pending_attention();
        (pending, !session.needs_attention)
    };
    tracing::info!(
        target: "claudette::agent_mcp",
        tool_use_id = %tool_use_id,
        expected_tool = %expected_tool,
        "routing user response to MCP interactive prompt"
    );
    // Send failing means the agent's tool call already returned (e.g. the
    // session was torn down and the receiver dropped) — nothing left to do.
    let _ = pending.reply.send(answer);
    if cleared {
        notify_attention_cleared(app, session_id, notify_factory);
    }
    Ok(())
}

fn build_attention_response(
    pending: &PendingPermission,
    approved: bool,
    reason: Option<String>,
    option_id: Option<&str>,
) -> Result<serde_json::Value, String> {
    if is_antigravity_acp_control_input(&pending.original_input) {
        return build_antigravity_approval_response_payload_with_option(
            &pending.original_input,
            approved,
            option_id,
        );
    }
    if is_codex_approval_tool_name(&pending.tool_name) {
        return build_codex_approval_response_payload(
            &pending.tool_name,
            &pending.original_input,
            approved,
        );
    }

    if approved {
        let updated_input = if pending.child_owned {
            claudette::agent::strip_subagent_run_id(&pending.original_input)
        } else {
            pending.original_input.clone()
        };
        Ok(serde_json::json!({
            "behavior": "allow",
            "updatedInput": updated_input,
        }))
    } else if super::review_posts::is_post(pending) {
        Ok(super::review_posts::denied_response(reason))
    } else if pending.tool_name != "ExitPlanMode" {
        Ok(claudette::tool_requests::denied_response(
            &pending.tool_name,
            reason.as_deref(),
        ))
    } else {
        let feedback = reason.unwrap_or_else(|| "Plan denied. Please revise the approach.".into());
        let message = format!(
            "{feedback}\n\nRevise the plan to address this feedback, then call ExitPlanMode again to present the updated plan for approval. Do not begin implementation until the user approves the revised plan."
        );
        Ok(serde_json::json!({
            "behavior": "deny",
            "message": message,
        }))
    }
}

/// Judge an ACP prompt's explicit `option_id` by what it will send, before the
/// pending entry is removed, so a refused answer leaves the prompt open. A
/// denial (`approved = false`) that names an option granting the request is
/// checked against the review ceiling (the `approved = true` case already
/// was), then refused as a mismatch for every session. So is an approval that
/// names no option when nothing allows the request once
/// (`check_acp_approval`). Other prompt kinds ignore `option_id`, so they pass
/// unchanged.
fn check_explicit_option(
    ceiling: &Result<(), String>,
    pending: &PendingPermission,
    approved: bool,
    option_id: Option<&str>,
) -> Result<(), String> {
    if !is_antigravity_acp_control_input(&pending.original_input) {
        return Ok(());
    }
    if !approved && acp_approval_response_allows(&pending.original_input, approved, option_id) {
        ceiling.clone()?;
    }
    check_acp_approval(&pending.original_input, approved, option_id)
}

fn is_user_approval_tool(pending: &PendingPermission) -> bool {
    claudette::tool_requests::is_approval_request(&pending.tool_name)
        || is_antigravity_acp_control_input(&pending.original_input)
}

pub(crate) fn is_synthetic_codex_plan_approval(pending: &PendingPermission) -> bool {
    pending.tool_name == "ExitPlanMode"
        && pending
            .original_input
            .get("codexSyntheticPlan")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
}

/// Resolve a pending approval-style `can_use_tool` request.
/// `approved=true` → allow with the model's original input (the CLI's
/// `call()` will save the plan and emit the real tool_result for Claude plan
/// approvals, while Codex receives an app-server protocol response).
/// `approved=false` → deny with the given reason (or a sensible default).
pub(crate) async fn submit_approval_response_inner(
    app: &AppHandle,
    state: &AppState,
    session_id: &str,
    tool_use_id: &str,
    approved: bool,
    reason: Option<String>,
    option_id: Option<String>,
    notify_factory: bool,
) -> Result<(), String> {
    submit_approval_response_core(
        Some(app),
        state,
        session_id,
        tool_use_id,
        approved,
        reason,
        option_id,
        notify_factory,
    )
    .await
}

pub(crate) async fn submit_approval_response_core(
    app: Option<&AppHandle>,
    state: &AppState,
    session_id: &str,
    tool_use_id: &str,
    approved: bool,
    reason: Option<String>,
    option_id: Option<String>,
    notify_factory: bool,
) -> Result<(), String> {
    // Review ceiling: factory review and merge-review sessions stay read-only
    // and can never be approved for write, command, or plan escalation, even
    // via raw IPC or MCP prompts. Check BEFORE touching pending state. A
    // denial whose explicit ACP option grants is caught by
    // `check_explicit_option` once the pending entry is in hand. The
    // ceiling is read here, before any lock, so SQLite is never opened
    // while the `agents` write lock is held; it fails only when it applies.
    let ceiling = check_review_approval_ceiling(state, session_id);
    // The other read-only ceiling, of a project-page pull request review: only
    // a post on its own pull request can be approved. Judged below, against
    // the pending request.
    let mut project_review = None;
    if approved {
        ceiling.clone()?;
        project_review = super::review_posts::ProjectReview::of(&state.db_path, session_id)?;
    }

    // MCP-origin branch: a `request_review` verdict routes to the awaiting
    // oneshot. The existing plan card surfaces "Approve" or a feedback textarea;
    // that feedback path is semantically "suggest changes", so map
    // approved=false WITH a non-empty note to `suggest` and reserve `deny` for
    // an explicit deny-without-note (not reachable from today's card, but kept
    // for completeness so the agent can tell the two apart).
    if state.is_mcp_pending(tool_use_id).await {
        let has_note = reason.as_deref().is_some_and(|r| !r.trim().is_empty());
        let verdict = match (approved, has_note) {
            (true, _) => "approve",
            (false, true) => "suggest",
            (false, false) => "deny",
        };
        return submit_mcp_answer(
            app,
            state,
            session_id,
            tool_use_id,
            "ExitPlanMode",
            serde_json::json!({ "verdict": verdict, "note": reason }),
            notify_factory,
        )
        .await;
    }

    // Same validate-before-remove pattern as submit_agent_answer — see that
    // function for the rationale.
    let (pending, ps, cleared) = {
        let mut agents = state.agents.write().await;
        let session = agents.get_mut(session_id).ok_or("Session not found")?;
        let is_synthetic = match session.pending_permissions.get(tool_use_id) {
            None => {
                let pending_ids: Vec<String> =
                    session.pending_permissions.keys().cloned().collect();
                return Err(format!(
                    "No pending permission request for tool_use_id {tool_use_id} (pending: {pending_ids:?})"
                ));
            }
            Some(p) if !is_user_approval_tool(p) => {
                return Err(format!(
                    "Pending tool for {tool_use_id} is {}, not an approval request",
                    p.tool_name
                ));
            }
            Some(p) => {
                if let Some(review) = &project_review {
                    review.check_approval(p)?;
                }
                check_explicit_option(&ceiling, p, approved, option_id.as_deref())?;
                is_synthetic_codex_plan_approval(p)
            }
        };
        let ps = if is_synthetic {
            None
        } else {
            Some(
                session
                    .persistent_session
                    .clone()
                    .ok_or("Agent session is not active")?,
            )
        };
        let pending = session
            .pending_permissions
            .remove(tool_use_id)
            .expect("checked above");
        session.refresh_pending_attention();
        let cleared = !session.needs_attention;
        (pending, ps, cleared)
    };
    // An approved plan ends plan mode: what the session reports to remote
    // callers follows, so their next message is not sent in plan mode.
    if approved && pending.tool_name == "ExitPlanMode" {
        state.turn_settings.plan_approved(session_id);
    }

    if is_synthetic_codex_plan_approval(&pending) {
        if cleared {
            notify_attention_cleared(app, session_id, notify_factory);
        }
        return Ok(());
    }

    let response = build_attention_response(&pending, approved, reason, option_id.as_deref())?;
    ps.expect("non-synthetic approvals require a persistent session")
        .send_control_response(&pending.request_id, response)
        .await?;
    // The lead, the CLI or a paired client may have answered: take the card
    // down in every window. A child's request reports this by itself.
    if let Some(app) = app
        && !pending.child_owned
    {
        let _ = app.emit(
            "subagent-control-resolved",
            serde_json::json!({"chat_session_id": session_id, "tool_use_id": tool_use_id}),
        );
    }
    if cleared {
        notify_attention_cleared(app, session_id, notify_factory);
    }
    Ok(())
}

#[tauri::command]
#[tracing::instrument(
    target = "claudette::chat",
    skip(reason, app, state),
    fields(chat_session_id = %session_id, tool_use_id = %tool_use_id, approved),
)]
pub async fn submit_plan_approval(
    session_id: String,
    tool_use_id: String,
    approved: bool,
    reason: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    submit_approval_response_inner(
        &app,
        state.inner(),
        &session_id,
        &tool_use_id,
        approved,
        reason,
        None,
        true,
    )
    .await
}

#[tauri::command]
#[tracing::instrument(
    target = "claudette::chat",
    skip(reason, option_id, app, state),
    fields(chat_session_id = %session_id, tool_use_id = %tool_use_id, approved),
)]
pub async fn submit_agent_approval(
    session_id: String,
    tool_use_id: String,
    approved: bool,
    reason: Option<String>,
    option_id: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    submit_approval_response_inner(
        &app,
        state.inner(),
        &session_id,
        &tool_use_id,
        approved,
        reason,
        option_id,
        true,
    )
    .await
}

/// Pending permission entries drained from a session while holding the agents
/// write lock, paired with the optional persistent `AgentSession` handle.
///
/// Keeping `ps` optional (and retaining each entry's `tool_use_id` key) ensures
/// MCP-origin prompts (`ask_user` / `request_review`) are still cancelled via
/// `AppState::take_mcp_reply` even when there is no persistent session, and
/// never send bogus `control_response` JSON to the CLI's stdin.
pub(crate) struct DrainedPermissions {
    pub(crate) ps: Option<Arc<AgentSession>>,
    pub(crate) items: Vec<(String, PendingPermission)>,
}

/// A new parent prompt does not cancel concurrently running child work.
pub(super) fn drain_parent_permissions(
    session: &mut AgentSessionState,
) -> Option<DrainedPermissions> {
    let items: Vec<(String, PendingPermission)> = session
        .pending_permissions
        .extract_if(|_, p| !p.child_owned)
        .collect();
    if items.is_empty() {
        return None;
    }
    session.refresh_pending_attention();
    Some(DrainedPermissions {
        ps: session.persistent_session.clone(),
        items,
    })
}

/// Synchronously drain any pending permission requests from `session` and
/// snapshot the optional [`AgentSession`] needed to deny CLI-origin entries.
/// Designed to be called while holding the agents write lock — does no async
/// work itself.
pub(crate) fn drain_pending_permissions(
    session: &mut AgentSessionState,
) -> Option<DrainedPermissions> {
    if session.pending_permissions.is_empty() {
        return None;
    }
    let items: Vec<(String, PendingPermission)> = session.pending_permissions.drain().collect();
    Some(DrainedPermissions {
        ps: session.persistent_session.clone(),
        items,
    })
}

/// Resolve every drained permission on cleanup/cancellation:
/// - MCP-origin prompts are cancelled by taking and dropping their reply
///   oneshot in `state.mcp_pending_replies` BEFORE touching CLI stdin (so
///   `block_on_interactive` wakes up cleanly and never hangs, and no bogus
///   `control_response` is ever written to `ps`).
/// - CLI-origin prompts receive a deny `control_response` via `ps`.
///
/// `chat_session_id` is the agents-map key the permissions were drained
/// from: only that session's MCP reply channels are taken, so a stale entry
/// under the same `tool_use_id` in another session can't cancel this one's.
///
/// Caller must have already released the agents lock.
pub(crate) async fn deny_drained_permissions(
    state: &AppState,
    chat_session_id: &str,
    drained: DrainedPermissions,
    reason: &str,
) {
    for (tool_use_id, pending) in drained.items {
        if let Some(mcp_reply) = state
            .take_mcp_reply_for_session(chat_session_id, &tool_use_id)
            .await
        {
            drop(mcp_reply);
            continue;
        }
        if is_synthetic_codex_plan_approval(&pending) {
            continue;
        }
        let Some(ref ps) = drained.ps else {
            continue;
        };
        let deny = build_attention_response(&pending, false, Some(reason.to_string()), None)
            .unwrap_or_else(|_| {
                serde_json::json!({
                    "behavior": "deny",
                    "message": reason,
                })
            });
        if let Err(e) = ps.send_control_response(&pending.request_id, deny).await {
            tracing::warn!(
                target: "claudette::chat",
                tool_name = %pending.tool_name,
                request_id = %pending.request_id,
                error = %e,
                "failed to deny pending tool on cleanup"
            );
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::state::AttentionKind;

    pub(crate) fn test_session(session_id: &str) -> AgentSessionState {
        AgentSessionState {
            workspace_id: String::new(),
            session_id: session_id.to_string(),
            turn_count: 1,
            active_pid: None,
            custom_instructions: None,
            needs_attention: false,
            attention_kind: None,
            attention_notification_sent: false,
            persistent_session: None,
            claude_remote_control: crate::state::ClaudeRemoteControlStatus::disabled(),
            claude_remote_control_monitor_pid: None,
            local_user_message_uuids: Default::default(),
            mcp_config_dirty: false,
            session_plan_mode: false,
            session_allowed_tools: Vec::new(),
            session_fast_mode: false,
            session_disable_1m_context: false,
            session_backend_hash: String::new(),
            session_additional_dirs: Vec::new(),
            pending_permissions: std::collections::HashMap::new(),
            running_background_tasks: Default::default(),
            background_wake_active: false,
            teardown: Default::default(),
            background_task_output_paths: std::collections::HashMap::new(),
            session_exited_plan: false,
            session_resolved_env: Default::default(),
            session_resolved_env_signature: String::new(),
            mcp_bridge: None,
            last_user_msg_id: None,
            posted_env_trust_warning: false,
            pending_history_prelude: None,
        }
    }

    #[tokio::test]
    async fn deny_drained_permissions_cancels_mcp_prompt_without_hanging() {
        let dir = tempfile::tempdir().unwrap();
        let registry = claudette::plugin_runtime::PluginRegistry::discover(dir.path());
        let state = AppState::new(
            dir.path().join("test.db"),
            dir.path().join("worktrees"),
            registry,
        );
        let rx = state
            .register_mcp_reply("mcp-tu-1".to_string(), "sess-1".to_string())
            .await;

        let mut session = test_session("sess-1");
        session.needs_attention = true;
        session.attention_kind = Some(AttentionKind::Ask);
        session.pending_permissions.insert(
            "mcp-tu-1".to_string(),
            PendingPermission {
                child_owned: false,
                request_id: "mcp-tu-1".to_string(),
                tool_name: "AskUserQuestion".to_string(),
                original_input: serde_json::json!({ "questions": [{ "question": "Proceed?" }] }),
            },
        );

        let drained = drain_parent_permissions(&mut session).expect("drained MCP prompt");
        assert!(session.pending_permissions.is_empty());
        assert!(!session.needs_attention);
        assert!(drained.ps.is_none());

        deny_drained_permissions(
            &state,
            "sess-1",
            drained,
            "User sent a new message instead of answering.",
        )
        .await;
        assert!(!state.is_mcp_pending("mcp-tu-1").await);
        // The awaiting bridge receiver must unblock immediately with RecvError.
        assert!(rx.await.is_err());
    }

    /// An app state whose database has a factory with a running review run
    /// in chat session `review-s`. Keep `dir` alive while `state` is used.
    fn review_session_state() -> (tempfile::TempDir, AppState) {
        use claudette::db::Database;
        use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
        use claudette::factory::recipe::default_recipe;
        use claudette::factory::runs::{PlanRun, mark_running, plan_run};
        use claudette::factory::state::{NewFactory, NewTask, create_task, move_task};
        use claudette::model::{
            AgentStatus, Repository, RoleKind, TaskStage, Workspace, WorkspaceStatus,
        };

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let db = Database::open(&db_path).unwrap();
        db.insert_repository(&Repository {
            id: "r1".into(),
            path: dir.path().to_string_lossy().into_owned(),
            name: "r1".into(),
            path_slug: "r1".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: Some("main".into()),
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        })
        .unwrap();
        for ws in ["lead-ws", "rev-ws"] {
            db.insert_workspace(&Workspace {
                id: ws.into(),
                repository_id: "r1".into(),
                name: ws.into(),
                branch_name: format!("b/{ws}"),
                worktree_path: Some(format!("/tmp/{ws}")),
                status: WorkspaceStatus::Active,
                agent_status: AgentStatus::Idle,
                status_line: String::new(),
                created_at: String::new(),
                sort_order: 0,
                input_values: None,
                sleeping: false,
                code_trust: claudette::model::CodeTrust::Trusted,
            })
            .unwrap();
        }
        let (f, _) = create_factory_with_lead(
            &db,
            NewFactory {
                repository_id: "r1".into(),
                lead_workspace_id: "lead-ws".into(),
                lead_session_id: None,
                name: "F".into(),
                goal: "G".into(),
                recipe: default_recipe(),
                permissions: Default::default(),
                max_workers: 2,
                budget_usd: None,
                delivery_mode: None,
                integration_branch: None,
            },
            Vec::new(),
            NewLeadRun {
                role_id: "lead".into(),
                agent: Default::default(),
                permission: "full".into(),
                chat_session_id: "lead-s".into(),
                choice_reason: None,
            },
        )
        .unwrap();
        let t = create_task(
            &db,
            NewTask {
                factory_id: f.id.clone(),
                title: "t".into(),
                ..Default::default()
            },
        )
        .unwrap();
        move_task(&db, &t.id, TaskStage::InFlight, None).unwrap();
        move_task(&db, &t.id, TaskStage::InReview, None).unwrap();
        let rev_session = "review-s";
        let rev_run = plan_run(
            &db,
            PlanRun {
                factory_id: f.id.clone(),
                task_id: Some(t.id.clone()),
                role_kind: RoleKind::Review,
                role_id: "review".into(),
                agent: Default::default(),
                permission: Some("review".into()),
                deadline_at: None,
                choice_reason: None,
                parent_run_id: None,
                case_insensitive_paths: false,
            },
        )
        .unwrap();
        mark_running(&db, &rev_run.id, "rev-ws", rev_session).unwrap();
        drop(db);

        let registry = claudette::plugin_runtime::PluginRegistry::discover(dir.path());
        let state = AppState::new(db_path, dir.path().join("worktrees"), registry);
        (dir, state)
    }

    /// Make `session` the tab of a workflow bot in `state`'s database. The
    /// bot's copy is unreadable, which counts as read-only.
    fn make_bot_session(state: &AppState, session: &str) {
        let db = claudette::db::Database::open(&state.db_path).unwrap();
        crate::commands::workflow::make_bot_session_for_test(&db, "rev-ws", session);
    }

    /// A read-only bot on Codex asks to run a command or change a file; every
    /// approval path goes through here.
    #[tokio::test]
    async fn a_write_cannot_be_approved_in_a_read_only_bots_session() {
        let (_dir, state) = review_session_state();
        let chat = {
            let db = claudette::db::Database::open(&state.db_path).unwrap();
            db.create_chat_session("rev-ws").unwrap().id
        };
        assert_eq!(check_review_approval_ceiling(&state, &chat), Ok(()));
        // From here on this process remembers which sessions are bots'. The bot
        // comes later and from elsewhere, as from a second app.
        {
            let db = claudette::db::Database::open(&state.db_path).unwrap();
            crate::commands::workflow::load_sessions_for_test(&db);
        }
        make_bot_session(&state, &chat);
        assert!(!crate::commands::workflow::may_be_bot_for_test(&chat));
        let mut session = test_session(&chat);
        session.needs_attention = true;
        for tool in ["CodexCommandApproval", "CodexFileChangeApproval"] {
            session.pending_permissions.insert(
                tool.to_string(),
                PendingPermission {
                    child_owned: false,
                    request_id: tool.to_string(),
                    tool_name: tool.to_string(),
                    original_input: serde_json::json!({}),
                },
            );
        }
        state.agents.write().await.insert(chat.clone(), session);
        for tool in ["CodexCommandApproval", "CodexFileChangeApproval"] {
            let approved =
                submit_approval_response_core(None, &state, &chat, tool, true, None, None, true);
            let err = approved.await.unwrap_err();
            assert!(
                err.starts_with("review_permission_ceiling"),
                "{tool}: {err}"
            );
        }
        let agents = state.agents.read().await;
        assert_eq!(agents[&chat].pending_permissions.len(), 2);
    }

    /// The bot is asked before the chat has any message of its own.
    #[tokio::test]
    async fn a_bots_message_leaves_the_workspaces_name_to_the_chat() {
        use crate::commands::chat::naming::claim_auto_rename;
        use crate::commands::factory::orchestrator::factory_session;

        let (_dir, state) = review_session_state();
        let db = claudette::db::Database::open(&state.db_path).unwrap();
        let bot = db.create_chat_session("rev-ws").unwrap().id;
        // What the host does with a bot's new tab.
        db.rename_chat_session(&bot, "Writer").unwrap();
        make_bot_session(&state, &bot);
        let info = factory_session(&db, &bot).unwrap();
        for _ in 0..2 {
            assert!(!claim_auto_rename(&db, "rev-ws", &info));
        }
        assert!(!db.is_branch_auto_rename_claimed("rev-ws").unwrap());
        assert!(!db.set_session_name_from_haiku(&bot, "Look at it").unwrap());

        let chat = db.create_chat_session("rev-ws").unwrap().id;
        let info = factory_session(&db, &chat).unwrap();
        assert!(claim_auto_rename(&db, "rev-ws", &info));
        assert!(!claim_auto_rename(&db, "rev-ws", &info), "only once");
    }

    /// Two apps on one database: this one loaded its sessions before the other
    /// started a read-only bot. Each limit is checked on a session of its own,
    /// because the first check that finds a bot remembers it.
    #[tokio::test]
    async fn another_apps_bot_is_limited_here_too() {
        use crate::commands::factory::orchestrator::{factory_session, session_level};
        use crate::commands::workflow::{
            is_bots_for_test, load_sessions_for_test, may_be_bot_for_test,
        };
        use claudette::agent_mcp::protocol::BridgePayload;

        let (_dir, state) = review_session_state();
        let db = claudette::db::Database::open(&state.db_path).unwrap();
        load_sessions_for_test(&db);
        let bot = || {
            let chat = db.create_chat_session("rev-ws").unwrap().id;
            make_bot_session(&state, &chat);
            assert!(!may_be_bot_for_test(&chat), "nothing told this app");
            chat
        };
        for requested in [None, Some("full"), Some("standard")] {
            let chat = bot();
            let info = factory_session(&db, &chat).unwrap();
            assert_eq!(info.effective_level(requested), "readonly");
            assert!(may_be_bot_for_test(&chat), "the hooks do not apply yet");
            let chat = bot();
            let level = session_level(&state.db_path, &chat, requested);
            assert_eq!(level.unwrap(), "readonly");
        }
        let monitor = BridgePayload::Monitor {
            task_id: "t".into(),
            until: None,
        };
        for payload in [
            monitor,
            BridgePayload::CronList,
            BridgePayload::FactoryToolList,
        ] {
            let chat = bot();
            assert_eq!(is_bots_for_test(&state.db_path, &chat, &payload), Ok(true));
        }
        let ordinary = db.create_chat_session("rev-ws").unwrap().id;
        assert_eq!(
            is_bots_for_test(&state.db_path, &ordinary, &BridgePayload::CronList),
            Ok(false)
        );
        let info = factory_session(&db, &ordinary).unwrap();
        assert_eq!(info.effective_level(None), "full");
        assert!(!may_be_bot_for_test(&ordinary));
    }

    #[test]
    fn an_approval_is_refused_when_the_ceiling_cannot_be_read() {
        let (dir, mut state) = review_session_state();
        state.db_path = dir.path().to_path_buf();
        assert!(check_review_approval_ceiling(&state, "any").is_err());
    }

    #[tokio::test]
    async fn submit_approval_response_enforces_review_permission_ceiling() {
        let (_dir, state) = review_session_state();
        let rev_session = "review-s";

        // Seed both an MCP request_review prompt and a synthetic plan prompt on the review session.
        let mcp_rx = state
            .register_mcp_reply("rev-mcp-1".to_string(), rev_session.to_string())
            .await;
        {
            let mut session = test_session(rev_session);
            session.needs_attention = true;
            session.attention_kind = Some(AttentionKind::Plan);
            session.pending_permissions.insert(
                "rev-mcp-1".to_string(),
                PendingPermission {
                    child_owned: false,
                    request_id: "rev-mcp-1".to_string(),
                    tool_name: "ExitPlanMode".to_string(),
                    original_input: serde_json::json!({ "plan": "edit files" }),
                },
            );
            session.pending_permissions.insert(
                "rev-syn-1".to_string(),
                PendingPermission {
                    child_owned: false,
                    request_id: "synthetic-codex-plan-rev-syn-1".to_string(),
                    tool_name: "ExitPlanMode".to_string(),
                    original_input: serde_json::json!({
                        "codexSyntheticPlan": true,
                        "codexPlanContent": "write changes",
                    }),
                },
            );
            state
                .agents
                .write()
                .await
                .insert(rev_session.to_string(), session);
        }

        // Approving EITHER prompt on a review session must be refused with
        // review_permission_ceiling and keep the pending prompts intact.
        for id in ["rev-mcp-1", "rev-syn-1"] {
            let err = submit_approval_response_core(
                None,
                &state,
                rev_session,
                id,
                true,
                None,
                None,
                true,
            )
            .await
            .unwrap_err();
            assert!(
                err.contains("review_permission_ceiling"),
                "expected review_permission_ceiling for {id}, got: {err}"
            );
        }
        assert!(state.is_mcp_pending("rev-mcp-1").await);
        {
            let agents = state.agents.read().await;
            let session = agents.get(rev_session).unwrap();
            assert_eq!(session.pending_permissions.len(), 2);
            assert!(session.needs_attention);
        }

        // Denying (approved = false) still works on both prompts.
        submit_approval_response_core(
            None,
            &state,
            rev_session,
            "rev-mcp-1",
            false,
            Some("Stay read-only.".into()),
            None,
            true,
        )
        .await
        .unwrap();
        let mcp_val = mcp_rx.await.unwrap();
        assert_eq!(mcp_val["verdict"], "suggest");
        assert_eq!(mcp_val["note"], "Stay read-only.");

        submit_approval_response_core(
            None,
            &state,
            rev_session,
            "rev-syn-1",
            false,
            Some("Stay read-only.".into()),
            None,
            true,
        )
        .await
        .unwrap();
        let agents = state.agents.read().await;
        let session = agents.get(rev_session).unwrap();
        assert!(session.pending_permissions.is_empty());
        assert!(!session.needs_attention);
        drop(agents);

        // An ACP prompt's explicit option id is judged by what it sends, not
        // by `approved`. These sessions have no live agent, so a response
        // that clears every check stops at "Agent session is not active"
        // with the prompt still pending; a refusal names its check.
        let plain_session = "plain-s";
        let acp_input = serde_json::json!({
            "acpMethod": "session/request_permission",
            "acpOptions": [
                { "optionId": "allow-1", "kind": "allow_once" },
                { "optionId": "always-1", "kind": "allow_always" },
                { "optionId": "reject-1", "kind": "reject_once" },
            ],
        });
        for sid in [rev_session, plain_session] {
            let mut session = test_session(sid);
            session.needs_attention = true;
            session.pending_permissions.insert(
                "acp-1".to_string(),
                PendingPermission {
                    child_owned: false,
                    request_id: "acp-req-1".to_string(),
                    tool_name: "Bash".to_string(),
                    original_input: acp_input.clone(),
                },
            );
            state.agents.write().await.insert(sid.to_string(), session);
        }
        let respond = |sid: &'static str, approved: bool, option: Option<&'static str>| {
            submit_approval_response_core(
                None,
                &state,
                sid,
                "acp-1",
                approved,
                None,
                option.map(String::from),
                true,
            )
        };
        let not_active = "Agent session is not active";
        for (sid, approved, option, expected) in [
            // Review session: a denial naming an allow option is an approval.
            (
                rev_session,
                false,
                Some("allow-1"),
                "review_permission_ceiling",
            ),
            (
                rev_session,
                false,
                Some("always-1"),
                "review_permission_ceiling",
            ),
            // Review session: rejecting by id, or an unknown id, still denies.
            (rev_session, false, Some("reject-1"), not_active),
            (rev_session, false, Some("missing"), not_active),
            // Review session: `approved = true` stays refused whatever the option.
            (
                rev_session,
                true,
                Some("reject-1"),
                "review_permission_ceiling",
            ),
            // Other sessions: the allow buttons work as before.
            (plain_session, true, Some("allow-1"), not_active),
            (plain_session, true, Some("always-1"), not_active),
            (plain_session, true, Some("missing"), not_active),
            // Other sessions: `approved` and the option must agree.
            (
                plain_session,
                false,
                Some("allow-1"),
                "approval_option_mismatch",
            ),
            (plain_session, false, Some("reject-1"), not_active),
            (plain_session, false, Some("missing"), not_active),
        ] {
            let err = respond(sid, approved, option).await.unwrap_err();
            assert!(
                err.contains(expected),
                "{sid} approved={approved} option={option:?}: expected {expected}, got: {err}"
            );
        }
        let agents = state.agents.read().await;
        for sid in [rev_session, plain_session] {
            assert!(
                agents[sid].pending_permissions.contains_key("acp-1"),
                "{sid} prompt must stay pending"
            );
        }
    }

    /// D103, for every caller, an older phone that sends no option id
    /// included: a plain approval goes through only when the agent offers a
    /// one-time one. Otherwise it is refused with the prompt still open, and
    /// naming the lasting option approves it.
    #[tokio::test]
    async fn a_plain_approval_never_takes_a_lasting_option() {
        let (_dir, state) = review_session_state();
        let once = serde_json::json!({ "optionId": "o", "kind": "Allow_Once" });
        let always =
            serde_json::json!({ "optionId": "a", "name": "Always", "kind": "allow_always" });
        let prompts = [
            ("both", serde_json::json!([always, once])),
            ("always", serde_json::json!([always])),
        ];
        let mut session = test_session("s");
        session.needs_attention = true;
        for (id, options) in prompts {
            session.pending_permissions.insert(
                id.to_string(),
                PendingPermission {
                    child_owned: false,
                    request_id: format!("req-{id}"),
                    tool_name: "CodexCommandApproval".to_string(),
                    original_input: serde_json::json!({
                        "acpMethod": "session/request_permission",
                        "acpOptions": options,
                    }),
                },
            );
        }
        state.agents.write().await.insert("s".into(), session);
        // No live agent: an answer past every check stops there.
        let sent = "Agent session is not active";
        for (id, option, expected) in [
            ("both", None, sent),
            ("always", None, "approval_option_required"),
            ("always", Some("missing"), "approval_option_required"),
            ("always", Some("a"), sent),
        ] {
            let err = submit_approval_response_core(
                None,
                &state,
                "s",
                id,
                true,
                None,
                option.map(String::from),
                true,
            )
            .await
            .unwrap_err();
            assert!(err.contains(expected), "{id} {option:?}: {err}");
        }
        let agents = state.agents.read().await;
        assert_eq!(agents["s"].pending_permissions.len(), 2);
        assert!(agents["s"].needs_attention);
    }

    /// An app state with a workspace made to review pull request 7, and that
    /// workspace's chat session.
    fn project_review_state() -> (tempfile::TempDir, AppState, String) {
        let (dir, state) = review_session_state();
        let session_id = {
            let db = claudette::db::Database::open(&state.db_path).unwrap();
            let mut ws = db.list_workspaces().unwrap().remove(0);
            ws.id = "pr-ws".into();
            ws.name = "review-7".into();
            ws.branch_name = "review-7".into();
            let link = claudette::db::NewReviewLink {
                number: 7,
                url: "https://github.com/o/r/pull/7",
                title: "t",
                head_sha: "a",
            };
            db.insert_review_workspace(&ws, link).unwrap();
            db.default_session_id_for_workspace("pr-ws")
                .unwrap()
                .unwrap()
        };
        (dir, state, session_id)
    }

    /// In a project-page review only a post on the reviewed pull request can be
    /// approved, judged again when it is approved. Denying always works. No
    /// session has a live agent, so an answer past every check stops at "Agent
    /// session is not active".
    #[tokio::test]
    async fn submit_approval_response_allows_only_the_own_post_in_a_project_review() {
        let (_dir, state, session_id) = project_review_state();
        let refused = "review_permission_ceiling";
        let not_active = "Agent session is not active";
        let cases = [
            (
                "Bash",
                "gh pr comment https://github.com/o/r/pull/7 --body 'ok'",
                not_active,
            ),
            (
                "Bash",
                "gh pr comment https://github.com/o/r/pull/8 --body 'ok'",
                refused,
            ),
            (
                "Bash",
                "gh pr comment https://github.com/o/r/pull/7 --body 'ok'; git push",
                refused,
            ),
            ("Bash", "gh pr comment 7 --body 'ok'", refused),
            ("Bash", "git push", refused),
            (
                "CodexCommandApproval",
                "/bin/zsh -lc 'gh pr review https://github.com/o/r/pull/7 --approve'",
                not_active,
            ),
            ("CodexCommandApproval", "/bin/zsh -lc 'git push'", refused),
            ("CodexFileChangeApproval", "", refused),
            ("CodexPermissionsApproval", "", refused),
            ("ExitPlanMode", "", not_active),
        ];
        let mut session = test_session(&session_id);
        for (i, (tool, command, _)) in cases.iter().enumerate() {
            session.pending_permissions.insert(
                format!("t{i}"),
                PendingPermission {
                    child_owned: false,
                    request_id: format!("r{i}"),
                    tool_name: tool.to_string(),
                    original_input: serde_json::json!({ "command": command }),
                },
            );
        }
        state
            .agents
            .write()
            .await
            .insert(session_id.clone(), session);
        for (i, (tool, command, expected)) in cases.iter().enumerate() {
            let id = format!("t{i}");
            for (approved, expected) in [(true, *expected), (false, not_active)] {
                let err = submit_approval_response_core(
                    None,
                    &state,
                    &session_id,
                    &id,
                    approved,
                    None,
                    None,
                    true,
                )
                .await
                .unwrap_err();
                assert!(
                    err.contains(expected),
                    "{tool} `{command}` approved={approved}: expected {expected}, got: {err}"
                );
            }
        }
        let agents = state.agents.read().await;
        assert_eq!(agents[&session_id].pending_permissions.len(), cases.len());
    }

    /// A post asked for by a child agent, or while no turn runs, is judged
    /// again when it is approved, and only the exact post reaches the agent.
    #[tokio::test]
    async fn approving_a_child_owned_post_goes_through_the_same_check() {
        use tokio::io::AsyncBufReadExt;

        const URL: &str = "https://github.com/o/r/pull/7";
        let (_dir, state, session_id) = project_review_state();
        assert_eq!(
            super::super::review_posts::post_url(&state.db_path, &session_id, "Bash").as_deref(),
            Some(URL)
        );
        let (ps, stdin, _events) = claudette::agent::PersistentSession::new_in_memory_for_test(1);
        let mut session = test_session(&session_id);
        session.persistent_session = Some(Arc::new(AgentSession::from_claude_code(ps)));
        let post = format!("gh pr comment {URL} --body 'ok'");
        for (id, command) in [("push", "git push"), ("post", post.as_str())] {
            session.pending_permissions.insert(
                id.to_string(),
                PendingPermission {
                    child_owned: true,
                    request_id: format!("req-{id}"),
                    tool_name: "Bash".to_string(),
                    original_input: serde_json::json!({
                        "command": command,
                        "subagent_run_id": "worker-1",
                    }),
                },
            );
        }
        state
            .agents
            .write()
            .await
            .insert(session_id.clone(), session);

        let approve = |id: &'static str| {
            submit_approval_response_core(None, &state, &session_id, id, true, None, None, true)
        };
        let err = approve("push").await.unwrap_err();
        assert!(err.contains("review_permission_ceiling"), "{err}");
        approve("post").await.unwrap();

        // The refused approval wrote nothing: the first line answers the post.
        let mut line = String::new();
        tokio::io::BufReader::new(stdin)
            .read_line(&mut line)
            .await
            .unwrap();
        let sent: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(sent["response"]["request_id"], "req-post");
        assert_eq!(
            sent["response"]["response"],
            serde_json::json!({ "behavior": "allow", "updatedInput": { "command": post } })
        );
        let agents = state.agents.read().await;
        let pending = &agents[&session_id].pending_permissions;
        assert_eq!(pending.keys().collect::<Vec<_>>(), ["push"]);
    }

    /// Any other declined tool request is neither a post nor a plan.
    #[test]
    fn declining_a_tool_request_says_what_was_declined() {
        for (tool, input) in [
            ("Bash", serde_json::json!({ "command": "git push" })),
            ("mcp__db__query", serde_json::json!({ "sql": "x" })),
        ] {
            let pending = PendingPermission {
                child_owned: true,
                request_id: "r".into(),
                tool_name: tool.into(),
                original_input: input.clone(),
            };
            assert!(is_user_approval_tool(&pending));
            let deny =
                build_attention_response(&pending, false, Some("not now".into()), None).unwrap();
            assert_eq!(
                deny["message"],
                format!("This {tool} request was not approved: not now")
            );
            let allow = build_attention_response(&pending, true, None, None).unwrap();
            assert_eq!(allow["updatedInput"], input);
        }
    }

    /// Declining a post answers the tool call as a declined post, not as a plan
    /// to revise.
    #[test]
    fn declining_a_post_tells_the_agent_why() {
        let pending = PendingPermission {
            child_owned: false,
            request_id: "r".into(),
            tool_name: "Bash".into(),
            original_input: serde_json::json!({ "command": "gh pr review 7 --approve" }),
        };
        let deny = |reason: Option<&str>| {
            build_attention_response(&pending, false, reason.map(String::from), None).unwrap()
        };
        assert_eq!(deny(Some("too harsh"))["message"], "Not posted: too harsh");
        for response in [deny(None), deny(Some(" "))] {
            assert_eq!(response["behavior"], "deny");
            let message = response["message"].as_str().unwrap();
            assert!(message.contains("declined") && !message.contains("plan"));
        }
        let allow = build_attention_response(&pending, true, None, None).unwrap();
        assert_eq!(allow["updatedInput"], pending.original_input);
    }

    /// An ACP `interaction_*` question is a permission request: on a review
    /// session an answer selecting a granting option is refused by the
    /// ceiling with the prompt kept, while reject answers, unmatched answers
    /// and genuine questions still go through. Sessions have no live agent,
    /// so an answer past every check stops at "Agent session is not active".
    #[tokio::test]
    async fn submit_agent_answer_enforces_review_permission_ceiling_on_acp_permissions() {
        let (_dir, state) = review_session_state();
        let rev_session = "review-s";
        let plain_session = "plain-s";
        let acp_question = serde_json::json!({
            "acpMethod": "session/request_permission",
            "acpOptions": [
                { "optionId": "allow-1", "name": "Allow", "kind": "allow_once" },
                { "optionId": "always-1", "name": "Always", "kind": "allow_always" },
                { "optionId": "reject-1", "name": "Deny", "kind": "reject_once" },
            ],
            "questions": [{ "id": "interaction", "question": "Proceed?" }],
        });
        let genuine_question = serde_json::json!({
            "questions": [{ "question": "Which file?", "options": [{ "label": "a.rs" }] }],
        });
        for sid in [rev_session, plain_session] {
            let mut session = test_session(sid);
            session.needs_attention = true;
            for (id, input) in [("acp-q", &acp_question), ("plain-q", &genuine_question)] {
                session.pending_permissions.insert(
                    id.to_string(),
                    PendingPermission {
                        child_owned: false,
                        request_id: format!("{id}-req"),
                        tool_name: "AskUserQuestion".to_string(),
                        original_input: input.clone(),
                    },
                );
            }
            state.agents.write().await.insert(sid.to_string(), session);
        }
        let not_active = "Agent session is not active";
        for (sid, id, answer, expected) in [
            (rev_session, "acp-q", "Allow", "review_permission_ceiling"),
            (
                rev_session,
                "acp-q",
                "always-1",
                "review_permission_ceiling",
            ),
            (rev_session, "acp-q", "Deny", not_active),
            (rev_session, "acp-q", "something else", not_active),
            (rev_session, "plain-q", "a.rs", not_active),
            (plain_session, "acp-q", "Allow", not_active),
            (plain_session, "plain-q", "a.rs", not_active),
        ] {
            let answers =
                std::collections::HashMap::from([("Proceed?".to_string(), answer.to_string())]);
            let err =
                submit_agent_answer_core(None, &state, sid, id, answers, None, None, None, true)
                    .await
                    .unwrap_err();
            assert!(
                err.contains(expected),
                "{sid} {id} answer={answer}: expected {expected}, got: {err}"
            );
        }
        let agents = state.agents.read().await;
        for sid in [rev_session, plain_session] {
            assert_eq!(agents[sid].pending_permissions.len(), 2, "{sid}");
        }
    }

    /// A remote answer that may last needs an Approver, and one that fits two
    /// options is refused for everyone. Both keep the prompt. An answer past
    /// every check stops at "Agent session is not active".
    #[tokio::test]
    async fn a_refused_answer_keeps_the_prompt() {
        let (_dir, state) = review_session_state();
        let mut session = test_session("plain-s");
        session.pending_permissions.insert(
            "q".into(),
            PendingPermission {
                child_owned: false,
                request_id: "r".into(),
                tool_name: "AskUserQuestion".into(),
                original_input: serde_json::json!({
                    "acpMethod": "session/request_permission",
                    "acpOptions": [
                        { "optionId": "once", "name": "Allow", "kind": "allow_once" },
                        { "optionId": "always", "name": "Always", "kind": "allow_always" },
                        { "optionId": "also", "name": "Always", "kind": "allow_once" },
                    ],
                }),
            },
        );
        let sid = "plain-s".to_string();
        state.agents.write().await.insert(sid.clone(), session);
        let not_active = "Agent session is not active";
        for (role, answer, option, expected) in [
            (Some(Role::Collaborator), "always", None, "Approver role"),
            (
                Some(Role::Collaborator),
                "Allow",
                Some("always"),
                "Approver role",
            ),
            (Some(Role::Collaborator), "Allow", None, not_active),
            (Some(Role::Approver), "always", None, not_active),
            (None, "Always", None, "answer_ambiguous"),
            (None, "Always", Some("always"), not_active),
        ] {
            let answers = std::collections::HashMap::from([("q".into(), answer.to_string())]);
            let option = option.map(String::from);
            let err = submit_agent_answer_core(
                None, &state, &sid, "q", answers, None, option, role, true,
            )
            .await
            .unwrap_err();
            assert!(err.contains(expected), "{role:?} {answer}: {err}");
        }
        assert_eq!(state.agents.read().await[&sid].pending_permissions.len(), 1);

        // With an agent to answer, the option chosen by id is what it gets.
        let (ps, stdin, _in_tx) = claudette::agent::PersistentSession::new_in_memory_for_test(9002);
        let ps = Arc::new(AgentSession::from_claude_code(ps));
        let mut agents = state.agents.write().await;
        agents.get_mut(&sid).unwrap().persistent_session = Some(ps);
        drop(agents);
        let answers = std::collections::HashMap::from([("q".into(), "Always".to_string())]);
        let id = Some("also".to_string());
        submit_agent_answer_core(None, &state, &sid, "q", answers, None, id, None, true)
            .await
            .unwrap();
        let mut line = String::new();
        let mut stdin = tokio::io::BufReader::new(stdin);
        tokio::io::AsyncBufReadExt::read_line(&mut stdin, &mut line)
            .await
            .unwrap();
        assert!(line.contains(r#""optionId":"also""#), "{line}");
    }

    /// `victim` has a pending MCP plan review (`tu-plan`). `bystander` is
    /// another live session carrying a stale entry under the same id, so
    /// only the reply channel's own session can tell them apart.
    async fn state_with_pending_plan() -> (
        AppState,
        tokio::sync::oneshot::Receiver<serde_json::Value>,
        tempfile::TempDir,
    ) {
        use crate::ipc::tests::fresh_agent_state;
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(
            dir.path().join("claudette.db"),
            dir.path().join("worktrees"),
            claudette::plugin_runtime::PluginRegistry::discover(dir.path()),
        );
        {
            let mut agents = state.agents.write().await;
            let mut victim = fresh_agent_state("cli-victim", None);
            victim.pending_permissions.insert(
                "tu-plan".into(),
                PendingPermission {
                    child_owned: false,
                    request_id: "tu-plan".into(),
                    tool_name: "ExitPlanMode".into(),
                    original_input: serde_json::json!({}),
                },
            );
            let mut bystander = fresh_agent_state("cli-other", None);
            bystander.pending_permissions.insert(
                "tu-plan".into(),
                victim.pending_permissions["tu-plan"].clone(),
            );
            agents.insert("victim".into(), victim);
            agents.insert("bystander".into(), bystander);
        }
        let rx = state
            .register_mcp_reply("tu-plan".into(), "victim".into())
            .await;
        (state, rx, dir)
    }

    #[tokio::test]
    async fn an_mcp_prompt_is_answered_only_through_its_own_session_and_kind() {
        let (state, mut rx, _dir) = state_with_pending_plan().await;
        let approve = || serde_json::json!({"verdict": "approve"});

        // Another session, or one that doesn't exist, can't resolve it.
        for session in ["bystander", "no-such-session"] {
            let err = submit_mcp_answer(
                None,
                &state,
                session,
                "tu-plan",
                "ExitPlanMode",
                approve(),
                false,
            )
            .await
            .unwrap_err();
            assert!(
                err.contains("tu-plan") || err.contains("not found"),
                "{err}"
            );
        }
        // The right session but the wrong kind (an answer, not an approval).
        let err = submit_mcp_answer(
            None,
            &state,
            "victim",
            "tu-plan",
            "AskUserQuestion",
            approve(),
            false,
        )
        .await
        .unwrap_err();
        assert!(err.contains("not AskUserQuestion"), "{err}");

        // Nothing was consumed by the refused attempts.
        assert!(state.is_mcp_pending("tu-plan").await);
        assert!(rx.try_recv().is_err());
        assert!(
            state.agents.read().await["victim"]
                .pending_permissions
                .contains_key("tu-plan")
        );

        submit_mcp_answer(
            None,
            &state,
            "victim",
            "tu-plan",
            "ExitPlanMode",
            approve(),
            false,
        )
        .await
        .unwrap();
        assert_eq!(rx.await.unwrap(), approve());
        assert!(!state.is_mcp_pending("tu-plan").await);
    }

    /// Cleanup cancels only the drained session's own MCP reply channels:
    /// a stale entry under the same id in another session leaves the real
    /// owner's prompt waiting.
    #[tokio::test]
    async fn draining_one_session_does_not_cancel_another_sessions_mcp_prompt() {
        let (state, mut rx, _dir) = state_with_pending_plan().await;
        let drained = {
            let mut agents = state.agents.write().await;
            drain_pending_permissions(agents.get_mut("bystander").unwrap()).unwrap()
        };
        deny_drained_permissions(&state, "bystander", drained, "Session reset.").await;
        assert!(state.is_mcp_pending("tu-plan").await);
        assert!(rx.try_recv().is_err());

        let drained = {
            let mut agents = state.agents.write().await;
            drain_pending_permissions(agents.get_mut("victim").unwrap()).unwrap()
        };
        deny_drained_permissions(&state, "victim", drained, "Session reset.").await;
        assert!(!state.is_mcp_pending("tu-plan").await);
        assert!(rx.await.is_err());
    }

    #[tokio::test]
    async fn submit_agent_answer_strips_subagent_run_id_from_claude_updated_input() {
        use tokio::io::AsyncBufReadExt;

        let dir = tempfile::tempdir().unwrap();
        let registry = claudette::plugin_runtime::PluginRegistry::discover(dir.path());
        let state = AppState::new(
            dir.path().join("test.db"),
            dir.path().join("worktrees"),
            registry,
        );
        let (ps, stdin_reader, _in_tx) =
            claudette::agent::PersistentSession::new_in_memory_for_test(9001);
        let ps = Arc::new(AgentSession::from_claude_code(ps));

        let mut session = test_session("sess-child");
        session.persistent_session = Some(ps);
        session.needs_attention = true;
        session.attention_kind = Some(AttentionKind::Ask);
        session.pending_permissions.insert(
            "subagent-approval-1-req-9".to_string(),
            PendingPermission {
                child_owned: true,
                request_id: "req-9".to_string(),
                tool_name: "AskUserQuestion".to_string(),
                original_input: serde_json::json!({
                    "subagent_run_id": "worker-9",
                    "questions": [{ "question": "Proceed?", "options": [{ "label": "Yes" }] }]
                }),
            },
        );
        state
            .agents
            .write()
            .await
            .insert("sess-child".to_string(), session);

        let answers =
            std::collections::HashMap::from([("Proceed?".to_string(), "Yes".to_string())]);
        submit_agent_answer_core(
            None,
            &state,
            "sess-child",
            "subagent-approval-1-req-9",
            answers,
            None,
            None,
            None,
            true,
        )
        .await
        .expect("submit child answer");

        let mut reader = tokio::io::BufReader::new(stdin_reader);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let parsed: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(parsed["type"], "control_response");
        assert_eq!(parsed["response"]["request_id"], "req-9");
        assert_eq!(parsed["response"]["response"]["behavior"], "allow");
        assert_eq!(
            parsed["response"]["response"]["updatedInput"]["answers"]["Proceed?"],
            "Yes"
        );
        assert!(
            parsed["response"]["response"]["updatedInput"]
                .get("subagent_run_id")
                .is_none()
        );
    }
}
