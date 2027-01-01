//! The owner's side of a task's review loop: the round table the task
//! drawer reads, the answer to a loop that stopped to ask, and a task's
//! own loop. Thin: parse, call `claudette::factory::review_rounds`, then
//! announce the factory and wake its lead. Owner surface only: there is no
//! agent tool for any of these (the IPC methods are owner-only).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use tauri::{AppHandle, State};

use claudette::db::Database;
use claudette::factory::lua_workflow::{
    AfterReviewAction, AfterReviewDiffContext, AfterReviewFindingsContext, AfterReviewHookContext,
    AfterReviewTaskContext,
};
use claudette::factory::review_loop::LoopInput;
use claudette::factory::review_rounds::{
    self as rounds, AnswerOutcome, LoopAnswer, REVIEW_LOOP_ASK, REVIEW_ROUND_RESOLVED,
    ReviewRoundDetail, RoundResolved,
};
use claudette::factory::{FactoryError, approval, journal, recipe, state as fstate};
use claudette::model::factory::FindingPriority;
use claudette::model::factory_review_loop::{LoopReason, LoopStep, MAX_AUTO_ROUNDS};
use claudette::model::{FactoryEvent, FactoryEventKind, ReviewerReport, TaskStage};

use super::host::Host;
use super::lua_workflow;
use super::manage::{CmdResult, FactoryHost, TauriHost};
use super::orchestrator::effective_task_base_branch;
use crate::state::AppState;

static RESOLVE_LOCKS: LazyLock<std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Default::default);

/// Per-factory lock serializing `review::resolve_rounds` so concurrent callers
/// wait until any in-flight Lua `after_review` hook and owner-approval gate
/// have committed before reading the resolved round state.
pub(crate) fn resolve_rounds_lock(factory_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    RESOLVE_LOCKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(factory_id.to_string())
        .or_default()
        .clone()
}

/// Side effects produced by Lua `after_review` and `require_owner_approval`
/// enforcement for a batch of newly resolved review rounds.
#[derive(Debug, Default)]
pub(crate) struct AfterReviewEffects {
    /// Task ids whose loop-generated ask was superseded by Lua (`Approve` or `Fix`).
    pub suppressed_ask_tasks: HashSet<String>,
    /// Extra owner notifications `(title, is_approval)` triggered by Lua hooks.
    pub owner_notifications: Vec<(String, bool)>,
    /// Whether any Lua post-review override should wake the lead.
    pub wake_lead: bool,
}

/// Evaluate the Lua `after_review` hook and enforce `require_owner_approval`
/// tightening for every round just resolved by `rounds::resolve::sweep`.
pub(crate) async fn apply_lua_after_review_with(
    host: &Host,
    factory_id: &str,
    resolved_rounds: &[rounds::resolve::ResolvedRound],
) -> AfterReviewEffects {
    let mut effects = AfterReviewEffects::default();
    let factory = match Database::open(host.db_path())
        .ok()
        .and_then(|db| fstate::get_factory(&db, factory_id).ok())
    {
        Some(f) if f.recipe.workflow_lua.is_some() => f,
        _ => return effects,
    };

    let has_after_review_hook = factory
        .recipe
        .workflow_lua
        .as_deref()
        .and_then(|src| claudette::factory::lua_workflow::parse_lua_workflow(src).ok())
        .is_some_and(|summary| summary.hooks.iter().any(|h| h == "after_review"));

    let base_branch = if has_after_review_hook {
        let repo = Database::open(host.db_path())
            .ok()
            .and_then(|db| db.get_repository(&factory.repository_id).ok().flatten());
        match repo.as_ref() {
            Some(r) => effective_task_base_branch(&factory, r).await,
            None => String::new(),
        }
    } else {
        String::new()
    };

    for r in resolved_rounds {
        let (task, worktree) = {
            let Ok(db) = Database::open(host.db_path()) else {
                continue;
            };
            let Ok(task) = fstate::get_task(&db, &r.task_id) else {
                continue;
            };
            let wt = task.workspace_id.as_deref().and_then(|ws_id| {
                db.list_workspaces()
                    .ok()?
                    .into_iter()
                    .find(|w| w.id == ws_id)
                    .and_then(|w| w.worktree_path)
            });
            (task, wt)
        };

        let diff_ctx = match worktree.as_deref() {
            Some(wt) if has_after_review_hook && !base_branch.is_empty() => {
                lua_workflow::collect_diff_context(wt, &base_branch).await
            }
            _ => Default::default(),
        };

        let Ok(db) = Database::open(host.db_path()) else {
            continue;
        };
        let Ok(state) = rounds::task_loop(&db, &factory.recipe, &task, None) else {
            continue;
        };
        let Some(round_view) = state
            .rounds
            .iter()
            .rev()
            .find(|rv| rv.opened.round == r.round)
        else {
            continue;
        };
        let Some(round_resolved) = round_view.resolved.clone() else {
            continue;
        };
        if round_resolved.abandoned || !round_resolved.record.counts {
            continue;
        }

        let verdict = round_resolved
            .result_run_id
            .as_deref()
            .and_then(|id| db.get_factory_run(id).ok().flatten())
            .and_then(|run| run.report)
            .and_then(|val| serde_json::from_value::<ReviewerReport>(val).ok())
            .map(|rep| rep.verdict.as_str().to_string())
            .unwrap_or_else(|| {
                if round_resolved.open_blocking == 0 {
                    "approve".to_string()
                } else {
                    "changes_requested".to_string()
                }
            });

        let mut p0 = 0u32;
        let mut p1 = 0u32;
        let mut p2 = 0u32;
        let mut finding_files = Vec::new();
        for entry in &round_resolved.findings {
            match entry.finding.priority {
                Some(FindingPriority::P0) => p0 = p0.saturating_add(1),
                Some(FindingPriority::P1) => p1 = p1.saturating_add(1),
                Some(FindingPriority::P2) => p2 = p2.saturating_add(1),
                Some(FindingPriority::P3) | None => {}
            }
            if !entry.finding.path.is_empty() && !finding_files.contains(&entry.finding.path) {
                finding_files.push(entry.finding.path.clone());
            }
        }

        let orig_lines = round_resolved.record.growth.map_or_else(
            || diff_ctx.added_lines.saturating_add(diff_ctx.removed_lines),
            |g| u32::try_from(g.original_lines).unwrap_or(u32::MAX),
        );
        let fix_lines = round_resolved
            .record
            .growth
            .map_or(0, |g| u32::try_from(g.fix_lines).unwrap_or(u32::MAX));
        let files = if !diff_ctx.files.is_empty() {
            diff_ctx.files
        } else {
            finding_files
        };

        let ctx = AfterReviewHookContext {
            task: AfterReviewTaskContext {
                id: task.id.clone(),
                title: task.title.clone(),
                risk: task.risk.as_str().to_string(),
            },
            round: r.round,
            auto_rounds: state.allowed(),
            verdict: verdict.clone(),
            findings: AfterReviewFindingsContext {
                p0,
                p1,
                p2,
                blocking: round_resolved.open_blocking,
                total: round_resolved
                    .record
                    .merged
                    .blocking
                    .saturating_add(round_resolved.record.merged.nits),
            },
            diff: AfterReviewDiffContext {
                orig_lines,
                fix_lines,
                files,
            },
        };

        let decision = if has_after_review_hook {
            lua_workflow::apply_after_review_hook(&db, &factory, &task, &ctx)
        } else {
            None
        };
        let mut effective_step = round_resolved.record.step.clone();

        if let Some(dec) = &decision {
            match dec.action {
                AfterReviewAction::Default => {}
                AfterReviewAction::AskOwner => {
                    let reason = LoopReason::RoundCap { rounds: r.round };
                    let mut updated = round_resolved.clone();
                    updated.record.step = Some(LoopStep::AskOwner {
                        reason: reason.clone(),
                    });
                    effective_step = updated.record.step.clone();
                    write_updated_round_resolved(
                        &db,
                        factory_id,
                        &task.id,
                        &round_view.key,
                        &updated,
                        "ask_owner",
                    );
                    if !round_view.ask_open {
                        let detail = dec
                            .reason
                            .as_deref()
                            .unwrap_or("Lua workflow after_review requested owner input");
                        let offered = state.run_round_offered();
                        let ask_body = format!(
                            "Lua workflow on \u{201c}{}\u{201d} needs your call (round {}): {detail}. Answer in the task drawer, or with {}.",
                            task.title.lines().next().unwrap_or(&task.title).trim(),
                            r.round,
                            rounds::resolve::answer_command(factory_id, &task.id, offered)
                        );
                        let ask_data = serde_json::json!({
                            "event": REVIEW_LOOP_ASK,
                            "run_id": round_view.key,
                            "round": r.round,
                            "rounds_done": state.counted(),
                            "rounds_allowed": state.allowed(),
                            "reason": reason,
                            "reason_text": detail,
                            "open_blocking": updated.open_blocking,
                            "options": rounds::resolve::answer_options(offered),
                            "commands": rounds::resolve::answer_commands(factory_id, &task.id, offered),
                            "lua_after_review": true,
                        });
                        if db
                            .insert_factory_event(
                                factory_id,
                                Some(&task.id),
                                Some(&round_view.key),
                                FactoryEventKind::OwnerAction,
                                &ask_body,
                                Some(&ask_data),
                            )
                            .is_ok()
                        {
                            effects.owner_notifications.push((ask_body, false));
                        }
                    }
                    effects.wake_lead = true;
                }
                AfterReviewAction::Approve => {
                    // Security ceiling: `Approve` only ends the review loop cleanly;
                    // owner-approval and standing-permission gates still apply.
                    let target_step = if round_resolved.open_blocking == 0 {
                        LoopStep::Converged
                    } else {
                        LoopStep::AcceptOpen
                    };
                    if round_resolved.record.step.as_ref() != Some(&target_step) {
                        let mut updated = round_resolved.clone();
                        updated.record.step = Some(target_step.clone());
                        effective_step = updated.record.step.clone();
                        write_updated_round_resolved(
                            &db,
                            factory_id,
                            &task.id,
                            &round_view.key,
                            &updated,
                            "approve",
                        );
                    }
                    if r.asked {
                        effects.suppressed_ask_tasks.insert(task.id.clone());
                    }
                    effects.wake_lead = true;
                }
                AfterReviewAction::Fix => {
                    if r.round < MAX_AUTO_ROUNDS
                        && round_resolved.record.step != Some(LoopStep::FixThenReview)
                    {
                        if state.review_loop.is_some()
                            && state.counted() >= state.allowed()
                            && let Ok(role) =
                                recipe::resolve_role(&factory.recipe, &round_view.opened.role_id)
                        {
                            lua_workflow::apply_review_auto_rounds_override(
                                &db,
                                &factory,
                                &task,
                                &role,
                                state.counted().saturating_add(1).min(MAX_AUTO_ROUNDS),
                            );
                        }
                        let mut updated = round_resolved.clone();
                        updated.record.step = Some(LoopStep::FixThenReview);
                        effective_step = updated.record.step.clone();
                        write_updated_round_resolved(
                            &db,
                            factory_id,
                            &task.id,
                            &round_view.key,
                            &updated,
                            "fix",
                        );
                        if r.asked {
                            effects.suppressed_ask_tasks.insert(task.id.clone());
                        }
                    }
                    effects.wake_lead = true;
                }
            }
        }

        // Security ceiling enforcement for `select_review`'s
        // `require_owner_approval = true`: when the factory has
        // `auto_approve_tasks` enabled and this round just passed, move the
        // task to `AwaitingApproval` and open an owner action so neither the
        // state machine nor `move_task_for_agent` can auto-approve it.
        let round_passed = matches!(
            effective_step,
            Some(LoopStep::Converged | LoopStep::AcceptOpen)
        ) || (effective_step.is_none()
            && verdict == "approve"
            && round_resolved.open_blocking == 0);
        if round_passed
            && factory.permissions.auto_approve_tasks
            && lua_workflow::task_requires_owner_approval(&db, factory_id, &task.id)
        {
            enforce_owner_approval_gate(&db, factory_id, &task, &mut effects);
        }
    }

    effects
}

/// Idempotent catch-up for `require_owner_approval` tightening: if another
/// concurrent `resolve_rounds` call already resolved a round while its
/// post-processing was in flight, ensure any passed `InReview` task whose
/// `select_review` hook required owner approval is moved to `AwaitingApproval`
/// with an open owner action before `state_machine::advance_with` can run.
pub(crate) fn enforce_pending_owner_approvals_with(
    host: &Host,
    factory_id: &str,
) -> Vec<(String, bool)> {
    let Ok(db) = Database::open(host.db_path()) else {
        return Vec::new();
    };
    let Ok(factory) = fstate::get_factory(&db, factory_id) else {
        return Vec::new();
    };
    if factory.recipe.workflow_lua.is_none() || !factory.permissions.auto_approve_tasks {
        return Vec::new();
    }
    let Ok(tasks) = fstate::list_tasks(&db, factory_id) else {
        return Vec::new();
    };
    let mut effects = AfterReviewEffects::default();
    for task in tasks
        .iter()
        .filter(|t| t.stage == TaskStage::InReview && t.blocked_reason.is_none())
    {
        if !lua_workflow::task_requires_owner_approval(&db, factory_id, &task.id) {
            continue;
        }
        let Ok(state) = rounds::task_loop(&db, &factory.recipe, task, None) else {
            continue;
        };
        let Some(latest) = state.latest() else {
            continue;
        };
        let Some(resolved) = latest.resolved.as_ref() else {
            continue;
        };
        if resolved.abandoned || !resolved.record.counts {
            continue;
        }
        let round_passed = matches!(
            resolved.record.step,
            Some(LoopStep::Converged | LoopStep::AcceptOpen)
        ) || (resolved.record.step.is_none() && resolved.open_blocking == 0);
        if round_passed {
            enforce_owner_approval_gate(&db, factory_id, task, &mut effects);
        }
    }
    effects.owner_notifications
}

fn write_updated_round_resolved(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    round_key: &str,
    resolved: &RoundResolved,
    action: &str,
) {
    let mut data = serde_json::to_value(resolved).unwrap_or_else(|_| serde_json::json!({}));
    if let serde_json::Value::Object(ref mut map) = data {
        map.insert("event".into(), REVIEW_ROUND_RESOLVED.into());
        map.insert("run_id".into(), round_key.into());
        map.insert("lua_after_review_action".into(), action.into());
    }
    let body = format!(
        "Review round {} updated by Lua workflow after_review ({action})",
        resolved.record.round
    );
    if let Err(e) = db.insert_factory_event(
        factory_id,
        Some(task_id),
        Some(round_key),
        FactoryEventKind::Note,
        &body,
        Some(&data),
    ) {
        tracing::warn!(
            target: "claudette::factory",
            factory_id,
            task_id,
            round_key,
            error = %e,
            "could not record Lua after_review round update"
        );
    }
}

fn enforce_owner_approval_gate(
    db: &Database,
    factory_id: &str,
    task: &claudette::model::FactoryTask,
    effects: &mut AfterReviewEffects,
) {
    let Ok(mut current) = fstate::get_task(db, &task.id) else {
        return;
    };
    if current.stage == TaskStage::InFlight
        && let Ok(moved) = fstate::move_task(
            db,
            &current.id,
            TaskStage::InReview,
            Some("Review completed"),
        )
    {
        current = moved;
    }
    if current.stage == TaskStage::InReview
        && let Ok(moved) = fstate::move_task(
            db,
            &current.id,
            TaskStage::AwaitingApproval,
            Some("Review passed; owner approval required by Lua workflow policy"),
        )
    {
        current = moved;
    }
    if current.stage != TaskStage::AwaitingApproval {
        return;
    }
    if approval::task_approval(db, factory_id, &current.id)
        .is_ok_and(|state| state == approval::TaskApproval::NotRequested)
    {
        let title = current
            .title
            .lines()
            .next()
            .unwrap_or(&current.title)
            .trim();
        let body = format!(
            "Approve \u{201c}{title}\u{201d}: owner approval required by Lua workflow policy."
        );
        if journal::add_owner_action(db, factory_id, Some(&current.id), &body).is_ok() {
            effects.owner_notifications.push((body, true));
        }
    }
}

fn open_db(path: &Path) -> CmdResult<Database> {
    Database::open(path).map_err(|e| FactoryError::from(e).into())
}

/// The task's review rounds since its last restart, oldest first.
pub(crate) fn task_review_rounds_in(
    db: &Database,
    factory_id: &str,
    task_id: &str,
) -> CmdResult<Vec<ReviewRoundDetail>> {
    Ok(rounds::task_review_rounds(db, factory_id, task_id)?)
}

/// Answer the round waiting on the owner, once (see
/// `review_rounds::answer`), then announce and wake the lead.
pub(crate) fn answer_review_loop_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: &str,
    answer: LoopAnswer,
    ask_action_id: Option<i64>,
) -> CmdResult<AnswerOutcome> {
    let db = open_db(host.db_path())?;
    let by = super::started_by::decided_by();
    let outcome =
        rounds::answer_ask_by(&db, factory_id, task_id, answer, ask_action_id, by.as_ref())?;
    host.factory_updated(factory_id);
    host.wake_lead(factory_id);
    Ok(outcome)
}

/// Set (`Some`) or clear (`None`) the task's own loop.
pub(crate) fn set_task_review_loop_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: &str,
    review_loop: Option<&LoopInput>,
) -> CmdResult<FactoryEvent> {
    let event = rounds::set_override(&open_db(host.db_path())?, factory_id, task_id, review_loop)?;
    host.factory_updated(factory_id);
    Ok(event)
}

#[tauri::command]
pub async fn get_factory_task_review_rounds(
    factory_id: String,
    task_id: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<ReviewRoundDetail>> {
    task_review_rounds_in(&open_db(&state.db_path)?, &factory_id, &task_id)
}

#[tauri::command]
pub async fn answer_factory_review_loop(
    factory_id: String,
    task_id: String,
    answer: LoopAnswer,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<AnswerOutcome> {
    answer_review_loop_with(
        &TauriHost {
            app: &app,
            state: &state,
        },
        &factory_id,
        &task_id,
        answer,
        None,
    )
}

#[tauri::command]
pub async fn set_factory_task_review_loop(
    factory_id: String,
    task_id: String,
    review_loop: Option<LoopInput>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<FactoryEvent> {
    set_task_review_loop_with(
        &TauriHost {
            app: &app,
            state: &state,
        },
        &factory_id,
        &task_id,
        review_loop.as_ref(),
    )
}
