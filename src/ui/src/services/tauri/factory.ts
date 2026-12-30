import { invoke } from "@tauri-apps/api/core";
import type {
  CreateFactoryInput,
  Estimate,
  Factory,
  FactoryEvent,
  FactoryInsights,
  FactoriesPortfolio,
  FactoryOverview,
  FactoryMembership,
  FactoryOverviewRow,
  FactoryProposal,
  FactorySettingsPatch,
  FactoryStatusSnapshot,
  FactoryRun,
  FactoryTask,
  FactoryUsage,
  NewFactoryRecipe,
  NewTaskInput,
  NudgeResult,
  Recipe,
  RecipeIssue,
  SetupIssue,
  SpawnedRun,
  StoppedRun,
  TaskPatch,
  TaskStory,
} from "../../types/factory";
import type {
  DescribeCatalog,
  DescribedReviewLoop,
  PromptPreview,
  PromptProblem,
  RecipeTemplate,
} from "../../types/factoryRecipe";

export function listFactories(): Promise<Factory[]> {
  return invoke("list_factories");
}

export function getFactory(id: string): Promise<Factory | null> {
  return invoke("get_factory", { id });
}

export function listFactoryTasks(factoryId: string): Promise<FactoryTask[]> {
  return invoke("list_factory_tasks", { factoryId });
}

export function listFactoryRuns(factoryId: string): Promise<FactoryRun[]> {
  return invoke("list_factory_runs", { factoryId });
}

export function listFactoryEvents(factoryId: string): Promise<FactoryEvent[]> {
  return invoke("list_factory_events", { factoryId });
}

// ---------------------------------------------------------------------------
// Management commands (T6a contract). Top-level arguments are camelCase;
// fields inside `input` and `patch` keep the Rust snake_case names. Failures
// reject with `{ code, message }`; use `factoryErrorMessage` to show one.
// ---------------------------------------------------------------------------

export function createFactory(input: CreateFactoryInput): Promise<Factory> {
  return invoke("create_factory", { input });
}

export function getRecipeForNewFactory(repositoryId: string): Promise<NewFactoryRecipe> {
  return invoke("get_recipe_for_new_factory", { repositoryId });
}

/** `scriptEdited`: the recipe's Lua script was written or changed here, rather than loaded with it. */
export function validateFactoryRecipe(recipe: Recipe, scriptEdited: boolean): Promise<RecipeIssue[]> {
  return invoke("validate_factory_recipe", { recipe, scriptEdited });
}

export function getFactoryStatus(factoryId: string): Promise<FactoryStatusSnapshot> {
  return invoke("get_factory_status", { factoryId });
}

export function getFactoryForWorkspace(workspaceId: string): Promise<FactoryMembership | null> {
  return invoke("get_factory_for_workspace", { workspaceId });
}

export function updateFactorySettings(
  factoryId: string,
  patch: FactorySettingsPatch,
): Promise<Factory> {
  return invoke("update_factory_settings", { factoryId, patch });
}

export function pauseFactory(factoryId: string): Promise<Factory> {
  return invoke("pause_factory", { factoryId });
}

export function resumeFactory(factoryId: string): Promise<Factory> {
  return invoke("resume_factory", { factoryId });
}

export function completeFactory(factoryId: string): Promise<Factory> {
  return invoke("complete_factory", { factoryId });
}

export function archiveFactory(factoryId: string, archiveWorkers: boolean): Promise<Factory> {
  return invoke("archive_factory", { factoryId, archiveWorkers });
}

/** Link a factory to its single pull request (for integration-branch delivery). */
export function linkFactoryPr(
  factoryId: string,
  prNumber?: number | null,
  prUrl?: string | null,
): Promise<Factory> {
  return invoke("link_factory_pr", {
    factoryId,
    prNumber: prNumber ?? null,
    prUrl: prUrl ?? null,
  });
}

export function createFactoryTask(input: NewTaskInput): Promise<FactoryTask> {
  return invoke("create_factory_task", { input });
}

export function updateFactoryTask(taskId: string, patch: TaskPatch): Promise<FactoryTask> {
  return invoke("update_factory_task", { taskId, patch });
}

export function reorderFactoryBacklog(factoryId: string, taskIds: string[]): Promise<void> {
  return invoke("reorder_factory_backlog", { factoryId, taskIds });
}

export function completeFactoryOwnerAction(
  factoryId: string,
  actionId: number,
  note?: string | null,
): Promise<FactoryEvent> {
  return invoke("complete_factory_owner_action", {
    factoryId,
    actionId,
    note: note ?? null,
  });
}

/**
 * One page of a factory's events, ascending. With `afterId`, the first
 * `limit` events after it; without, the newest `limit`. `taskId` keeps only
 * that task's events, applied before the limit.
 */
export function listFactoryEventsPage(
  factoryId: string,
  afterId?: number | null,
  limit?: number | null,
  taskId?: string | null,
): Promise<FactoryEvent[]> {
  return invoke("list_factory_events_page", {
    factoryId,
    afterId: afterId ?? null,
    limit: limit ?? null,
    taskId: taskId ?? null,
  });
}

/** Events asked for at a time by `listFactoryTaskEvents` (the command's cap). */
export const TASK_EVENTS_PAGE = 500;

/**
 * Every event of one task after `afterId` (default: from the first), oldest
 * first, however many pages that takes. Event ids start at 1, so paging
 * from 0 starts at the beginning; a null `afterId` would instead ask the
 * command for the newest page only. A backend without the task filter
 * returns the factory's events, so callers still narrow by `task_id`.
 */
export async function listFactoryTaskEvents(
  factoryId: string,
  taskId: string,
  afterId = 0,
): Promise<FactoryEvent[]> {
  const out: FactoryEvent[] = [];
  let last = afterId;
  for (;;) {
    const page = await listFactoryEventsPage(factoryId, last, TASK_EVENTS_PAGE, taskId);
    out.push(...page);
    if (page.length < TASK_EVENTS_PAGE) return out;
    last = page[page.length - 1].id;
  }
}

export function getFactoryUsage(factoryId: string): Promise<FactoryUsage> {
  return invoke("get_factory_usage", { factoryId });
}

// ---------------------------------------------------------------------------
// Insights (T13). Reject with `{ code, message }` like the commands above.
// ---------------------------------------------------------------------------

export function getFactoryInsights(factoryId: string): Promise<FactoryInsights> {
  return invoke("get_factory_insights", { factoryId });
}

/** Active and paused factories; `since` (RFC 3339, the local midnight) bounds "today". */
export function getFactoriesOverview(since: string): Promise<FactoryOverviewRow[]> {
  return invoke("get_factories_overview", { since });
}

/** The owner asks for changes to a task awaiting approval; completes nothing. */
export function requestFactoryTaskChanges(
  factoryId: string,
  taskId: string,
  note: string,
): Promise<FactoryEvent> {
  return invoke("request_factory_task_changes", { factoryId, taskId, note });
}

// ---------------------------------------------------------------------------
// Recipe editor commands (`commands/factory/recipes.rs`). Failures reject with
// `{ code, message }` like the management commands.
// ---------------------------------------------------------------------------

/** The recipe the app ships; what "Reset to default" applies. */
export function getDefaultFactoryRecipe(): Promise<Recipe> {
  return invoke("get_default_factory_recipe");
}

/** The names a prompt's `builtin` accepts. */
export function listFactoryBuiltinBriefs(): Promise<string[]> {
  return invoke("list_factory_builtin_briefs");
}

export function listFactoryRecipeTemplates(): Promise<RecipeTemplate[]> {
  return invoke("list_factory_recipe_templates");
}

/** Saves `recipe` under `name`, replacing a template of that name. Returns the new list. */
export function saveFactoryRecipeTemplate(name: string, recipe: Recipe): Promise<RecipeTemplate[]> {
  return invoke("save_factory_recipe_template", { name, recipe });
}

/** Returns the new list. */
export function deleteFactoryRecipeTemplate(name: string): Promise<RecipeTemplate[]> {
  return invoke("delete_factory_recipe_template", { name });
}

/**
 * Renders what an agent in `roleId` would receive for a sample task. `merge`
 * renders the merge run's prompt of a review role. Skills are looked up in
 * `repositoryId` when given.
 */
export function previewFactoryPrompt(
  recipe: Recipe,
  roleId: string,
  merge: boolean,
  repositoryId: string | null,
  factoryId: string | null,
): Promise<PromptPreview> {
  return invoke("preview_factory_prompt", { recipe, roleId, merge, repositoryId, factoryId });
}

/** The unknown skills and commands the recipe's prompts name (D15). */
export function checkFactoryRecipePrompts(
  recipe: Recipe,
  repositoryId: string | null,
): Promise<PromptProblem[]> {
  return invoke("check_factory_recipe_prompts", { recipe, repositoryId });
}

/**
 * Steers a short check-in into a silent run's running turn, at most once per
 * silence. Refused (`run_not_steerable`) unless the run's session is a
 * persistent session (Claude Code or Codex app-server) with a turn in flight,
 * and (`run_not_silent`) unless the run is silent now: no output for the
 * threshold and no background task of its own running. See `NudgeRefusalCode`.
 */
export function nudgeFactoryRun(runId: string): Promise<NudgeResult> {
  return invoke("factory_run_nudge", { runId });
}

/** Stops a run and its agent; the reason defaults to "stopped by the owner". */
export function stopFactoryRun(runId: string, reason?: string): Promise<StoppedRun> {
  return invoke("factory_run_stop", { runId, reason: reason ?? null });
}

/** Starts a fix round on a settled implement or fix run (a stall's `resume`). */
export function resumeFactoryRun(runId: string, note?: string): Promise<SpawnedRun> {
  return invoke("factory_run_resume", { runId, note: note ?? null });
}

/**
 * Reads a sentence describing a review loop into the structured loop, without
 * a model. `catalog` adds backends to recognise by id or label; a reviewer's
 * command or skill is checked against `repositoryId`'s. Nothing is saved.
 */
export function describeFactoryReviewLoop(
  text: string,
  catalog: DescribeCatalog | null,
  repositoryId: string | null,
): Promise<DescribedReviewLoop> {
  return invoke("factory_describe_review_loop", { text, catalog, repositoryId });
}

/** The templates the app ships ("Three-reviewer loop"), offered beside the saved ones. */
export function listFactoryBuiltinRecipeTemplates(): Promise<RecipeTemplate[]> {
  return invoke("list_factory_builtin_recipe_templates");
}

/** Every problem with a setup, as `create_factory` would refuse it. Empty
 *  when it can be created. */
export function validateFactorySetup(input: CreateFactoryInput): Promise<SetupIssue[]> {
  return invoke("validate_factory_setup", { input });
}

/** `null` until the repository has enough finished runs to go on. */
export function factorySetupEstimate(
  repositoryId: string,
  taskCount: number,
  riskyCount: number,
  maxWorkers: number,
): Promise<Estimate | null> {
  return invoke("factory_setup_estimate", { repositoryId, taskCount, riskyCount, maxWorkers });
}

export function getFactoryProposal(id: string): Promise<FactoryProposal> {
  return invoke("get_factory_proposal", { id });
}

/** A chat's proposals, oldest first. */
export function listFactoryProposals(chatSessionId: string): Promise<FactoryProposal[]> {
  return invoke("list_factory_proposals", { chatSessionId });
}

/** Also stops the chat proposing again until the owner clears it. */
export function dismissFactoryProposal(id: string): Promise<FactoryProposal> {
  return invoke("dismiss_factory_proposal", { id });
}

/** Lets the chat propose again; returns how many dismissals it cleared. */
export function clearFactoryProposalRefusal(chatSessionId: string): Promise<number> {
  return invoke("clear_factory_proposal_refusal", { chatSessionId });
}

// ----- The review loop engine (T24) -----

/** A task's review rounds since its last restart, oldest first. */
export function getFactoryTaskReviewRounds(
  factoryId: string,
  taskId: string,
): Promise<import("../../types/factory").ReviewRoundDetail[]> {
  return invoke("get_factory_task_review_rounds", { factoryId, taskId });
}

/** The owner's answer to the review round waiting on them. Refused with
 *  `review_loop_not_waiting` when no round waits, or it was answered. */
export function answerFactoryReviewLoop(
  factoryId: string,
  taskId: string,
  answer: import("../../types/factory").ReviewLoopAnswer,
): Promise<import("../../types/factory").ReviewLoopAnswerOutcome> {
  return invoke("answer_factory_review_loop", { factoryId, taskId, answer });
}

/** Give a task its own review loop (it wins over the recipe's), or clear
 *  it with `null`. */
export function setFactoryTaskReviewLoop(
  factoryId: string,
  taskId: string,
  reviewLoop: import("../../types/factoryRecipe").ReviewLoopInput | null,
): Promise<FactoryEvent> {
  return invoke("set_factory_task_review_loop", { factoryId, taskId, reviewLoop });
}

// ---------------------------------------------------------------------------
// Overview, task story and portfolio (T26). Reject with `{ code, message }`.
// `since` (RFC 3339, the local midnight) starts "today"; omitted, the app
// uses its own local midnight.
// ---------------------------------------------------------------------------

export function getFactoryOverview(factoryId: string, since?: string): Promise<FactoryOverview> {
  return invoke("get_factory_overview", { factoryId, since: since ?? null });
}

export function getFactoryTaskStory(taskId: string): Promise<TaskStory> {
  return invoke("get_factory_task_story", { taskId });
}

/** Every active or paused factory's row and the inbox line across them. */
export function getFactoriesPortfolio(since?: string): Promise<FactoriesPortfolio> {
  return invoke("get_factories_portfolio", { since: since ?? null });
}
