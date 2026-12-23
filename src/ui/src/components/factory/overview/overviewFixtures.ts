// Fixtures for the Overview tests, built from the real type definitions.
import type {
  DecisionItem,
  FactoryHealth,
  FactoryOverview,
  FinishedItem,
  HealthDetail,
  Lane,
  LaneRun,
  NeedItem,
  NextItem,
  StallCause,
  StallDetail,
  StallInfo,
} from "../../../types/factory";

export function makeHealth(kind: FactoryHealth["kind"], detail: Partial<HealthDetail> = {}): FactoryHealth {
  return {
    kind,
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
      ...detail,
    },
  };
}

export function makeStall(cause: StallCause, over: Partial<StallInfo> = {}, detail: Partial<StallDetail> = {}): StallInfo {
  return {
    cause,
    since: "2026-12-07T10:00:00Z",
    seconds: 14 * 60,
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
      ...detail,
    },
    actions: [],
    ...over,
  };
}

export function makeLaneRun(runId: string, over: Partial<LaneRun> = {}): LaneRun {
  return {
    run_id: runId,
    run_ids: [runId],
    task_id: `task-${runId}`,
    task_title: `Task ${runId}`,
    role: "implement",
    role_label: "Implement",
    role_kind: "implement",
    review_round: null,
    backend_id: null,
    model: null,
    status: "running",
    age_seconds: 18 * 60,
    cost_usd: 0,
    acceptance: { met: 0, total: 0, indices: [] },
    stall: null,
    chat_session_id: `session-${runId}`,
    workspace_id: `ws-${runId}`,
    review: null,
    ...over,
  };
}

export function makeNeed(over: Partial<NeedItem> = {}): NeedItem {
  return {
    kind: "action",
    task_id: null,
    task_title: null,
    event_id: 11,
    run_id: null,
    chat_session_id: null,
    summary: "Add the secret to CI",
    since: "2026-12-07T09:00:00Z",
    waiting_seconds: 65 * 60,
    unblocks: 0,
    pr_number: null,
    pr_url: null,
    review: null,
    merge_after_approval: false,
    budget_reached: false,
    ...over,
  };
}

export function makeNext(taskId: string, waits_on: NextItem["waits_on"], over: Partial<NextItem> = {}): NextItem {
  return { task_id: taskId, title: `Task ${taskId}`, stage: "backlog", risk: "routine", waits_on, ...over };
}

export function makeFinished(taskId: string, over: Partial<FinishedItem> = {}): FinishedItem {
  return {
    task_id: taskId,
    title: `Task ${taskId}`,
    stage: "done",
    finished_at: "2026-12-07T10:00:00Z",
    cycle_seconds: 48 * 60,
    fix_rounds: 0,
    cost_usd: 0.88,
    pr_number: null,
    pr_url: null,
    pending_approval_action_id: null,
    changes_requested: false,
    ...over,
  };
}

export function makeDecision(eventId: number, over: Partial<DecisionItem> = {}): DecisionItem {
  return {
    event_id: eventId,
    seq: eventId,
    task_id: null,
    text: `Decision ${eventId}`,
    reason: null,
    created_at: "2026-12-07T10:00:00Z",
    ...over,
  };
}

/** `max` free slots numbered from 1, with `runs` taking the first ones. */
export function makeLanes(max: number, runs: readonly LaneRun[] = []): Lane[] {
  const n = Math.max(max, runs.length);
  return Array.from({ length: n }, (_, i) => ({ slot: i + 1, run: runs[i] ?? null }));
}

/** An active factory, on track, nothing running. */
export function makeOverview(over: Partial<FactoryOverview> = {}): FactoryOverview {
  return {
    factory_id: "f1",
    name: "Build factories",
    status: "active",
    never_started: false,
    health: makeHealth("on_track"),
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
    lanes: makeLanes(3),
    lead: { state: "waiting_for_run", run_id: "lead-run", backend_id: null, model: null, chat_session_id: "lead-session-f1", stall: null },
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
