// Mirrors `src/bundle.rs`.
import type { Bot, BotPermission, BotSource } from "./bots";
import type { DeliveryMode, FactoryPermissions, Recipe, TaskRisk } from "./factory";
import type { RecipeTemplate } from "./factoryRecipe";
import type { WorkflowDefinition, WorkflowSource } from "./workflowDefinitions";

export interface FactoryBlueprintTask {
  title: string;
  spec?: string;
  risk?: TaskRisk;
  hot_files?: string[];
  acceptance?: string[];
  out_of_scope?: string;
  depends_on?: number[];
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

export interface BotExportRef {
  handle: string;
  source?: BotSource | null;
}

export interface WorkflowExportRef {
  id: string;
  source?: WorkflowSource | null;
  origin_path?: string | null;
}

export interface ExportSelection {
  bot_handles?: string[];
  bots?: BotExportRef[];
  workflow_ids?: string[];
  workflows?: WorkflowExportRef[];
  recipe_template_names?: string[];
  factory_ids?: string[];
  inline_recipe?: RecipeTemplate | null;
  repository_id?: string | null;
}

export type ConflictResolution = "skip" | "overwrite" | "rename";

export type ImportConflict =
  | { kind: "app" }
  | { kind: "builtin" }
  | { kind: "repository"; repository_name: string };

export interface WorkflowCommandPreview {
  step: string;
  run: string[];
  needs_approval: boolean;
}

export type DefaultRecipeImpact =
  | { kind: "becomes_default"; template_name: string }
  | { kind: "overwrites_default"; template_name: string };

export type DefaultRecipeChoice = "use_imported" | "keep_current";

export interface BotImportPreview {
  handle: string;
  name: string;
  permission: BotPermission;
  elevated_permission: boolean;
  conflict: boolean;
  conflicts?: ImportConflict[];
  issues: string[];
  bot: Bot;
}

export interface WorkflowImportPreview {
  id: string;
  step_count: number;
  conflict: boolean;
  conflicts?: ImportConflict[];
  commands?: WorkflowCommandPreview[];
  issues: string[];
  definition: WorkflowDefinition;
}

export interface RecipeTemplateImportPreview {
  name: string;
  role_count: number;
  has_workflow_lua: boolean;
  conflict: boolean;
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
  default_recipe_impact?: DefaultRecipeImpact | null;
}

export interface BundleImportOptions {
  conflict_resolution?: ConflictResolution;
  import_bots?: boolean;
  import_workflows?: boolean;
  import_recipe_templates?: boolean;
  import_factories?: boolean;
  selected_bot_handles?: string[] | null;
  selected_workflow_ids?: string[] | null;
  selected_recipe_template_names?: string[] | null;
  selected_factory_names?: string[] | null;
  default_recipe_choice?: DefaultRecipeChoice | null;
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
