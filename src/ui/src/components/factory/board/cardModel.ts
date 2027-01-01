// View-model for a board card: which glyph, which one line, which exception
// line and which footer facts a task shows. Pure over the status snapshot's
// `TaskSummary` and `RunSummary` plus the overview's per-task facts, so the
// card component only formats. Reused by every layout that draws a task card.
import type {
  AcceptanceProgress,
  DeliveryMode,
  FactoryOverview,
  FactoryStatus,
  RunSummary,
  StallAction,
  StallInfo,
  TaskStage,
  TaskSummary,
  WaitsOn,
} from "../../../types/factory";
import { taskAgentState, type FactoryAgentState } from "../shared/runAgentState";

/** What the overview adds to a card; every part may be absent (older backend, not loaded yet). */
export interface CardData {
  /** Backlog: the one thing the task waits on. */
  waitsOn: WaitsOn | null;
  /** Cost so far; null when nothing was priced (show nothing, never $0). */
  costUsd: number | null;
  /** Null, or `total` 0: no criteria, hide the meter. */
  acceptance: AcceptanceProgress | null;
  /** The task's review round, from the lane it occupies. */
  round: { round: number | null; reviewers: number | null } | null;
  /** The worker's question to the owner, when one was found. */
  question: { summary: string; runId: string | null; sessionId: string | null } | null;
  /** The pending approval also merges the PR. */
  mergeAfterApproval: boolean;
}

export const NO_CARD_DATA: CardData = {
  waitsOn: null,
  costUsd: null,
  acceptance: null,
  round: null,
  question: null,
  mergeAfterApproval: false,
};

/** Per-task card data from the overview; an empty map without one. */
export function cardDataByTask(overview: FactoryOverview | null): ReadonlyMap<string, CardData> {
  const out = new Map<string, CardData>();
  if (!overview) return out;
  const at = (id: string): CardData => {
    let data = out.get(id);
    if (!data) {
      data = {
        ...NO_CARD_DATA,
        costUsd: overview.task_cost_usd?.[id] ?? null,
        acceptance: overview.acceptance?.[id] ?? null,
      };
      out.set(id, data);
    }
    return data;
  };
  for (const id of Object.keys(overview.task_cost_usd ?? {})) at(id);
  for (const id of Object.keys(overview.acceptance ?? {})) at(id);
  for (const next of overview.up_next ?? []) at(next.task_id).waitsOn = next.waits_on;
  for (const lane of overview.lanes ?? []) {
    const run = lane.run;
    if (run?.task_id && run.review_round != null) {
      at(run.task_id).round = { round: run.review_round, reviewers: run.review?.reviewers ?? null };
    }
  }
  const integration = overview.delivery_mode === "integration_branch";
  for (const need of overview.needs_you ?? []) {
    if (!need.task_id) continue;
    if (need.kind === "question") {
      at(need.task_id).question = {
        summary: need.summary,
        runId: need.run_id,
        sessionId: need.chat_session_id,
      };
    } else if (need.kind === "approval" && need.merge_after_approval && !integration) {
      at(need.task_id).mergeAfterApproval = true;
    }
  }
  return out;
}

const isActive = (r: Pick<RunSummary, "status">) =>
  r.status === "running" || r.status === "queued" || r.status === "needs_attention";

/**
 * The card's one glyph: the shared task state, except that a task nothing is
 * working (a `no_run` stall, or the older bare `stalled` flag) is stopped.
 */
export function cardGlyph(
  task: TaskSummary,
  stage: TaskStage,
  runs: readonly RunSummary[],
  factoryStatus?: FactoryStatus,
): FactoryAgentState {
  const unattended = task.stall ? task.stall.cause === "no_run" : task.stalled;
  if (unattended && stage !== "done") return "stopped";
  const state = taskAgentState(task, stage, runs);
  // A paused factory runs nothing, whatever its last snapshot still lists.
  return factoryStatus === "paused" && state === "running" ? "sleeping" : state;
}

/** The one line under the title. `null`: nothing to say. */
export type CardLine =
  | { kind: "run"; run: RunSummary }
  | { kind: "review"; round: number | null; reviewers: number | null; seconds: number }
  | { kind: "review_queued" }
  | { kind: "ready"; position: number }
  | { kind: "waits_dependency"; titles: string[] }
  | { kind: "waits_lease"; path: string; holder: string | null }
  | { kind: "waits_slot" }
  | { kind: "waits_owner" }
  | { kind: "blocked"; reason: string | null }
  | { kind: "approved"; merge: boolean }
  | { kind: "awaiting" }
  | { kind: "fixing"; run: RunSummary; theirs?: boolean }
  /** `theirs`: another account's Owner asked, not you. */
  | { kind: "changes_asked"; theirs?: boolean };

function waitsLine(waits: WaitsOn): CardLine {
  switch (waits.kind) {
    case "ready":
      return { kind: "ready", position: waits.position };
    case "slot":
      return { kind: "waits_slot" };
    case "dependency":
      return { kind: "waits_dependency", titles: waits.tasks.map((x) => x.title) };
    case "lease":
      return { kind: "waits_lease", path: waits.resource, holder: waits.holder_task_title };
    case "owner":
      return { kind: "waits_owner" };
    case "blocked":
      return { kind: "blocked", reason: waits.reason };
  }
}

export function cardLine(
  task: TaskSummary,
  stage: TaskStage,
  runs: readonly RunSummary[],
  data: CardData,
  deliveryMode: DeliveryMode = "per_task_pr",
): CardLine | null {
  if (stage === "done") return null;
  if (task.blocked) return { kind: "blocked", reason: task.blocked_reason };
  const active = runs.filter(isActive);
  if (stage === "backlog") return data.waitsOn ? waitsLine(data.waitsOn) : null;

  if (stage === "awaiting_approval") {
    // A change request wins: a fix running for it is "fixing", never
    // "approved" at the same time.
    if (task.changes_requested) {
      const fix = active.find((r) => r.role_kind !== "review" && r.role_kind !== "merge_review");
      const theirs = task.changes_requested_by_someone_else;
      return fix ? { kind: "fixing", run: fix, theirs } : { kind: "changes_asked", theirs };
    }
    if (task.pending_approval_action_id != null) {
      return task.latest_review_verdict === "approve"
        ? { kind: "approved", merge: data.mergeAfterApproval && deliveryMode !== "integration_branch" }
        : { kind: "awaiting" };
    }
    return active[0] ? { kind: "run", run: active[0] } : null;
  }

  if (stage === "in_review") {
    const reviewing = active.filter((r) => r.role_kind === "review" || r.role_kind === "merge_review");
    if (reviewing.length > 0) {
      if (reviewing.every((r) => r.status === "queued")) return { kind: "review_queued" };
      const reviewers = reviewing.filter((r) => r.role_kind === "review").length;
      return {
        kind: "review",
        round: data.round?.round ?? null,
        reviewers: data.round?.reviewers ?? (reviewers > 0 ? reviewers : null),
        seconds: Math.max(...reviewing.map((r) => r.age_seconds)),
      };
    }
  }
  return active[0] ? { kind: "run", run: active[0] } : null;
}

/** What the suggested action does; `label` picks its words. */
export type CardAction =
  | { kind: "nudge"; label: "nudge"; runId: string }
  | { kind: "stop"; label: "stop"; runId: string }
  | { kind: "resume"; label: "resume"; runId: string }
  | { kind: "open_session"; label: "open_session" | "answer"; workspaceId: string; sessionId: string | null }
  | { kind: "open_task"; label: "answer" };

/**
 * The first suggested action the card can run. `nudge` is only ever in a
 * stall's actions when the run's session can take a steered message, so it
 * is never offered otherwise. Actions with no command behind them (reassign,
 * restart, wait for the lease, approve) are left to the lead and the
 * approval controls.
 */
export function pickAction(stall: StallInfo, question: CardData["question"] = null): CardAction | null {
  const d = stall.detail;
  for (const action of stall.actions as StallAction[]) {
    switch (action) {
      case "nudge":
        if (d.run_id) return { kind: "nudge", label: "nudge", runId: d.run_id };
        break;
      case "stop":
        if (d.run_id) return { kind: "stop", label: "stop", runId: d.run_id };
        break;
      case "resume":
        if (d.resume_run_id) return { kind: "resume", label: "resume", runId: d.resume_run_id };
        break;
      case "open_session":
        if (d.workspace_id) {
          return { kind: "open_session", label: "open_session", workspaceId: d.workspace_id, sessionId: d.session_id };
        }
        break;
      case "answer_owner_action":
        if (d.workspace_id) {
          return {
            kind: "open_session",
            label: "answer",
            workspaceId: d.workspace_id,
            sessionId: d.session_id ?? question?.sessionId ?? null,
          };
        }
        return { kind: "open_task", label: "answer" };
      default:
        break;
    }
  }
  return null;
}

export type NoRunReason = "failed" | "missing_report" | "timed_out" | "stopped" | "completed" | "gone" | "unknown";

/** The cause sentence of a stall; the card turns it into words. */
export type StallSentence =
  | { cause: "no_run"; reason: NoRunReason }
  | { cause: "run_silent"; seconds: number }
  | { cause: "waiting_on_lease"; path: string | null; holder: string | null }
  | { cause: "waiting_on_owner"; question: string | null };

export type ExceptionLine =
  | { kind: "stall"; sentence: StallSentence; action: CardAction | null }
  /** A question with no stall record (older data). */
  | { kind: "question"; summary: string; action: CardAction | null }
  /** `stalled` with no `stall` (older data): the bare word. */
  | { kind: "stalled_legacy" }
  /** The reviewers asked for changes and no fix run is active. */
  | { kind: "reviewers_changes" };

/**
 * The stall or question line under the title, or null. An approval wait gets
 * no line of its own: the approval links are its exception line.
 */
export function exceptionLine(
  task: TaskSummary,
  stage: TaskStage,
  data: CardData,
  titleOf: (taskId: string) => string | null,
  runs: readonly RunSummary[] = [],
): ExceptionLine | null {
  const found = stallOrQuestionLine(task, stage, data, titleOf, runs);
  if (found || stage === "done" || stage === "backlog") return found;
  // The owner's own change request has its line already (`changes_asked`, `fixing`).
  const fixing = runs.some((r) => isActive(r) && r.role_kind !== "review" && r.role_kind !== "merge_review");
  // A review running now is the re-review after a fix: the old verdict is being replaced.
  const reviewing = runs.some((r) => isActive(r) && (r.role_kind === "review" || r.role_kind === "merge_review"));
  return task.latest_review_verdict === "changes_requested" && !task.changes_requested && !fixing && !reviewing
    ? { kind: "reviewers_changes" }
    : null;
}

function stallOrQuestionLine(
  task: TaskSummary,
  stage: TaskStage,
  data: CardData,
  titleOf: (taskId: string) => string | null,
  runs: readonly RunSummary[],
): ExceptionLine | null {
  if (stage === "done") return null;
  const stall = task.stall;
  if (!stall) {
    if (data.question) {
      const run = runs.find((r) => r.id === data.question?.runId && r.workspace_id);
      const action: CardAction = run?.workspace_id
        ? { kind: "open_session", label: "answer", workspaceId: run.workspace_id, sessionId: run.chat_session_id }
        : { kind: "open_task", label: "answer" };
      return { kind: "question", summary: data.question.summary, action };
    }
    return task.stalled ? { kind: "stalled_legacy" } : null;
  }
  const d = stall.detail;
  switch (stall.cause) {
    case "waiting_on_owner":
      if (d.approval) return null;
      return {
        kind: "stall",
        sentence: { cause: "waiting_on_owner", question: data.question?.summary ?? null },
        action: pickAction(stall, data.question),
      };
    case "run_silent":
      return {
        kind: "stall",
        sentence: { cause: "run_silent", seconds: d.silent_seconds ?? stall.seconds },
        action: pickAction(stall),
      };
    case "waiting_on_lease":
      return {
        kind: "stall",
        sentence: {
          cause: "waiting_on_lease",
          path: d.lease_resource,
          holder: (d.holder_task_id && titleOf(d.holder_task_id)) || null,
        },
        action: pickAction(stall),
      };
    case "no_run":
      return {
        kind: "stall",
        sentence: { cause: "no_run", reason: d.workspace_gone ? "gone" : (d.last_run_end ?? "unknown") },
        action: pickAction(stall),
      };
  }
}

/** Whether the card shows Approve / Request changes. */
export function showsApproval(task: TaskSummary): boolean {
  return task.pending_approval_action_id != null || !!task.changes_requested;
}

/** "Claude Code sonnet": the backend's label and the model, space-separated. */
export function agentModel(
  run: Pick<RunSummary, "backend_id" | "model">,
  backends: readonly { id: string; label: string }[],
  fallback: string,
): string {
  const backend = run.backend_id ? (backends.find((b) => b.id === run.backend_id)?.label ?? run.backend_id) : null;
  const parts = [backend, run.model].filter((p): p is string => !!p);
  return parts.length > 0 ? parts.join(" ") : fallback;
}

/** Runs in a column: unsettled runs whose task is in it. */
export function columnWorkers(taskIds: readonly string[], runs: readonly RunSummary[]): number {
  const ids = new Set(taskIds);
  return runs.filter((r) => r.task_id !== null && ids.has(r.task_id) && isActive(r)).length;
}
