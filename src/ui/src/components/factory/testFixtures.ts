// Fixtures for the factory view tests, built from the real type definitions.
import type { Workspace } from "../../types/workspace";
import type {
  FactoryOverview,
  Factory,
  FactoryRun,
  FactoryStatusSnapshot,
  FactoryTask,
  RunSummary,
  StallCause,
  StallDetail,
  StallInfo,
  TaskStage,
  TaskSummary,
} from "../../types/factory";
import { TASK_STAGES } from "../../types/factory";

export function makeWorkspace(id: string, name = id): Workspace {
  return {
    id,
    repository_id: "repo-1",
    name,
    branch_name: name,
    worktree_path: `/tmp/${id}`,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-11-25T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
  };
}

export function makeFactory(id = "f1", over: Partial<Factory> = {}): Factory {
  return {
    id,
    repository_id: "repo-1",
    lead_workspace_id: `lead-${id}`,
    lead_session_id: `lead-session-${id}`,
    name: "Build factories",
    goal: "",
    recipe: { roles: [], guidance: "" },
    permissions: {
      push_branches: false,
      open_prs: false,
      mark_ready: false,
      merge_after_approval: false,
    },
    max_workers: 3,
    budget_usd: null,
    status: "active",
    next_decision_seq: 1,
    created_at: "2026-11-25T00:00:00Z",
    updated_at: "2026-11-25T00:00:00Z",
    delivery_mode: "per_task_pr",
    integration_branch: null,
    pr_number: null,
    pr_url: null,
    ...over,
  };
}

export function makeTask(id: string, factoryId = "f1", over: Partial<FactoryTask> = {}): FactoryTask {
  return {
    id,
    factory_id: factoryId,
    title: `Task ${id}`,
    spec: "",
    acceptance: [],
    out_of_scope: "",
    stage: "backlog",
    blocked_reason: null,
    risk: "routine",
    depends_on: [],
    hot_files: [],
    workspace_id: null,
    issue_number: null,
    issue_url: null,
    pr_number: null,
    pr_url: null,
    sort_order: 0,
    created_at: "2026-11-25T00:00:00Z",
    updated_at: "2026-11-25T00:00:00Z",
    ...over,
  };
}

export function makeSummary(id: string, over: Partial<TaskSummary> = {}): TaskSummary {
  return {
    id,
    title: `Task ${id}`,
    risk: "routine",
    blocked: false,
    blocked_reason: null,
    workspace_id: null,
    issue_number: null,
    issue_url: null,
    pr_number: null,
    pr_url: null,
    waiting_on: [],
    fix_rounds: 0,
    latest_review_verdict: null,
    stalled: false,
    ...over,
  };
}

export function makeRunSummary(id: string, taskId: string | null, over: Partial<RunSummary> = {}): RunSummary {
  return {
    id,
    task_id: taskId,
    role: "implement",
    role_kind: "implement",
    backend_id: null,
    model: "opus",
    status: "running",
    workspace_id: `ws-${id}`,
    chat_session_id: `sess-${id}`,
    age_seconds: 60,
    deadline_at: null,
    overdue: false,
    ...over,
  };
}

export function makeRun(id: string, taskId: string | null, over: Partial<FactoryRun> = {}): FactoryRun {
  return {
    id,
    factory_id: "f1",
    task_id: taskId,
    role: "implement",
    role_kind: "implement",
    parent_run_id: null,
    workspace_id: null,
    chat_session_id: null,
    backend_id: null,
    model: "opus",
    effort: null,
    permission: null,
    status: "completed",
    choice_reason: null,
    deadline_at: null,
    report: null,
    error: null,
    started_at: "2026-11-25T00:00:00Z",
    finished_at: "2026-11-25T01:00:00Z",
    created_at: "2026-11-25T00:00:00Z",
    ...over,
  };
}

/** A snapshot with the given tasks per stage; stages not listed are empty. */
export function makeSnapshot(
  stages: Partial<Record<TaskStage, TaskSummary[]>> = {},
  over: Partial<FactoryStatusSnapshot> = {},
): FactoryStatusSnapshot {
  return {
    factory_id: "f1",
    name: "Build factories",
    status: "active",
    lead_workspace_id: "lead-f1",
    lead_session_id: "lead-session-f1",
    stages: TASK_STAGES.map((stage) => ({
      stage,
      tasks: stages[stage] ?? [],
      total: stages[stage]?.length ?? 0,
    })),
    active_runs: [],
    open_owner_actions: [],
    open_owner_actions_total: 0,
    recent_decisions: [],
    spend: {
      allowed: true,
      blocked_by: null,
      status: "active",
      active_workers: 0,
      max_workers: 3,
      capacity_left: 3,
      spent_usd: 0,
      budget_usd: null,
    },
    delivery_mode: "per_task_pr",
    integration_branch: null,
    pr_number: null,
    pr_url: null,
    ...over,
  };
}

/** A stall of `cause`; `detail` and `actions` override the all-null defaults. */
export function makeStall(
  cause: StallCause,
  over: { seconds?: number; actions?: StallInfo["actions"]; detail?: Partial<StallDetail> } = {},
): StallInfo {
  return {
    cause,
    since: "2026-11-25T00:00:00Z",
    seconds: over.seconds ?? 840,
    actions: over.actions ?? [],
    detail: {
      last_run_end: null,
      last_run_id: null,
      resume_run_id: null,
      workspace_gone: false,
      run_id: null,
      session_id: null,
      workspace_id: null,
      silent_seconds: null,
      deadline_at: null,
      deadline_in_seconds: null,
      lease_kind: null,
      lease_resource: null,
      holder_run_id: null,
      holder_task_id: null,
      holder_session_id: null,
      owner_action_ids: [],
      approval: false,
      ...over.detail,
    },
  };
}

/** An overview with nothing in it; tests set the parts a card reads. */
export function makeOverview(over: Partial<FactoryOverview> = {}): FactoryOverview {
  return {
    factory_id: "f1",
    name: "Build factories",
    status: "active",
    never_started: false,
    health: {
      kind: "on_track",
      detail: {
        count: null,
        oldest_seconds: null,
        blocks_tasks: null,
        spent_usd: null,
        budget_usd: null,
        held: false,
        longest_seconds: null,
        cause: null,
        lead: false,
        queued: null,
        by_owner: null,
        seconds: null,
        eta_seconds: null,
      },
    },
    pace: { done_today: 0, done_per_day: [0, 0, 0, 0, 0, 0, 0], median_to_ready_seconds: null, eta_seconds: null },
    spend: { spent_usd: 0, budget_usd: null, projected_usd: null, over_budget: false },
    workers_busy: 0,
    lanes_busy: 0,
    max_workers: 3,
    capacity_left: 3,
    full_since: null,
    full_seconds: null,
    done: 0,
    total: 0,
    paused_seconds: null,
    needs_you: [],
    lanes: [],
    lead: {
      state: "waiting_for_run",
      run_id: null,
      backend_id: null,
      model: null,
      chat_session_id: null,
      stall: null,
    },
    up_next: [],
    finished: [],
    acceptance: {},
    task_cost_usd: {},
    delivery_mode: "per_task_pr",
    integration_branch: null,
    pr_number: null,
    pr_url: null,
    ...over,
  };
}
