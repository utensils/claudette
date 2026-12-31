// Mirrors `src/bundle.rs`.
import type { Bot, BotPermission, BotSource } from "./bots";
import type { DeliveryMode, FactoryPermissions, Recipe, TaskRisk } from "./factory";
import type { RecipeTemplate } from "./factoryRecipe";
import type { WorkflowDefinition, WorkflowSource } from "./workflowDefinitions";

/** Rust leaves out empty lists and texts, so every optional field may be absent. */
export interface FactoryBlueprintTask {
  title: string;
  spec: string;
  risk: TaskRisk;
  hot_files?: string[];
  acceptance?: string[];
  /** Positions (from 0) in the blueprint's `tasks` of those to finish first. */
  depends_on?: number[];
  out_of_scope?: string;
  /** Ids of roles in the blueprint's recipe. */
  implement_role?: string | null;
  review_role?: string | null;
}

export interface FactoryBlueprint {
  name: string;
  goal: string;
  delivery_mode: DeliveryMode;
  max_workers: number;
  budget_usd?: number | null;
  permissions: FactoryPermissions;
  recipe: Recipe;
  tasks?: FactoryBlueprintTask[];
}

/** One row of the bot list; `nth` tells apart bots of one source with one handle. */
export interface BotRow {
  source: BotSource;
  handle: string;
  nth: number;
}

export interface WorkflowRow {
  source: WorkflowSource;
  id: string;
  nth: number;
}

export interface ExportSelection {
  bots?: BotRow[];
  workflows?: WorkflowRow[];
  recipe_template_names?: string[];
  factory_ids?: string[];
  inline_recipe?: RecipeTemplate | null;
  repository_id?: string | null;
}

export type ConflictResolution = "skip" | "overwrite" | "rename";

/** Something that has an imported item's name already. `bundle`: an earlier item of the same bundle. */
export type NameHolder =
  | { source: "app" }
  | { source: "builtin" }
  | { source: "bundle" }
  | { source: "repository"; repository: string };

/** A bot's handle and name, or a workflow's id and title, as saved. */
export interface SavedAs {
  id: string;
  title: string | null;
}

/** What an item is saved as where it gets a new id, under each policy that can give it one. */
export interface Renames {
  rename: SavedAs | null;
  overwrite: SavedAs | null;
}

export interface BotImportPreview {
  handle: string;
  name: string;
  permission: BotPermission;
  elevated_permission: boolean;
  conflict: boolean;
  conflict_with: NameHolder[];
  /** Ids of the bundle's workflows that name this bot. */
  used_by: string[];
  saved_as: Renames;
  issues: string[];
  bot: Bot;
}

export interface WorkflowImportPreview {
  id: string;
  /** Without the end steps. */
  step_count: number;
  conflict: boolean;
  conflict_with: NameHolder[];
  saved_as: Renames;
  issues: string[];
  definition: WorkflowDefinition;
}

/** How a template would change the recipe new factories start from. */
export type DefaultRecipeChange = "becomes_default" | "replaces_default";

export interface RecipeTemplateImportPreview {
  name: string;
  role_count: number;
  has_workflow_lua: boolean;
  conflict: boolean;
  conflict_with: NameHolder[];
  default_change: DefaultRecipeChange | null;
  issues: string[];
  template: RecipeTemplate;
}

export interface FactoryBlueprintImportPreview {
  name: string;
  goal: string;
  task_count: number;
  has_workflow_lua: boolean;
  elevated_permissions: string[];
  issues: string[];
  blueprint: FactoryBlueprint;
}

/** An item that could not be read. It is never imported. */
export interface UnreadableItem {
  kind: "bot" | "workflow" | "recipe_template" | "factory";
  name: string | null;
  /** Its place among the bundle's items of this kind, from 1. */
  position: number;
  issues: string[];
}

export interface BundleImportPreview {
  bots: BotImportPreview[];
  workflows: WorkflowImportPreview[];
  recipe_templates: RecipeTemplateImportPreview[];
  factories: FactoryBlueprintImportPreview[];
  unreadable: UnreadableItem[];
  /** Without the unreadable ones. */
  total_items: number;
  has_errors: boolean;
  /** Repositories not read in full, so names they use may not be marked as conflicts. */
  unreadable_repositories: string[];
}

export interface BundleImportOptions {
  conflict_resolution?: ConflictResolution;
  /** Whether the recipe new factories start from may change. An import that would change it is refused without an answer. */
  change_default_recipe?: boolean | null;
  import_bots?: boolean;
  import_workflows?: boolean;
  import_recipe_templates?: boolean;
  import_factories?: boolean;
  selected_bot_handles?: string[] | null;
  selected_workflow_ids?: string[] | null;
  selected_recipe_template_names?: string[] | null;
  selected_factory_names?: string[] | null;
}

export interface BundleImportResult {
  imported_bots: string[];
  skipped_bots: string[];
  imported_workflows: string[];
  skipped_workflows: string[];
  imported_recipe_templates: string[];
  skipped_recipe_templates: string[];
  factory_blueprints: FactoryBlueprint[];
  warnings: string[];
}
