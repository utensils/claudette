//! `clear_attention`, `submit_agent_answer`, `submit_agent_approval` and
//! `submit_plan_approval`: answer the interactive cards over the CLI socket.
//! Replies go
//! through `backend::mcp_bridge::answer`, the path the window's buttons use,
//! after validation, so a stale or mismatched prompt is an
//! error to the CLI instead of a toast.

use std::collections::HashMap;

use claudette::db::Database;
use serde_json::{Value, json};

use super::ipc::{Ctx, db, session_id_param};
use crate::backend::agent_runtime::{Pending, PermissionChoice, PromptKind, Reply, ReplyTo};
use crate::backend::mcp_bridge::{self, AnswerError};

pub const METHODS: &[&str] = &[
    "clear_attention",
    "submit_agent_answer",
    "submit_agent_approval",
    "submit_plan_approval",
];

/// The params key a factory shell's session id travels in.
const CALLER_PARAM: &str = "caller_session_id";

/// Refuse prompt-answering and attention-clearing calls from any active
/// factory session's shell: subagents cannot self-approve, and leads must use
/// their audited `run_respond` tool. Owner terminals (no caller id) and
/// ordinary sessions pass.
pub fn check_interaction_caller(db: &Database, p: &Value) -> Result<(), String> {
    let caller = p
        .get(CALLER_PARAM)
        .or_else(|| p.get("CLAUDETTE_SESSION_ID"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(caller) = caller else {
        return Ok(());
    };
    let info =
        claudette::factory::orchestration::session_info(db, caller).map_err(|e| e.to_string())?;
    if info
        .active_run
        .as_ref()
        .is_some_and(|run| run.role_kind == claudette::model::RoleKind::Lead)
    {
        return Err(
            "factory lead sessions cannot answer prompts or clear attention via raw CLI IPC; \
             use the audited MCP `run_respond` tool instead"
                .to_string(),
        );
    }
    if info.reviewer || info.active_run.is_some() {
        return Err(
            "factory subagents cannot answer prompts or clear attention via CLI IPC; \
             wait for the factory lead"
                .to_string(),
        );
    }
    Ok(())
}

pub async fn dispatch(ctx: &Ctx, method: &str, p: &Value) -> Option<Result<Value, String>> {
    if !METHODS.contains(&method) {
        return None;
    }
    let guard = p.clone();
    if let Err(e) = db(ctx, move |db| check_interaction_caller(db, &guard)).await {
        return Some(Err(e));
    }
    Some(match method {
        "clear_attention" => session_id_param(p).map(|cs| {
            ctx.worker.runtime.mark_attention_cleared(&cs);
            crate::backend::factory::live::orchestrator::on_attention_cleared(&ctx.worker, &cs);
            json!({ "ok": true })
        }),
        "submit_agent_answer" => answer(ctx, p).await,
        "submit_plan_approval" => approval(ctx, p, true).await,
        _ => approval(ctx, p, false).await,
    })
}

fn tool_use_id(p: &Value) -> Result<String, String> {
    p.get("tool_use_id")
        .or_else(|| p.get("toolUseId"))
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| "missing tool_use_id".to_string())
}

/// Take the pending prompt or fail with an error naming what was missing.
fn take(ctx: &Ctx, cs: &str, id: &str) -> Result<Pending, String> {
    ctx.worker.runtime.take_pending(cs, id).ok_or_else(|| {
        let ids = ctx.worker.runtime.pending_ids(cs);
        format!("No pending permission request for tool_use_id {id} (pending: {ids:?})")
    })
}

/// Put the prompt back and answer it through the window's reply path,
/// reporting instead of toasting.
async fn deliver(
    ctx: &Ctx,
    cs: String,
    id: String,
    pending: Pending,
    reply: Reply,
    option_id: Option<&str>,
) -> Result<Value, String> {
    ctx.worker.runtime.restore_pending(id.clone(), pending);
    match mcp_bridge::answer_result_with_option(&ctx.worker, &cs, &id, reply, option_id).await {
        Ok(()) => Ok(json!({ "ok": true })),
        Err(AnswerError::NotPending) => Err(format!(
            "No pending permission request for tool_use_id {id} (pending: {:?})",
            ctx.worker.runtime.pending_ids(&cs)
        )),
        Err(AnswerError::Failed(e)) => Err(e),
    }
}

async fn answer(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let cs = session_id_param(p)?;
    let id = tool_use_id(p)?;
    let answers: HashMap<String, String> = p
        .get("answers")
        .cloned()
        .ok_or_else(|| "missing answers".to_string())
        .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))?;
    let annotations = p.get("annotations").cloned();
    let mut pending = take(ctx, &cs, &id)?;
    if pending.kind != PromptKind::Question {
        let tool = pending.tool_name.clone();
        ctx.worker.runtime.restore_pending(id.clone(), pending);
        return Err(format!(
            "Pending tool for {id} is {tool}, not AskUserQuestion"
        ));
    }
    // Enforce the factory review approval ceiling on ACP permission questions
    // submitted via `submit_agent_answer`.
    if claudette::agent::acp_user_input_response_allows(&pending.input, &answers) {
        let c = cs.clone();
        let check =
            db(
                ctx,
                move |db| match claudette::factory::orchestration::review_approval_refusal(db, &c)
                    .map_err(|e| {
                    format!("Failed to check factory review ceiling: {e}")
                })? {
                    Some(refusal) => Err(refusal.to_string()),
                    None => Ok(()),
                },
            )
            .await;
        if let Err(refusal) = check {
            ctx.worker.runtime.restore_pending(id, pending);
            return Err(refusal);
        }
    }
    // Annotations ride in the updated input of a plain CLI reply.
    if let Some(ann) = annotations
        && matches!(pending.reply_to, ReplyTo::Control { .. })
        && !claudette::agent::is_acp_control_input(&pending.input)
        && pending.input.get("codexMethod").is_none()
        && let Some(obj) = pending.input.as_object_mut()
    {
        obj.insert("annotations".into(), ann);
    }
    deliver(ctx, cs, id, pending, Reply::Answers(answers), None).await
}

/// Validate `option_id` against the pending prompt's offered options (or known
/// canonical identifiers for non-ACP prompts) so contradictory inputs such as
/// `approved=true, option_id="reject_always"` are rejected and never create
/// persistent repository-wide grants.
fn resolve_permission_choice(
    pending: &Pending,
    approved: bool,
    option_id: Option<&str>,
) -> Result<PermissionChoice, String> {
    let Some(opt) = option_id else {
        return Ok(if approved {
            PermissionChoice::AllowOnce
        } else {
            PermissionChoice::Deny
        });
    };
    if claudette::agent::is_acp_control_input(&pending.input) {
        if let Some(err) =
            claudette::agent::acp_approval_option_mismatch(&pending.input, approved, Some(opt))
        {
            return Err(err);
        }
        let options = pending
            .input
            .get("acpOptions")
            .and_then(Value::as_array)
            .ok_or_else(|| "ACP prompt has no offered options".to_string())?;
        let matched = options
            .iter()
            .find(|o| o.get("optionId").and_then(Value::as_str) == Some(opt))
            .ok_or_else(|| format!("Unknown permission option_id: {opt}"))?;
        let kind = matched.get("kind").and_then(Value::as_str).unwrap_or("");
        return match (approved, kind) {
            (true, "allow_always") => Ok(PermissionChoice::AlwaysAllow),
            (true, "allow_once") => Ok(PermissionChoice::AllowOnce),
            (false, "reject_once" | "reject_always") => Ok(PermissionChoice::Deny),
            (true, "reject_once" | "reject_always") => Err(format!(
                "Contradictory approval: approved=true cannot select rejecting option `{opt}`"
            )),
            (false, "allow_once" | "allow_always") => Err(format!(
                "Contradictory denial: approved=false cannot select allowing option `{opt}`"
            )),
            _ => Err(format!("Unsupported ACP option kind `{kind}` for `{opt}`")),
        };
    }
    // Non-ACP permission prompts: accept only exact canonical option IDs.
    match opt.to_ascii_lowercase().as_str() {
        "allow_always" | "always_allow" => {
            if approved {
                Ok(PermissionChoice::AlwaysAllow)
            } else {
                Err(format!(
                    "Contradictory denial: approved=false cannot select `{opt}`"
                ))
            }
        }
        "allow_once" | "allow" => {
            if approved {
                Ok(PermissionChoice::AllowOnce)
            } else {
                Err(format!(
                    "Contradictory denial: approved=false cannot select `{opt}`"
                ))
            }
        }
        "deny" | "reject" | "reject_once" | "reject_always" => {
            if approved {
                Err(format!(
                    "Contradictory approval: approved=true cannot select `{opt}`"
                ))
            } else {
                Ok(PermissionChoice::Deny)
            }
        }
        _ => Err(format!("Unknown permission option_id: {opt}")),
    }
}

/// `submit_agent_approval` and `submit_plan_approval`.
async fn approval(ctx: &Ctx, p: &Value, plan_only: bool) -> Result<Value, String> {
    let cs = session_id_param(p)?;
    let id = tool_use_id(p)?;
    let approved = p
        .get("approved")
        .and_then(Value::as_bool)
        .ok_or("missing approved")?;
    let accept_edits = p
        .get("accept_edits")
        .or_else(|| p.get("acceptEdits"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let option_id = p
        .get("option_id")
        .or_else(|| p.get("optionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let reason = p.get("reason").and_then(Value::as_str).map(String::from);
    if approved {
        let c = cs.clone();
        db(
            ctx,
            move |db| match claudette::factory::orchestration::review_approval_refusal(db, &c)
                .map_err(|e| format!("Failed to check factory review ceiling: {e}"))?
            {
                Some(refusal) => Err(refusal.to_string()),
                None => Ok(()),
            },
        )
        .await?;
    }
    let pending = take(ctx, &cs, &id)?;
    let reply = match pending.kind {
        PromptKind::Plan => {
            if let Some(opt) = option_id.as_deref()
                && claudette::agent::is_acp_control_input(&pending.input)
                && let Some(err) = claudette::agent::acp_approval_option_mismatch(
                    &pending.input,
                    approved,
                    Some(opt),
                )
            {
                ctx.worker.runtime.restore_pending(id.clone(), pending);
                return Err(err);
            }
            Reply::Plan {
                approved,
                accept_edits,
                feedback: reason,
            }
        }
        PromptKind::Permission if !plan_only => {
            let choice = match resolve_permission_choice(&pending, approved, option_id.as_deref()) {
                Ok(c) => c,
                Err(e) => {
                    ctx.worker.runtime.restore_pending(id.clone(), pending);
                    return Err(e);
                }
            };
            Reply::permission(choice, reason.as_deref())
        }
        PromptKind::Permission => {
            let tool = pending.tool_name.clone();
            ctx.worker.runtime.restore_pending(id.clone(), pending);
            return Err(format!(
                "Pending tool for {id} is {tool}, not a plan approval request"
            ));
        }
        PromptKind::Question => {
            let tool = pending.tool_name.clone();
            ctx.worker.runtime.restore_pending(id.clone(), pending);
            return Err(format!(
                "Pending tool for {id} is {tool}, not an approval request"
            ));
        }
    };
    deliver(ctx, cs, id, pending, reply, option_id.as_deref()).await
}

#[cfg(test)]
mod option_tests {
    use super::*;

    fn pending(input: Value) -> Pending {
        let (tx, _rx) = tokio::sync::oneshot::channel();
        Pending {
            chat_session_id: "cs".into(),
            workspace_id: "ws".into(),
            tool_name: "Bash".into(),
            input,
            kind: PromptKind::Permission,
            reply_to: ReplyTo::Mcp(tx),
        }
    }

    #[test]
    fn rejects_contradictory_reject_always_with_approved_true() {
        let p = pending(json!({}));
        assert!(resolve_permission_choice(&p, true, Some("reject_always")).is_err());
        assert!(resolve_permission_choice(&p, true, Some("arbitrary_always_id")).is_err());
        assert_eq!(
            resolve_permission_choice(&p, true, Some("allow_always")).unwrap(),
            PermissionChoice::AlwaysAllow
        );
        assert_eq!(
            resolve_permission_choice(&p, false, Some("reject_always")).unwrap(),
            PermissionChoice::Deny
        );
    }

    #[test]
    fn validates_acp_option_id_against_offered_options() {
        let p = pending(json!({
            "acpMethod": "session/request_permission",
            "acpOptions": [
                { "optionId": "opt-allow-once", "kind": "allow_once", "name": "Allow once" },
                { "optionId": "opt-allow-always", "kind": "allow_always", "name": "Always allow" },
                { "optionId": "opt-reject-always", "kind": "reject_always", "name": "Always reject" }
            ]
        }));
        assert!(resolve_permission_choice(&p, true, Some("opt-reject-always")).is_err());
        assert!(resolve_permission_choice(&p, true, Some("opt-unknown")).is_err());
        assert_eq!(
            resolve_permission_choice(&p, true, Some("opt-allow-always")).unwrap(),
            PermissionChoice::AlwaysAllow
        );
        assert_eq!(
            resolve_permission_choice(&p, true, Some("opt-allow-once")).unwrap(),
            PermissionChoice::AllowOnce
        );
        assert_eq!(
            resolve_permission_choice(&p, false, Some("opt-reject-always")).unwrap(),
            PermissionChoice::Deny
        );
    }
}
