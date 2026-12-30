//! Tauri commands and runtime policy-hook helpers for Lua factory workflows.
//!
//! Pure Lua VM evaluation lives in `claudette::factory::lua_workflow`. This
//! module provides:
//! - Two thin Tauri commands (`validate_lua_workflow`, `simulate_lua_workflow`)
//!   for the recipe editor and dry-run simulator.
//! - Runtime hook evaluators (`apply_select_worker_hook`,
//!   `apply_select_review_hook`, `apply_after_review_hook`) wired into worker
//!   spawn, review spawn, and post-review resolution.
//! - Security ceilings: Lua can only tighten approval requirements
//!   (`require_owner_approval: true`), never weaken standing permissions,
//!   budget caps, or the `review` permission cap (D31). Every Lua runtime or
//!   budget error fails closed to the default recipe and records a journal note.

use std::collections::HashSet;
use std::path::Path;

use claudette::db::Database;
use claudette::factory::lua_workflow::{
    AfterReviewAction, AfterReviewHookContext, AfterReviewHookDecision, HookFactoryInfo,
    LuaWorkflowSummary, ReviewDiffContext, ReviewHookContext, ReviewHookDecision,
    ReviewTaskContext, WorkerHookContext, WorkerHookDecision, WorkerTaskContext,
    WorkflowSimulationInput, WorkflowSimulationOutput, eval_after_review, eval_select_review,
    eval_select_worker,
};
use claudette::factory::recipe::{self, ResolvedRole};
use claudette::factory::review_loop::LoopInput;
use claudette::factory::review_rounds::{self as rounds, RoundView};
use claudette::factory::task_restart::TASK_RESTARTED;
use claudette::factory::{journal, orchestration};
use claudette::model::factory_review_loop::{MAX_AUTO_ROUNDS, ReviewLoop};
use claudette::model::{Factory, FactoryEventKind, FactoryTask, Recipe, RecipeAgent, RoleKind};

/// `data.event` recorded on `Decision` events emitted by Lua workflow hooks.
pub const LUA_WORKFLOW_DECISION: &str = "lua_workflow_decision";

/// `data.event` recorded on `Note` events when a Lua workflow hook errors or
/// produces an invalid role id and falls back to the default recipe.
pub const LUA_WORKFLOW_FALLBACK: &str = "lua_workflow_fallback";

/// Validate a Lua workflow script (and its optional static roles) against an
/// optional base recipe.
// Registered in `main.rs` during Wave 2 integration.
#[allow(dead_code)]
#[tauri::command]
pub async fn validate_lua_workflow(
    source: String,
    base_recipe: Option<Recipe>,
) -> Result<LuaWorkflowSummary, String> {
    claudette::factory::lua_workflow::validate_lua_workflow(&source, base_recipe.as_ref())
        .map_err(|e| e.to_string())
}

/// Dry-run a Lua workflow script across one or more synthetic scenarios.
// Registered in `main.rs` during Wave 2 integration.
#[allow(dead_code)]
#[tauri::command]
pub async fn simulate_lua_workflow(
    source: String,
    base_recipe: Option<Recipe>,
    inputs: Vec<WorkflowSimulationInput>,
) -> Result<Vec<WorkflowSimulationOutput>, String> {
    claudette::factory::lua_workflow::simulate_lua_workflow(&source, base_recipe.as_ref(), &inputs)
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Diff context collection
// ---------------------------------------------------------------------------

/// Collect the diff summary (`files`, `added_lines`, `removed_lines`) for a
/// task's worktree against `base_branch` using `claudette::git` helpers.
/// Fails gracefully to an empty diff on git errors (logs a warning, never
/// crashes the factory).
pub(crate) async fn collect_diff_context(
    worktree_path: &str,
    base_branch: &str,
) -> ReviewDiffContext {
    let worktree = worktree_path.trim();
    let base = base_branch.trim();
    if worktree.is_empty() || base.is_empty() || !Path::new(worktree).is_dir() {
        return ReviewDiffContext::default();
    }
    let from = match claudette::diff::merge_base(worktree, "HEAD", base).await {
        Ok(sha) if !sha.trim().is_empty() => sha.trim().to_string(),
        _ => base.to_string(),
    };
    match claudette::git::diff_numstat(worktree, &from, "HEAD").await {
        Ok(entries) => {
            let mut files = Vec::with_capacity(entries.len());
            let mut seen = HashSet::with_capacity(entries.len());
            let mut added_total: u64 = 0;
            let mut removed_total: u64 = 0;
            for (path, added, deleted) in entries {
                let normalized = path.replace('\\', "/");
                if seen.insert(normalized.clone()) {
                    files.push(normalized);
                }
                added_total = added_total.saturating_add(added);
                removed_total = removed_total.saturating_add(deleted);
            }
            ReviewDiffContext {
                files,
                added_lines: u32::try_from(added_total).unwrap_or(u32::MAX),
                removed_lines: u32::try_from(removed_total).unwrap_or(u32::MAX),
            }
        }
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                worktree_path = %worktree,
                base_branch = %base,
                error = %e,
                "could not collect git diff context for Lua workflow hook; using empty diff"
            );
            ReviewDiffContext::default()
        }
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn workflow_source(factory: &Factory) -> Option<&str> {
    factory
        .recipe
        .workflow_lua
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn factory_info(factory: &Factory) -> HookFactoryInfo {
    HookFactoryInfo {
        id: factory.id.clone(),
        name: factory.name.clone(),
        goal: factory.goal.clone(),
        delivery_mode: factory.delivery_mode.as_str().to_string(),
    }
}

fn clean_opt(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn has_role_of_kind(factory: &Factory, role_id: &str, kind: RoleKind) -> bool {
    factory
        .recipe
        .roles
        .iter()
        .any(|r| r.id == role_id && r.kind == kind)
}

fn record_fallback_note(db: &Database, factory_id: &str, task_id: &str, hook: &str, message: &str) {
    let body = format!("Lua workflow {hook} fallback: {message}");
    let data = serde_json::json!({
        "event": LUA_WORKFLOW_FALLBACK,
        "hook": hook,
        "error": message,
    });
    if let Err(e) = db.insert_factory_event(
        factory_id,
        Some(task_id),
        None,
        FactoryEventKind::Note,
        &body,
        Some(&data),
    ) {
        tracing::warn!(
            target: "claudette::factory",
            factory_id,
            task_id,
            hook,
            error = %e,
            "could not record Lua workflow fallback note"
        );
    }
}

fn record_decision_event(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    hook: &str,
    body: &str,
    data: &serde_json::Value,
) {
    if let Err(e) = db.insert_factory_event(
        factory_id,
        Some(task_id),
        None,
        FactoryEventKind::Decision,
        body,
        Some(data),
    ) {
        tracing::warn!(
            target: "claudette::factory",
            factory_id,
            task_id,
            hook,
            error = %e,
            "could not record Lua workflow decision event"
        );
    }
}

// ---------------------------------------------------------------------------
// select_worker hook
// ---------------------------------------------------------------------------

/// Result of evaluating a factory's `select_worker` Lua hook.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WorkerHookOutcome {
    /// Validated `RoleKind::Implement` role id override, if any.
    pub role_id: Option<String>,
    pub backend_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub reason: Option<String>,
    pub applied: bool,
}

impl WorkerHookOutcome {
    /// Apply any non-empty agent overrides onto `agent`.
    pub(crate) fn apply_to_agent(&self, agent: &mut RecipeAgent) {
        if let Some(backend_id) = &self.backend_id {
            agent.backend_id = Some(backend_id.clone());
        }
        if let Some(model) = &self.model {
            agent.model = Some(model.clone());
        }
        if let Some(effort) = &self.effort {
            agent.effort = Some(effort.clone());
        }
    }
}

/// Evaluate the optional `select_worker` Lua hook for `task`.
///
/// Validates any returned `role_id` against `Implement` roles in
/// `factory.recipe.roles`, records a `FactoryEventKind::Decision` event on a
/// valid decision, and fails closed (warning + `Note` event) on any Lua error.
pub(crate) fn apply_select_worker_hook(
    db: &Database,
    factory: &Factory,
    task: &FactoryTask,
    requested_role_id: Option<&str>,
    attempt: u32,
) -> WorkerHookOutcome {
    let Some(source) = workflow_source(factory) else {
        return WorkerHookOutcome::default();
    };
    let ctx = WorkerHookContext {
        task: WorkerTaskContext {
            id: task.id.clone(),
            title: task.title.clone(),
            spec: task.spec.clone(),
            risk: task.risk.as_str().to_string(),
            hot_files: task.hot_files.clone(),
            stage: task.stage.as_str().to_string(),
            attempt,
        },
        factory: factory_info(factory),
    };
    let decision = match eval_select_worker(source, &ctx) {
        Ok(Some(d)) => d,
        Ok(None) => return WorkerHookOutcome::default(),
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                factory_id = %factory.id,
                task_id = %task.id,
                error = %e,
                "Lua workflow select_worker failed; falling back to default selection"
            );
            record_fallback_note(db, &factory.id, &task.id, "select_worker", &e.to_string());
            return WorkerHookOutcome::default();
        }
    };

    let raw_role_id = clean_opt(&decision.role_id);
    let role_id = match raw_role_id {
        Some(ref rid) if has_role_of_kind(factory, rid, RoleKind::Implement) => Some(rid.clone()),
        Some(ref rid) => {
            let msg =
                format!("returned unknown or non-implement role_id {rid:?}; keeping default role");
            tracing::warn!(
                target: "claudette::factory",
                factory_id = %factory.id,
                task_id = %task.id,
                role_id = %rid,
                "Lua workflow select_worker: {msg}"
            );
            record_fallback_note(db, &factory.id, &task.id, "select_worker", &msg);
            None
        }
        None => None,
    };

    let backend_id = clean_opt(&decision.backend_id);
    let model = clean_opt(&decision.model);
    let effort = clean_opt(&decision.effort);
    let reason = clean_opt(&decision.reason);

    if role_id.is_none()
        && backend_id.is_none()
        && model.is_none()
        && effort.is_none()
        && reason.is_none()
    {
        return WorkerHookOutcome::default();
    }

    let body = format_worker_decision_body(&decision, role_id.as_deref(), requested_role_id);
    let data = serde_json::json!({
        "event": LUA_WORKFLOW_DECISION,
        "hook": "select_worker",
        "requested_role_id": requested_role_id,
        "decision": decision,
        "reason": reason,
    });
    record_decision_event(db, &factory.id, &task.id, "select_worker", &body, &data);

    WorkerHookOutcome {
        role_id,
        backend_id,
        model,
        effort,
        reason,
        applied: true,
    }
}

fn format_worker_decision_body(
    decision: &WorkerHookDecision,
    valid_role_id: Option<&str>,
    requested_role_id: Option<&str>,
) -> String {
    let mut parts = Vec::new();
    if let Some(rid) = valid_role_id {
        parts.push(format!("role={rid}"));
    } else if let Some(req) = requested_role_id {
        parts.push(format!("role={req}"));
    }
    if let Some(b) = clean_opt(&decision.backend_id) {
        parts.push(format!("backend={b}"));
    }
    if let Some(m) = clean_opt(&decision.model) {
        parts.push(format!("model={m}"));
    }
    if let Some(e) = clean_opt(&decision.effort) {
        parts.push(format!("effort={e}"));
    }
    let summary = if parts.is_empty() {
        "default worker".to_string()
    } else {
        parts.join(", ")
    };
    match clean_opt(&decision.reason) {
        Some(reason) => format!("Lua workflow select_worker: {summary} ({reason})"),
        None => format!("Lua workflow select_worker: {summary}"),
    }
}

// ---------------------------------------------------------------------------
// select_review hook
// ---------------------------------------------------------------------------

/// Result of evaluating a factory's `select_review` Lua hook.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ReviewHookOutcome {
    /// Single validated `RoleKind::Review` role id override, if any.
    pub role_id: Option<String>,
    /// Multiple validated `RoleKind::Review` role ids combined into a panel.
    pub roles: Vec<String>,
    /// Explicit reviewer agent list supplied by the hook.
    pub agents: Vec<RecipeAgent>,
    /// Optional clamped `auto_rounds` override (`1..=MAX_AUTO_ROUNDS`).
    pub auto_rounds: Option<u32>,
    /// Security ceiling: `true` ONLY when Lua explicitly tightened approval
    /// (`require_owner_approval == Some(true)`).
    pub require_owner_approval: bool,
    pub reason: Option<String>,
    pub applied: bool,
}

impl ReviewHookOutcome {
    /// Resolve the effective review role, combining multiple roles or applying
    /// custom reviewer agents while always enforcing the `review` permission
    /// ceiling (D31).
    pub(crate) fn resolve_role(
        &self,
        factory: &Factory,
        default_role_id: &str,
    ) -> Result<ResolvedRole, recipe::RecipeError> {
        let mut role = if !self.roles.is_empty() {
            let primary_id = &self.roles[0];
            let mut primary = recipe::resolve_role(&factory.recipe, primary_id)?;
            let mut combined_agents = Vec::new();
            for rid in &self.roles {
                let r = recipe::resolve_role(&factory.recipe, rid)?;
                for mut agent in r.agents {
                    if agent.prompt.is_none() && rid != primary_id {
                        agent.prompt = Some(r.prompt.clone());
                    }
                    combined_agents.push(agent);
                }
                if primary.merge.is_none() && r.merge.is_some() {
                    primary.merge = r.merge.clone();
                }
                for fb in r.fallback {
                    if !primary.fallback.contains(&fb) {
                        primary.fallback.push(fb);
                    }
                }
            }
            if !self.agents.is_empty() {
                primary.agents = self.agents.clone();
            } else if !combined_agents.is_empty() {
                primary.agents = combined_agents;
            }
            primary
        } else {
            let effective_id = self.role_id.as_deref().unwrap_or(default_role_id);
            let mut resolved = recipe::resolve_role(&factory.recipe, effective_id)?;
            if !self.agents.is_empty() {
                resolved.agents = self.agents.clone();
            }
            resolved
        };
        // D31 security ceiling: review roles can never exceed `review`.
        role.permission = orchestration::clamp_role_level(RoleKind::Review, &role.permission);
        Ok(role)
    }
}

/// Evaluate the optional `select_review` Lua hook for `task`.
///
/// Validates any returned review role id(s), clamps `auto_rounds` to
/// `1..=MAX_AUTO_ROUNDS`, enforces the tightening-only security ceiling on
/// `require_owner_approval`, records a `Decision` event, and fails closed on
/// Lua errors.
pub(crate) fn apply_select_review_hook(
    db: &Database,
    factory: &Factory,
    task: &FactoryTask,
    diff: &ReviewDiffContext,
    round: u32,
) -> ReviewHookOutcome {
    let Some(source) = workflow_source(factory) else {
        return ReviewHookOutcome::default();
    };
    let ctx = ReviewHookContext {
        task: ReviewTaskContext {
            id: task.id.clone(),
            title: task.title.clone(),
            spec: task.spec.clone(),
            risk: task.risk.as_str().to_string(),
            hot_files: task.hot_files.clone(),
        },
        diff: diff.clone(),
        round,
        factory: factory_info(factory),
    };
    let decision = match eval_select_review(source, &ctx) {
        Ok(Some(d)) => d,
        Ok(None) => return ReviewHookOutcome::default(),
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                factory_id = %factory.id,
                task_id = %task.id,
                round,
                error = %e,
                "Lua workflow select_review failed; falling back to default review role"
            );
            record_fallback_note(db, &factory.id, &task.id, "select_review", &e.to_string());
            return ReviewHookOutcome::default();
        }
    };

    let role_id = match clean_opt(&decision.role_id) {
        Some(ref rid) if has_role_of_kind(factory, rid, RoleKind::Review) => Some(rid.clone()),
        Some(ref rid) => {
            let msg = format!(
                "returned unknown or non-review role_id {rid:?}; keeping default review role"
            );
            tracing::warn!(
                target: "claudette::factory",
                factory_id = %factory.id,
                task_id = %task.id,
                role_id = %rid,
                "Lua workflow select_review: {msg}"
            );
            record_fallback_note(db, &factory.id, &task.id, "select_review", &msg);
            None
        }
        None => None,
    };

    let mut roles = Vec::new();
    let mut seen_roles = HashSet::new();
    for raw in &decision.roles {
        let rid = raw.trim();
        if rid.is_empty() {
            continue;
        }
        if has_role_of_kind(factory, rid, RoleKind::Review) {
            if seen_roles.insert(rid.to_string()) {
                roles.push(rid.to_string());
            }
        } else {
            let msg = format!("ignored unknown or non-review role {rid:?} in roles list");
            tracing::warn!(
                target: "claudette::factory",
                factory_id = %factory.id,
                task_id = %task.id,
                role_id = %rid,
                "Lua workflow select_review: {msg}"
            );
            record_fallback_note(db, &factory.id, &task.id, "select_review", &msg);
        }
    }

    let agents = decision.agents.clone();
    let auto_rounds = decision.auto_rounds.map(|n| n.clamp(1, MAX_AUTO_ROUNDS));
    // Security ceiling: `require_owner_approval` can ONLY tighten (true).
    // Explicit `false` or `None` never weakens standing permissions.
    let require_owner_approval = decision.require_owner_approval == Some(true);
    let reason = clean_opt(&decision.reason);

    if role_id.is_none()
        && roles.is_empty()
        && agents.is_empty()
        && auto_rounds.is_none()
        && !require_owner_approval
        && reason.is_none()
    {
        return ReviewHookOutcome::default();
    }

    let body = format_review_decision_body(
        &decision,
        role_id.as_deref(),
        &roles,
        auto_rounds,
        require_owner_approval,
    );
    let data = serde_json::json!({
        "event": LUA_WORKFLOW_DECISION,
        "hook": "select_review",
        "round": round,
        "matched_files_count": diff.files.len(),
        "decision": decision,
        "effective_auto_rounds": auto_rounds,
        "require_owner_approval": require_owner_approval,
        "reason": reason,
    });
    record_decision_event(db, &factory.id, &task.id, "select_review", &body, &data);

    ReviewHookOutcome {
        role_id,
        roles,
        agents,
        auto_rounds,
        require_owner_approval,
        reason,
        applied: true,
    }
}

fn format_review_decision_body(
    decision: &ReviewHookDecision,
    valid_role_id: Option<&str>,
    valid_roles: &[String],
    auto_rounds: Option<u32>,
    require_owner_approval: bool,
) -> String {
    let mut parts = Vec::new();
    if !valid_roles.is_empty() {
        parts.push(format!("roles=[{}]", valid_roles.join(", ")));
    } else if let Some(rid) = valid_role_id {
        parts.push(format!("role={rid}"));
    }
    if !decision.agents.is_empty() {
        parts.push(format!("agents={}", decision.agents.len()));
    }
    if let Some(n) = auto_rounds {
        parts.push(format!("auto_rounds={n}"));
    }
    if require_owner_approval {
        parts.push("require_owner_approval=true".to_string());
    }
    let summary = if parts.is_empty() {
        "default review".to_string()
    } else {
        parts.join(", ")
    };
    match clean_opt(&decision.reason) {
        Some(reason) => format!("Lua workflow select_review: {summary} ({reason})"),
        None => format!("Lua workflow select_review: {summary}"),
    }
}

/// Apply a clamped `auto_rounds` override from Lua onto the task's review loop
/// via `review_rounds::set_override`, preserving existing loop settings.
pub(crate) fn apply_review_auto_rounds_override(
    db: &Database,
    factory: &Factory,
    task: &FactoryTask,
    role: &ResolvedRole,
    auto_rounds: u32,
) {
    let clamped = auto_rounds.clamp(1, MAX_AUTO_ROUNDS);
    let current = match rounds::task_loop(db, &factory.recipe, task, Some(&role.id)) {
        Ok(state) => state,
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                factory_id = %factory.id,
                task_id = %task.id,
                error = %e,
                "could not read task review loop before applying Lua auto_rounds override"
            );
            return;
        }
    };
    if current
        .review_loop
        .as_ref()
        .is_some_and(|l| l.auto_rounds == clamped)
    {
        return;
    }
    let base: ReviewLoop = current
        .review_loop
        .or_else(|| role.review_loop.clone())
        .unwrap_or_default();
    let input = LoopInput {
        auto_rounds: Some(i64::from(clamped)),
        then: Some(base.then.as_str().to_string()),
        blocking: Some(base.blocking.iter().map(|p| format!("{p:?}")).collect()),
        rereview: Some(base.rereview.as_str().to_string()),
        stop_early: Some(
            base.stop_early
                .iter()
                .map(|r| r.as_str().to_string())
                .collect(),
        ),
        fix: Some(base.fix.as_str().to_string()),
        // Task-level override explicitly requested by Lua applies to this task
        // even if the base recipe loop had `applies_to: risky_only`.
        applies_to: Some("every_task".to_string()),
        described_as: base.described_as,
        unknown: Default::default(),
    };
    if let Err(e) = rounds::set_override(db, &factory.id, &task.id, Some(&input)) {
        tracing::warn!(
            target: "claudette::factory",
            factory_id = %factory.id,
            task_id = %task.id,
            auto_rounds = clamped,
            error = %e,
            "could not apply Lua auto_rounds review-loop override"
        );
    }
}

/// Whether a `select_review` Lua hook decision in `task_id`'s current epoch
/// tightened approval with `require_owner_approval = true`.
pub(crate) fn task_requires_owner_approval(db: &Database, factory_id: &str, task_id: &str) -> bool {
    let Ok(events) = journal::list_task_events_page(db, factory_id, task_id, None, 500) else {
        return false;
    };
    let mut required = false;
    for e in &events {
        let Some(data) = e.data.as_ref() else {
            continue;
        };
        let event_key = data.get("event").and_then(|v| v.as_str());
        if event_key == Some(TASK_RESTARTED) {
            required = false;
            continue;
        }
        if e.kind == FactoryEventKind::Decision
            && event_key == Some(LUA_WORKFLOW_DECISION)
            && data.get("hook").and_then(|v| v.as_str()) == Some("select_review")
            && data.get("require_owner_approval").and_then(|v| v.as_bool()) == Some(true)
        {
            required = true;
        }
    }
    required
}

// ---------------------------------------------------------------------------
// after_review hook
// ---------------------------------------------------------------------------

/// Evaluate the optional `after_review` Lua hook for a settled review round.
///
/// Records a `FactoryEventKind::Decision` event when a non-default decision
/// (`Approve`, `Fix`, or `AskOwner`) is returned. On Lua errors, logs a warning,
/// records a `Note` event, and returns `None` so default review-loop behavior
/// proceeds safely.
pub(crate) fn apply_after_review_hook(
    db: &Database,
    factory: &Factory,
    task: &FactoryTask,
    ctx: &AfterReviewHookContext,
) -> Option<AfterReviewHookDecision> {
    let source = workflow_source(factory)?;
    let mut decision = match eval_after_review(source, ctx) {
        Ok(Some(d)) => d,
        Ok(None) => return None,
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                factory_id = %factory.id,
                task_id = %task.id,
                round = ctx.round,
                error = %e,
                "Lua workflow after_review failed; falling back to default loop decision"
            );
            record_fallback_note(db, &factory.id, &task.id, "after_review", &e.to_string());
            return None;
        }
    };

    if let Some(ref rid) = clean_opt(&decision.fix_role_id) {
        if has_role_of_kind(factory, rid, RoleKind::Fix) {
            decision.fix_role_id = Some(rid.clone());
        } else {
            let msg = format!(
                "returned unknown or non-fix fix_role_id {rid:?}; keeping default fix role"
            );
            tracing::warn!(
                target: "claudette::factory",
                factory_id = %factory.id,
                task_id = %task.id,
                fix_role_id = %rid,
                "Lua workflow after_review: {msg}"
            );
            record_fallback_note(db, &factory.id, &task.id, "after_review", &msg);
            decision.fix_role_id = None;
        }
    } else {
        decision.fix_role_id = None;
    }
    decision.fix_model = clean_opt(&decision.fix_model);
    decision.fix_backend_id = clean_opt(&decision.fix_backend_id);
    decision.fix_effort = clean_opt(&decision.fix_effort);
    decision.reason = clean_opt(&decision.reason);

    if decision.action != AfterReviewAction::Default {
        let body = format_after_review_decision_body(&decision, ctx.round);
        let data = serde_json::json!({
            "event": LUA_WORKFLOW_DECISION,
            "hook": "after_review",
            "round": ctx.round,
            "decision": decision,
            "reason": decision.reason,
        });
        record_decision_event(db, &factory.id, &task.id, "after_review", &body, &data);
    }

    Some(decision)
}

fn format_after_review_decision_body(decision: &AfterReviewHookDecision, round: u32) -> String {
    let action = match decision.action {
        AfterReviewAction::Default => "default",
        AfterReviewAction::Approve => "approve",
        AfterReviewAction::Fix => "fix",
        AfterReviewAction::AskOwner => "ask_owner",
    };
    let mut parts = vec![format!("round {round} -> {action}")];
    if let Some(ref rid) = decision.fix_role_id {
        parts.push(format!("fix_role={rid}"));
    }
    if let Some(ref b) = decision.fix_backend_id {
        parts.push(format!("fix_backend={b}"));
    }
    if let Some(ref m) = decision.fix_model {
        parts.push(format!("fix_model={m}"));
    }
    if let Some(ref e) = decision.fix_effort {
        parts.push(format!("fix_effort={e}"));
    }
    let summary = parts.join(", ");
    match decision.reason.as_deref() {
        Some(reason) => format!("Lua workflow after_review: {summary} ({reason})"),
        None => format!("Lua workflow after_review: {summary}"),
    }
}

/// Fix-run override persisted by an `after_review` `Fix` decision.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FixHookOverride {
    pub role_id: Option<String>,
    pub backend_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub reason: Option<String>,
}

/// Read any `after_review` `Fix` override recorded for `task`'s latest
/// resolved review round.
pub(crate) fn latest_fix_override_for_task(
    db: &Database,
    factory: &Factory,
    task: &FactoryTask,
) -> Option<FixHookOverride> {
    workflow_source(factory)?;
    let latest_round = rounds::task_loop(db, &factory.recipe, task, None)
        .ok()
        .and_then(|state| {
            state
                .rounds
                .iter()
                .rev()
                .find(|r| r.resolved.is_some())
                .map(|r| r.opened.round)
        });
    let events = journal::list_task_events_page(db, &factory.id, &task.id, None, 500).ok()?;
    let mut latest: Option<(Option<u32>, AfterReviewHookDecision)> = None;
    for e in &events {
        let Some(data) = e.data.as_ref() else {
            continue;
        };
        let event_key = data.get("event").and_then(|v| v.as_str());
        if event_key == Some(TASK_RESTARTED) {
            latest = None;
            continue;
        }
        if e.kind == FactoryEventKind::Decision
            && event_key == Some(LUA_WORKFLOW_DECISION)
            && data.get("hook").and_then(|v| v.as_str()) == Some("after_review")
            && let Some(dec_val) = data.get("decision")
            && let Ok(decision) = serde_json::from_value::<AfterReviewHookDecision>(dec_val.clone())
        {
            let round = data
                .get("round")
                .and_then(|v| v.as_u64())
                .and_then(|n| u32::try_from(n).ok());
            latest = Some((round, decision));
        }
    }
    let (round, decision) = latest?;
    if let (Some(expected), Some(recorded)) = (latest_round, round)
        && expected != recorded
    {
        return None;
    }
    if decision.action != AfterReviewAction::Fix {
        return None;
    }
    let role_id = clean_opt(&decision.fix_role_id)
        .filter(|rid| has_role_of_kind(factory, rid, RoleKind::Fix));
    let backend_id = clean_opt(&decision.fix_backend_id);
    let model = clean_opt(&decision.fix_model);
    let effort = clean_opt(&decision.fix_effort);
    let reason = clean_opt(&decision.reason);
    if role_id.is_none()
        && backend_id.is_none()
        && model.is_none()
        && effort.is_none()
        && reason.is_none()
    {
        return None;
    }
    Some(FixHookOverride {
        role_id,
        backend_id,
        model,
        effort,
        reason,
    })
}

/// Whether `task` currently has an unanswered owner ask opened by the review
/// loop (including an `after_review` `AskOwner` decision on a task whose recipe
/// has no static `review_loop`).
pub(crate) fn has_open_lua_ask(
    db: &Database,
    factory: &Factory,
    task: &FactoryTask,
) -> claudette::factory::Result<bool> {
    if workflow_source(factory).is_none() {
        return Ok(false);
    }
    let state = rounds::task_loop(db, &factory.recipe, task, None)?;
    Ok(state
        .waiting_round()
        .is_some_and(|r: &RoundView| r.ask_open))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use claudette::db::Database;
    use claudette::factory::recipe::default_recipe;
    use claudette::factory::runs::{self, PlanRun};
    use claudette::factory::state::{self as fstate, NewFactory, NewTask};
    use claudette::model::factory_review_loop::{LoopStep, ReviewLoop};
    use claudette::model::{
        AgentStatus, Factory, FactoryEventKind, FactoryPermissions, FactoryTask, Recipe,
        RecipeAgent, RecipeRole, Repository, RoleKind, RunStatus, TaskRisk, TaskStage, Workspace,
        WorkspaceStatus,
    };

    use super::*;
    use crate::commands::factory::host::Host;
    use crate::commands::factory::host::fake::FakeHost;
    use crate::commands::factory::orchestrator::{
        ResumeRunInput, SpawnRunInput, resume_run_with, spawn_run_with, submit_report_with,
    };
    use crate::commands::factory::review::{
        SpawnReviewInput, resolve_groups_with, spawn_review_with,
    };

    struct TestFx {
        _dir: tempfile::TempDir,
        db_path: PathBuf,
        repo_path: PathBuf,
        fake: Arc<FakeHost>,
        host: Host,
        factory: Factory,
    }

    fn init_git_repo(dir: &Path) {
        let run = |args: &[&str]| {
            let out = claudette::process::std_command("git")
                .args(args)
                .current_dir(dir)
                .output()
                .expect("git command should run");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init", "-b", "main"]);
        run(&["config", "user.email", "test@claudette.local"]);
        run(&["config", "user.name", "Claudette Test"]);
        std::fs::write(dir.join("README.md"), "# repo\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-m", "initial"]);
    }

    fn recipe_with_lua(workflow_lua: &str, with_review_loop: bool) -> Recipe {
        let mut recipe = default_recipe();
        // Add specialized implement & review roles for routing tests.
        recipe.roles.push(RecipeRole {
            id: "implement_risky".into(),
            kind: RoleKind::Implement,
            agents: vec![RecipeAgent {
                backend_id: Some("anthropic".into()),
                model: Some("claude-opus-4-6".into()),
                effort: Some("high".into()),
                prompt: None,
            }],
            permission: "full".into(),
            ..Default::default()
        });
        recipe.roles.push(RecipeRole {
            id: "review_security".into(),
            kind: RoleKind::Review,
            agents: vec![RecipeAgent {
                backend_id: Some("anthropic".into()),
                model: Some("claude-opus-4-6".into()),
                effort: Some("high".into()),
                prompt: None,
            }],
            permission: "full".into(), // Intentionally high; D31 must clamp to `review`
            ..Default::default()
        });
        recipe.roles.push(RecipeRole {
            id: "review_fast".into(),
            kind: RoleKind::Review,
            agents: vec![RecipeAgent {
                backend_id: Some("anthropic".into()),
                model: Some("claude-haiku-4-5".into()),
                effort: Some("low".into()),
                prompt: None,
            }],
            permission: "review".into(),
            ..Default::default()
        });
        if with_review_loop {
            for role in &mut recipe.roles {
                if role.kind == RoleKind::Review {
                    role.review_loop = Some(ReviewLoop {
                        auto_rounds: 3,
                        ..ReviewLoop::default()
                    });
                }
            }
        }
        recipe.workflow_lua = Some(workflow_lua.to_string());
        recipe
    }

    fn setup_fx(workflow_lua: &str, with_review_loop: bool, auto_approve_tasks: bool) -> TestFx {
        let dir = tempfile::tempdir().unwrap();
        let repo_path = dir.path().join("repo");
        std::fs::create_dir_all(&repo_path).unwrap();
        init_git_repo(&repo_path);

        let db_path = dir.path().join("claudette.db");
        let db = Database::open(&db_path).unwrap();
        db.insert_repository(&Repository {
            id: "r1".into(),
            path: repo_path.to_string_lossy().into_owned(),
            name: "repo".into(),
            path_slug: "repo".into(),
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
        db.insert_workspace(&Workspace {
            id: "lead".into(),
            repository_id: "r1".into(),
            name: "lead".into(),
            branch_name: "main".into(),
            worktree_path: Some(repo_path.to_string_lossy().into_owned()),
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
        let lead_session = db
            .default_session_id_for_workspace("lead")
            .unwrap()
            .unwrap();
        let permissions = FactoryPermissions {
            auto_approve_tasks,
            ..FactoryPermissions::default()
        };
        let factory = fstate::create_factory(
            &db,
            NewFactory {
                repository_id: "r1".into(),
                lead_workspace_id: "lead".into(),
                lead_session_id: Some(lead_session.clone()),
                name: "Lua Factory".into(),
                goal: "Test Lua hooks".into(),
                recipe: recipe_with_lua(workflow_lua, with_review_loop),
                permissions,
                max_workers: 4,
                budget_usd: None,
                delivery_mode: None,
                integration_branch: None,
            },
        )
        .unwrap();
        let lead_run = runs::plan_run(
            &db,
            PlanRun {
                factory_id: factory.id.clone(),
                task_id: None,
                role_kind: RoleKind::Lead,
                role_id: "lead".into(),
                agent: Default::default(),
                permission: Some("full".into()),
                deadline_at: None,
                choice_reason: None,
                parent_run_id: None,
                case_insensitive_paths: false,
            },
        )
        .unwrap();
        runs::mark_running(&db, &lead_run.id, "lead", &lead_session).unwrap();
        let fake = FakeHost::new(&db_path);
        let host = fake.host();
        fake.set_idle(&lead_session);
        TestFx {
            _dir: dir,
            db_path,
            repo_path,
            fake,
            host,
            factory,
        }
    }

    impl TestFx {
        fn db(&self) -> Database {
            Database::open(&self.db_path).unwrap()
        }

        fn create_task(&self, title: &str, risk: TaskRisk) -> FactoryTask {
            fstate::create_task(
                &self.db(),
                NewTask {
                    factory_id: self.factory.id.clone(),
                    title: title.into(),
                    spec: format!("Implement {title}"),
                    risk: Some(risk),
                    ..Default::default()
                },
            )
            .unwrap()
        }

        /// Create a real git branch + commit inside a separate worktree dir,
        /// attach it to `task`, and leave the task ready for review.
        fn attach_real_worktree_with_change(
            &self,
            task: &FactoryTask,
            branch: &str,
            rel_file: &str,
            contents: &str,
        ) -> String {
            let wt_dir = self._dir.path().join(format!("wt-{}", task.id));
            let out = claudette::process::std_command("git")
                .args([
                    "worktree",
                    "add",
                    "-b",
                    branch,
                    wt_dir.to_str().unwrap(),
                    "main",
                ])
                .current_dir(&self.repo_path)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "worktree add failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let target = wt_dir.join(rel_file);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&target, contents).unwrap();
            for args in [vec!["add", "."], vec!["commit", "-m", "task change"]] {
                let out = claudette::process::std_command("git")
                    .args(&args)
                    .current_dir(&wt_dir)
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "git {:?} failed: {}",
                    args,
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            let db = self.db();
            let ws_id = format!("ws-{}", task.id);
            db.insert_workspace(&Workspace {
                id: ws_id.clone(),
                repository_id: "r1".into(),
                name: branch.into(),
                branch_name: branch.into(),
                worktree_path: Some(wt_dir.to_string_lossy().into_owned()),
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
            fstate::attach_workspace(&db, &task.id, &ws_id).unwrap();
            fstate::move_task(&db, &task.id, TaskStage::InFlight, None).unwrap();
            ws_id
        }
    }

    fn worker_done_report() -> serde_json::Value {
        serde_json::json!({
            "status": "completed",
            "branch": "feat/test",
            "summary": "Implemented change",
            "checks": [],
            "decisions": [],
            "unverified": []
        })
    }

    fn review_report(verdict: &str, priority: Option<&str>) -> serde_json::Value {
        let blocking = match priority {
            Some(p) => serde_json::json!([{
                "path": "src/migrations/001.sql",
                "line": 1,
                "priority": p,
                "scenario": "migration drops column without backup",
                "fix": "preserve column during rollout"
            }]),
            None => serde_json::json!([]),
        };
        serde_json::json!({
            "verdict": verdict,
            "blocking": blocking,
            "nits": [],
            "risksChecked": [],
            "summary": verdict,
        })
    }

    #[tokio::test]
    async fn select_review_routes_by_changed_files_and_tightens_approval() {
        let lua = r#"
return {
  select_review = function(ctx)
    if ctx.diff.matches("src/migrations/**") then
      return {
        role_id = "review_security",
        auto_rounds = 4,
        require_owner_approval = true,
        reason = "migration touches schema",
      }
    end
    return {
      role_id = "review_fast",
      auto_rounds = 1,
      require_owner_approval = false,
      reason = "docs only",
    }
  end,
}
"#;
        // Enable `auto_approve_tasks` to verify `require_owner_approval = true`
        // tightens approval while `false` never weakens anything.
        let fx = setup_fx(lua, false, true);

        // Task 1: touches `src/migrations/001.sql` -> routed to `review_security`,
        // `auto_rounds = 4`, `require_owner_approval = true`.
        let mig_task = fx.create_task("Schema migration", TaskRisk::Routine);
        fx.attach_real_worktree_with_change(
            &mig_task,
            "feat/migration",
            "src/migrations/001.sql",
            "ALTER TABLE users ADD COLUMN role TEXT;\n",
        );

        let mig_runs = spawn_review_with(
            &fx.host,
            SpawnReviewInput {
                factory_id: fx.factory.id.clone(),
                task_id: mig_task.id.clone(),
                role_id: None,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(mig_runs.len(), 1);
        assert_eq!(mig_runs[0].run.role, "review_security");
        assert_eq!(mig_runs[0].run.model.as_deref(), Some("claude-opus-4-6"));
        // D31 security ceiling: even though `review_security` declared `full`,
        // permission is clamped to `review`.
        assert_eq!(mig_runs[0].run.permission.as_deref(), Some("review"));

        // Verify `auto_rounds` override applied on task's review loop.
        let mig_loop = rounds::task_loop(
            &fx.db(),
            &fx.factory.recipe,
            &fstate::get_task(&fx.db(), &mig_task.id).unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(mig_loop.allowed(), 4);

        // Verify `FactoryEventKind::Decision` recorded with structured data.
        let events =
            journal::list_task_events_page(&fx.db(), &fx.factory.id, &mig_task.id, None, 100)
                .unwrap();
        let dec = events
            .iter()
            .find(|e| {
                e.kind == FactoryEventKind::Decision
                    && e.data
                        .as_ref()
                        .and_then(|d| d.get("hook"))
                        .and_then(|v| v.as_str())
                        == Some("select_review")
            })
            .expect("select_review Decision event recorded");
        assert!(dec.body.contains("review_security"), "{}", dec.body);
        assert_eq!(
            dec.data
                .as_ref()
                .unwrap()
                .get("require_owner_approval")
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            dec.data
                .as_ref()
                .unwrap()
                .get("matched_files_count")
                .and_then(|v| v.as_u64()),
            Some(1)
        );

        // Complete the review cleanly -> `require_owner_approval = true` MUST
        // move task to `AwaitingApproval` and open an owner action so
        // `move_task_for_agent(..., Done)` is refused even with `auto_approve_tasks = true`!
        submit_report_with(
            &fx.host,
            &mig_runs[0].chat_session_id,
            review_report("approve", None),
        )
        .unwrap();
        resolve_groups_with(&fx.host, &fx.factory.id).await;
        let mig_now = fstate::get_task(&fx.db(), &mig_task.id).unwrap();
        assert_eq!(mig_now.stage, TaskStage::AwaitingApproval);
        let head = claudette::git::head_commit(
            fx.db()
                .list_workspaces()
                .unwrap()
                .into_iter()
                .find(|w| w.id == mig_now.workspace_id.clone().unwrap())
                .unwrap()
                .worktree_path
                .as_deref()
                .unwrap(),
        )
        .await
        .ok();
        let err = fstate::move_task_for_agent(
            &fx.db(),
            &mig_task.id,
            TaskStage::Done,
            None,
            head.as_deref(),
        )
        .unwrap_err();
        assert_eq!(err.code(), "approval_required", "{err}");

        // Task 2: touches `README.md` -> routed to `review_fast`, `auto_rounds = 1`.
        let doc_task = fx.create_task("Update readme", TaskRisk::Routine);
        fx.attach_real_worktree_with_change(
            &doc_task,
            "feat/readme",
            "README.md",
            "# repo\n\nUpdated docs.\n",
        );
        let doc_runs = spawn_review_with(
            &fx.host,
            SpawnReviewInput {
                factory_id: fx.factory.id.clone(),
                task_id: doc_task.id.clone(),
                role_id: None,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(doc_runs.len(), 1);
        assert_eq!(doc_runs[0].run.role, "review_fast");
        assert_eq!(doc_runs[0].run.model.as_deref(), Some("claude-haiku-4-5"));
        assert!(!task_requires_owner_approval(
            &fx.db(),
            &fx.factory.id,
            &doc_task.id
        ));
    }

    #[tokio::test]
    async fn select_worker_routes_risky_tasks_with_role_and_model_override() {
        let lua = r#"
return {
  select_worker = function(ctx)
    if ctx.task.risk == "risky" then
      return {
        role_id = "implement_risky",
        model = "claude-opus-4-6-custom",
        effort = "max",
        reason = "risky task needs senior worker",
      }
    end
    return nil
  end,
}
"#;
        let fx = setup_fx(lua, false, false);
        let default_impl = fx
            .factory
            .recipe
            .roles
            .iter()
            .find(|r| r.kind == RoleKind::Implement)
            .unwrap()
            .id
            .clone();

        let risky = fx.create_task("Auth token rotation", TaskRisk::Risky);
        let spawned = spawn_run_with(
            &fx.host,
            SpawnRunInput {
                factory_id: fx.factory.id.clone(),
                task_id: risky.id.clone(),
                role_id: default_impl.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(spawned.run.role, "implement_risky");
        assert_eq!(spawned.run.model.as_deref(), Some("claude-opus-4-6-custom"));
        assert_eq!(spawned.run.effort.as_deref(), Some("max"));
        assert!(
            spawned
                .run
                .choice_reason
                .as_deref()
                .unwrap_or_default()
                .contains("risky task needs senior worker")
        );

        let events =
            journal::list_task_events_page(&fx.db(), &fx.factory.id, &risky.id, None, 100).unwrap();
        assert!(events.iter().any(|e| {
            e.kind == FactoryEventKind::Decision
                && e.data
                    .as_ref()
                    .and_then(|d| d.get("hook"))
                    .and_then(|v| v.as_str())
                    == Some("select_worker")
        }));

        // Routine task returns nil -> stays on default role without a Lua Decision event.
        let routine = fx.create_task("Fix typo", TaskRisk::Routine);
        let routine_spawn = spawn_run_with(
            &fx.host,
            SpawnRunInput {
                factory_id: fx.factory.id.clone(),
                task_id: routine.id.clone(),
                role_id: default_impl.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(routine_spawn.run.role, default_impl);
        let routine_events =
            journal::list_task_events_page(&fx.db(), &fx.factory.id, &routine.id, None, 100)
                .unwrap();
        assert!(!routine_events.iter().any(|e| {
            e.kind == FactoryEventKind::Decision
                && e.data
                    .as_ref()
                    .and_then(|d| d.get("hook"))
                    .and_then(|v| v.as_str())
                    == Some("select_worker")
        }));
    }

    #[tokio::test]
    async fn after_review_escalates_fix_model_on_round_2_p0_and_supports_ask_owner() {
        let lua = r#"
return {
  after_review = function(ctx)
    if ctx.round >= 2 and ctx.findings.p0 > 0 then
      return {
        action = "fix",
        fix_model = "opus",
        fix_effort = "max",
        reason = "escalate persistent P0 to opus",
      }
    end
    if ctx.task.title == "Needs Human" and ctx.findings.blocking > 0 then
      return {
        action = "ask_owner",
        reason = "policy requires human sign-off on findings",
      }
    end
    return { action = "default" }
  end,
}
"#;
        let fx = setup_fx(lua, true, false);
        let default_impl = fx
            .factory
            .recipe
            .roles
            .iter()
            .find(|r| r.kind == RoleKind::Implement)
            .unwrap()
            .id
            .clone();

        // Scenario A: Round 1 (P0) -> normal fix; Round 2 (P0) -> escalated to `opus`.
        let task = fx.create_task("Persistent P0", TaskRisk::Risky);
        let impl_run = spawn_run_with(
            &fx.host,
            SpawnRunInput {
                factory_id: fx.factory.id.clone(),
                task_id: task.id.clone(),
                role_id: default_impl.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        submit_report_with(&fx.host, &impl_run.chat_session_id, worker_done_report()).unwrap();
        fx.fake.set_idle(&impl_run.chat_session_id);

        // Round 1 review with P0.
        let r1 = spawn_review_with(
            &fx.host,
            SpawnReviewInput {
                factory_id: fx.factory.id.clone(),
                task_id: task.id.clone(),
                role_id: None,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        submit_report_with(
            &fx.host,
            &r1[0].chat_session_id,
            review_report("changes_requested", Some("P0")),
        )
        .unwrap();
        resolve_groups_with(&fx.host, &fx.factory.id).await;

        let fix1 = resume_run_with(
            &fx.host,
            ResumeRunInput {
                run_id: impl_run.run.id.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        // Round 1 returned `default`, so model was NOT escalated to `opus`.
        assert_ne!(fix1.run.model.as_deref(), Some("opus"));
        submit_report_with(&fx.host, &fix1.chat_session_id, worker_done_report()).unwrap();
        fx.fake.set_idle(&fix1.chat_session_id);

        // Round 2 review still has P0 -> Lua `after_review` escalates fix to `opus`!
        let r2 = spawn_review_with(
            &fx.host,
            SpawnReviewInput {
                factory_id: fx.factory.id.clone(),
                task_id: task.id.clone(),
                role_id: None,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        submit_report_with(
            &fx.host,
            &r2[0].chat_session_id,
            review_report("changes_requested", Some("P0")),
        )
        .unwrap();
        resolve_groups_with(&fx.host, &fx.factory.id).await;

        let fix2 = resume_run_with(
            &fx.host,
            ResumeRunInput {
                run_id: fix1.run.id.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(fix2.run.model.as_deref(), Some("opus"));
        assert_eq!(fix2.run.effort.as_deref(), Some("max"));
        assert!(
            fix2.run
                .choice_reason
                .as_deref()
                .unwrap_or_default()
                .contains("escalate persistent P0 to opus")
        );

        // Scenario B: `after_review` returns `ask_owner` -> pauses loop and blocks fix run.
        let human_task = fx.create_task("Needs Human", TaskRisk::Risky);
        let h_impl = spawn_run_with(
            &fx.host,
            SpawnRunInput {
                factory_id: fx.factory.id.clone(),
                task_id: human_task.id.clone(),
                role_id: default_impl,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        submit_report_with(&fx.host, &h_impl.chat_session_id, worker_done_report()).unwrap();
        fx.fake.set_idle(&h_impl.chat_session_id);

        let hr1 = spawn_review_with(
            &fx.host,
            SpawnReviewInput {
                factory_id: fx.factory.id.clone(),
                task_id: human_task.id.clone(),
                role_id: None,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        submit_report_with(
            &fx.host,
            &hr1[0].chat_session_id,
            review_report("changes_requested", Some("P1")),
        )
        .unwrap();
        resolve_groups_with(&fx.host, &fx.factory.id).await;

        let h_loop = rounds::task_loop(
            &fx.db(),
            &fx.factory.recipe,
            &fstate::get_task(&fx.db(), &human_task.id).unwrap(),
            None,
        )
        .unwrap();
        assert!(
            matches!(
                h_loop
                    .latest()
                    .and_then(|r| r.resolved.as_ref())
                    .and_then(|r| r.record.step.as_ref()),
                Some(LoopStep::AskOwner { .. })
            ),
            "after_review ask_owner must set step to AskOwner"
        );
        assert!(h_loop.waiting_round().is_some());

        let refused = resume_run_with(
            &fx.host,
            ResumeRunInput {
                run_id: h_impl.run.id.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(refused.code, "review_round_cap", "{refused}");
    }

    #[tokio::test]
    async fn broken_or_infinite_loop_lua_hook_fails_closed_and_records_note() {
        let lua = r#"
return {
  select_worker = function(ctx)
    while true do end
  end,
  select_review = function(ctx)
    error("boom in select_review")
  end,
  after_review = function(ctx)
    return 42
  end,
}
"#;
        let fx = setup_fx(lua, true, false);
        let default_impl = fx
            .factory
            .recipe
            .roles
            .iter()
            .find(|r| r.kind == RoleKind::Implement)
            .unwrap()
            .id
            .clone();
        let default_review = fx
            .factory
            .recipe
            .roles
            .iter()
            .find(|r| r.kind == RoleKind::Review)
            .unwrap()
            .id
            .clone();

        let task = fx.create_task("Resilient task", TaskRisk::Routine);

        // 1. Infinite loop in `select_worker` hits budget limit, falls back to default role.
        let worker = spawn_run_with(
            &fx.host,
            SpawnRunInput {
                factory_id: fx.factory.id.clone(),
                task_id: task.id.clone(),
                role_id: default_impl.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(worker.run.role, default_impl);
        submit_report_with(&fx.host, &worker.chat_session_id, worker_done_report()).unwrap();

        // 2. Runtime error in `select_review` falls back to default review role.
        let reviews = spawn_review_with(
            &fx.host,
            SpawnReviewInput {
                factory_id: fx.factory.id.clone(),
                task_id: task.id.clone(),
                role_id: None,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(reviews[0].run.role, default_review);

        // 3. Invalid return type in `after_review` falls back cleanly without crashing.
        submit_report_with(
            &fx.host,
            &reviews[0].chat_session_id,
            review_report("approve", None),
        )
        .unwrap();
        resolve_groups_with(&fx.host, &fx.factory.id).await;
        let final_run = fx
            .db()
            .get_factory_run(&reviews[0].run.id)
            .unwrap()
            .unwrap();
        assert_eq!(final_run.status, RunStatus::Completed);

        // All three fallback notes were recorded in the journal.
        let events =
            journal::list_task_events_page(&fx.db(), &fx.factory.id, &task.id, None, 100).unwrap();
        let fallback_hooks: Vec<&str> = events
            .iter()
            .filter(|e| {
                e.kind == FactoryEventKind::Note
                    && e.data
                        .as_ref()
                        .and_then(|d| d.get("event"))
                        .and_then(|v| v.as_str())
                        == Some(LUA_WORKFLOW_FALLBACK)
            })
            .filter_map(|e| {
                e.data
                    .as_ref()
                    .and_then(|d| d.get("hook"))
                    .and_then(|v| v.as_str())
            })
            .collect();
        assert!(
            fallback_hooks.contains(&"select_worker"),
            "{fallback_hooks:?}"
        );
        assert!(
            fallback_hooks.contains(&"select_review"),
            "{fallback_hooks:?}"
        );
        assert!(
            fallback_hooks.contains(&"after_review"),
            "{fallback_hooks:?}"
        );
    }

    #[tokio::test]
    async fn validate_and_simulate_tauri_commands_work() {
        let lua = r#"
return {
  select_review = function(ctx)
    if ctx.diff.matches("src/migrations/**") then
      return { role_id = "review_security", auto_rounds = 3, require_owner_approval = true }
    end
    return { role_id = "review_fast", auto_rounds = 1 }
  end,
}
"#;
        let base = recipe_with_lua("", false);
        let summary = validate_lua_workflow(lua.to_string(), Some(base.clone()))
            .await
            .unwrap();
        assert_eq!(summary.hooks, vec!["select_review"]);
        assert!(!summary.has_static_roles);

        let sim = simulate_lua_workflow(
            lua.to_string(),
            Some(base),
            vec![
                WorkflowSimulationInput {
                    name: Some("migration".into()),
                    select_review: Some(ReviewHookContext {
                        diff: ReviewDiffContext {
                            files: vec!["src/migrations/001.sql".into()],
                            added_lines: 12,
                            removed_lines: 0,
                        },
                        round: 1,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                WorkflowSimulationInput {
                    name: Some("docs".into()),
                    select_review: Some(ReviewHookContext {
                        diff: ReviewDiffContext {
                            files: vec!["README.md".into()],
                            added_lines: 4,
                            removed_lines: 1,
                        },
                        round: 1,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ],
        )
        .await
        .unwrap();
        assert_eq!(sim.len(), 2);
        assert_eq!(
            sim[0]
                .review_decision
                .as_ref()
                .and_then(|d| d.role_id.as_deref()),
            Some("review_security")
        );
        assert!(sim[0].warnings.is_empty());
        assert_eq!(
            sim[1]
                .review_decision
                .as_ref()
                .and_then(|d| d.role_id.as_deref()),
            Some("review_fast")
        );
    }

    #[tokio::test]
    async fn select_review_combines_multiple_roles_into_panel() {
        let lua = r#"
return {
  select_review = function(ctx)
    return {
      roles = { "review_security", "review_fast" },
      reason = "combine security and fast reviewers",
    }
  end,
}
"#;
        let fx = setup_fx(lua, false, false);
        let task = fx.create_task("Multi-role review", TaskRisk::Risky);
        fx.attach_real_worktree_with_change(&task, "feat/multi", "src/auth.rs", "pub fn ok() {}\n");

        let runs = spawn_review_with(
            &fx.host,
            SpawnReviewInput {
                factory_id: fx.factory.id.clone(),
                task_id: task.id.clone(),
                role_id: None,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].run.model.as_deref(), Some("claude-opus-4-6"));
        assert_eq!(runs[1].run.model.as_deref(), Some("claude-haiku-4-5"));
        // D31 cap enforced for all panel members.
        assert!(
            runs.iter()
                .all(|r| r.run.permission.as_deref() == Some("review"))
        );
    }

    #[tokio::test]
    async fn after_review_approve_ends_loop_cleanly_but_preserves_approval_ceiling() {
        let lua = r#"
return {
  after_review = function(ctx)
    return {
      action = "approve",
      reason = "acceptable residual risk",
    }
  end,
}
"#;
        // `auto_approve_tasks = false`: Lua `approve` MUST NOT bypass owner approval!
        let fx = setup_fx(lua, true, false);
        let default_impl = fx
            .factory
            .recipe
            .roles
            .iter()
            .find(|r| r.kind == RoleKind::Implement)
            .unwrap()
            .id
            .clone();

        let task = fx.create_task("Accept open with ceiling", TaskRisk::Routine);
        let impl_run = spawn_run_with(
            &fx.host,
            SpawnRunInput {
                factory_id: fx.factory.id.clone(),
                task_id: task.id.clone(),
                role_id: default_impl,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        submit_report_with(&fx.host, &impl_run.chat_session_id, worker_done_report()).unwrap();

        let rev = spawn_review_with(
            &fx.host,
            SpawnReviewInput {
                factory_id: fx.factory.id.clone(),
                task_id: task.id.clone(),
                role_id: None,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        submit_report_with(
            &fx.host,
            &rev[0].chat_session_id,
            review_report("changes_requested", Some("P1")),
        )
        .unwrap();
        resolve_groups_with(&fx.host, &fx.factory.id).await;

        // Loop closed cleanly (`AcceptOpen`), not asking for fixes.
        let loop_state = rounds::task_loop(
            &fx.db(),
            &fx.factory.recipe,
            &fstate::get_task(&fx.db(), &task.id).unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(
            loop_state
                .latest()
                .and_then(|r| r.resolved.as_ref())
                .and_then(|r| r.record.step.as_ref()),
            Some(&LoopStep::AcceptOpen)
        );
        assert!(loop_state.waiting_round().is_none());

        // Move to awaiting_approval; `move_task_for_agent(..., Done)` STILL enforces
        // `approval_required`!
        fstate::move_task(&fx.db(), &task.id, TaskStage::AwaitingApproval, None).unwrap();
        let err = fstate::move_task_for_agent(&fx.db(), &task.id, TaskStage::Done, None, None)
            .unwrap_err();
        assert_eq!(err.code(), "approval_required", "{err}");
    }
}
