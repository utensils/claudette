//! Pure-computation, sandboxed Lua workflow policy engine for factories.
//!
//! A Lua workflow script returns a table containing optional static recipe
//! fields (`roles`, `guidance`) and/or pure decision hooks (`select_worker`,
//! `select_review`, `after_review`).
//!
//! Every evaluation runs in a fresh sandboxed Luau VM with:
//! - Only `table`, `string`, `math`, and `utf8` standard libraries loaded.
//! - Dangerous globals (`os`, `io`, `package`, `require`, `debug`, `coroutine`,
//!   `ffi`, `dofile`, `loadfile`, `load`, `loadstring`, `collectgarbage`, etc.)
//!   explicitly removed and Luau sandbox mode enabled.
//! - An 8 MiB memory cap and a deterministic VM execution budget so infinite
//!   loops fail fast and safely.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use mlua::{
    Function as LuaFunction, Lua, LuaOptions, LuaSerdeExt, MultiValue, StdLib, Table as LuaTable,
    Value as LuaValue, VmState,
};
use serde::{Deserialize, Serialize};

use crate::model::factory_review_loop::ReviewLoop;
use crate::model::{PromptSource, Recipe, RecipeAgent, RecipeMerge, RecipeRole, RoleKind};

/// Hard memory cap for each sandboxed Lua workflow VM (8 MiB).
const MEMORY_LIMIT_BYTES: usize = 8 * 1024 * 1024;

/// Maximum VM interrupt ticks allowed per evaluation before aborting.
/// Luau invokes the interrupt handler on loop back-edges and calls, so an
/// infinite loop aborts deterministically within milliseconds.
const MAX_EXECUTION_TICKS: usize = 200_000;

/// Allowed top-level keys in the table returned by a Lua workflow script.
const ALLOWED_TOP_LEVEL_KEYS: &[&str] = &[
    "roles",
    "guidance",
    "select_worker",
    "select_review",
    "after_review",
];

/// Canonical order of workflow hook names.
const HOOK_KEYS: &[&str] = &["select_worker", "select_review", "after_review"];

/// Allowed keys in a `ReviewLoop` table.
const REVIEW_LOOP_KEYS: &[&str] = &[
    "auto_rounds",
    "then",
    "blocking",
    "rereview",
    "stop_early",
    "fix",
    "applies_to",
    "described_as",
];

#[derive(Debug)]
struct ExecutionBudgetExceeded;

impl fmt::Display for ExecutionBudgetExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Lua workflow exceeded execution budget ({MAX_EXECUTION_TICKS} steps)"
        )
    }
}

impl std::error::Error for ExecutionBudgetExceeded {}

/// Classification of an error returned by the Lua workflow engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LuaWorkflowErrorKind {
    Syntax,
    Runtime,
    BudgetExceeded,
    MemoryLimit,
    InvalidReturn,
    UnknownKey,
    InvalidField,
    Validation,
}

/// Structured error from parsing, validating, or evaluating a Lua workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LuaWorkflowError {
    pub kind: LuaWorkflowErrorKind,
    pub message: String,
}

impl LuaWorkflowError {
    pub fn new(kind: LuaWorkflowErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn syntax(message: impl Into<String>) -> Self {
        Self::new(LuaWorkflowErrorKind::Syntax, message)
    }

    pub fn runtime(message: impl Into<String>) -> Self {
        Self::new(LuaWorkflowErrorKind::Runtime, message)
    }

    pub fn budget_exceeded(message: impl Into<String>) -> Self {
        Self::new(LuaWorkflowErrorKind::BudgetExceeded, message)
    }

    pub fn memory_limit(message: impl Into<String>) -> Self {
        Self::new(LuaWorkflowErrorKind::MemoryLimit, message)
    }

    pub fn invalid_return(message: impl Into<String>) -> Self {
        Self::new(LuaWorkflowErrorKind::InvalidReturn, message)
    }

    pub fn unknown_key(message: impl Into<String>) -> Self {
        Self::new(LuaWorkflowErrorKind::UnknownKey, message)
    }

    pub fn invalid_field(message: impl Into<String>) -> Self {
        Self::new(LuaWorkflowErrorKind::InvalidField, message)
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(LuaWorkflowErrorKind::Validation, message)
    }
}

impl fmt::Display for LuaWorkflowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LuaWorkflowError {}

/// Summary produced by [`parse_lua_workflow`] and [`validate_lua_workflow`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LuaWorkflowSummary {
    /// Hook functions defined by the script, in canonical order.
    pub hooks: Vec<String>,
    /// Whether the script returned a static `roles` table.
    pub has_static_roles: bool,
    /// Extracted static recipe (with `workflow_lua` set to the script source)
    /// when `has_static_roles` is `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<Recipe>,
    /// The script's `guidance`, whether or not it returned `roles`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guidance: Option<String>,
    /// From [`validate_lua_workflow`] with a base recipe: which of `guidance`
    /// and `roles` that recipe has differently, so that the script's do
    /// nothing (`super::lua_settings`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unused: Vec<String>,
}

/// Factory metadata exposed as `ctx.factory` to Lua hooks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HookFactoryInfo {
    pub id: String,
    pub name: String,
    pub goal: String,
    pub delivery_mode: String,
}

/// Task fields exposed as `ctx.task` to `select_worker(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkerTaskContext {
    pub id: String,
    pub title: String,
    pub spec: String,
    pub risk: String,
    pub hot_files: Vec<String>,
    pub stage: String,
    pub attempt: u32,
}

/// Input context for `select_worker(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkerHookContext {
    pub task: WorkerTaskContext,
    pub factory: HookFactoryInfo,
}

/// Decision returned by `select_worker(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkerHookDecision {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(alias = "backend", skip_serializing_if = "Option::is_none")]
    pub backend_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Task fields exposed as `ctx.task` to `select_review(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewTaskContext {
    pub id: String,
    pub title: String,
    pub spec: String,
    pub risk: String,
    pub hot_files: Vec<String>,
}

/// Diff summary exposed as `ctx.diff` to `select_review(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewDiffContext {
    pub files: Vec<String>,
    pub added_lines: u32,
    pub removed_lines: u32,
}

/// Input context for `select_review(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewHookContext {
    pub task: ReviewTaskContext,
    pub diff: ReviewDiffContext,
    pub round: u32,
    pub factory: HookFactoryInfo,
}

/// Decision returned by `select_review(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewHookDecision {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<RecipeAgent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_rounds: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub require_owner_approval: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Task fields exposed as `ctx.task` to `after_review(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AfterReviewTaskContext {
    pub id: String,
    pub title: String,
    pub risk: String,
}

/// Findings breakdown exposed as `ctx.findings` to `after_review(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AfterReviewFindingsContext {
    pub p0: u32,
    pub p1: u32,
    pub p2: u32,
    pub blocking: u32,
    pub total: u32,
}

/// Diff summary exposed as `ctx.diff` to `after_review(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AfterReviewDiffContext {
    pub orig_lines: u32,
    pub fix_lines: u32,
    pub files: Vec<String>,
}

/// Input context for `after_review(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AfterReviewHookContext {
    pub task: AfterReviewTaskContext,
    pub round: u32,
    pub auto_rounds: u32,
    pub verdict: String,
    pub findings: AfterReviewFindingsContext,
    pub diff: AfterReviewDiffContext,
}

/// Action returned by `after_review(ctx)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterReviewAction {
    #[default]
    Default,
    Approve,
    Fix,
    AskOwner,
}

impl FromStr for AfterReviewAction {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "default" => Ok(Self::Default),
            "approve" => Ok(Self::Approve),
            "fix" => Ok(Self::Fix),
            "ask_owner" => Ok(Self::AskOwner),
            _ => Err(()),
        }
    }
}

/// Decision returned by `after_review(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AfterReviewHookDecision {
    pub action: AfterReviewAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix_role_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix_model: Option<String>,
    #[serde(alias = "fix_backend", skip_serializing_if = "Option::is_none")]
    pub fix_backend_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One dry-run scenario for [`simulate_lua_workflow`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkflowSimulationInput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub select_worker: Option<WorkerHookContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub select_review: Option<ReviewHookContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_review: Option<AfterReviewHookContext>,
}

/// Dry-run result for one [`WorkflowSimulationInput`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkflowSimulationOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker_decision: Option<WorkerHookDecision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_decision: Option<ReviewHookDecision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_review_decision: Option<AfterReviewHookDecision>,
    /// Advisory warnings checked against the effective recipe (e.g. a hook
    /// returned a `role_id` that is not in the recipe).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Evaluate a Lua workflow script in a sandboxed VM, inspect its returned
/// table, detect hook functions, and extract any static `roles` / `guidance`
/// into a [`Recipe`].
pub fn parse_lua_workflow(source: &str) -> Result<LuaWorkflowSummary, LuaWorkflowError> {
    let lua = create_sandboxed_lua()?;
    let table = eval_workflow_table(&lua, source)?;
    inspect_workflow_table(&lua, &table, source)
}

/// Parse a Lua workflow script and validate its static roles (via
/// `crate::factory::recipe::validate_recipe_roles`) or verify a hook-only
/// script against an optional `base_recipe`.
pub fn validate_lua_workflow(
    source: &str,
    base_recipe: Option<&Recipe>,
) -> Result<LuaWorkflowSummary, LuaWorkflowError> {
    let mut summary = parse_lua_workflow(source)?;
    if let Some(ref recipe) = summary.recipe {
        let issues: Vec<_> = crate::factory::recipe::validate_recipe_roles(recipe)
            .into_iter()
            .filter(|issue| !issue.is_warning())
            .collect();
        if !issues.is_empty() {
            let list = issues
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ");
            return Err(LuaWorkflowError::validation(list));
        }
    }
    // The base recipe's own role issues are validated separately by
    // `validate_recipe`.
    if let Some(base) = base_recipe {
        let unused = super::lua_settings::unused(&summary, base);
        summary.unused = unused.into_iter().map(str::to_string).collect();
    }
    Ok(summary)
}

/// Evaluate the optional `select_worker(ctx)` hook in a fresh sandboxed VM.
pub fn eval_select_worker(
    source: &str,
    ctx: &WorkerHookContext,
) -> Result<Option<WorkerHookDecision>, LuaWorkflowError> {
    let lua = create_sandboxed_lua()?;
    let table = eval_workflow_table(&lua, source)?;
    let Some(func) = get_hook_function(&table, "select_worker")? else {
        return Ok(None);
    };
    let lua_ctx = build_worker_ctx(&lua, ctx)?;
    let result: LuaValue = func.call(lua_ctx).map_err(map_lua_error)?;
    match result {
        LuaValue::Nil => Ok(None),
        LuaValue::Table(t) => parse_worker_decision(&t).map(Some),
        other => Err(LuaWorkflowError::invalid_return(format!(
            "select_worker must return nil or a table, got {}",
            lua_type_name(&other)
        ))),
    }
}

/// Evaluate the optional `select_review(ctx)` hook in a fresh sandboxed VM.
pub fn eval_select_review(
    source: &str,
    ctx: &ReviewHookContext,
) -> Result<Option<ReviewHookDecision>, LuaWorkflowError> {
    let lua = create_sandboxed_lua()?;
    let table = eval_workflow_table(&lua, source)?;
    let Some(func) = get_hook_function(&table, "select_review")? else {
        return Ok(None);
    };
    let lua_ctx = build_review_ctx(&lua, ctx)?;
    let result: LuaValue = func.call(lua_ctx).map_err(map_lua_error)?;
    match result {
        LuaValue::Nil => Ok(None),
        LuaValue::Table(t) => parse_review_decision(&t).map(Some),
        other => Err(LuaWorkflowError::invalid_return(format!(
            "select_review must return nil or a table, got {}",
            lua_type_name(&other)
        ))),
    }
}

/// Evaluate the optional `after_review(ctx)` hook in a fresh sandboxed VM.
pub fn eval_after_review(
    source: &str,
    ctx: &AfterReviewHookContext,
) -> Result<Option<AfterReviewHookDecision>, LuaWorkflowError> {
    let lua = create_sandboxed_lua()?;
    let table = eval_workflow_table(&lua, source)?;
    let Some(func) = get_hook_function(&table, "after_review")? else {
        return Ok(None);
    };
    let lua_ctx = build_after_review_ctx(&lua, ctx)?;
    let result: LuaValue = func.call(lua_ctx).map_err(map_lua_error)?;
    match result {
        LuaValue::Nil => Ok(None),
        LuaValue::Table(t) => parse_after_review_decision(&t).map(Some),
        other => Err(LuaWorkflowError::invalid_return(format!(
            "after_review must return nil or a table, got {}",
            lua_type_name(&other)
        ))),
    }
}

/// Dry-run a Lua workflow script across one or more synthetic scenarios.
///
/// Validates the script first, then executes each requested hook in isolation
/// and checks returned role ids against the effective recipe (the script's
/// static recipe if present, otherwise `base_recipe`).
pub fn simulate_lua_workflow(
    source: &str,
    base_recipe: Option<&Recipe>,
    inputs: &[WorkflowSimulationInput],
) -> Result<Vec<WorkflowSimulationOutput>, LuaWorkflowError> {
    let summary = validate_lua_workflow(source, base_recipe)?;
    let effective_recipe = summary.recipe.as_ref().or(base_recipe);
    let has_role = |role_id: &str| {
        effective_recipe.is_none_or(|recipe| recipe.roles.iter().any(|r| r.id == role_id))
    };

    let mut outputs = Vec::with_capacity(inputs.len());
    for input in inputs {
        let mut warnings = Vec::new();

        let worker_decision = match &input.select_worker {
            Some(ctx) => {
                let decision = eval_select_worker(source, ctx)?;
                if let Some(ref d) = decision
                    && let Some(ref role_id) = d.role_id
                    && !has_role(role_id)
                {
                    warnings.push(format!(
                        "select_worker returned unknown role_id {role_id:?}"
                    ));
                }
                decision
            }
            None => None,
        };

        let review_decision = match &input.select_review {
            Some(ctx) => {
                let decision = eval_select_review(source, ctx)?;
                if let Some(ref d) = decision {
                    if let Some(ref role_id) = d.role_id
                        && !has_role(role_id)
                    {
                        warnings.push(format!(
                            "select_review returned unknown role_id {role_id:?}"
                        ));
                    }
                    for role_id in &d.roles {
                        if !has_role(role_id) {
                            warnings.push(format!(
                                "select_review returned unknown role {role_id:?} in roles"
                            ));
                        }
                    }
                }
                decision
            }
            None => None,
        };

        let after_review_decision = match &input.after_review {
            Some(ctx) => {
                let decision = eval_after_review(source, ctx)?;
                if let Some(ref d) = decision
                    && let Some(ref role_id) = d.fix_role_id
                    && !has_role(role_id)
                {
                    warnings.push(format!(
                        "after_review returned unknown fix_role_id {role_id:?}"
                    ));
                }
                decision
            }
            None => None,
        };

        outputs.push(WorkflowSimulationOutput {
            name: input.name.clone(),
            worker_decision,
            review_decision,
            after_review_decision,
            warnings,
        });
    }

    Ok(outputs)
}

// ---------------------------------------------------------------------------
// Pure-Rust glob matching (`*`, `**`, `?`)
// ---------------------------------------------------------------------------

/// Normalize a repo-relative path or glob pattern for matching: convert `\`
/// to `/` and strip leading `./`.
fn normalize_path(input: &str) -> String {
    let replaced = input.replace('\\', "/");
    let mut trimmed = replaced.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.to_string()
}

/// Match a repo-relative path against a glob pattern supporting `*` (single
/// path segment wildcard), `**` (zero or more path segments), and `?` (single
/// non-`/` character). Runs in guaranteed polynomial time with no backtracking
/// blowup.
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    let pat = normalize_path(pattern);
    let txt = normalize_path(path);

    if pat.is_empty() {
        return txt.is_empty();
    }

    let p_segs: Vec<&str> = pat.split('/').collect();
    let has_inline_double_star = p_segs.iter().any(|s| *s != "**" && s.contains("**"));

    if has_inline_double_star {
        return glob_matches_chars(&pat, &txt);
    }

    let s_segs: Vec<&str> = if txt.is_empty() {
        Vec::new()
    } else {
        txt.split('/').collect()
    };

    let m = p_segs.len();
    let n = s_segs.len();
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[m][n] = true;

    for i in (0..m).rev() {
        if p_segs[i] == "**" {
            dp[i][n] = dp[i + 1][n];
            for j in (0..n).rev() {
                dp[i][j] = dp[i + 1][j] || dp[i][j + 1];
            }
        } else {
            for j in (0..n).rev() {
                dp[i][j] = dp[i + 1][j + 1] && segment_matches(p_segs[i], s_segs[j]);
            }
        }
    }

    dp[0][0]
}

/// Match one path segment (no `/`) against a segment pattern containing `*`
/// and `?`.
fn segment_matches(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (m, n) = (p.len(), t.len());
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[m][n] = true;

    for i in (0..m).rev() {
        match p[i] {
            '*' => {
                dp[i][n] = dp[i + 1][n];
                for j in (0..n).rev() {
                    dp[i][j] = dp[i + 1][j] || dp[i][j + 1];
                }
            }
            '?' => {
                for j in (0..n).rev() {
                    dp[i][j] = dp[i + 1][j + 1];
                }
            }
            ch => {
                for j in (0..n).rev() {
                    dp[i][j] = t[j] == ch && dp[i + 1][j + 1];
                }
            }
        }
    }

    dp[0][0]
}

/// Character-level DP fallback for patterns that combine `**` inline with
/// other characters inside a single segment (e.g. `src/**.rs`).
fn glob_matches_chars(pattern: &str, text: &str) -> bool {
    #[derive(Clone, Copy)]
    enum Token {
        DoubleStar,
        Star,
        Question,
        Literal(char),
    }

    let mut tokens = Vec::new();
    let chars: Vec<char> = pattern.chars().collect();
    let mut idx = 0;
    while idx < chars.len() {
        match chars[idx] {
            '*' => {
                let mut stars = 0;
                while idx < chars.len() && chars[idx] == '*' {
                    stars += 1;
                    idx += 1;
                }
                if stars >= 2 {
                    tokens.push(Token::DoubleStar);
                } else {
                    tokens.push(Token::Star);
                }
            }
            '?' => {
                tokens.push(Token::Question);
                idx += 1;
            }
            ch => {
                tokens.push(Token::Literal(ch));
                idx += 1;
            }
        }
    }

    let t: Vec<char> = text.chars().collect();
    let (m, n) = (tokens.len(), t.len());
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[m][n] = true;

    for i in (0..m).rev() {
        match tokens[i] {
            Token::DoubleStar => {
                dp[i][n] = dp[i + 1][n];
                for j in (0..n).rev() {
                    dp[i][j] = dp[i + 1][j] || dp[i][j + 1];
                }
            }
            Token::Star => {
                dp[i][n] = dp[i + 1][n];
                for j in (0..n).rev() {
                    dp[i][j] = dp[i + 1][j] || (t[j] != '/' && dp[i][j + 1]);
                }
            }
            Token::Question => {
                for j in (0..n).rev() {
                    dp[i][j] = t[j] != '/' && dp[i + 1][j + 1];
                }
            }
            Token::Literal(ch) => {
                for j in (0..n).rev() {
                    dp[i][j] = t[j] == ch && dp[i + 1][j + 1];
                }
            }
        }
    }

    dp[0][0]
}

// ---------------------------------------------------------------------------
// Sandboxed VM construction & evaluation
// ---------------------------------------------------------------------------

fn create_sandboxed_lua() -> Result<Lua, LuaWorkflowError> {
    let libs = StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8;
    let lua = Lua::new_with(libs, LuaOptions::default())
        .map_err(|e| LuaWorkflowError::runtime(format!("failed to create Lua VM: {e}")))?;

    let globals = lua.globals();
    for name in [
        "os",
        "io",
        "package",
        "require",
        "debug",
        "coroutine",
        "ffi",
        "dofile",
        "loadfile",
        "load",
        "loadstring",
        "collectgarbage",
        "gcinfo",
        "newproxy",
        "setfenv",
        "getfenv",
    ] {
        globals.set(name, LuaValue::Nil).map_err(|e| {
            LuaWorkflowError::runtime(format!("failed to remove global '{name}': {e}"))
        })?;
    }

    lua.sandbox(true)
        .map_err(|e| LuaWorkflowError::runtime(format!("failed to enable Lua sandbox: {e}")))?;

    lua.set_memory_limit(MEMORY_LIMIT_BYTES)
        .map_err(|e| LuaWorkflowError::runtime(format!("failed to set Lua memory limit: {e}")))?;

    let ticks = Arc::new(AtomicUsize::new(0));
    lua.set_interrupt(move |_| {
        let count = ticks.fetch_add(1, Ordering::Relaxed) + 1;
        if count > MAX_EXECUTION_TICKS {
            Err(mlua::Error::external(ExecutionBudgetExceeded))
        } else {
            Ok(VmState::Continue)
        }
    });

    Ok(lua)
}

fn eval_workflow_table(lua: &Lua, source: &str) -> Result<LuaTable, LuaWorkflowError> {
    let value: LuaValue = lua
        .load(source)
        .set_name("workflow.lua")
        .eval()
        .map_err(map_lua_error)?;
    match value {
        LuaValue::Table(t) => Ok(t),
        other => Err(LuaWorkflowError::invalid_return(format!(
            "workflow script must return a table, got {}",
            lua_type_name(&other)
        ))),
    }
}

fn is_budget_exceeded(err: &mlua::Error) -> bool {
    match err {
        mlua::Error::ExternalError(e) => e.downcast_ref::<ExecutionBudgetExceeded>().is_some(),
        mlua::Error::CallbackError { cause, .. } | mlua::Error::WithContext { cause, .. } => {
            is_budget_exceeded(cause)
        }
        _ => false,
    }
}

fn is_memory_error(err: &mlua::Error) -> bool {
    match err {
        mlua::Error::MemoryError(_) => true,
        mlua::Error::CallbackError { cause, .. } | mlua::Error::WithContext { cause, .. } => {
            is_memory_error(cause)
        }
        _ => false,
    }
}

fn map_lua_error(err: mlua::Error) -> LuaWorkflowError {
    if is_budget_exceeded(&err) {
        return LuaWorkflowError::budget_exceeded(ExecutionBudgetExceeded.to_string());
    }
    if is_memory_error(&err) {
        return LuaWorkflowError::memory_limit(format!(
            "Lua workflow exceeded memory limit ({} bytes)",
            MEMORY_LIMIT_BYTES
        ));
    }
    match err {
        mlua::Error::SyntaxError { message, .. } => LuaWorkflowError::syntax(message),
        other => LuaWorkflowError::runtime(other.to_string()),
    }
}

fn lua_type_name(v: &LuaValue) -> &'static str {
    match v {
        LuaValue::Nil => "nil",
        LuaValue::Boolean(_) => "boolean",
        LuaValue::LightUserData(_) => "lightuserdata",
        LuaValue::Integer(_) | LuaValue::Number(_) => "number",
        LuaValue::Vector(_) => "vector",
        LuaValue::String(_) => "string",
        LuaValue::Table(_) => "table",
        LuaValue::Function(_) => "function",
        LuaValue::Thread(_) => "thread",
        LuaValue::UserData(_) => "userdata",
        LuaValue::Buffer(_) => "buffer",
        LuaValue::Error(_) => "error",
        LuaValue::Other(_) => "other",
    }
}

// ---------------------------------------------------------------------------
// Workflow table inspection & static recipe extraction
// ---------------------------------------------------------------------------

fn inspect_workflow_table(
    lua: &Lua,
    table: &LuaTable,
    source: &str,
) -> Result<LuaWorkflowSummary, LuaWorkflowError> {
    let mut found_hooks = std::collections::BTreeSet::new();
    let mut guidance: Option<String> = None;
    let mut static_roles: Option<Vec<RecipeRole>> = None;

    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, v) = pair.map_err(map_lua_error)?;
        let LuaValue::String(key_str) = k else {
            return Err(LuaWorkflowError::unknown_key(format!(
                "workflow table keys must be strings, got {}",
                lua_type_name(&k)
            )));
        };
        let key = key_str
            .to_str()
            .map_err(|e| LuaWorkflowError::invalid_field(format!("invalid UTF-8 key: {e}")))?
            .to_string();

        if !ALLOWED_TOP_LEVEL_KEYS.contains(&key.as_str()) {
            return Err(LuaWorkflowError::unknown_key(format!(
                "unknown workflow field {key:?}; allowed fields: {}",
                ALLOWED_TOP_LEVEL_KEYS.join(", ")
            )));
        }

        match key.as_str() {
            "select_worker" | "select_review" | "after_review" => {
                if !matches!(v, LuaValue::Function(_)) {
                    return Err(LuaWorkflowError::invalid_field(format!(
                        "hook {key:?} must be a function, got {}",
                        lua_type_name(&v)
                    )));
                }
                found_hooks.insert(key);
            }
            "guidance" => {
                let LuaValue::String(s) = v else {
                    return Err(LuaWorkflowError::invalid_field(format!(
                        "workflow field \"guidance\" must be a string, got {}",
                        lua_type_name(&v)
                    )));
                };
                let text = s.to_str().map_err(|e| {
                    LuaWorkflowError::invalid_field(format!("invalid UTF-8 in guidance: {e}"))
                })?;
                guidance = Some(text.to_string());
            }
            "roles" => {
                let LuaValue::Table(roles_table) = v else {
                    return Err(LuaWorkflowError::invalid_field(format!(
                        "workflow field \"roles\" must be a table, got {}",
                        lua_type_name(&v)
                    )));
                };
                static_roles = Some(parse_roles_table(lua, &roles_table)?);
            }
            _ => unreachable!(),
        }
    }

    let hooks = HOOK_KEYS
        .iter()
        .filter(|h| found_hooks.contains(**h))
        .map(|h| (*h).to_string())
        .collect();

    let has_static_roles = static_roles.is_some();
    let recipe = static_roles.map(|roles| Recipe {
        roles,
        guidance: guidance.clone().unwrap_or_default(),
        workflow_lua: Some(source.to_string()),
    });

    Ok(LuaWorkflowSummary {
        hooks,
        has_static_roles,
        recipe,
        guidance,
        unused: Vec::new(),
    })
}

fn get_hook_function(
    table: &LuaTable,
    name: &str,
) -> Result<Option<LuaFunction>, LuaWorkflowError> {
    let val: LuaValue = table.get(name).map_err(map_lua_error)?;
    match val {
        LuaValue::Nil => Ok(None),
        LuaValue::Function(f) => Ok(Some(f)),
        other => Err(LuaWorkflowError::invalid_field(format!(
            "hook {name:?} must be a function, got {}",
            lua_type_name(&other)
        ))),
    }
}

fn parse_roles_table(lua: &Lua, table: &LuaTable) -> Result<Vec<RecipeRole>, LuaWorkflowError> {
    let mut int_entries: Vec<(i64, LuaValue)> = Vec::new();
    let mut str_entries: Vec<(String, LuaValue)> = Vec::new();

    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, v) = pair.map_err(map_lua_error)?;
        match k {
            LuaValue::Integer(i) => int_entries.push((i64::from(i), v)),
            LuaValue::Number(n) if n.fract() == 0.0 && n >= 1.0 => {
                int_entries.push((n as i64, v));
            }
            LuaValue::String(s) => {
                let key = s
                    .to_str()
                    .map_err(|e| {
                        LuaWorkflowError::invalid_field(format!("invalid UTF-8 role key: {e}"))
                    })?
                    .to_string();
                str_entries.push((key, v));
            }
            other => {
                return Err(LuaWorkflowError::invalid_field(format!(
                    "roles table keys must be strings or integers, got {}",
                    lua_type_name(&other)
                )));
            }
        }
    }

    if !int_entries.is_empty() && !str_entries.is_empty() {
        return Err(LuaWorkflowError::invalid_field(
            "roles table cannot mix array entries and named keys",
        ));
    }

    if !int_entries.is_empty() {
        int_entries.sort_by_key(|(idx, _)| *idx);
        let mut roles = Vec::with_capacity(int_entries.len());
        for (idx, val) in int_entries {
            let LuaValue::Table(role_tbl) = val else {
                return Err(LuaWorkflowError::invalid_field(format!(
                    "roles[{idx}] must be a table, got {}",
                    lua_type_name(&val)
                )));
            };
            roles.push(parse_role_table(lua, &role_tbl, None)?);
        }
        return Ok(roles);
    }

    let mut roles = Vec::with_capacity(str_entries.len());
    for (key, val) in str_entries {
        let LuaValue::Table(role_tbl) = val else {
            return Err(LuaWorkflowError::invalid_field(format!(
                "roles.{key} must be a table, got {}",
                lua_type_name(&val)
            )));
        };
        roles.push(parse_role_table(lua, &role_tbl, Some(&key))?);
    }
    // Sort map-defined roles deterministically: lead first, then implement,
    // review, merge_review, fix, with id as tie-breaker.
    roles.sort_by(|a, b| {
        role_kind_rank(a.kind)
            .cmp(&role_kind_rank(b.kind))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(roles)
}

fn role_kind_rank(kind: RoleKind) -> u8 {
    match kind {
        RoleKind::Lead => 0,
        RoleKind::Implement => 1,
        RoleKind::Review => 2,
        RoleKind::MergeReview => 3,
        RoleKind::Fix => 4,
    }
}

fn infer_role_kind_from_id(id: &str) -> RoleKind {
    let lower = id.to_ascii_lowercase();
    if lower == "lead" || lower.starts_with("lead_") || lower.starts_with("lead-") {
        RoleKind::Lead
    } else if lower == "merge_review"
        || lower == "merge-review"
        || lower.starts_with("merge_review_")
        || lower.starts_with("merge-review-")
    {
        RoleKind::MergeReview
    } else if lower == "review" || lower.starts_with("review_") || lower.starts_with("review-") {
        RoleKind::Review
    } else if lower == "fix" || lower.starts_with("fix_") || lower.starts_with("fix-") {
        RoleKind::Fix
    } else {
        RoleKind::Implement
    }
}

fn parse_role_table(
    lua: &Lua,
    table: &LuaTable,
    default_id: Option<&str>,
) -> Result<RecipeRole, LuaWorkflowError> {
    const ALLOWED_ROLE_KEYS: &[&str] = &[
        "id",
        "kind",
        "label",
        "agents",
        "merge",
        "prompt",
        "permission",
        "timeout_minutes",
        "fallback",
        "use_when",
        "review_loop",
        // Ergonomic single-agent shorthand fields
        "backend",
        "backend_id",
        "agent",
        "model",
        "effort",
    ];

    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, _) = pair.map_err(map_lua_error)?;
        let key = expect_string_key(&k, "role")?;
        if !ALLOWED_ROLE_KEYS.contains(&key.as_str()) {
            return Err(LuaWorkflowError::unknown_key(format!(
                "unknown field {key:?} in role definition"
            )));
        }
    }

    let id = match get_opt_string(table, "id", "role")? {
        Some(explicit) if !explicit.trim().is_empty() => explicit,
        _ => match default_id {
            Some(name) if !name.trim().is_empty() => name.to_string(),
            _ => {
                return Err(LuaWorkflowError::invalid_field(
                    "role definition is missing required string field \"id\"",
                ));
            }
        },
    };

    let kind = match get_opt_string(table, "kind", &format!("role {id:?}"))? {
        Some(raw) => RoleKind::from_str(&raw).map_err(|e| {
            LuaWorkflowError::invalid_field(format!("role {id:?} has invalid kind: {e}"))
        })?,
        None => infer_role_kind_from_id(&id),
    };

    let label = get_opt_string(table, "label", &format!("role {id:?}"))?.unwrap_or_default();
    let permission =
        get_opt_string(table, "permission", &format!("role {id:?}"))?.unwrap_or_default();
    let use_when = get_opt_string(table, "use_when", &format!("role {id:?}"))?.unwrap_or_default();

    let timeout_minutes = get_opt_u32(table, "timeout_minutes", &format!("role {id:?}"))?;

    let shorthand_backend = extract_backend_id(table, &format!("role {id:?}"))?;
    let shorthand_model = get_opt_string(table, "model", &format!("role {id:?}"))?;
    let shorthand_effort = get_opt_string(table, "effort", &format!("role {id:?}"))?;
    let has_shorthand =
        shorthand_backend.is_some() || shorthand_model.is_some() || shorthand_effort.is_some();

    let agents_val: LuaValue = table.get("agents").map_err(map_lua_error)?;
    let agents = match agents_val {
        LuaValue::Nil => {
            if has_shorthand {
                vec![RecipeAgent {
                    backend_id: shorthand_backend,
                    model: shorthand_model,
                    effort: shorthand_effort,
                    prompt: None,
                }]
            } else {
                // Ergonomic default: `lead = {}` means a single default agent.
                vec![RecipeAgent::default()]
            }
        }
        LuaValue::Table(t) => {
            if has_shorthand {
                return Err(LuaWorkflowError::invalid_field(format!(
                    "role {id:?} cannot set both \"agents\" and top-level backend/model/effort shorthand"
                )));
            }
            parse_agent_list(&t, &format!("role {id:?}.agents"))?
        }
        other => {
            return Err(LuaWorkflowError::invalid_field(format!(
                "role {id:?} field \"agents\" must be a table, got {}",
                lua_type_name(&other)
            )));
        }
    };

    let merge = match table.get::<LuaValue>("merge").map_err(map_lua_error)? {
        LuaValue::Nil => None,
        LuaValue::Table(t) => Some(parse_merge_table(&t, &format!("role {id:?}.merge"))?),
        other => {
            return Err(LuaWorkflowError::invalid_field(format!(
                "role {id:?} field \"merge\" must be a table, got {}",
                lua_type_name(&other)
            )));
        }
    };

    let prompt = match table.get::<LuaValue>("prompt").map_err(map_lua_error)? {
        LuaValue::Nil => PromptSource::default(),
        other => parse_prompt_source(other, &format!("role {id:?}.prompt"))?,
    };

    let fallback = match table.get::<LuaValue>("fallback").map_err(map_lua_error)? {
        LuaValue::Nil => Vec::new(),
        LuaValue::Table(t) => parse_agent_list(&t, &format!("role {id:?}.fallback"))?,
        other => {
            return Err(LuaWorkflowError::invalid_field(format!(
                "role {id:?} field \"fallback\" must be a table, got {}",
                lua_type_name(&other)
            )));
        }
    };

    let review_loop = match table
        .get::<LuaValue>("review_loop")
        .map_err(map_lua_error)?
    {
        LuaValue::Nil => None,
        LuaValue::Table(t) => Some(parse_review_loop_table(
            lua,
            &t,
            &format!("role {id:?}.review_loop"),
        )?),
        other => {
            return Err(LuaWorkflowError::invalid_field(format!(
                "role {id:?} field \"review_loop\" must be a table, got {}",
                lua_type_name(&other)
            )));
        }
    };

    Ok(RecipeRole {
        id,
        kind,
        label,
        agents,
        merge,
        prompt,
        permission,
        timeout_minutes,
        fallback,
        use_when,
        review_loop,
    })
}

fn parse_agent_list(table: &LuaTable, context: &str) -> Result<Vec<RecipeAgent>, LuaWorkflowError> {
    let items = collect_sequence(table, context)?;
    let mut out = Vec::with_capacity(items.len());
    for (idx, val) in items.into_iter().enumerate() {
        let LuaValue::Table(t) = val else {
            return Err(LuaWorkflowError::invalid_field(format!(
                "{context}[{}] must be a table, got {}",
                idx + 1,
                lua_type_name(&val)
            )));
        };
        out.push(parse_agent_table(&t, &format!("{context}[{}]", idx + 1))?);
    }
    Ok(out)
}

fn parse_agent_table(table: &LuaTable, context: &str) -> Result<RecipeAgent, LuaWorkflowError> {
    const ALLOWED_AGENT_KEYS: &[&str] = &[
        "backend_id",
        "backend",
        "agent",
        "model",
        "effort",
        "prompt",
    ];
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, _) = pair.map_err(map_lua_error)?;
        let key = expect_string_key(&k, context)?;
        if !ALLOWED_AGENT_KEYS.contains(&key.as_str()) {
            return Err(LuaWorkflowError::unknown_key(format!(
                "unknown field {key:?} in {context}"
            )));
        }
    }

    let backend_id = extract_backend_id(table, context)?;
    let model = get_opt_string(table, "model", context)?;
    let effort = get_opt_string(table, "effort", context)?;
    let prompt = match table.get::<LuaValue>("prompt").map_err(map_lua_error)? {
        LuaValue::Nil => None,
        other => Some(parse_prompt_source(other, &format!("{context}.prompt"))?),
    };

    Ok(RecipeAgent {
        backend_id,
        model,
        effort,
        prompt,
    })
}

fn parse_merge_table(table: &LuaTable, context: &str) -> Result<RecipeMerge, LuaWorkflowError> {
    const ALLOWED_MERGE_KEYS: &[&str] = &[
        "agent",
        "prompt",
        "backend",
        "backend_id",
        "model",
        "effort",
    ];
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, _) = pair.map_err(map_lua_error)?;
        let key = expect_string_key(&k, context)?;
        if !ALLOWED_MERGE_KEYS.contains(&key.as_str()) {
            return Err(LuaWorkflowError::unknown_key(format!(
                "unknown field {key:?} in {context}"
            )));
        }
    }

    let agent = match table.get::<LuaValue>("agent").map_err(map_lua_error)? {
        LuaValue::Table(t) => parse_agent_table(&t, &format!("{context}.agent"))?,
        LuaValue::String(s) => RecipeAgent {
            backend_id: Some(
                s.to_str()
                    .map_err(|e| {
                        LuaWorkflowError::invalid_field(format!(
                            "invalid UTF-8 in {context}.agent: {e}"
                        ))
                    })?
                    .to_string(),
            ),
            ..RecipeAgent::default()
        },
        LuaValue::Nil => RecipeAgent {
            backend_id: extract_backend_id(table, context)?,
            model: get_opt_string(table, "model", context)?,
            effort: get_opt_string(table, "effort", context)?,
            prompt: None,
        },
        other => {
            return Err(LuaWorkflowError::invalid_field(format!(
                "{context}.agent must be a table or string, got {}",
                lua_type_name(&other)
            )));
        }
    };

    let prompt = match table.get::<LuaValue>("prompt").map_err(map_lua_error)? {
        LuaValue::Nil => PromptSource::default(),
        other => parse_prompt_source(other, &format!("{context}.prompt"))?,
    };

    Ok(RecipeMerge { agent, prompt })
}

fn parse_prompt_source(value: LuaValue, context: &str) -> Result<PromptSource, LuaWorkflowError> {
    match value {
        LuaValue::String(s) => Ok(PromptSource {
            inline: Some(
                s.to_str()
                    .map_err(|e| {
                        LuaWorkflowError::invalid_field(format!("invalid UTF-8 in {context}: {e}"))
                    })?
                    .to_string(),
            ),
            ..PromptSource::default()
        }),
        LuaValue::Table(table) => {
            const ALLOWED_PROMPT_KEYS: &[&str] =
                &["skill", "command", "inline", "builtin", "append"];
            for pair in table.pairs::<LuaValue, LuaValue>() {
                let (k, _) = pair.map_err(map_lua_error)?;
                let key = expect_string_key(&k, context)?;
                if !ALLOWED_PROMPT_KEYS.contains(&key.as_str()) {
                    return Err(LuaWorkflowError::unknown_key(format!(
                        "unknown field {key:?} in {context}"
                    )));
                }
            }
            Ok(PromptSource {
                skill: get_opt_string(&table, "skill", context)?,
                command: get_opt_string(&table, "command", context)?,
                inline: get_opt_string(&table, "inline", context)?,
                builtin: get_opt_string(&table, "builtin", context)?,
                append: get_opt_string(&table, "append", context)?,
            })
        }
        other => Err(LuaWorkflowError::invalid_field(format!(
            "{context} must be a string or table, got {}",
            lua_type_name(&other)
        ))),
    }
}

fn parse_review_loop_table(
    lua: &Lua,
    table: &LuaTable,
    context: &str,
) -> Result<ReviewLoop, LuaWorkflowError> {
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, _) = pair.map_err(map_lua_error)?;
        let key = expect_string_key(&k, context)?;
        if !REVIEW_LOOP_KEYS.contains(&key.as_str()) {
            return Err(LuaWorkflowError::unknown_key(format!(
                "unknown field {key:?} in {context}"
            )));
        }
    }
    let json: serde_json::Value = lua
        .from_value(LuaValue::Table(table.clone()))
        .map_err(|e| LuaWorkflowError::invalid_field(format!("{context}: {e}")))?;
    serde_json::from_value(json)
        .map_err(|e| LuaWorkflowError::invalid_field(format!("{context}: {e}")))
}

fn extract_backend_id(table: &LuaTable, context: &str) -> Result<Option<String>, LuaWorkflowError> {
    let mut found: Option<(&str, String)> = None;
    for key in ["backend_id", "backend", "agent"] {
        if let Some(val) = get_opt_string(table, key, context)? {
            if let Some((prev_key, _)) = found {
                return Err(LuaWorkflowError::invalid_field(format!(
                    "{context} specifies both {prev_key:?} and {key:?}; use only one"
                )));
            }
            found = Some((key, val));
        }
    }
    Ok(found.map(|(_, v)| v))
}

// ---------------------------------------------------------------------------
// Hook context builders
// ---------------------------------------------------------------------------

fn build_factory_table(lua: &Lua, factory: &HookFactoryInfo) -> Result<LuaTable, LuaWorkflowError> {
    let t = lua.create_table().map_err(map_lua_error)?;
    t.set("id", factory.id.as_str()).map_err(map_lua_error)?;
    t.set("name", factory.name.as_str())
        .map_err(map_lua_error)?;
    t.set("goal", factory.goal.as_str())
        .map_err(map_lua_error)?;
    t.set("delivery_mode", factory.delivery_mode.as_str())
        .map_err(map_lua_error)?;
    Ok(t)
}

fn build_string_seq(lua: &Lua, items: &[String]) -> Result<LuaTable, LuaWorkflowError> {
    let t = lua.create_table().map_err(map_lua_error)?;
    for (idx, item) in items.iter().enumerate() {
        t.set(idx + 1, item.as_str()).map_err(map_lua_error)?;
    }
    Ok(t)
}

fn build_worker_ctx(lua: &Lua, ctx: &WorkerHookContext) -> Result<LuaTable, LuaWorkflowError> {
    let root = lua.create_table().map_err(map_lua_error)?;

    let task = lua.create_table().map_err(map_lua_error)?;
    task.set("id", ctx.task.id.as_str())
        .map_err(map_lua_error)?;
    task.set("title", ctx.task.title.as_str())
        .map_err(map_lua_error)?;
    task.set("spec", ctx.task.spec.as_str())
        .map_err(map_lua_error)?;
    task.set("risk", ctx.task.risk.as_str())
        .map_err(map_lua_error)?;
    task.set("hot_files", build_string_seq(lua, &ctx.task.hot_files)?)
        .map_err(map_lua_error)?;
    task.set("stage", ctx.task.stage.as_str())
        .map_err(map_lua_error)?;
    task.set("attempt", ctx.task.attempt)
        .map_err(map_lua_error)?;

    root.set("task", task).map_err(map_lua_error)?;
    root.set("factory", build_factory_table(lua, &ctx.factory)?)
        .map_err(map_lua_error)?;
    Ok(root)
}

/// Extract the single string argument from a Lua helper call, accepting both
/// dot syntax (`ctx.diff.matches(pat)`) and colon syntax (`ctx.diff:matches(pat)`).
fn extract_helper_string_arg(args: MultiValue, helper: &str) -> mlua::Result<String> {
    let mut iter = args.into_iter();
    match (iter.next(), iter.next(), iter.next()) {
        (Some(LuaValue::String(s)), None, None) => Ok(s.to_str()?.to_string()),
        (Some(LuaValue::Table(_)), Some(LuaValue::String(s)), None) => Ok(s.to_str()?.to_string()),
        _ => Err(mlua::Error::runtime(format!(
            "diff.{helper} expects a single string argument"
        ))),
    }
}

fn attach_diff_helpers(
    lua: &Lua,
    diff_table: &LuaTable,
    files: &[String],
) -> Result<(), LuaWorkflowError> {
    let normalized_files: Arc<Vec<String>> =
        Arc::new(files.iter().map(|f| normalize_path(f)).collect());

    let files_for_matches = Arc::clone(&normalized_files);
    let matches_fn = lua
        .create_function(move |_, args: MultiValue| {
            let pattern = extract_helper_string_arg(args, "matches")?;
            Ok(files_for_matches
                .iter()
                .any(|file| glob_matches(&pattern, file)))
        })
        .map_err(map_lua_error)?;
    diff_table
        .set("matches", matches_fn)
        .map_err(map_lua_error)?;

    let files_for_touches = Arc::clone(&normalized_files);
    let touches_fn = lua
        .create_function(move |_, args: MultiValue| {
            let target = normalize_path(&extract_helper_string_arg(args, "touches")?);
            Ok(files_for_touches.iter().any(|file| file == &target))
        })
        .map_err(map_lua_error)?;
    diff_table
        .set("touches", touches_fn)
        .map_err(map_lua_error)?;

    let files_for_prefix = normalized_files;
    let prefix_fn = lua
        .create_function(move |_, args: MultiValue| {
            let prefix = normalize_path(&extract_helper_string_arg(args, "any_prefix")?);
            Ok(files_for_prefix
                .iter()
                .any(|file| file.starts_with(&prefix)))
        })
        .map_err(map_lua_error)?;
    diff_table
        .set("any_prefix", prefix_fn)
        .map_err(map_lua_error)?;

    Ok(())
}

fn build_review_ctx(lua: &Lua, ctx: &ReviewHookContext) -> Result<LuaTable, LuaWorkflowError> {
    let root = lua.create_table().map_err(map_lua_error)?;

    let task = lua.create_table().map_err(map_lua_error)?;
    task.set("id", ctx.task.id.as_str())
        .map_err(map_lua_error)?;
    task.set("title", ctx.task.title.as_str())
        .map_err(map_lua_error)?;
    task.set("spec", ctx.task.spec.as_str())
        .map_err(map_lua_error)?;
    task.set("risk", ctx.task.risk.as_str())
        .map_err(map_lua_error)?;
    task.set("hot_files", build_string_seq(lua, &ctx.task.hot_files)?)
        .map_err(map_lua_error)?;

    let diff = lua.create_table().map_err(map_lua_error)?;
    diff.set("files", build_string_seq(lua, &ctx.diff.files)?)
        .map_err(map_lua_error)?;
    diff.set("added_lines", ctx.diff.added_lines)
        .map_err(map_lua_error)?;
    diff.set("removed_lines", ctx.diff.removed_lines)
        .map_err(map_lua_error)?;
    attach_diff_helpers(lua, &diff, &ctx.diff.files)?;

    root.set("task", task).map_err(map_lua_error)?;
    root.set("diff", diff).map_err(map_lua_error)?;
    root.set("round", ctx.round).map_err(map_lua_error)?;
    root.set("factory", build_factory_table(lua, &ctx.factory)?)
        .map_err(map_lua_error)?;
    Ok(root)
}

fn build_after_review_ctx(
    lua: &Lua,
    ctx: &AfterReviewHookContext,
) -> Result<LuaTable, LuaWorkflowError> {
    let root = lua.create_table().map_err(map_lua_error)?;

    let task = lua.create_table().map_err(map_lua_error)?;
    task.set("id", ctx.task.id.as_str())
        .map_err(map_lua_error)?;
    task.set("title", ctx.task.title.as_str())
        .map_err(map_lua_error)?;
    task.set("risk", ctx.task.risk.as_str())
        .map_err(map_lua_error)?;

    let findings = lua.create_table().map_err(map_lua_error)?;
    findings.set("p0", ctx.findings.p0).map_err(map_lua_error)?;
    findings.set("p1", ctx.findings.p1).map_err(map_lua_error)?;
    findings.set("p2", ctx.findings.p2).map_err(map_lua_error)?;
    findings
        .set("blocking", ctx.findings.blocking)
        .map_err(map_lua_error)?;
    findings
        .set("total", ctx.findings.total)
        .map_err(map_lua_error)?;

    let diff = lua.create_table().map_err(map_lua_error)?;
    diff.set("orig_lines", ctx.diff.orig_lines)
        .map_err(map_lua_error)?;
    diff.set("fix_lines", ctx.diff.fix_lines)
        .map_err(map_lua_error)?;
    diff.set("files", build_string_seq(lua, &ctx.diff.files)?)
        .map_err(map_lua_error)?;
    attach_diff_helpers(lua, &diff, &ctx.diff.files)?;

    root.set("task", task).map_err(map_lua_error)?;
    root.set("round", ctx.round).map_err(map_lua_error)?;
    root.set("auto_rounds", ctx.auto_rounds)
        .map_err(map_lua_error)?;
    root.set("verdict", ctx.verdict.as_str())
        .map_err(map_lua_error)?;
    root.set("findings", findings).map_err(map_lua_error)?;
    root.set("diff", diff).map_err(map_lua_error)?;
    Ok(root)
}

// ---------------------------------------------------------------------------
// Decision parsers
// ---------------------------------------------------------------------------

fn parse_worker_decision(table: &LuaTable) -> Result<WorkerHookDecision, LuaWorkflowError> {
    const ALLOWED: &[&str] = &[
        "role_id",
        "model",
        "backend_id",
        "backend",
        "effort",
        "reason",
    ];
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, _) = pair.map_err(map_lua_error)?;
        let key = expect_string_key(&k, "select_worker result")?;
        if !ALLOWED.contains(&key.as_str()) {
            return Err(LuaWorkflowError::unknown_key(format!(
                "unknown field {key:?} in select_worker return table"
            )));
        }
    }

    let backend_id = get_opt_string(table, "backend_id", "select_worker result")?;
    let backend = get_opt_string(table, "backend", "select_worker result")?;
    if backend_id.is_some() && backend.is_some() {
        return Err(LuaWorkflowError::invalid_field(
            "select_worker result specifies both \"backend_id\" and \"backend\"",
        ));
    }

    Ok(WorkerHookDecision {
        role_id: get_opt_string(table, "role_id", "select_worker result")?,
        model: get_opt_string(table, "model", "select_worker result")?,
        backend_id: backend_id.or(backend),
        effort: get_opt_string(table, "effort", "select_worker result")?,
        reason: get_opt_string(table, "reason", "select_worker result")?,
    })
}

fn parse_review_decision(table: &LuaTable) -> Result<ReviewHookDecision, LuaWorkflowError> {
    const ALLOWED: &[&str] = &[
        "role_id",
        "roles",
        "agents",
        "auto_rounds",
        "require_owner_approval",
        "reason",
    ];
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, _) = pair.map_err(map_lua_error)?;
        let key = expect_string_key(&k, "select_review result")?;
        if !ALLOWED.contains(&key.as_str()) {
            return Err(LuaWorkflowError::unknown_key(format!(
                "unknown field {key:?} in select_review return table"
            )));
        }
    }

    let roles = match table.get::<LuaValue>("roles").map_err(map_lua_error)? {
        LuaValue::Nil => Vec::new(),
        LuaValue::Table(t) => {
            let items = collect_sequence(&t, "select_review result.roles")?;
            let mut out = Vec::with_capacity(items.len());
            for (idx, val) in items.into_iter().enumerate() {
                let LuaValue::String(s) = val else {
                    return Err(LuaWorkflowError::invalid_field(format!(
                        "select_review result.roles[{}] must be a string, got {}",
                        idx + 1,
                        lua_type_name(&val)
                    )));
                };
                out.push(
                    s.to_str()
                        .map_err(|e| {
                            LuaWorkflowError::invalid_field(format!(
                                "invalid UTF-8 in select_review result.roles[{}]: {e}",
                                idx + 1
                            ))
                        })?
                        .to_string(),
                );
            }
            out
        }
        other => {
            return Err(LuaWorkflowError::invalid_field(format!(
                "select_review result.roles must be a list of strings, got {}",
                lua_type_name(&other)
            )));
        }
    };

    let agents = match table.get::<LuaValue>("agents").map_err(map_lua_error)? {
        LuaValue::Nil => Vec::new(),
        LuaValue::Table(t) => parse_agent_list(&t, "select_review result.agents")?,
        other => {
            return Err(LuaWorkflowError::invalid_field(format!(
                "select_review result.agents must be a list of agent tables, got {}",
                lua_type_name(&other)
            )));
        }
    };

    let require_owner_approval = match table
        .get::<LuaValue>("require_owner_approval")
        .map_err(map_lua_error)?
    {
        LuaValue::Nil => None,
        LuaValue::Boolean(b) => Some(b),
        other => {
            return Err(LuaWorkflowError::invalid_field(format!(
                "select_review result.require_owner_approval must be a boolean, got {}",
                lua_type_name(&other)
            )));
        }
    };

    Ok(ReviewHookDecision {
        role_id: get_opt_string(table, "role_id", "select_review result")?,
        roles,
        agents,
        auto_rounds: get_opt_u32(table, "auto_rounds", "select_review result")?,
        require_owner_approval,
        reason: get_opt_string(table, "reason", "select_review result")?,
    })
}

fn parse_after_review_decision(
    table: &LuaTable,
) -> Result<AfterReviewHookDecision, LuaWorkflowError> {
    const ALLOWED: &[&str] = &[
        "action",
        "fix_role_id",
        "fix_model",
        "fix_backend_id",
        "fix_backend",
        "fix_effort",
        "reason",
    ];
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, _) = pair.map_err(map_lua_error)?;
        let key = expect_string_key(&k, "after_review result")?;
        if !ALLOWED.contains(&key.as_str()) {
            return Err(LuaWorkflowError::unknown_key(format!(
                "unknown field {key:?} in after_review return table"
            )));
        }
    }

    let action_str = get_opt_string(table, "action", "after_review result")?.ok_or_else(|| {
        LuaWorkflowError::invalid_field(
            "after_review return table must include \"action\" (\"default\", \"approve\", \"fix\", or \"ask_owner\")",
        )
    })?;
    let action = AfterReviewAction::from_str(&action_str).map_err(|()| {
        LuaWorkflowError::invalid_field(format!(
            "after_review result has invalid action {action_str:?}; expected \"default\", \"approve\", \"fix\", or \"ask_owner\""
        ))
    })?;

    let fix_backend_id = get_opt_string(table, "fix_backend_id", "after_review result")?;
    let fix_backend = get_opt_string(table, "fix_backend", "after_review result")?;
    if fix_backend_id.is_some() && fix_backend.is_some() {
        return Err(LuaWorkflowError::invalid_field(
            "after_review result specifies both \"fix_backend_id\" and \"fix_backend\"",
        ));
    }

    Ok(AfterReviewHookDecision {
        action,
        fix_role_id: get_opt_string(table, "fix_role_id", "after_review result")?,
        fix_model: get_opt_string(table, "fix_model", "after_review result")?,
        fix_backend_id: fix_backend_id.or(fix_backend),
        fix_effort: get_opt_string(table, "fix_effort", "after_review result")?,
        reason: get_opt_string(table, "reason", "after_review result")?,
    })
}

// ---------------------------------------------------------------------------
// Small Lua table helpers
// ---------------------------------------------------------------------------

fn expect_string_key(key: &LuaValue, context: &str) -> Result<String, LuaWorkflowError> {
    let LuaValue::String(s) = key else {
        return Err(LuaWorkflowError::invalid_field(format!(
            "{context} keys must be strings, got {}",
            lua_type_name(key)
        )));
    };
    s.to_str().map(|v| v.to_string()).map_err(|e| {
        LuaWorkflowError::invalid_field(format!("invalid UTF-8 key in {context}: {e}"))
    })
}

fn get_opt_string(
    table: &LuaTable,
    key: &str,
    context: &str,
) -> Result<Option<String>, LuaWorkflowError> {
    match table.get::<LuaValue>(key).map_err(map_lua_error)? {
        LuaValue::Nil => Ok(None),
        LuaValue::String(s) => s.to_str().map(|v| Some(v.to_string())).map_err(|e| {
            LuaWorkflowError::invalid_field(format!("invalid UTF-8 in {context}.{key}: {e}"))
        }),
        other => Err(LuaWorkflowError::invalid_field(format!(
            "{context}.{key} must be a string, got {}",
            lua_type_name(&other)
        ))),
    }
}

fn get_opt_u32(
    table: &LuaTable,
    key: &str,
    context: &str,
) -> Result<Option<u32>, LuaWorkflowError> {
    match table.get::<LuaValue>(key).map_err(map_lua_error)? {
        LuaValue::Nil => Ok(None),
        LuaValue::Integer(n) => u32::try_from(n).map(Some).map_err(|_| {
            LuaWorkflowError::invalid_field(format!(
                "{context}.{key} must be a non-negative integer, got {n}"
            ))
        }),
        LuaValue::Number(n)
            if n.is_finite() && n.fract() == 0.0 && n >= 0.0 && n <= u32::MAX as f64 =>
        {
            Ok(Some(n as u32))
        }
        other => Err(LuaWorkflowError::invalid_field(format!(
            "{context}.{key} must be a non-negative integer, got {}",
            lua_type_name(&other)
        ))),
    }
}

fn collect_sequence(table: &LuaTable, context: &str) -> Result<Vec<LuaValue>, LuaWorkflowError> {
    let mut entries: Vec<(i64, LuaValue)> = Vec::new();
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, v) = pair.map_err(map_lua_error)?;
        let idx = match k {
            LuaValue::Integer(i) if i >= 1 => i64::from(i),
            LuaValue::Number(n) if n.is_finite() && n.fract() == 0.0 && n >= 1.0 => n as i64,
            other => {
                return Err(LuaWorkflowError::invalid_field(format!(
                    "{context} must be a list (1-based integer keys), found {}",
                    lua_type_name(&other)
                )));
            }
        };
        entries.push((idx, v));
    }
    entries.sort_by_key(|(i, _)| *i);
    for (pos, (idx, _)) in entries.iter().enumerate() {
        let expected = (pos + 1) as i64;
        if *idx != expected {
            return Err(LuaWorkflowError::invalid_field(format!(
                "{context} must be a contiguous list starting at 1 (expected index {expected}, found {idx})"
            )));
        }
    }
    Ok(entries.into_iter().map(|(_, v)| v).collect())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::recipe::default_recipe;

    #[test]
    fn glob_matching_handles_single_star_double_star_and_question_mark() {
        // Double-star across segments
        assert!(glob_matches("src/migrations/**", "src/migrations/001.sql"));
        assert!(glob_matches(
            "src/migrations/**",
            "src/migrations/v2/001_init.sql"
        ));
        assert!(!glob_matches(
            "src/migrations/**",
            "src/migrations_extra/001.sql"
        ));
        assert!(glob_matches("**/*.rs", "lib.rs"));
        assert!(glob_matches("**/*.rs", "src/lib.rs"));
        assert!(glob_matches("**/*.rs", "src/factory/lua_workflow.rs"));
        assert!(!glob_matches("**/*.rs", "src/factory/lua_workflow.ts"));
        assert!(glob_matches("src/**/test_*.rs", "src/test_a.rs"));
        assert!(glob_matches("src/**/test_*.rs", "src/a/b/test_a.rs"));

        // Single star does not cross path separators
        assert!(glob_matches("*.rs", "lib.rs"));
        assert!(!glob_matches("*.rs", "src/lib.rs"));
        assert!(glob_matches("src/*.rs", "src/lib.rs"));
        assert!(!glob_matches("src/*.rs", "src/factory/mod.rs"));

        // Question mark matches exactly one non-separator char
        assert!(glob_matches("src/v?.rs", "src/v1.rs"));
        assert!(!glob_matches("src/v?.rs", "src/v10.rs"));
        assert!(!glob_matches("src/v?.rs", "src/v/.rs"));

        // Inline double-star fallback and path normalization
        assert!(glob_matches("src/**.rs", "src/factory/mod.rs"));
        assert!(glob_matches(
            "src/migrations/**",
            r".\src\migrations\01.sql"
        ));
    }

    #[test]
    fn parses_full_lua_workflow_with_map_roles_and_hooks() {
        let src = r#"
return {
  guidance = "Escalate migrations to deep review.",
  roles = {
    lead = { backend = "anthropic", model = "claude-opus-4-6" },
    implement = { backend = "anthropic", model = "claude-sonnet-4-6", effort = "medium" },
    review_deep = {
      kind = "review",
      label = "Deep Review",
      agents = {
        { backend = "codex", model = "gpt-5.4" },
        { backend = "anthropic", model = "claude-opus-4-6" },
      },
      merge = {
        agent = { backend = "anthropic" },
        prompt = { builtin = "merge-reviews" },
      },
      review_loop = {
        auto_rounds = 2,
        ["then"] = "ask",
      },
    },
    fix = { backend = "anthropic" },
  },
  select_worker = function(ctx)
    if ctx.task.risk == "risky" then
      return { role_id = "implement", effort = "high", reason = "risky task" }
    end
    return nil
  end,
  select_review = function(ctx)
    if ctx.diff.matches("src/migrations/**") then
      return { role_id = "review_deep", auto_rounds = 3, require_owner_approval = true }
    end
    return nil
  end,
  after_review = function(ctx)
    if ctx.findings.p0 > 0 and ctx.round >= ctx.auto_rounds then
      return { action = "ask_owner", reason = "unresolved P0" }
    end
    return { action = "default" }
  end,
}
"#;

        let summary = validate_lua_workflow(src, None).unwrap();
        assert!(summary.has_static_roles);
        assert_eq!(
            summary.hooks,
            vec!["select_worker", "select_review", "after_review"]
        );
        let recipe = summary.recipe.expect("static recipe extracted");
        assert_eq!(recipe.guidance, "Escalate migrations to deep review.");
        assert_eq!(recipe.workflow_lua.as_deref(), Some(src));
        let ids: Vec<_> = recipe.roles.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["lead", "implement", "review_deep", "fix"]);
        let deep = recipe.roles.iter().find(|r| r.id == "review_deep").unwrap();
        assert_eq!(deep.kind, RoleKind::Review);
        assert_eq!(deep.agents.len(), 2);
        assert_eq!(deep.review_loop.as_ref().unwrap().auto_rounds, 2);
    }

    #[test]
    fn parses_array_roles_workflow() {
        let src = r#"
return {
  roles = {
    { id = "lead", kind = "lead", agents = { {} } },
    { id = "impl", kind = "implement", agents = { { backend_id = "anthropic" } }, prompt = "Build it." },
    { id = "rev", kind = "review", agents = { { backend = "codex" } }, permission = "review" },
  },
}
"#;
        let summary = validate_lua_workflow(src, None).unwrap();
        assert!(summary.has_static_roles);
        assert!(summary.hooks.is_empty());
        let recipe = summary.recipe.unwrap();
        assert_eq!(recipe.roles.len(), 3);
        assert_eq!(recipe.roles[1].prompt.inline.as_deref(), Some("Build it."));
    }

    #[test]
    fn validates_hook_only_policy_without_static_roles() {
        let src = r#"
return {
  select_worker = function(ctx)
    return { model = "claude-opus-4-6" }
  end,
}
"#;
        let base = default_recipe();
        let summary = validate_lua_workflow(src, Some(&base)).unwrap();
        assert!(!summary.has_static_roles);
        assert!(summary.recipe.is_none());
        assert_eq!(summary.hooks, vec!["select_worker"]);
    }

    #[test]
    fn rejects_invalid_static_roles_in_validate_lua_workflow() {
        let src = r#"
return {
  roles = {
    implement = { backend = "anthropic" },
  },
}
"#;
        let err = validate_lua_workflow(src, None).unwrap_err();
        assert_eq!(err.kind, LuaWorkflowErrorKind::Validation);
        assert!(err.message.contains("no role has kind \"lead\""), "{err}");
    }

    #[test]
    fn evaluates_select_worker_select_review_and_after_review_hooks() {
        let src = r#"
return {
  select_worker = function(ctx)
    if ctx.task.attempt > 1 or ctx.task.risk == "risky" then
      return {
        role_id = "implement-risky",
        backend_id = "anthropic",
        model = "claude-opus-4-6",
        effort = "high",
        reason = "escalated for " .. ctx.factory.name,
      }
    end
    return nil
  end,

  select_review = function(ctx)
    if ctx.diff.matches("src/migrations/**") or ctx.diff.touches("Cargo.toml") or ctx.diff:any_prefix("src/auth/") then
      return {
        role_id = "review",
        roles = { "review" },
        agents = { { backend = "codex", model = "gpt-5.4" } },
        auto_rounds = 3,
        require_owner_approval = true,
        reason = "sensitive diff (" .. tostring(ctx.diff.added_lines) .. " added)",
      }
    end
    return nil
  end,

  after_review = function(ctx)
    if ctx.verdict == "approve" then
      return { action = "approve", reason = "clean" }
    end
    if ctx.findings.p0 > 0 and ctx.diff.matches("src/migrations/**") then
      return { action = "ask_owner", reason = "P0 in migration" }
    end
    if ctx.round < ctx.auto_rounds then
      return {
        action = "fix",
        fix_role_id = "fix",
        fix_backend = "anthropic",
        fix_model = "claude-sonnet-4-6",
        fix_effort = "high",
        reason = "auto-fix round",
      }
    end
    return { action = "default" }
  end,
}
"#;

        let worker_ctx = WorkerHookContext {
            task: WorkerTaskContext {
                id: "t1".into(),
                title: "Add auth".into(),
                spec: "Implement OAuth".into(),
                risk: "risky".into(),
                hot_files: vec!["src/auth/mod.rs".into()],
                stage: "backlog".into(),
                attempt: 1,
            },
            factory: HookFactoryInfo {
                id: "f1".into(),
                name: "Core".into(),
                goal: "Ship".into(),
                delivery_mode: "per_task_pr".into(),
            },
        };
        let worker = eval_select_worker(src, &worker_ctx).unwrap().unwrap();
        assert_eq!(worker.role_id.as_deref(), Some("implement-risky"));
        assert_eq!(worker.backend_id.as_deref(), Some("anthropic"));
        assert_eq!(worker.model.as_deref(), Some("claude-opus-4-6"));
        assert_eq!(worker.effort.as_deref(), Some("high"));
        assert_eq!(worker.reason.as_deref(), Some("escalated for Core"));

        let review_ctx = ReviewHookContext {
            task: ReviewTaskContext {
                id: "t1".into(),
                title: "Add migration".into(),
                spec: "Schema change".into(),
                risk: "risky".into(),
                hot_files: vec![],
            },
            diff: ReviewDiffContext {
                files: vec!["src/migrations/0042.sql".into()],
                added_lines: 42,
                removed_lines: 3,
            },
            round: 1,
            factory: HookFactoryInfo {
                id: "f1".into(),
                name: "Core".into(),
                goal: "Ship".into(),
                delivery_mode: "per_task_pr".into(),
            },
        };
        let review = eval_select_review(src, &review_ctx).unwrap().unwrap();
        assert_eq!(review.role_id.as_deref(), Some("review"));
        assert_eq!(review.roles, vec!["review"]);
        assert_eq!(review.agents.len(), 1);
        assert_eq!(review.agents[0].backend_id.as_deref(), Some("codex"));
        assert_eq!(review.auto_rounds, Some(3));
        assert_eq!(review.require_owner_approval, Some(true));
        assert_eq!(review.reason.as_deref(), Some("sensitive diff (42 added)"));

        // Also test touches() and colon-call any_prefix()
        let auth_review_ctx = ReviewHookContext {
            diff: ReviewDiffContext {
                files: vec!["src/auth/token.rs".into()],
                added_lines: 10,
                removed_lines: 0,
            },
            ..review_ctx.clone()
        };
        assert!(eval_select_review(src, &auth_review_ctx).unwrap().is_some());

        let mundane_review_ctx = ReviewHookContext {
            diff: ReviewDiffContext {
                files: vec!["README.md".into()],
                added_lines: 5,
                removed_lines: 1,
            },
            ..review_ctx
        };
        assert!(
            eval_select_review(src, &mundane_review_ctx)
                .unwrap()
                .is_none()
        );

        let after_ctx = AfterReviewHookContext {
            task: AfterReviewTaskContext {
                id: "t1".into(),
                title: "Add migration".into(),
                risk: "risky".into(),
            },
            round: 1,
            auto_rounds: 2,
            verdict: "changes_requested".into(),
            findings: AfterReviewFindingsContext {
                p0: 1,
                p1: 0,
                p2: 2,
                blocking: 1,
                total: 3,
            },
            diff: AfterReviewDiffContext {
                orig_lines: 45,
                fix_lines: 0,
                files: vec!["src/migrations/0042.sql".into()],
            },
        };
        let after = eval_after_review(src, &after_ctx).unwrap().unwrap();
        assert_eq!(after.action, AfterReviewAction::AskOwner);
        assert_eq!(after.reason.as_deref(), Some("P0 in migration"));

        let fix_ctx = AfterReviewHookContext {
            findings: AfterReviewFindingsContext {
                p0: 0,
                p1: 1,
                p2: 0,
                blocking: 1,
                total: 1,
            },
            ..after_ctx
        };
        let fix = eval_after_review(src, &fix_ctx).unwrap().unwrap();
        assert_eq!(fix.action, AfterReviewAction::Fix);
        assert_eq!(fix.fix_role_id.as_deref(), Some("fix"));
        assert_eq!(fix.fix_backend_id.as_deref(), Some("anthropic"));
        assert_eq!(fix.fix_model.as_deref(), Some("claude-sonnet-4-6"));
        assert_eq!(fix.fix_effort.as_deref(), Some("high"));
    }

    #[test]
    fn simulate_lua_workflow_runs_multiple_scenarios_and_flags_unknown_roles() {
        let src = r#"
return {
  select_worker = function(ctx)
    if ctx.task.risk == "risky" then
      return { role_id = "implement-risky" }
    end
    return { role_id = "nonexistent-role" }
  end,
  select_review = function(ctx)
    if ctx.diff.matches("*.rs") then
      return { role_id = "review", roles = { "review", "missing-review" } }
    end
    return nil
  end,
}
"#;
        let base = default_recipe();
        let inputs = vec![
            WorkflowSimulationInput {
                name: Some("risky task".into()),
                select_worker: Some(WorkerHookContext {
                    task: WorkerTaskContext {
                        risk: "risky".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
                select_review: None,
                after_review: None,
            },
            WorkflowSimulationInput {
                name: Some("routine + rs diff".into()),
                select_worker: Some(WorkerHookContext {
                    task: WorkerTaskContext {
                        risk: "routine".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
                select_review: Some(ReviewHookContext {
                    diff: ReviewDiffContext {
                        files: vec!["lib.rs".into()],
                        added_lines: 10,
                        removed_lines: 0,
                    },
                    ..Default::default()
                }),
                after_review: None,
            },
        ];

        let outputs = simulate_lua_workflow(src, Some(&base), &inputs).unwrap();
        assert_eq!(outputs.len(), 2);
        assert!(outputs[0].warnings.is_empty());
        assert_eq!(
            outputs[0]
                .worker_decision
                .as_ref()
                .and_then(|d| d.role_id.as_deref()),
            Some("implement-risky")
        );
        assert_eq!(outputs[1].warnings.len(), 2);
        assert!(outputs[1].warnings[0].contains("nonexistent-role"));
        assert!(outputs[1].warnings[1].contains("missing-review"));
    }

    #[test]
    fn sandbox_blocks_os_io_require_load_and_other_dangerous_globals() {
        let probe = r#"
return {
  select_worker = function(ctx)
    local forbidden = {
      "os", "io", "package", "require", "debug", "coroutine",
      "ffi", "dofile", "loadfile", "load", "loadstring", "collectgarbage"
    }
    for _, name in ipairs(forbidden) do
      if _G[name] ~= nil then
        error("sandbox leak: " .. name)
      end
    end
    -- Safe stdlib modules must remain available
    assert(type(table.insert) == "function")
    assert(type(string.lower) == "function")
    assert(type(math.max) == "function")
    assert(type(utf8.len) == "function")
    return { reason = "sandbox ok" }
  end,
}
"#;
        let decision = eval_select_worker(probe, &WorkerHookContext::default())
            .unwrap()
            .unwrap();
        assert_eq!(decision.reason.as_deref(), Some("sandbox ok"));

        // Direct attempt to call os.execute or io.open fails cleanly
        for attempt in [
            "os.execute('echo hi'); return {}",
            "io.open('/etc/passwd', 'r'); return {}",
            "require('os'); return {}",
            "load('return {}')(); return {}",
        ] {
            let err = parse_lua_workflow(attempt).unwrap_err();
            assert_eq!(err.kind, LuaWorkflowErrorKind::Runtime, "{attempt}: {err}");
        }
    }

    #[test]
    fn infinite_loop_aborts_with_budget_exceeded() {
        let top_level_loop = "while true do end\nreturn {}";
        let err = parse_lua_workflow(top_level_loop).unwrap_err();
        assert_eq!(err.kind, LuaWorkflowErrorKind::BudgetExceeded);

        let hook_loop = r#"
return {
  select_worker = function(ctx)
    while true do end
  end,
}
"#;
        assert!(parse_lua_workflow(hook_loop).is_ok());
        let err = eval_select_worker(hook_loop, &WorkerHookContext::default()).unwrap_err();
        assert_eq!(err.kind, LuaWorkflowErrorKind::BudgetExceeded);
    }

    #[test]
    fn memory_limit_aborts_excessive_allocation() {
        let oom = r#"
local s = string.rep("a", 1024)
for _ = 1, 20 do
  s = s .. s
end
return {}
"#;
        let err = parse_lua_workflow(oom).unwrap_err();
        assert_eq!(err.kind, LuaWorkflowErrorKind::MemoryLimit, "{err}");
    }

    #[test]
    fn rejects_invalid_return_shapes_unknown_hooks_and_bad_types() {
        // Non-table return
        let err = parse_lua_workflow("return 42").unwrap_err();
        assert_eq!(err.kind, LuaWorkflowErrorKind::InvalidReturn);

        // Unknown top-level hook / key
        let err = parse_lua_workflow("return { select_reviewer = function() end }").unwrap_err();
        assert_eq!(err.kind, LuaWorkflowErrorKind::UnknownKey);

        // Non-function hook field
        let err = parse_lua_workflow("return { select_worker = 'nope' }").unwrap_err();
        assert_eq!(err.kind, LuaWorkflowErrorKind::InvalidField);

        // Hook returning non-table
        let err = eval_select_worker(
            "return { select_worker = function() return 'bad' end }",
            &WorkerHookContext::default(),
        )
        .unwrap_err();
        assert_eq!(err.kind, LuaWorkflowErrorKind::InvalidReturn);

        // after_review missing action or invalid action
        let err = eval_after_review(
            "return { after_review = function() return { reason = 'forgot action' } end }",
            &AfterReviewHookContext::default(),
        )
        .unwrap_err();
        assert_eq!(err.kind, LuaWorkflowErrorKind::InvalidField);

        let err = eval_after_review(
            "return { after_review = function() return { action = 'ship_it' } end }",
            &AfterReviewHookContext::default(),
        )
        .unwrap_err();
        assert_eq!(err.kind, LuaWorkflowErrorKind::InvalidField);

        // Unknown field in decision table
        let err = eval_select_review(
            "return { select_review = function() return { unknown_key = true } end }",
            &ReviewHookContext::default(),
        )
        .unwrap_err();
        assert_eq!(err.kind, LuaWorkflowErrorKind::UnknownKey);
    }
}
