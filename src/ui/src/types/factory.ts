// Mirrors `src/model/factory.rs` and `src/model/turn_usage.rs`. Field names
// and enum strings must match the Rust serde output exactly.

export const FACTORY_STATUSES = ["active", "paused", "completed", "archived"] as const;
export type FactoryStatus = (typeof FACTORY_STATUSES)[number];

export const DELIVERY_MODES = ["per_task_pr", "integration_branch"] as const;
export type DeliveryMode = (typeof DELIVERY_MODES)[number];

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
  auto_approve_tasks?: boolean;
}

export interface RecipeAgent {
  backend_id: string | null;
  model: string | null;
  effort: string | null;
  /** A review role's member only: this reviewer's own prompt. Absent when unset. */
  prompt?: PromptSource;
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
  /** A review role only. Absent means one review round and one fix round. */
  review_loop?: ReviewLoop;
}

export interface Recipe {
  roles: RecipeRole[];
  guidance: string;
  workflow_lua?: string | null;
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
  delivery_mode?: DeliveryMode;
  integration_branch?: string | null;
  pr_number?: number | null;
  pr_url?: string | null;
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
  implement_role?: string | null;
  review_role?: string | null;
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
  /** When the agent last produced output. Absent (or null) on rows from an
   *  older backend: fall back to `started_at`, then `created_at`. */
  last_activity_at?: string | null;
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
  /** 0-based indices of the acceptance bullets verified; omitted when none. */
  acceptanceMet?: number[];
}

export const FINDING_PRIORITIES = ["P0", "P1", "P2", "P3"] as const;
export type FindingPriority = (typeof FINDING_PRIORITIES)[number];

/** One blocking finding of a reviewer report. Core omits the optional
 *  fields when empty, and reports stored before they existed lack them. */
export interface ReviewFinding {
  path: string;
  line?: number | null;
  scenario: string;
  fix: string;
  priority?: FindingPriority;
  /** One of pr-review's categories; free text to the UI. */
  category?: string;
  /** Consolidated (`merge_review`) reports only: the reviewers' labels. */
  raisedBy?: string[];
  /** Consolidated reports only: member finding ids, `<reviewer label>-<n>`. */
  sources?: string[];
}

/** A member finding a consolidated report left out, and why. */
export interface DroppedFinding {
  source: string;
  reason: string;
}

/** Wire shape of SSK's reviewer report schema (note camelCase `risksChecked`). */
export interface ReviewerReport {
  verdict: "approve" | "changes_requested";
  blocking: ReviewFinding[];
  nits: string[];
  risksChecked: { risk: string; status: string }[];
  summary: string;
  /** Consolidated reports only. */
  dropped?: DroppedFinding[];
  /** 0-based indices of the acceptance bullets confirmed; omitted when none. */
  acceptanceMet?: number[];
}

// ---------------------------------------------------------------------------
// Review groups. A review round with several reviewers is recorded in the
// event log as `note` events (`src/factory/review_merge.rs`); `data.event`
// says which. The drawer joins runs to their round through these ids.
// ---------------------------------------------------------------------------

/** `data.event` of the note that seals a group with its member run ids. */
export const REVIEW_GROUP_NOTE = "review_group";
/** `data.event` of the note written with the group's merge run. */
export const REVIEW_GROUP_MERGING_NOTE = "review_group_merging";
/** `data.event` of the note that resolves a group without a merge run. */
export const REVIEW_GROUP_RESOLVED_NOTE = "review_group_resolved";
/** `data.event` of the note for a sealed member that never got a run. */
export const REVIEW_MEMBER_UNPLANNED_NOTE = "review_member_unplanned";

/** One reviewer's result as a group note stores it (Rust `Tally`). */
export interface ReviewTally {
  label: string;
  run_id: string;
  /** The run's status, or why it never started. */
  status: string;
  verdict?: string | null;
  blocking?: number | null;
  fallback_from?: string | null;
}

export type ReviewGroupOutcome = "single" | "failed" | "merge_refused" | "abandoned";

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

// ---------------------------------------------------------------------------
// Snapshot and command types. Mirror `src/model/factory_status.rs` and the
// T6a command contract (`create_factory`, `get_factory_status`, ...).
// ---------------------------------------------------------------------------

export type MembershipRole = "lead" | "worker";

export interface FactoryMembership {
  factory_id: string;
  status: FactoryStatus;
  role: MembershipRole;
  /** `null` for the lead. */
  task_id: string | null;
}

export type SpawnBlock = "not_active" | "at_capacity" | "over_budget";

export interface SpawnDecision {
  allowed: boolean;
  blocked_by: SpawnBlock | null;
  status: FactoryStatus;
  active_workers: number;
  max_workers: number;
  capacity_left: number;
  spent_usd: number;
  budget_usd: number | null;
}

export type ReviewVerdict = "approve" | "changes_requested";

export interface TaskSummary {
  id: string;
  title: string;
  risk: TaskRisk;
  blocked: boolean;
  blocked_reason: string | null;
  workspace_id: string | null;
  issue_number: number | null;
  issue_url: string | null;
  pr_number: number | null;
  pr_url: string | null;
  waiting_on: string[];
  fix_rounds: number;
  latest_review_verdict: ReviewVerdict | null;
  stalled: boolean;
  /** For an `awaiting_approval` task: the open owner action whose
   *  completion approves it (D32). Absent from an older backend. */
  pending_approval_action_id?: number | null;
  /** For an `awaiting_approval` task: the latest "request changes" note
   *  since it last reached that stage. Absent from an older backend. */
  changes_requested?: string | null;
  /** The note is another account's Owner's, not yours. Absent when it is yours. */
  changes_requested_by_someone_else?: boolean;
  /** Why the task is stuck and what to do. Absent from an older backend. */
  stall?: StallInfo | null;
}

export interface StageColumn {
  stage: TaskStage;
  tasks: TaskSummary[];
  /** Tasks in the stage, including any left out of `tasks` (the done column
   *  lists only the newest 50). */
  total: number;
}

export interface RunSummary {
  id: string;
  task_id: string | null;
  role: string;
  role_kind: RoleKind;
  backend_id: string | null;
  model: string | null;
  status: RunStatus;
  workspace_id: string | null;
  chat_session_id: string | null;
  age_seconds: number;
  deadline_at: string | null;
  overdue: boolean;
  /** Absent from an older backend. */
  last_activity_at?: string | null;
  /** Seconds since the last output, for a `running` run. */
  silent_seconds?: number | null;
  /** Running with no output for at least the silence threshold. */
  silent?: boolean;
}

export interface EventLine {
  event_id: number;
  /** Decision number; `null` for owner actions. */
  seq: number | null;
  task_id: string | null;
  summary: string;
  created_at: string;
}

export type PendingRequestKind = "question" | "plan" | "approval";

export interface PendingRequestSummary {
  run_id: string;
  request_id: string;
  kind: PendingRequestKind;
  summary: string;
}

export interface FactoryStatusSnapshot {
  factory_id: string;
  name: string;
  status: FactoryStatus;
  lead_workspace_id: string;
  lead_session_id: string | null;
  stages: StageColumn[];
  active_runs: RunSummary[];
  open_owner_actions: EventLine[];
  open_owner_actions_total: number;
  recent_decisions: EventLine[];
  spend: SpawnDecision;
  /** The owner stopped the lead; wakes wait until the owner messages the
   *  lead or resumes the factory. Absent from older backends. */
  lead_wakes_held?: boolean;
  /** Spend reached the budget: no run starts and the lead is not woken
   *  until the budget is raised or cleared. Absent from older backends. */
  budget_wakes_held?: boolean;
  /** The lead's own run went silent mid-turn. Absent from older backends. */
  lead_stall?: StallInfo | null;
  /** The silence threshold the snapshot used. Absent from older backends. */
  silence_threshold_seconds?: number;
  /** A paused draft not yet started: its first resume sends the lead its
   *  brief. Never true unless the factory is paused. Absent from older
   *  backends. */
  never_started?: boolean;
  /** Why the factory is paused, when it was not simply paused by hand:
   *  the person who created or last resumed it lost access. Absent
   *  otherwise and on older backends. */
  pause_reason?: "starter_removed";
  /** Compact summaries of pending subagent prompts. Absent when empty or on older backends. */
  pending_requests?: PendingRequestSummary[];
  delivery_mode?: DeliveryMode;
  integration_branch?: string | null;
  pr_number?: number | null;
  pr_url?: string | null;
}

export type StallCause = "no_run" | "run_silent" | "waiting_on_lease" | "waiting_on_owner";

export type StallAction =
  | "resume"
  | "reassign"
  | "restart"
  | "nudge"
  | "open_session"
  | "stop"
  | "wait_for_lease"
  | "answer_owner_action"
  | "approve";

export type LastRunEnd = "completed" | "failed" | "missing_report" | "timed_out" | "stopped";

/** The facts behind a stall; which are set depends on the cause. */
export interface StallDetail {
  // no_run
  last_run_end: LastRunEnd | null;
  last_run_id: string | null;
  /** The run `resume` resumes (`resumeFactoryRun`). */
  resume_run_id: string | null;
  workspace_gone: boolean;
  // run_silent (and waiting_on_owner for a run waiting on a person)
  run_id: string | null;
  session_id: string | null;
  workspace_id: string | null;
  silent_seconds: number | null;
  deadline_at: string | null;
  /** Negative once past. */
  deadline_in_seconds: number | null;
  // waiting_on_lease
  lease_kind: LeaseKind | null;
  /** For a hot file, its repo-relative path. */
  lease_resource: string | null;
  holder_run_id: string | null;
  holder_task_id: string | null;
  holder_session_id: string | null;
  // waiting_on_owner
  owner_action_ids: number[];
  /** The open action is the task's approval ask. */
  approval: boolean;
}

export interface StallInfo {
  cause: StallCause;
  /** RFC 3339: when the condition began. */
  since: string;
  seconds: number;
  detail: StallDetail;
  /** The first is the suggestion. */
  actions: StallAction[];
}

/** What `nudgeFactoryRun` did: `sent` is false when this silence was
 *  nudged already. */
export interface NudgeResult {
  run_id: string;
  sent: boolean;
}

/** The error codes `nudgeFactoryRun` refuses with (mirrors the Rust
 *  `FactoryError` codes): the session cannot be steered, the run is not
 *  silent (recent output, or waiting on its own background task), or the
 *  run is not running. */
export type NudgeRefusalCode =
  | "run_not_steerable"
  | "run_not_silent"
  | "illegal_run_status";

export interface StoppedRun {
  run: FactoryRun;
  /** False when it had settled already. */
  newly_settled: boolean;
}

/** A run that was started, and where it runs. */
export interface SpawnedRun {
  run: FactoryRun;
  workspace_id: string;
  chat_session_id: string;
}

/** A problem `validate_factory_recipe` found; tagged by `issue`, no message. */
export type RecipeIssue =
  | { issue: "duplicate_role_id"; role: string }
  | { issue: "no_lead_role" }
  | { issue: "no_agents"; role: string }
  | { issue: "multiple_agents_on_non_review_role"; role: string; count: number }
  | { issue: "missing_merge"; role: string }
  | { issue: "unknown_permission"; role: string; permission: string }
  | { issue: "lead_permission_not_full"; role: string }
  | { issue: "unknown_builtin"; role: string; name: string }
  | { issue: "zero_timeout"; role: string }
  | { issue: "review_loop_on_non_review_role"; role: string }
  | { issue: "auto_rounds_out_of_range"; role: string; value: number }
  | { issue: "empty_blocking"; role: string }
  | { issue: "unknown_loop_value"; role: string; field: string; value: string }
  | { issue: "reviewer_prompt_on_non_review_role"; role: string }
  | { issue: "prompt_on_fallback_or_merge_agent"; role: string }
  | { issue: "unknown_reviewer_builtin"; role: string; reviewer: number; name: string }
  | { issue: "unknown_reviewer_skill"; role: string; reviewer: number; name: string }
  | { issue: "unknown_reviewer_command"; role: string; reviewer: number; name: string }
  | { issue: "unknown_key"; path: string; key: string }
  | { issue: "review_overrides_recipe"; role: string; fields: string[] }
  | { issue: "fix_without_loop"; role: string }
  | { issue: "unknown_agent_name"; name: string }
  | { issue: "command_without_agent"; name: string }
  | { issue: "nothing_understood" }
  /** Warning: a reviewer (`reviewer`, 0-based) or the merge run (no
   * `reviewer`) is sent a slash command its agent's harness cannot run. */
  | { issue: "command_prompt_not_native"; role: string; reviewer?: number; name: string }
  | { issue: "invalid_workflow_lua"; message: string }
  /** The Lua policy sets these, but the recipe's own differ and are the ones used. */
  | { issue: "workflow_lua_unused"; fields: string[]; script_edited: boolean };

export type RecipeSource = "repo" | "template" | "default";

export interface NewFactoryRecipe {
  recipe: Recipe;
  source: RecipeSource;
  issues: RecipeIssue[];
  /** The repository's `factory.review` changed the review role of the `source` recipe. Absent from older backends. */
  repo_review?: boolean;
  /** The repository's worker limit, when the backend reports one. */
  max_workers?: number | null;
  /** The repository's `.claudette.json` `factory.delivery_mode`, or `null` when unset. */
  delivery_mode?: DeliveryMode | null;
}

export interface NewTaskInput {
  factory_id: string;
  title: string;
  spec: string;
  acceptance: string[];
  out_of_scope: string;
  risk: TaskRisk | null;
  depends_on: string[];
  hot_files: string[];
  /** Initial tasks only (`create_factory`): positions of earlier tasks of
   *  the same setup this one waits for. */
  depends_on_index?: number[];
  /** Ids of recipe roles to run this task with. */
  implement_role?: string;
  review_role?: string;
}

/** Only the fields present are changed. */
export interface TaskPatch {
  title?: string;
  spec?: string;
  acceptance?: string[];
  out_of_scope?: string;
  risk?: TaskRisk;
  depends_on?: string[];
  hot_files?: string[];
}

export interface CreateFactoryInput {
  repository_id: string;
  name: string;
  goal: string;
  recipe: Recipe | null;
  max_workers: number | null;
  budget_usd: number | null;
  permissions: FactoryPermissions | null;
  tasks: NewTaskInput[];
  /** The chat it was set up from: its recent messages go in the lead's
   *  first brief. Must be a chat of the same repository. */
  source_chat_session_id?: string | null;
  /** The proposal being accepted; accepted at most once. */
  proposal_id?: string | null;
  /** `false` creates a paused draft that sends no brief until resumed.
   *  Omitted means start now. */
  start?: boolean | null;
  /** Whether each task opens its own PR (`per_task_pr`, default) or tasks
   *  land onto a shared integration branch (`integration_branch`). */
  delivery_mode?: DeliveryMode | null;
  /** Custom branch name when `delivery_mode` is `integration_branch`. */
  integration_branch?: string | null;
}

export interface FactorySettingsPatch {
  name?: string;
  goal?: string;
  max_workers?: number;
  /** Omitted: unchanged. `null`: clear the budget. */
  budget_usd?: number | null;
  permissions?: FactoryPermissions;
  recipe?: Recipe;
}

export interface FactoryUsageByRole {
  role_kind: RoleKind;
  model: string | null;
  harness: string | null;
  turns: number;
  cost: number;
  estimated_cost: number;
  tokens: number;
}

export interface FactoryUsageByTask {
  task_id: string;
  cost: number;
  /** The estimated part of `cost`; absent from an older backend. */
  estimated_cost?: number;
  tokens: number;
  runs: number;
  fix_rounds: number;
}

export interface FactoryUsage {
  spent_usd: number;
  estimated_usd: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  by_role: FactoryUsageByRole[];
  by_task: FactoryUsageByTask[];
}

/** A command failure: `code` is stable, `message` is for people. */
export interface FactoryCommandError {
  code: string;
  message: string;
}

// ---------------------------------------------------------------------------
// Insights (Tracks, per-factory dashboard, app dashboard tile). Mirror
// `src/factory/insights.rs`.
// ---------------------------------------------------------------------------

export interface UsageTotals {
  turns: number;
  /** Known costs, reported and estimated; unpriced turns add 0. */
  cost: number;
  /** The estimated part of `cost`. */
  estimated_cost: number;
  /** Turns with no cost at all. */
  unpriced_turns: number;
  /** Input plus output tokens. */
  tokens: number;
}

export interface RunUsage extends UsageTotals {
  run_id: string;
}

export interface SpendPoint extends UsageTotals {
  /** Start of a UTC hour, RFC 3339. */
  hour: string;
}

export type TimelineKind =
  | "stage_changed"
  | "needs_attention"
  | "attention_cleared"
  | "owner_action"
  | "owner_action_done";

export interface TimelineEvent {
  id: number;
  kind: TimelineKind;
  task_id: string | null;
  run_id: string | null;
  created_at: string;
  from: TaskStage | null;
  to: TaskStage | null;
  action_id: number | null;
  summary: string;
}

export interface FactoryInsights {
  factory_id: string;
  by_run: RunUsage[];
  lead_without_run: UsageTotals;
  spend_by_hour: SpendPoint[];
  timeline: TimelineEvent[];
}

export interface FactoryOverviewRow {
  factory_id: string;
  name: string;
  status: FactoryStatus;
  lead_workspace_id: string;
  running_agents: number;
  awaiting_approval: number;
  open_owner_actions: number;
  today: UsageTotals;
  // T26. Optional: an older app sends none of them.
  health?: FactoryHealth | null;
  needs_you?: number;
  needs_you_oldest_seconds?: number | null;
  /** Implement and fix runs holding a worker slot (what max_workers limits). */
  workers_busy?: number;
  /** Occupied lanes: worker runs plus review rounds; can exceed max_workers. */
  lanes_busy?: number;
  max_workers?: number;
  /** Worker slots free; 0 or less: full. */
  capacity_left?: number;
  done?: number;
  total?: number;
  spent_usd?: number;
  budget_usd?: number | null;
  /** Tasks done on each of the last seven local days, oldest first. */
  done_per_day?: number[];
  paused_seconds?: number | null;
  never_started?: boolean;
  /** Empty from an older app. */
  repository_id?: string;
  delivery_mode?: DeliveryMode;
  integration_branch?: string | null;
  pr_number?: number | null;
  pr_url?: string | null;
}

// ---------------------------------------------------------------------------
// Review loops (`src/model/factory_review_loop.rs`, `src/factory/review_loop.rs`).
// Enum fields may hold a value a newer app wrote; validation reports it.
// ---------------------------------------------------------------------------

/** Highest `auto_rounds` a loop may ask for. */
export const MAX_AUTO_ROUNDS = 10;

/** `ask_each_round`, `stop_and_ask` and `accept` are read as aliases and saved canonically. */
export const LOOP_THENS = ["ask", "stop", "continue"] as const;
export type LoopThen = (typeof LOOP_THENS)[number];
export const REREVIEWS = ["delta", "full"] as const;
export type Rereview = (typeof REREVIEWS)[number];
export const STOP_RULES = ["fix_outgrows_change", "findings_on_fix_code", "preexisting_p0"] as const;
export type StopRule = (typeof STOP_RULES)[number];
export const FIX_MODES = ["same_session", "fresh"] as const;
export type FixMode = (typeof FIX_MODES)[number];
export const LOOP_SCOPES = ["every_task", "risky_only"] as const;
export type LoopScope = (typeof LOOP_SCOPES)[number];

export interface ReviewLoop {
  auto_rounds: number;
  then: LoopThen;
  blocking: FindingPriority[];
  rereview: Rereview;
  stop_early: StopRule[];
  fix: FixMode;
  applies_to: LoopScope;
  /** The owner's own words, from "Describe it". */
  described_as?: string;
}

export interface GrowthNumbers {
  original_lines: number;
  fix_lines: number;
  blocking: number;
  blocking_on_fix_code: number;
  preexisting_p0: number;
}

export type LoopReason =
  | { kind: "growth"; rules: StopRule[] }
  | { kind: "round_cap"; rounds: number }
  | { kind: "no_reports"; rounds: number };

export type LoopStep =
  | { step: "converged" }
  | { step: "fix_then_review" }
  | { step: "ask_owner"; reason: LoopReason }
  | { step: "stop"; reason: LoopReason }
  | { step: "accept_open" };

export type FindingOutcome = "open" | "fixed" | "declined" | "deferred" | "carried";

export interface FindingDissent {
  reviewer: string;
  priority?: FindingPriority;
  dropped: boolean;
  reason?: string;
}

export interface LedgerFinding {
  id: string;
  round_raised: number;
  priority?: FindingPriority;
  category?: string;
  path: string;
  line?: number;
  scenario: string;
  raised_by: string[];
  dissent: FindingDissent[];
  on_fix_code: boolean;
  outcome: FindingOutcome;
  reason?: string;
}

export interface RoundReviewer {
  label: string;
  run_id?: string;
  verdict?: ReviewVerdict;
  blocking: number;
}

export interface ReviewRoundRecord {
  round: number;
  head_sha?: string;
  base_sha?: string;
  counts: boolean;
  reviewers: RoundReviewer[];
  merged: { blocking: number; nits: number; dropped: number };
  growth?: GrowthNumbers;
  findings: string[];
  step?: LoopStep;
}

/** A task as an agent proposed it; `depends_on` holds positions in the
 *  proposal's task list. */
export interface ProposedTask {
  title: string;
  spec: string;
  /** An imported blueprint leaves out empty lists. */
  acceptance?: string[];
  risk: TaskRisk | null;
  depends_on?: number[];
  hot_files?: string[];
  /** Only from an imported blueprint. */
  out_of_scope?: string;
  implement_role?: string | null;
  review_role?: string | null;
}

export interface ProposalPayload {
  goal: string;
  name: string | null;
  tasks: ProposedTask[];
  /** Why the agent thinks this is factory work. */
  reason: string;
  max_workers: number | null;
}

export type ProposalStatus = "open" | "accepted" | "dismissed";

/** A `propose_factory` call: a record the owner answers, never a factory. */
export interface FactoryProposal {
  id: string;
  chat_session_id: string;
  workspace_id: string;
  repository_id: string;
  payload: ProposalPayload;
  status: ProposalStatus;
  /** Set once the accepting `create_factory` wrote its factory. */
  factory_id: string | null;
  created_at: string;
  resolved_at: string | null;
}

/** A problem with a setup, by field (`name`, `tasks[2].title`,
 *  `tasks[1].depends_on_index`, `source_chat_session_id`, ...). */
export interface SetupIssue {
  field: string;
  message: string;
}

/** A setup's likely cost and duration from this repository's past runs. */
export interface Estimate {
  low_usd: number;
  high_usd: number;
  low_hours: number;
  high_hours: number;
  /** Runs behind the samples ("from N past runs"). */
  sample_runs: number;
}

// ----- The review loop engine (T24) -----

/** Where a task's review loop stands. */
export type ReviewLoopState =
  | "running"
  | "fixing"
  | "waiting_on_owner"
  | "converged"
  | "accepted_open"
  | "stopped";

export interface TaskSummary {
  /** The task's newest review round (1-based since its last restart), when
   *  a review loop applies. Absent from an older backend. */
  review_round?: number | null;
  /** Where the loop stands, when one applies. Absent from an older backend. */
  review_loop_state?: ReviewLoopState | null;
}

export interface WorkerReport {
  /** A fix run in a review loop: what became of each ledger finding it
   *  was sent. Absent otherwise. */
  findingsAddressed?: { id: string; outcome: "fixed" | "declined"; reason?: string }[];
}

/** The owner's answer when a review loop stops to ask. */
export type ReviewLoopAnswer = "run_round" | "accept" | "take_over";

/** One review round as the task drawer reads it: the record (flattened),
 *  the ledger after it, and the owner's side. */
export interface ReviewRoundDetail extends ReviewRoundRecord {
  ledger: LedgerFinding[];
  /** False while the round's reviewers are still out. */
  resolved: boolean;
  /** The round never got a reviewer started (it does not count). */
  abandoned: boolean;
  loop_on: boolean;
  open_blocking: number;
  answer?: ReviewLoopAnswer;
  /** The owner action that asked about this round. */
  ask_action_id?: number;
  ask_open: boolean;
  /** The task's total cost when the round resolved. */
  cost_usd?: number;
  /** The run to read: the merge run, else the one reviewer that reported. */
  result_run_id?: string;
  /** This round waits on the owner's answer now. Absent from an older backend. */
  waiting?: boolean;
  /** The answers the owner may give now; empty unless `waiting`. */
  options?: ReviewLoopAnswer[];
  /** "Run one more round" is among `options`. */
  run_round_offered?: boolean;
  /** Why the round waits, when it does. */
  waiting_reason?: LoopReason;
  /** "Round n of m": counted rounds up to and including this one... */
  rounds_counted?: number;
  /** ...of the rounds the loop allows now (`auto_rounds` plus grants);
   * absent without a loop, which caps nothing. */
  rounds_allowed?: number;
  /** The loop in force for the task; absent without one. */
  review_loop?: ReviewLoop;
  /** The loop in force is the task's own, not the recipe's. */
  overridden?: boolean;
  /** This round's cost: the task's spend since the previous round resolved. */
  round_cost_usd?: number;
  /** Each finding of the ledger after this round. */
  finding_details?: RoundFindingDetail[];
  /** The lead's decision about this round's ask, if they recorded one. */
  lead_take?: { event_id: number; text: string };
}

/** One ledger finding in a round's detail. */
export interface RoundFindingDetail {
  id: string;
  priority?: FindingPriority;
  outcome: FindingOutcome;
  /** The round after which the fix run that reported it fixed or declined ran. */
  addressed_after_round?: number;
  /**
   * Whether the loop in force blocks on this finding's priority. Absent
   * without a loop or from an older build.
   */
  blocking?: boolean;
}

export interface RoundReviewer {
  /** Categories of the reviewer's blocking findings, each once. Absent from older records. */
  categories?: string[];
}

/** What answering a review loop did. */
export interface ReviewLoopAnswerOutcome {
  task_id: string;
  round: number;
  answer: ReviewLoopAnswer;
  closed_action_id?: number;
  event_id: number;
}

// ---------------------------------------------------------------------------
// Overview, task story and portfolio (T26). Mirror
// `src/model/factory_overview.rs` and `FactoriesPortfolio` in
// `src/factory/insights.rs`. Core gives kinds and numbers; the UI writes the
// sentences.
// ---------------------------------------------------------------------------

/** In precedence order: the first that applies wins. */
export type HealthKind =
  | "waiting_on_you"
  | "budget"
  | "stalled"
  | "capacity"
  | "paused"
  | "never_started"
  | "done"
  | "on_track";

/** Which fields are set depends on the kind; the rest are null or false. */
export interface HealthDetail {
  /** waiting_on_you: items; stalled: stuck tasks (plus the lead). */
  count: number | null;
  oldest_seconds: number | null;
  blocks_tasks: number | null;
  spent_usd: number | null;
  budget_usd: number | null;
  /** budget: the lead's wakes are held. */
  held: boolean;
  longest_seconds: number | null;
  cause: StallCause | null;
  /** stalled: the lead itself is silent. */
  lead: boolean;
  queued: number | null;
  /** paused: never populated (always null): a pause does not record who
   *  paused. Do not read it as "not by the owner". */
  by_owner: boolean | null;
  seconds: number | null;
  eta_seconds: number | null;
}

export interface FactoryHealth {
  kind: HealthKind;
  detail: HealthDetail;
}

export interface Pace {
  done_today: number;
  /** Seven local days, oldest first; the last is today. */
  done_per_day: number[];
  median_to_ready_seconds: number | null;
  /** null under two done tasks. */
  eta_seconds: number | null;
}

export interface SpendProjection {
  spent_usd: number;
  budget_usd: number | null;
  /** null under two done tasks. */
  projected_usd: number | null;
  over_budget: boolean;
}

/** A review round's reviewers, counted (Rust `RoundTally`). */
export interface RoundTally {
  reviewers: number;
  reported: number;
  approve: number;
  changes_requested: number;
  /** Still working. */
  reading: number;
  failed: number;
  blocking: number;
  verdict: ReviewVerdict | null;
  /**
   * Blocking findings still open as the task's review loop counts them; null
   * when no loop governs the task. Absent from older builds: read `blocking`.
   */
  open_blocking?: number | null;
}

export type NeedKind = "approval" | "question" | "action";

export interface NeedItem {
  kind: NeedKind;
  task_id: string | null;
  task_title: string | null;
  event_id: number | null;
  run_id: string | null;
  chat_session_id: string | null;
  summary: string;
  /** Full text of the action or question, with newlines intact. Absent from older backends. */
  body?: string | null;
  since: string;
  waiting_seconds: number;
  unblocks: number;
  pr_number: number | null;
  pr_url: string | null;
  review: RoundTally | null;
  /** approval: approving also merges the PR (standing permission). */
  merge_after_approval: boolean;
  /** The factory's budget_reached action: health reads it as "budget". */
  budget_reached: boolean;
}

export interface AcceptanceProgress {
  met: number;
  /** 0: hide the meter. */
  total: number;
  indices: number[];
}

export interface LaneRun {
  run_id: string;
  run_ids: string[];
  task_id: string | null;
  task_title: string | null;
  role: string;
  role_label: string;
  role_kind: RoleKind;
  review_round: number | null;
  backend_id: string | null;
  model: string | null;
  status: RunStatus;
  age_seconds: number;
  cost_usd: number;
  acceptance: AcceptanceProgress;
  stall: StallInfo | null;
  /** Join with the webview's live tool activity for "last action". */
  chat_session_id: string | null;
  workspace_id: string | null;
  review: RoundTally | null;
}

export interface Lane {
  slot: number;
  /** null: the slot is free. */
  run: LaneRun | null;
}

export type LeadState =
  | "working"
  | "waiting_for_run"
  | "held"
  | "budget_held"
  | "stopped"
  | "silent";

export interface LeadLane {
  state: LeadState;
  run_id: string | null;
  backend_id: string | null;
  model: string | null;
  chat_session_id: string | null;
  stall: StallInfo | null;
}

export interface TaskRef {
  id: string;
  title: string;
}

/** Precedence: blocked, dependency, owner, lease, slot, ready. */
export type WaitsOn =
  | { kind: "ready"; position: number }
  | { kind: "slot" }
  | { kind: "dependency"; tasks: TaskRef[] }
  | {
      kind: "lease";
      lease_kind: LeaseKind | null;
      resource: string;
      holder_run_id: string | null;
      holder_task_id: string | null;
      holder_task_title: string | null;
    }
  | { kind: "owner"; event_id: number }
  | { kind: "blocked"; reason: string };

export interface NextItem {
  task_id: string;
  title: string;
  stage: TaskStage;
  risk: TaskRisk;
  waits_on: WaitsOn;
}

export interface FinishedItem {
  task_id: string;
  title: string;
  stage: TaskStage;
  finished_at: string | null;
  cycle_seconds: number | null;
  fix_rounds: number;
  cost_usd: number;
  pr_number: number | null;
  pr_url: string | null;
  pending_approval_action_id: number | null;
  changes_requested: boolean;
  changes_requested_by_someone_else?: boolean;
}

export interface DecisionItem {
  event_id: number;
  seq: number | null;
  task_id: string | null;
  /** Full decision text (without the appended `\n\nReason: …` suffix). */
  text: string;
  /** The `Reason:` the lead gave, when it gave one. */
  reason: string | null;
  created_at: string;
}

export interface FactoryOverview {
  factory_id: string;
  name: string;
  status: FactoryStatus;
  never_started: boolean;
  health: FactoryHealth;
  pace: Pace;
  spend: SpendProjection;
  /** Implement and fix runs holding a worker slot (what max_workers limits). */
  workers_busy: number;
  /** Occupied lanes: worker runs plus review rounds; can exceed max_workers. */
  lanes_busy: number;
  max_workers: number;
  /** Worker slots free; 0 or less: full. */
  capacity_left: number;
  /** When every worker slot last filled up (RFC 3339); null unless full. */
  full_since: string | null;
  full_seconds: number | null;
  done: number;
  total: number;
  paused_seconds: number | null;
  /** Most unblocked first, then oldest first. */
  needs_you: NeedItem[];
  /** One per slot; at least max_workers. */
  lanes: Lane[];
  lead: LeadLane;
  /** The lead's newest decisions (up to 200), newest first, with full text and optional reason. Absent from older backends. */
  decisions?: DecisionItem[];
  up_next: NextItem[];
  /** Awaiting approval first, then up to 50 done, newest first. */
  finished: FinishedItem[];
  /** Tasks with acceptance bullets, by id. */
  acceptance: Record<string, AcceptanceProgress>;
  /** Cost so far of each task not done, by id (absent: nothing priced). */
  task_cost_usd: Record<string, number>;
  delivery_mode?: DeliveryMode;
  integration_branch?: string | null;
  pr_number?: number | null;
  pr_url?: string | null;
}

export interface FactoriesPortfolio {
  rows: FactoryOverviewRow[];
  needs_you_total: number;
  needs_you_oldest_seconds: number | null;
}

export interface StoryFinding {
  priority: FindingPriority | null;
  path: string;
  line: number | null;
  scenario: string;
  /** Whether the loop in force blocks on it; absent without a loop. */
  blocking?: boolean;
}

export type StoryEntry =
  | {
      kind: "decision";
      event_id: number;
      seq: number | null;
      summary: string;
      reason: string | null;
      at: string;
    }
  | {
      kind: "stage_changed";
      event_id: number;
      from: TaskStage | null;
      to: TaskStage | null;
      at: string;
    }
  | {
      kind: "run";
      run_id: string;
      role: string;
      role_kind: RoleKind;
      fix_round: number | null;
      backend_id: string | null;
      model: string | null;
      status: RunStatus;
      checks_passed: number;
      checks_total: number;
      unverified: number;
      finished_at: string | null;
      at: string;
    }
  | {
      kind: "review_round";
      round: number;
      run_ids: string[];
      tally: RoundTally;
      findings: StoryFinding[];
      finished_at: string | null;
      at: string;
    }
  | {
      kind: "owner_action";
      event_id: number;
      summary: string;
      approval: boolean;
      done_at: string | null;
      done_by_someone_else?: boolean;
      at: string;
    }
  | { kind: "change_request"; event_id: number; note: string; by_someone_else?: boolean; at: string };

export type NextStepKind =
  | "unblock"
  | "dependencies"
  | "implement"
  | "wait"
  | "review"
  | "fix"
  | "approve"
  | "nothing";

export interface NextStep {
  kind: NextStepKind;
  /** Not computed: true for every task not done (moving to done always
   *  needs the owner's approval, D32). */
  owner_asked: boolean;
  merge_after_approval: boolean;
  risky: boolean;
}

export interface CostLine {
  /** Plain-English default: "Implement", "Review 1 ×2", "Fix 1". */
  label: string;
  role_kind: RoleKind;
  round: number | null;
  runs: number;
  usd: number;
}

export interface AcceptanceItem {
  text: string;
  met: boolean;
}

export interface TaskStory {
  task_id: string;
  factory_id: string;
  title: string;
  stage: TaskStage;
  risk: TaskRisk;
  /** Oldest first; the newest 200 when there are more. */
  entries: StoryEntry[];
  /** Older entries were left out. */
  truncated: boolean;
  right_now: LaneRun[];
  next: NextStep;
  cost_by_run: CostLine[];
  cost_usd: number;
  acceptance: AcceptanceProgress;
  acceptance_items: AcceptanceItem[];
  /** Review-loop rounds; empty until the loop engine fills them. */
  loop_rounds: ReviewRoundRecord[];
}
