// Mirrors `src/model/factory.rs` and `src/model/turn_usage.rs`. Field names
// and enum strings must match the Rust serde output exactly.

export const FACTORY_STATUSES = ["active", "paused", "completed", "archived"] as const;
export type FactoryStatus = (typeof FACTORY_STATUSES)[number];

export const TASK_STAGES = [
  "backlog",
  "in_flight",
  "in_review",
  "awaiting_approval",
  "done",
] as const;
export type TaskStage = (typeof TASK_STAGES)[number];

export const TASK_RISKS = ["routine", "risky"] as const;
export type TaskRisk = (typeof TASK_RISKS)[number];

export const ROLE_KINDS = ["lead", "implement", "review", "merge_review", "fix"] as const;
export type RoleKind = (typeof ROLE_KINDS)[number];

export const RUN_STATUSES = [
  "queued",
  "running",
  "needs_attention",
  "completed",
  "failed",
  "stopped",
  "timed_out",
] as const;
export type RunStatus = (typeof RUN_STATUSES)[number];

export const LEASE_KINDS = ["task", "workspace", "session", "hot_file"] as const;
export type LeaseKind = (typeof LEASE_KINDS)[number];

export const FACTORY_EVENT_KINDS = [
  "stage_changed",
  "decision",
  "owner_action",
  "owner_action_done",
  "lesson",
  "run_spawned",
  "run_settled",
  "note",
] as const;
export type FactoryEventKind = (typeof FACTORY_EVENT_KINDS)[number];

export type CostSource = "reported" | "estimated";

export interface FactoryPermissions {
  push_branches: boolean;
  open_prs: boolean;
  mark_ready: boolean;
  merge_after_approval: boolean;
}

export interface RecipeAgent {
  backend_id: string | null;
  model: string | null;
  effort: string | null;
}

export interface PromptSource {
  skill: string | null;
  command: string | null;
  inline: string | null;
  builtin: string | null;
  append: string | null;
}

export interface RecipeMerge {
  agent: RecipeAgent;
  prompt: PromptSource;
}

export interface RecipeRole {
  id: string;
  kind: RoleKind;
  label: string;
  agents: RecipeAgent[];
  merge: RecipeMerge | null;
  prompt: PromptSource;
  permission: string;
  timeout_minutes: number | null;
  fallback: RecipeAgent[];
  use_when: string;
}

export interface Recipe {
  roles: RecipeRole[];
  guidance: string;
}

export interface Factory {
  id: string;
  repository_id: string;
  lead_workspace_id: string;
  lead_session_id: string | null;
  name: string;
  goal: string;
  recipe: Recipe;
  permissions: FactoryPermissions;
  max_workers: number;
  budget_usd: number | null;
  status: FactoryStatus;
  next_decision_seq: number;
  created_at: string;
  updated_at: string;
}

export interface FactoryTask {
  id: string;
  factory_id: string;
  title: string;
  spec: string;
  acceptance: string[];
  out_of_scope: string;
  stage: TaskStage;
  blocked_reason: string | null;
  risk: TaskRisk;
  depends_on: string[];
  hot_files: string[];
  workspace_id: string | null;
  issue_number: number | null;
  issue_url: string | null;
  pr_number: number | null;
  pr_url: string | null;
  sort_order: number;
  created_at: string;
  updated_at: string;
}

export interface FactoryRun {
  id: string;
  factory_id: string;
  task_id: string | null;
  role: string;
  role_kind: RoleKind;
  parent_run_id: string | null;
  workspace_id: string | null;
  chat_session_id: string | null;
  backend_id: string | null;
  model: string | null;
  effort: string | null;
  permission: string | null;
  status: RunStatus;
  choice_reason: string | null;
  deadline_at: string | null;
  /** Arbitrary JSON as stored; for a settled worker or reviewer this is a
   *  `WorkerReport` or `ReviewerReport`. Narrow before use. */
  report: unknown;
  error: string | null;
  started_at: string | null;
  finished_at: string | null;
  created_at: string;
}

export interface FactoryLease {
  kind: LeaseKind;
  resource: string;
  factory_id: string;
  run_id: string;
  acquired_at: string;
}

export interface FactoryEvent {
  id: number;
  factory_id: string;
  task_id: string | null;
  run_id: string | null;
  kind: FactoryEventKind;
  /** Decision number; set only for `decision` events. */
  seq: number | null;
  body: string;
  data: unknown;
  created_at: string;
}

/** Wire shape of SSK's worker report schema (note camelCase `prUrl`). */
export interface WorkerReport {
  status: "completed" | "blocked" | "needs_decision";
  prUrl: string | null;
  branch: string;
  checks: { command: string; passed: boolean; summary: string }[];
  decisions: string[];
  unverified: string[];
  summary: string;
}

/** Wire shape of SSK's reviewer report schema (note camelCase `risksChecked`). */
export interface ReviewerReport {
  verdict: "approve" | "changes_requested";
  blocking: { path: string; line: number | null; scenario: string; fix: string }[];
  nits: string[];
  risksChecked: { risk: string; status: string }[];
  summary: string;
}

/** Mirrors Rust `TurnUsage`; named apart from the chat store's `TurnUsage`. */
export interface TurnUsageRecord {
  message_id: string;
  chat_session_id: string;
  workspace_id: string;
  repository_id: string | null;
  backend_id: string | null;
  backend_kind: string | null;
  harness: string | null;
  model: string | null;
  effort: string | null;
  input_tokens: number | null;
  output_tokens: number | null;
  cache_read_tokens: number | null;
  cache_creation_tokens: number | null;
  subagent_tokens: number | null;
  cost_usd: number | null;
  cost_source: CostSource | null;
  duration_ms: number | null;
  created_at: string;
}

/** Tauri event the backend emits when a factory's state changes. */
export const FACTORY_UPDATED_EVENT = "factory-updated";

export interface FactoryUpdatedPayload {
  factory_id: string;
}
