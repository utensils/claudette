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
  /** For an `awaiting_approval` task: your latest "request changes" note
   *  since it last reached that stage. Absent from an older backend. */
  changes_requested?: string | null;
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
  | { issue: "nothing_understood" };

export type RecipeSource = "repo" | "template" | "default";

export interface NewFactoryRecipe {
  recipe: Recipe;
  source: RecipeSource;
  issues: RecipeIssue[];
  /** The repository's `factory.review` changed the review role of the `source` recipe. Absent from older backends. */
  repo_review?: boolean;
  /** The repository's worker limit, when the backend reports one. */
  max_workers?: number | null;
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
  | { kind: "round_cap"; rounds: number };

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
  acceptance: string[];
  risk: TaskRisk | null;
  depends_on: number[];
  hot_files: string[];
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
