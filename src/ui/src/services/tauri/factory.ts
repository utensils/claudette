import { invoke } from "@tauri-apps/api/core";
import type {
  CreateFactoryInput,
  Factory,
  FactoryEvent,
  FactoryMembership,
  FactorySettingsPatch,
  FactoryStatusSnapshot,
  FactoryRun,
  FactoryTask,
  FactoryUsage,
  NewFactoryRecipe,
  NewTaskInput,
  Recipe,
  RecipeIssue,
  TaskPatch,
} from "../../types/factory";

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

export function validateFactoryRecipe(recipe: Recipe): Promise<RecipeIssue[]> {
  return invoke("validate_factory_recipe", { recipe });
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

export function listFactoryEventsPage(
  factoryId: string,
  afterId?: number | null,
  limit?: number | null,
): Promise<FactoryEvent[]> {
  return invoke("list_factory_events_page", {
    factoryId,
    afterId: afterId ?? null,
    limit: limit ?? null,
  });
}

export function getFactoryUsage(factoryId: string): Promise<FactoryUsage> {
  return invoke("get_factory_usage", { factoryId });
}
