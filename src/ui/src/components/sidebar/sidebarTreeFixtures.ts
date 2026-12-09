// Fixtures shared by the sidebar tree and factory group tests. Built from the
// real type definitions so a renamed field breaks them at typecheck.
import type { Factory, FactoryRun, FactoryTask } from "../../types/factory";
import type { Workspace } from "../../types/workspace";

export function makeWorkspace(
  id: string,
  overrides: Partial<Workspace> = {},
): Workspace {
  return {
    id,
    repository_id: "repo-1",
    name: id,
    branch_name: `branch-${id}`,
    worktree_path: `/tmp/${id}`,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    remote_connection_id: null,
    input_values: null,
    ...overrides,
  };
}

export function makeFactory(
  id: string,
  leadWorkspaceId: string,
  overrides: Partial<Factory> = {},
): Factory {
  return {
    id,
    repository_id: "repo-1",
    lead_workspace_id: leadWorkspaceId,
    lead_session_id: null,
    name: `Factory ${id}`,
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
    ...overrides,
  };
}

export function makeTask(
  id: string,
  factoryId: string,
  workspaceId: string | null,
  overrides: Partial<FactoryTask> = {},
): FactoryTask {
  return {
    id,
    factory_id: factoryId,
    title: `Task ${id}`,
    spec: "",
    acceptance: [],
    out_of_scope: "",
    stage: "in_flight",
    blocked_reason: null,
    risk: "routine",
    depends_on: [],
    hot_files: [],
    workspace_id: workspaceId,
    issue_number: null,
    issue_url: null,
    pr_number: null,
    pr_url: null,
    sort_order: 0,
    created_at: "2026-11-25T00:00:00Z",
    updated_at: "2026-11-25T00:00:00Z",
    ...overrides,
  };
}

export function makeRun(
  id: string,
  factoryId: string,
  taskId: string | null,
  overrides: Partial<FactoryRun> = {},
): FactoryRun {
  return {
    id,
    factory_id: factoryId,
    task_id: taskId,
    role: "implement",
    role_kind: "implement",
    parent_run_id: null,
    workspace_id: null,
    chat_session_id: null,
    backend_id: null,
    model: null,
    effort: null,
    permission: null,
    status: "running",
    choice_reason: null,
    deadline_at: null,
    report: null,
    error: null,
    started_at: null,
    finished_at: null,
    created_at: "2026-11-25T00:00:00Z",
    ...overrides,
  };
}
