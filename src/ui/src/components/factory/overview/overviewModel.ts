// Pure view-models for the factory Overview tab. The backend gives kinds and
// numbers (`FactoryOverview`, `StallInfo`); this file turns them into
// translation keys plus parameters. Nothing here formats a word.
import type {
  AcceptanceProgress,
  DecisionItem,
  DeliveryMode,
  FactoryOverview,
  FactoryStatusSnapshot,
  FactoryTask,
  Lane,
  LastRunEnd,
  LeadState,
  NeedItem,
  NextItem,
  StallAction,
  StallInfo,
  TaskSummary,
  WaitsOn,
} from "../../../types/factory";
import type { FactoryAgentState } from "../shared/runAgentState";
import { runAgentState } from "../shared/runAgentState";

/** A translation key under the `factoryOverview` namespace and its parameters. */
export interface Msg {
  key: string;
  params?: Record<string, string | number>;
  /** Plural count, when the key has `_one` / `_other` forms. */
  count?: number;
}

/** Durations the view formats itself, so the model stays free of `t`. */
export interface Dur {
  seconds: number;
}

// ---------------------------------------------------------------------------
// The status sentence ("pulse")
// ---------------------------------------------------------------------------

export interface Pulse {
  state: FactoryAgentState;
  title: Msg;
  /**
   * The supporting sentence comes from `shared/health.ts` (the same wording
   * the all-factories view uses), unless `line` is false.
   */
  line: boolean;
  /** Clauses added after it: only what that sentence does not say. */
  extras: PulsePart[];
}

export interface PulsePart extends Msg {
  /** Params that are durations in seconds, formatted by the view. */
  durations?: Record<string, number>;
}

const dur = (name: string, seconds: number): Record<string, number> => ({ [name]: seconds });

/**
 * A title per kind and the clauses the shared health sentence lacks. Numbers
 * come only from the payload; a clause whose number is null is left out.
 */
export function pulseFor(o: Pick<FactoryOverview, "health" | "pace" | "status" | "workers_busy">): Pulse {
  const { health, pace } = o;
  const d = health.detail;
  const eta = pace.eta_seconds;
  const etaClause: PulsePart[] = eta != null ? [{ key: "health.eta_clause", durations: dur("eta", eta) }] : [];
  switch (health.kind) {
    case "done": {
      const ended = o.status === "completed" || o.status === "archived";
      return {
        state: "done",
        title: { key: ended ? "health.ended_title" : "health.done_title" },
        line: !ended,
        extras: ended ? [{ key: "health.ended_sub" }] : [],
      };
    }
    case "never_started":
      return { state: "sleeping", title: { key: "health.never_started_title" }, line: true, extras: [] };
    case "waiting_on_you": {
      const extras: PulsePart[] = [];
      if (d.blocks_tasks != null && d.blocks_tasks > 0) {
        extras.push({ key: "health.waiting_blocks", count: d.blocks_tasks });
      }
      return {
        state: "needs-you",
        title: { key: o.workers_busy > 0 ? "health.waiting_title_moving" : "health.waiting_title_idle" },
        line: true,
        extras: [...extras, ...etaClause],
      };
    }
    case "budget":
      return { state: "stopped", title: { key: "health.budget_title" }, line: true, extras: [] };
    case "stalled":
      return { state: "stopped", title: { key: "health.stalled_title" }, line: true, extras: [] };
    case "capacity":
      return { state: "running", title: { key: "health.capacity_title" }, line: true, extras: etaClause };
    case "paused":
      return { state: "sleeping", title: { key: "health.paused_title" }, line: true, extras: [] };
    case "on_track":
      return {
        state: o.workers_busy > 0 ? "running" : "idle",
        title: { key: "health.on_track_title" },
        line: true,
        extras: [],
      };
  }
}

// ---------------------------------------------------------------------------
// Tiles
// ---------------------------------------------------------------------------

/** Tasks queued for a worker slot: the ones whose single reason is a slot (as health counts them). */
export function queuedForSlot(upNext: readonly NextItem[]): number {
  return upNext.filter((n) => n.waits_on.kind === "slot").length;
}

export interface TileLine {
  msg: Msg;
  /** `warn` only for a projection over the budget. */
  tone: "muted" | "warn";
  /** RFC 3339 for a clock param, or seconds for durations, formatted by the view. */
  clock?: { name: string; iso: string };
  durations?: Record<string, number>;
  money?: Record<string, number>;
}

export interface Tiles {
  workers: { busy: number; max: number; line: TileLine };
  done: { done: number; total: number; line: TileLine | null; perDay: number[] | null };
  spend: { spent: number; priced: boolean; line: TileLine | null };
  waiting: { count: number; line: TileLine; oldestSeconds: number | null };
}

/** The waiting-on-you items: the budget's own action is not one (health does not count it). */
export function waitingItems(needs: readonly NeedItem[]): NeedItem[] {
  return needs.filter((n) => !n.budget_reached);
}

export function tilesFor(o: FactoryOverview): Tiles {
  // Workers: implement and fix runs against max_workers, never lanes.
  const queued = queuedForSlot(o.up_next);
  let workersLine: TileLine;
  if (o.full_since != null) {
    workersLine = {
      msg: queued > 0 ? { key: "tiles.workers_full_queued", count: queued } : { key: "tiles.workers_full" },
      tone: "muted",
      clock: { name: "time", iso: o.full_since },
    };
  } else {
    const free = Math.max(0, o.capacity_left);
    workersLine = { msg: { key: "tiles.workers_free", count: free }, tone: "muted" };
  }

  // Done
  const doneLine: TileLine | null =
    o.total > 0
      ? {
          msg: {
            key:
              o.pace.median_to_ready_seconds != null ? "tiles.done_today_median" : "tiles.done_today",
            count: o.pace.done_today,
          },
          tone: "muted",
          durations:
            o.pace.median_to_ready_seconds != null ? dur("median", o.pace.median_to_ready_seconds) : undefined,
        }
      : null;
  const perDay = o.pace.done_per_day.some((n) => n > 0) ? o.pace.done_per_day : null;

  // Spend
  const s = o.spend;
  let spendLine: TileLine | null = null;
  if (s.projected_usd != null && s.budget_usd != null && s.over_budget) {
    spendLine = {
      msg: { key: "tiles.spend_over" },
      tone: "warn",
      money: { projected: s.projected_usd, budget: s.budget_usd },
    };
  } else if (s.projected_usd != null) {
    spendLine = { msg: { key: "tiles.spend_pace" }, tone: "muted", money: { projected: s.projected_usd } };
  } else if (s.budget_usd != null) {
    spendLine = { msg: { key: "tiles.spend_budget" }, tone: "muted", money: { budget: s.budget_usd } };
  }

  // Waiting on you. "Blocks n" comes from the health's union of tasks only.
  const items = waitingItems(o.needs_you);
  const oldest = items.length > 0 ? Math.max(...items.map((n) => n.waiting_seconds)) : null;
  const blocks = o.health.kind === "waiting_on_you" ? o.health.detail.blocks_tasks : null;
  let waitingLine: TileLine;
  if (items.length === 0 || oldest == null) {
    waitingLine = { msg: { key: "tiles.waiting_none" }, tone: "muted" };
  } else if (blocks != null && blocks > 0) {
    waitingLine = {
      msg: { key: "tiles.waiting_oldest_blocks", count: blocks },
      tone: "muted",
      durations: dur("oldest", oldest),
    };
  } else {
    waitingLine = { msg: { key: "tiles.waiting_oldest" }, tone: "muted", durations: dur("oldest", oldest) };
  }

  return {
    workers: { busy: o.workers_busy, max: o.max_workers, line: workersLine },
    done: { done: o.done, total: o.total, line: doneLine, perDay },
    spend: { spent: s.spent_usd, priced: s.spent_usd > 0, line: spendLine },
    waiting: { count: items.length, line: waitingLine, oldestSeconds: oldest },
  };
}

/** Cumulative spend over the insights' hourly points; null under two points. */
export function spendSeries(points: readonly { hour: string; cost: number }[]): number[] | null {
  const sorted = [...points].sort((a, b) => Date.parse(a.hour) - Date.parse(b.hour));
  if (sorted.length < 2) return null;
  let total = 0;
  const out = sorted.map((p) => (total += p.cost));
  return out[out.length - 1] > 0 ? out : null;
}

// ---------------------------------------------------------------------------
// Header
// ---------------------------------------------------------------------------

export type LeadLineKey =
  | "working"
  | "waiting_for_run"
  | "idle"
  | "held"
  | "budget_held"
  | "stopped"
  | "not_started"
  | "paused"
  | "ended"
  | "silent";

/**
 * What the header says about the lead. The overview knows whether the lead is
 * mid-turn; the snapshot alone knows held, budget-held and silent. Without
 * the overview, "working" and "waiting" cannot be told apart, so nothing is
 * said for them.
 */
export function leadLine(
  snapshot: FactoryStatusSnapshot,
  overviewLead: LeadState | "idle" | null,
): LeadLineKey | null {
  if (snapshot.never_started) return "not_started";
  if (snapshot.status === "paused") return "paused";
  if (snapshot.status === "completed" || snapshot.status === "archived") return "ended";
  if (snapshot.status !== "active") return "stopped";
  if (snapshot.lead_wakes_held) return "held";
  if (snapshot.budget_wakes_held) return "budget_held";
  if (snapshot.lead_stall) return "silent";
  return overviewLead;
}

/**
 * The lead's state as the owner should read it. The backend says
 * `waiting_for_run` whenever the lead is not mid-turn; with no worker busy and
 * nothing queued for a slot there is no run to wait for, so say "idle".
 */
export function overviewLeadState(o: FactoryOverview): LeadState | "idle" {
  const state = o.lead.state;
  if (state !== "waiting_for_run") return state;
  const queued = o.up_next.some((n) => n.waits_on.kind === "slot");
  return o.workers_busy === 0 && o.lanes_busy === 0 && !queued ? "idle" : state;
}

/**
 * Lead decisions for the Overview panel, newest first. Prefers the full
 * `overview.decisions` list; falls back to the compact `snapshot.recent_decisions`
 * (sorted newest-first) for older backends that omit `overview.decisions`.
 */
export function leadDecisions(
  overview: Pick<FactoryOverview, "decisions">,
  snapshot: Pick<FactoryStatusSnapshot, "recent_decisions"> | undefined,
): DecisionItem[] {
  if (overview.decisions && overview.decisions.length > 0) {
    return overview.decisions;
  }
  const fallback = snapshot?.recent_decisions ?? [];
  if (fallback.length === 0) return [];
  return [...fallback]
    .sort((a, b) => (b.seq ?? b.event_id) - (a.seq ?? a.event_id))
    .map((d) => ({
      event_id: d.event_id,
      seq: d.seq,
      task_id: d.task_id,
      text: d.summary,
      reason: null,
      created_at: d.created_at,
    }));
}

export function leadAgentGlyph(state: LeadLineKey | null): FactoryAgentState {
  switch (state) {
    case "working":
      return "running";
    case "waiting_for_run":
    case "held":
    case "budget_held":
      return "sleeping";
    case "silent":
      return "stopped";
    case "stopped":
      return "stopped";
    case "not_started":
    case "idle":
      return "idle";
    case "paused":
      return "sleeping";
    case "ended":
      return "done";
    case null:
      return "idle";
  }
}

// ---------------------------------------------------------------------------
// Time
// ---------------------------------------------------------------------------

/** Seconds elapsed since the data was read, so a figure keeps ticking between reads. */
export function tick(seconds: number, fetchedAt: number, now: number): number {
  return Math.max(0, seconds + Math.max(0, Math.round((now - fetchedAt) / 1000)));
}

// ---------------------------------------------------------------------------
// Stalls
// ---------------------------------------------------------------------------

export interface StallView {
  cause: StallInfo["cause"];
  msg: Msg;
  durations: Record<string, number>;
  /** Task titles to name in the sentence. */
  texts: Record<string, string>;
  /** In the order the backend gave; the first is the suggestion. */
  actions: StallAction[];
}

const RUN_END_KEYS: Record<LastRunEnd, string> = {
  completed: "stall.no_run_completed",
  failed: "stall.no_run_failed",
  missing_report: "stall.no_run_missing_report",
  timed_out: "stall.no_run_timed_out",
  stopped: "stall.no_run_stopped",
};

/** The amber line for a stall: one sentence per cause. */
export function stallView(stall: StallInfo, titleOf: (taskId: string) => string | null): StallView {
  const d = stall.detail;
  const durations: Record<string, number> = {};
  const texts: Record<string, string> = {};
  let msg: Msg;
  switch (stall.cause) {
    case "run_silent": {
      const silent = d.silent_seconds ?? stall.seconds;
      durations.silent = silent;
      if (d.deadline_in_seconds == null) {
        msg = { key: "stall.silent" };
      } else if (d.deadline_in_seconds >= 0) {
        durations.timeout = d.deadline_in_seconds;
        msg = { key: "stall.silent_timeout" };
      } else {
        durations.over = -d.deadline_in_seconds;
        msg = { key: "stall.silent_overdue" };
      }
      break;
    }
    case "no_run":
      msg = {
        key: d.workspace_gone ? "stall.no_run_workspace_gone" : d.last_run_end ? RUN_END_KEYS[d.last_run_end] : "stall.no_run",
      };
      durations.since = stall.seconds;
      break;
    case "waiting_on_lease": {
      const holder = d.holder_task_id ? titleOf(d.holder_task_id) : null;
      texts.resource = d.lease_resource ?? "";
      if (holder) texts.holder = holder;
      msg = {
        key: d.lease_resource
          ? holder
            ? "stall.lease_file_held"
            : "stall.lease_file"
          : holder
            ? "stall.lease_held"
            : "stall.lease",
      };
      durations.since = stall.seconds;
      break;
    }
    case "waiting_on_owner":
      msg = { key: d.approval ? "stall.owner_approval" : "stall.owner_action" };
      durations.since = stall.seconds;
      break;
  }
  return { cause: stall.cause, msg, durations, texts, actions: stall.actions };
}

/** The run a stall's `nudge` and `stop` act on. */
export function stallRunId(stall: StallInfo, fallback: string | null): string | null {
  return stall.detail.run_id ?? fallback;
}

/** Tasks stalled with no run, from the snapshot (a task with no run has no lane). */
export function notRunning(
  snapshot: FactoryStatusSnapshot | undefined,
  laneTaskIds: ReadonlySet<string>,
): { task: TaskSummary; stall: StallInfo }[] {
  const out: { task: TaskSummary; stall: StallInfo }[] = [];
  for (const column of snapshot?.stages ?? []) {
    for (const task of column.tasks) {
      if (task.stall?.cause === "no_run" && !laneTaskIds.has(task.id)) out.push({ task, stall: task.stall });
    }
  }
  return out;
}

// ---------------------------------------------------------------------------
// Lanes
// ---------------------------------------------------------------------------

export interface LaneView {
  slot: number;
  free: boolean;
  state: FactoryAgentState;
  runId: string;
  taskId: string | null;
  title: string;
  roleLabel: string;
  reviewRound: number | null;
  /** "Backend · model"; null when neither is recorded. */
  agentParts: { backend: string | null; model: string | null };
  chatSessionId: string | null;
  workspaceId: string | null;
  ageSeconds: number;
  acceptance: AcceptanceProgress | null;
  cost: number | null;
  /** needs_attention: the question the worker asked, when one was found. */
  asked: { text: string | null } | null;
  stall: StallInfo | null;
}

/** One row per slot; a free slot has `free: true` and nothing else to show. */
export function laneView(
  lane: Lane,
  needs: readonly NeedItem[],
  titleOf: (taskId: string) => string | null,
): LaneView {
  const run = lane.run;
  if (!run) {
    return {
      slot: lane.slot,
      free: true,
      state: "idle",
      runId: "",
      taskId: null,
      title: "",
      roleLabel: "",
      reviewRound: null,
      agentParts: { backend: null, model: null },
      chatSessionId: null,
      workspaceId: null,
      ageSeconds: 0,
      acceptance: null,
      cost: null,
      asked: null,
      stall: null,
    };
  }
  const state = runAgentState(run);
  let asked: LaneView["asked"] = null;
  if (run.status === "needs_attention") {
    const q = needs.find((n) => n.run_id != null && (n.run_id === run.run_id || run.run_ids.includes(n.run_id)));
    asked = { text: q?.summary ?? null };
  }
  const title = run.task_title ?? (run.task_id ? titleOf(run.task_id) : null) ?? run.role_label;
  return {
    slot: lane.slot,
    free: false,
    state,
    runId: run.run_id,
    taskId: run.task_id,
    title,
    roleLabel: run.role_label,
    reviewRound: run.review_round,
    agentParts: { backend: run.backend_id, model: run.model },
    chatSessionId: run.chat_session_id,
    workspaceId: run.workspace_id,
    ageSeconds: run.age_seconds,
    acceptance: run.acceptance.total > 0 ? run.acceptance : null,
    // A run with no priced turn has cost 0: show nothing, not $0.
    cost: run.cost_usd > 0 ? run.cost_usd : null,
    asked,
    // A run that asked a question shows that line, not the owner wait as a stall.
    stall: asked && run.stall?.cause === "waiting_on_owner" ? null : run.stall,
  };
}

// ---------------------------------------------------------------------------
// Up next
// ---------------------------------------------------------------------------

export interface WaitsView {
  msg: Msg;
  texts: Record<string, string>;
  /** The reason is a state of the factory ("blocked") rather than a wait. */
  blocked: boolean;
}

export function waitsView(waits: WaitsOn, capacityLeft: number): WaitsView {
  switch (waits.kind) {
    case "ready":
      return {
        msg: { key: capacityLeft > 0 ? "next.ready_next" : "next.ready_slot" },
        texts: {},
        blocked: false,
      };
    case "slot":
      return { msg: { key: "next.slot" }, texts: {}, blocked: false };
    case "dependency":
      return {
        msg: { key: "next.dependency", count: waits.tasks.length },
        texts: { tasks: waits.tasks.map((t) => t.title).join(", ") },
        blocked: false,
      };
    case "lease": {
      const holder = waits.holder_task_title;
      return {
        msg: { key: holder ? "next.lease_held" : "next.lease" },
        texts: { resource: waits.resource, ...(holder ? { holder } : {}) },
        blocked: false,
      };
    }
    case "owner":
      return { msg: { key: "next.owner" }, texts: {}, blocked: false };
    case "blocked":
      return { msg: { key: "next.blocked" }, texts: { reason: waits.reason }, blocked: true };
  }
}

export function nextGlyph(item: NextItem): FactoryAgentState {
  return item.waits_on.kind === "blocked" ? "stopped" : "idle";
}

// ---------------------------------------------------------------------------
// Needs you
// ---------------------------------------------------------------------------

export type NeedView =
  | "approval"
  | "question"
  | "action"
  /** A kind this build does not know (a later release's); shown as a summary with "Open task". */
  | "other";

export function needView(item: NeedItem): NeedView {
  const kind: string = item.kind;
  return kind === "approval" || kind === "question" || kind === "action" ? kind : "other";
}

/** Whether the factory's permissions let an approval also merge (the label says so only then). */
export function approveKey(
  item: Pick<NeedItem, "merge_after_approval">,
  deliveryMode: DeliveryMode = "per_task_pr",
): string {
  return item.merge_after_approval && deliveryMode !== "integration_branch"
    ? "needs.approve_merge"
    : "needs.approve";
}

/** Task title for an item, falling back through the store's tasks. */
export function needTitle(item: NeedItem, tasks: readonly FactoryTask[]): string | null {
  return item.task_title ?? tasks.find((t) => t.id === item.task_id)?.title ?? null;
}

/** Stable key for a need row, used both by React and to keep an open detail dialog synced across refreshes. */
export function needItemKey(
  item: Pick<NeedItem, "kind" | "event_id" | "run_id" | "task_id" | "since">,
  index: number,
): string {
  if (item.event_id !== null) return `event:${item.event_id}`;
  if (item.run_id !== null) return `run:${item.run_id}`;
  return `${item.kind}:${item.task_id ?? "none"}:${item.since}:${index}`;
}

/** Full text of a need, falling back to the one-line summary for older backends. */
export function needFullText(item: Pick<NeedItem, "summary" | "body">): string {
  const body = item.body?.trim();
  return body || item.summary;
}

/** True when the full body carries more text than the one-line summary (truncated or multi-line). */
export function needHasMore(item: Pick<NeedItem, "summary" | "body">): boolean {
  const body = item.body?.trim();
  return Boolean(body && body !== item.summary.trim());
}

/** Tasks waiting on something outside the factory: how many, and the first reason. */
export function blockedOutside(upNext: readonly NextItem[]): { count: number; reason: string } | null {
  const blocked = upNext.flatMap((n) => (n.waits_on.kind === "blocked" ? [n.waits_on.reason] : []));
  return blocked.length > 0 ? { count: blocked.length, reason: blocked[0] } : null;
}
