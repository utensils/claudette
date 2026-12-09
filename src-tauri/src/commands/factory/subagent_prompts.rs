//! Lead-mediated inspection and answering of pending subagent prompts
//! (questions, plans, and tool/command approvals).
//!
//! Keeps prompt routing, review permission ceiling enforcement, immediate
//! attention clearing, and audit logging in one focused module instead of
//! growing `agent_tools.rs`, `orchestrator.rs`, or `interaction.rs`.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use claudette::agent_mcp::tools::factory::{ToolError, codes};
use claudette::db::Database;
use claudette::factory::orchestration as orch;
use claudette::factory::prompts::{classify_prompt, summarize_prompt};
use claudette::factory::runs;
use claudette::model::{
    FactoryEventKind, PendingRequestKind, PendingRequestSummary, PendingSubagentRequest, RoleKind,
    RunStatus,
};

use super::host::Host;
use crate::state::AppState;

/// One pending interactive prompt held on a live chat session.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SessionPendingPrompt {
    pub request_id: String,
    pub tool_name: String,
    pub input: Value,
}

/// The lead's reply to a pending subagent prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PromptReply {
    Answer {
        answers: HashMap<String, String>,
    },
    Approval {
        approved: bool,
        reason: Option<String>,
    },
}

/// Parsed input for [`respond_with`].
#[derive(Debug, Clone)]
pub(crate) struct RespondInput {
    pub run_id: String,
    pub request_id: String,
    pub answers: Option<HashMap<String, String>>,
    pub approved: Option<bool>,
    pub note: Option<String>,
}

/// Compact result returned to the lead after answering a subagent prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct RespondOutcome {
    pub run_id: String,
    pub request_id: String,
    pub kind: PendingRequestKind,
    pub remaining_pending: usize,
    pub attention_cleared: bool,
}

/// List pending interactive prompts across active subagent runs in `factory_id`
/// (or one specific subagent run when `run_id` is `Some`).
pub(crate) async fn list_pending_with(
    host: &Host,
    factory_id: &str,
    run_id: Option<&str>,
) -> Result<Vec<PendingSubagentRequest>, ToolError> {
    let candidates = {
        let db = Database::open(host.db_path())?;
        let mut out = Vec::new();
        for run in runs::list_runs(&db, factory_id)? {
            if run.role_kind == RoleKind::Lead {
                continue;
            }
            if !matches!(
                run.status,
                RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
            ) {
                continue;
            }
            if let Some(target) = run_id
                && run.id != target
            {
                continue;
            }
            if let Some(session_id) = run.chat_session_id.clone() {
                out.push((run, session_id));
            }
        }
        out
    };

    let mut requests = Vec::new();
    for (run, session_id) in candidates {
        for prompt in host.pending_requests(&session_id).await {
            let kind = classify_prompt(&prompt.tool_name, &prompt.input);
            requests.push(PendingSubagentRequest {
                run_id: run.id.clone(),
                task_id: run.task_id.clone(),
                role: run.role.clone(),
                request_id: prompt.request_id,
                kind,
                tool_name: prompt.tool_name,
                input: prompt.input,
            });
        }
    }
    requests.sort_by(|a, b| {
        a.run_id
            .cmp(&b.run_id)
            .then_with(|| a.request_id.cmp(&b.request_id))
    });
    Ok(requests)
}

/// Compact pending prompt summaries for `factory_status`. Best-effort: returns
/// an empty list if reading fails so status snapshots never fail on this field.
pub(crate) async fn pending_summaries_with(
    host: &Host,
    factory_id: &str,
) -> Vec<PendingRequestSummary> {
    list_pending_with(host, factory_id, None)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|req| PendingRequestSummary {
            summary: summarize_prompt(&req.tool_name, &req.input),
            run_id: req.run_id,
            request_id: req.request_id,
            kind: req.kind,
        })
        .collect()
}

/// Answer or approve/deny a pending subagent prompt on behalf of the lead.
///
/// Enforces:
/// - target run belongs to `factory_id` and is a subagent (`role_kind != Lead`);
/// - reply shape (`answers` vs `approved`) matches the pending prompt's kind;
/// - review ceiling: `RoleKind::Review` and `RoleKind::MergeReview` runs NEVER
///   accept `approved: true` (refused with `review_permission_ceiling`);
/// - immediate `NeedsAttention -> Running` transition when no pending prompts
///   remain on that session;
/// - `FactoryEventKind::Note` (`"lead_responded"`) audit event.
pub(crate) async fn respond_with(
    host: &Host,
    factory_id: &str,
    input: RespondInput,
) -> Result<RespondOutcome, ToolError> {
    let (run, session_id) = {
        let db = Database::open(host.db_path())?;
        let Some(run) = db.get_factory_run(&input.run_id)? else {
            return Err(ToolError::new(
                "not_found",
                format!("run {} not found", input.run_id),
            ));
        };
        if run.factory_id != factory_id {
            return Err(ToolError::new(
                "not_found",
                format!("run {} not found", input.run_id),
            ));
        }
        if run.role_kind == RoleKind::Lead {
            return Err(ToolError::new(
                "invalid",
                "run_respond: cannot respond to the lead's own run",
            ));
        }
        let Some(session_id) = run.chat_session_id.clone() else {
            return Err(ToolError::new(
                "invalid",
                format!("run {} has no active chat session", run.id),
            ));
        };
        (run, session_id)
    };

    let pending = host
        .pending_requests(&session_id)
        .await
        .into_iter()
        .find(|p| p.request_id == input.request_id)
        .ok_or_else(|| {
            ToolError::new(
                "not_found",
                format!(
                    "no pending request {:?} on run {}",
                    input.request_id, run.id
                ),
            )
        })?;

    let is_codex_synthetic_plan = pending.tool_name == "ExitPlanMode"
        && pending
            .input
            .get("codexSyntheticPlan")
            .and_then(Value::as_bool)
            == Some(true);

    let kind = classify_prompt(&pending.tool_name, &pending.input);
    let reply = match kind {
        PendingRequestKind::Question => {
            let Some(answers) = input.answers else {
                return Err(ToolError::new(
                    "invalid",
                    "this pending request is a question; pass `answers` keyed by question text",
                ));
            };
            PromptReply::Answer { answers }
        }
        PendingRequestKind::Plan | PendingRequestKind::Approval => {
            let Some(approved) = input.approved else {
                return Err(ToolError::new(
                    "invalid",
                    format!(
                        "this pending request is a {}; pass `approved` (true or false)",
                        kind.as_str()
                    ),
                ));
            };
            if matches!(run.role_kind, RoleKind::Review | RoleKind::MergeReview) && approved {
                return Err(ToolError::new(
                    codes::REVIEW_PERMISSION_CEILING,
                    "review and merge-review runs are read-only: you may answer their questions \
                     or deny with guidance (approved: false), never approve file edits, commands, \
                     plans, or permission escalations",
                ));
            }
            if approved && kind == PendingRequestKind::Approval {
                super::lead_ceiling::check_lead_approval(host, &run, &pending)?;
            }
            PromptReply::Approval {
                approved,
                reason: input.note.clone(),
            }
        }
    };

    let remaining_pending = host
        .respond_to_request(&session_id, &input.request_id, reply)
        .await
        .map_err(|e| ToolError::new("respond_failed", e))?;

    let attention_cleared = {
        let db = Database::open(host.db_path())?;
        let cleared = if remaining_pending == 0 {
            orch::set_attention(&db, &run.id, false)?.is_some()
        } else {
            false
        };
        if is_codex_synthetic_plan && let Some(approved) = input.approved {
            let _ = db.set_app_setting(
                &format!("plan_mode:{session_id}"),
                if approved { "false" } else { "true" },
            );
        }
        let action_label = match (kind, input.approved) {
            (PendingRequestKind::Question, _) => "Lead answered question",
            (_, Some(true)) => "Lead approved request",
            (_, Some(false)) => "Lead denied request",
            (_, None) => "Lead responded to request",
        };
        let body = match input
            .note
            .as_deref()
            .and_then(|n| orch::one_line_cut(n, orch::WAKE_SUMMARY_CHARS))
        {
            Some(note_line) => format!("{action_label}: {note_line}"),
            None => action_label.to_string(),
        };
        db.insert_factory_event(
            &run.factory_id,
            run.task_id.as_deref(),
            Some(&run.id),
            FactoryEventKind::Note,
            &body,
            Some(&json!({
                "event": orch::LEAD_RESPONDED,
                "run_id": run.id,
                "request_id": input.request_id,
                "kind": kind.as_str(),
                "approved": input.approved,
                "note": input.note,
            })),
        )?;
        cleared
    };

    host.emit_factory_updated(factory_id);

    // Codex synthetic plan approvals occur after Codex has already ended its
    // turn and gone idle; clearing the pending prompt does not send anything on
    // stdin. Mirror `PendingControlCards.tsx` by dispatching the follow-up turn
    // with the updated `plan_mode` so the subagent resumes work instead of
    // sitting idle in `Running`.
    if is_codex_synthetic_plan && let Some(approved) = input.approved {
        let mut spec = super::orchestrator::send_spec_for_run(&run);
        spec.plan_mode = Some(!approved);
        let continuation = if approved {
            "Implement the plan.".to_string()
        } else {
            let feedback = input
                .note
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Plan denied. Please revise the approach.");
            format!(
                "{feedback}\n\nRevise the plan to address this feedback. Do not begin implementation."
            )
        };
        super::orchestrator::send_checked(host, &run, &session_id, &continuation, &spec)
            .await
            .map_err(|e| ToolError::new(e.code, e.message))?;
    }

    Ok(RespondOutcome {
        run_id: run.id,
        request_id: input.request_id,
        kind,
        remaining_pending,
        attention_cleared,
    })
}

/// Real Tauri host implementation: snapshot pending prompts on `chat_session_id`.
pub(crate) async fn tauri_pending_requests(
    app: &AppHandle,
    chat_session_id: &str,
) -> Vec<SessionPendingPrompt> {
    let state = app.state::<AppState>();
    let agents = state.agents.read().await;
    let Some(session) = agents.get(chat_session_id) else {
        return Vec::new();
    };
    let mut out: Vec<SessionPendingPrompt> = session
        .pending_permissions
        .iter()
        .map(|(tool_use_id, p)| SessionPendingPrompt {
            request_id: tool_use_id.clone(),
            tool_name: p.tool_name.clone(),
            input: p.original_input.clone(),
        })
        .collect();
    out.sort_by(|a, b| a.request_id.cmp(&b.request_id));
    out
}

/// Real Tauri host implementation: route a lead reply through the shared chat
/// interaction core and return how many pending prompts remain on the session.
pub(crate) async fn tauri_respond_to_request(
    app: &AppHandle,
    chat_session_id: &str,
    request_id: &str,
    reply: PromptReply,
) -> Result<usize, String> {
    let state = app.state::<AppState>();
    match reply {
        PromptReply::Answer { answers } => {
            crate::commands::chat::interaction::submit_agent_answer_inner(
                app,
                state.inner(),
                chat_session_id,
                request_id,
                answers,
                None,
                false,
            )
            .await?;
        }
        PromptReply::Approval { approved, reason } => {
            crate::commands::chat::interaction::submit_approval_response_inner(
                app,
                state.inner(),
                chat_session_id,
                request_id,
                approved,
                reason,
                None,
                false,
            )
            .await?;
        }
    }
    let agents = state.agents.read().await;
    Ok(agents
        .get(chat_session_id)
        .map_or(0, |s| s.pending_permissions.len()))
}
