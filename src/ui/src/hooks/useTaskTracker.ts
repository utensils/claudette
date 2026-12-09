import i18n from "../i18n";
import { EMPTY_RUNS, subagentSessionKey, type SubagentRun } from "../types/subagent";
import { isLiveSubagentStatus, mergeSubagentTaskRuns, type AgentDetails } from "./mergeSubagentTaskRuns";
import { useMemo } from "react";
import { useAppStore } from "../stores/useAppStore";
import type { ToolActivity, CompletedTurn } from "../stores/useAppStore";

export type TaskStatus =
  | "pending"
  | "in_progress"
  | "completed"
  | "blocked"
  | "cancelled";

export interface TrackedTask {
  id: string;
  description: string;
  status: TaskStatus;
  priority?: "high" | "medium" | "low";
  source: "task" | "todo" | "plan";
}

export interface TaskTrackerResult {
  tasks: TrackedTask[];
  completedCount: number;
  totalCount: number;
  explanation?: string;
}

export interface TaskRun extends TaskTrackerResult {
  agent?: AgentDetails;
  id: string;
  sequence: number;
  startedAt?: string;
  updatedAt?: string;
  turnId?: string;
  /// Optional display label. Set by the subagent-archive path so the
  /// history section can render the agent's description (e.g.
  /// "Agent A: build pagination") instead of the generic "Run N".
  /// Absent for TodoWrite-replacement and main-agent delete-burst runs.
  label?: string;
  /// Optional full hover text when `label` was truncated upstream.
  /// Used by the right-sidebar History row's `title=` so a long
  /// subagent prompt remains readable on hover.
  tooltip?: string;
}

export interface TaskTrackerWithHistory {
  current: TaskTrackerResult;
  history: TaskRun[];
  /// Per-subagent task buckets. Each Agent tool activity that ran any
  /// Task* / TodoWrite calls inside its `agentToolCalls` array becomes
  /// one entry here, keyed on the parent's `toolUseId` and labelled
  /// with `agentDescription`. Subagent task IDs share the main-agent's
  /// "Task #N" numbering space upstream, so the right-sidebar renders
  /// them in separate sections to avoid collision.
  subagents: SubagentTaskRun[];
}

export interface SubagentTaskRun extends TaskTrackerResult {
  agent?: AgentDetails;
  /// Stable key for React — sourced from the parent Agent activity's
  /// `toolUseId`. Same `toolUseId` across renders → same key.
  id: string;
  /// Display label for the right-sidebar section header. Falls back
  /// to a non-empty placeholder when the parent activity has no
  /// `agentDescription`, so the section can never render blank.
  /// Truncated to ~80 chars and single-line so a multi-line spawn
  /// prompt can't blow up the layout.
  label: string;
  /// Full, unredacted single-line collapse of the parent activity's
  /// `agentDescription`. Used as the section's `title=` hover so the
  /// user can read the whole thing without bloating the row. Falls
  /// back to `label` when no description was provided.
  tooltip?: string;
  /// Latest `agentStatus` from the parent activity (running /
  /// completed / failed). UI can use this to dim completed sections.
  status?: string;
}

export interface TaskActivityTurn {
  id: string;
  activities: ToolActivity[];
}

const EMPTY_ACTIVITIES: ToolActivity[] = [];
const EMPTY_TURNS: CompletedTurn[] = [];
const EMPTY_RESULT: TaskTrackerResult = {
  tasks: [],
  completedCount: 0,
  totalCount: 0,
};
const EMPTY_SUBAGENTS: SubagentTaskRun[] = [];

const EMPTY_WITH_HISTORY: TaskTrackerWithHistory = {
  current: EMPTY_RESULT,
  history: [],
  subagents: EMPTY_SUBAGENTS,
};

/** Normalise status strings from Claude's TaskCreate/TaskUpdate/TodoWrite inputs. */
function normalizeStatus(raw: string | undefined): TaskStatus {
  if (!raw) return "pending";
  const s = raw
    .replace(/([a-z])([A-Z])/g, "$1_$2")
    .toLowerCase()
    .replace(/[\s_-]+/g, "_");
  if (s === "completed" || s === "done") return "completed";
  if (s === "in_progress" || s === "started" || s === "running")
    return "in_progress";
  if (s === "blocked") return "blocked";
  if (
    s === "cancelled" ||
    s === "canceled" ||
    s === "stopped" ||
    s === "deleted"
  )
    return "cancelled";
  return "pending";
}

/** Extract the task id from a TaskUpdate / TaskStop / TaskGet input payload.
 *  Claude Code's own tools are inconsistent: `TaskUpdate`/`TaskGet` use
 *  `taskId`, `TaskStop`/`TaskOutput` use `task_id` (with `shell_id` as a
 *  deprecated alias). Accept that documented surface only — `id` is a
 *  generic JSON key (record id, row id, UUID) and tolerating it here
 *  invites silent mis-binds if any future tool ever lands a TaskUpdate
 *  shape with `id` meaning something else. */
function extractInputTaskId(input: Record<string, unknown>): string {
  const raw = input.taskId ?? input.task_id ?? input.shell_id;
  return raw != null ? String(raw) : "";
}

/** Pick the display label for a TaskCreate. Claude Code emits both
 *  `subject` (brief title) and `description` (longer body); prefer the
 *  brief title so the right-sidebar list stays readable. */
function extractTaskDescription(input: Record<string, unknown>): string {
  const subject = input.subject;
  if (typeof subject === "string" && subject.trim().length > 0) return subject;
  const description = input.description;
  if (typeof description === "string") return description;
  return "";
}

/** Try to extract a numeric task ID from a TaskCreate result string. */
export function extractTaskId(resultText: string): string | null {
  if (!resultText) return null;
  try {
    const parsed = JSON.parse(resultText);
    if (parsed?.task_id != null) return String(parsed.task_id);
    if (parsed?.id != null) return String(parsed.id);
  } catch {
    // Not JSON — try regex
  }
  // Match patterns like "Created task 3", "task #3", "Task ID: 3"
  const match = resultText.match(/(?:task\s*#?\s*|id[:\s]+)(\d+)/i);
  return match ? match[1] : null;
}

/** Scan a list of tool activities and update the task/todo maps. */
export function processActivities(
  activities: ToolActivity[],
  taskMap: Map<string, TrackedTask>,
  todoMap: Map<string, TrackedTask>,
  nextSyntheticId: { value: number },
  planMap?: Map<string, TrackedTask>,
  planMeta?: { explanation?: string },
) {
  for (const act of activities) {
    if (
      act.toolName !== "TaskCreate" &&
      act.toolName !== "TaskUpdate" &&
      act.toolName !== "TaskStop" &&
      act.toolName !== "TodoWrite" &&
      act.toolName !== "update_plan" &&
      act.toolName !== "update_steps"
    ) {
      continue;
    }

    let input: Record<string, unknown>;
    try {
      input = JSON.parse(act.inputJson);
    } catch {
      continue;
    }

    switch (act.toolName) {
      case "TaskCreate": {
        const id =
          extractTaskId(act.resultText) ?? `_t${nextSyntheticId.value++}`;
        taskMap.set(id, {
          id,
          description: extractTaskDescription(input),
          status: normalizeStatus(input.status as string | undefined),
          priority: normalizePriority(input.priority as string | undefined),
          source: "task",
        });
        break;
      }
      case "TaskUpdate": {
        const id = extractInputTaskId(input);
        // `status: "deleted"` means the agent deleted the task server-side;
        // drop it from the map rather than rendering it as cancelled.
        const rawStatus =
          typeof input.status === "string" ? input.status : undefined;
        if (rawStatus && rawStatus.toLowerCase() === "deleted") {
          if (id) taskMap.delete(id);
          break;
        }
        const existing = taskMap.get(id);
        if (existing) {
          if (rawStatus) existing.status = normalizeStatus(rawStatus);
          // TaskUpdate.description is the long body, not the title.
          // The display label was set from TaskCreate.subject and must
          // stay sticky — otherwise the sidebar entry silently swaps
          // from "Implement feature X" to a multi-paragraph essay.
          // Only honour an explicit `subject` (not currently in the
          // upstream TaskUpdate schema, but defensive against drift).
          if (typeof input.subject === "string" && input.subject.trim())
            existing.description = input.subject;
          if (input.priority)
            existing.priority = normalizePriority(input.priority as string);
        } else if (id) {
          // Orphaned update (TaskCreate result not yet available) — create a stub
          taskMap.set(id, {
            id,
            description:
              extractTaskDescription(input) ||
              i18n.t("modals:task_default_description", { id }),
            status: normalizeStatus(rawStatus),
            priority: normalizePriority(input.priority as string | undefined),
            source: "task",
          });
        }
        break;
      }
      case "TaskStop": {
        const id = extractInputTaskId(input);
        const existing = taskMap.get(id);
        if (existing) {
          existing.status = "cancelled";
        }
        break;
      }
      case "TodoWrite": {
        const todos = input.todos;
        if (!Array.isArray(todos)) break;
        todoMap.clear();
        for (const task of parseTodoTasks(todos, nextSyntheticId)) {
          todoMap.set(task.id, task);
        }
        break;
      }
      case "update_steps": {
        const steps = input.steps;
        if (!Array.isArray(steps)) break;
        todoMap.clear();
        for (const task of parseStepsTasks(steps, nextSyntheticId)) {
          todoMap.set(task.id, task);
        }
        break;
      }
      case "update_plan": {
        if (!planMap) break;
        const plan = input.plan;
        if (!Array.isArray(plan)) break;
        planMap.clear();
        for (const task of parsePlanTasks(plan, nextSyntheticId)) {
          planMap.set(task.id, task);
        }
        if (planMeta) {
          planMeta.explanation =
            typeof input.explanation === "string" && input.explanation.trim()
              ? input.explanation.trim()
              : undefined;
        }
        break;
      }
    }
  }
}

function parseTodoTasks(
  todos: unknown[],
  nextSyntheticId: { value: number },
): TrackedTask[] {
  const tasks: TrackedTask[] = [];
  for (const item of todos) {
    if (!item || typeof item !== "object") continue;
    const raw = item as Record<string, unknown>;
    const id = String(raw.id ?? `_d${nextSyntheticId.value++}`);
    tasks.push({
      id,
      description: String(raw.content ?? ""),
      status: normalizeStatus(raw.status as string | undefined),
      priority: normalizePriority(raw.priority as string | undefined),
      source: "todo",
    });
  }
  return tasks;
}

function parseStepsTasks(
  steps: unknown[],
  nextSyntheticId: { value: number },
): TrackedTask[] {
  const tasks: TrackedTask[] = [];
  for (const item of steps) {
    if (!item || typeof item !== "object") continue;
    const raw = item as Record<string, unknown>;
    const title = String(raw.title ?? raw.content ?? "");
    if (!title.trim()) continue;
    const rawStatus = raw.status as string | undefined;
    const mappedStatus =
      rawStatus === "skipped" || rawStatus === "failed" ? "cancelled" : rawStatus;
    tasks.push({
      id: `_s${nextSyntheticId.value++}`,
      description: title,
      status: normalizeStatus(mappedStatus),
      source: "todo",
    });
  }
  return tasks;
}

function parsePlanTasks(
  plan: unknown[],
  nextSyntheticId: { value: number },
): TrackedTask[] {
  const tasks: TrackedTask[] = [];
  let hasInProgress = false;
  for (const item of plan) {
    if (!item || typeof item !== "object") continue;
    const raw = item as Record<string, unknown>;
    const description = String(raw.step ?? "");
    const id = `_p${nextSyntheticId.value++}`;
    let status = normalizeStatus(raw.status as string | undefined);
    if (status === "in_progress") {
      if (hasInProgress) status = "pending";
      else hasInProgress = true;
    }
    tasks.push({
      id,
      description,
      status,
      source: "plan",
    });
  }
  return tasks;
}

function normalizePriority(
  raw: string | undefined,
): "high" | "medium" | "low" | undefined {
  if (!raw) return undefined;
  const s = raw.toLowerCase();
  if (s === "high" || s === "h") return "high";
  if (s === "low" || s === "l") return "low";
  if (s === "medium" || s === "m" || s === "med") return "medium";
  return undefined;
}

function taskResult(
  tasks: TrackedTask[],
  explanation?: string,
): TaskTrackerResult {
  if (tasks.length === 0) return EMPTY_RESULT;
  return {
    tasks,
    completedCount: tasks.filter((t) => t.status === "completed").length,
    totalCount: tasks.length,
    explanation,
  };
}

interface SnapshotRunDraft {
  id: string;
  sequence: number;
  tasks: TrackedTask[];
  explanation?: string;
  startedAt?: string;
  updatedAt?: string;
  turnId?: string;
}

function normalizeTaskContent(value: string): string {
  return value.trim().toLowerCase().replace(/\s+/g, " ");
}

function taskContentSet(tasks: TrackedTask[]): Set<string> {
  return new Set(
    tasks.map((task) => normalizeTaskContent(task.description)).filter(Boolean),
  );
}

function isReplacedTodoRun(
  previous: TrackedTask[],
  next: TrackedTask[],
): boolean {
  if (previous.length === 0 || next.length === 0) return false;

  const previousSet = taskContentSet(previous);
  const nextSet = taskContentSet(next);
  if (previousSet.size === 0 || nextSet.size === 0) return false;

  let intersection = 0;
  for (const item of previousSet) {
    if (nextSet.has(item)) intersection++;
  }

  if (Math.min(previousSet.size, nextSet.size) <= 1) {
    return intersection === 0;
  }

  const union = new Set([...previousSet, ...nextSet]).size;
  return union > 0 && intersection / union < 0.25;
}

function finalizeSnapshotRun(run: SnapshotRunDraft): TaskRun {
  const result = taskResult(run.tasks, run.explanation);
  return {
    ...result,
    id: run.id,
    sequence: run.sequence,
    startedAt: run.startedAt,
    updatedAt: run.updatedAt,
    turnId: run.turnId,
  };
}

/** Build a single subagent task bucket from the parent Agent activity.
 *  Returns `null` when the activity has no task-related nested calls.
 *
 *  Subagent calls land in `activity.agentToolCalls`, not at the top
 *  level. The shape differs from top-level activities in two ways
 *  (verified against live dev-app data):
 *    1. `input` is already a parsed object — no JSON.parse needed.
 *    2. `TaskCreate` response is the parsed `{ task: { id, subject } }`
 *       struct stored in `call.response`, not a textual
 *       `"Task #N created..."` string in `resultText`.
 *
 *  Mirrors the per-tool semantics from `processActivities` /
 *  `deriveTaskStateFromEntries` so subagent task lists behave the
 *  same as the main agent's — status flips, deletions, todo writes,
 *  and orphaned-update stubs all work identically.
 */
function deriveSubagentRunFromActivity(
  activity: ToolActivity,
  syntheticIdSeed: { value: number },
): SubagentTaskRun {
  const calls = activity.agentToolCalls ?? [];

  const taskMap = new Map<string, TrackedTask>();
  const todoMap = new Map<string, TrackedTask>();
  const planMap = new Map<string, TrackedTask>();
  const planMeta: { explanation?: string } = {};

  for (const call of calls) {
    if (!TASK_TOOL_NAMES.has(call.toolName)) continue;
    const rawInput = call.input;
    if (!rawInput || typeof rawInput !== "object") continue;
    const input = rawInput as Record<string, unknown>;

    switch (call.toolName) {
      case "TaskCreate": {
        // Subagent TaskCreate carries the assigned id in `response.task.id`
        // (already a parsed object), unlike the top-level form where it
        // lives in `resultText`. Fall through to a synthetic id when the
        // response shape is unexpected (e.g. status: "failed").
        const response = call.response as
          | { task?: { id?: unknown } | null }
          | null
          | undefined;
        const responseId =
          response?.task && response.task.id != null
            ? String(response.task.id)
            : null;
        const id = responseId ?? `_st${syntheticIdSeed.value++}`;
        taskMap.set(id, {
          id,
          description: extractTaskDescription(input),
          status: normalizeStatus(input.status as string | undefined),
          priority: normalizePriority(input.priority as string | undefined),
          source: "task",
        });
        break;
      }
      case "TaskUpdate": {
        const id = extractInputTaskId(input);
        const rawStatus =
          typeof input.status === "string" ? input.status : undefined;
        if (rawStatus && rawStatus.toLowerCase() === "deleted") {
          if (id) taskMap.delete(id);
          break;
        }
        const existing = taskMap.get(id);
        if (existing) {
          if (rawStatus) existing.status = normalizeStatus(rawStatus);
          // Same rule as the main-agent path: TaskUpdate.description
          // is the long body, not the title. Keep the existing
          // subject-derived label sticky.
          if (typeof input.subject === "string" && input.subject.trim())
            existing.description = input.subject;
          if (input.priority)
            existing.priority = normalizePriority(input.priority as string);
        } else if (id) {
          taskMap.set(id, {
            id,
            description:
              extractTaskDescription(input) ||
              i18n.t("modals:task_default_description", { id }),
            status: normalizeStatus(rawStatus),
            priority: normalizePriority(input.priority as string | undefined),
            source: "task",
          });
        }
        break;
      }
      case "TaskStop": {
        const id = extractInputTaskId(input);
        const existing = taskMap.get(id);
        if (existing) existing.status = "cancelled";
        break;
      }
      case "TodoWrite": {
        const todos = input.todos;
        if (!Array.isArray(todos)) break;
        todoMap.clear();
        for (const task of parseTodoTasks(todos, syntheticIdSeed)) {
          todoMap.set(task.id, task);
        }
        break;
      }
      case "update_steps": {
        const steps = input.steps;
        if (!Array.isArray(steps)) break;
        todoMap.clear();
        for (const task of parseStepsTasks(steps, syntheticIdSeed)) {
          todoMap.set(task.id, task);
        }
        break;
      }
      case "update_plan": {
        const plan = input.plan;
        if (!Array.isArray(plan)) break;
        planMap.clear();
        for (const task of parsePlanTasks(plan, syntheticIdSeed)) {
          planMap.set(task.id, task);
        }
        planMeta.explanation =
          typeof input.explanation === "string" && input.explanation.trim()
            ? input.explanation.trim()
            : undefined;
        break;
      }
    }
  }

  const tasks = [...taskMap.values(), ...todoMap.values(), ...planMap.values()];
  const { label, tooltip } = formatSubagentLabel(activity);
  return {
    ...taskResult(tasks, planMeta.explanation),
    id: activity.toolUseId,
    // Never render blank: fall back through the activity's own metadata
    // so subagents that arrived without a description still get a chip.
    label,
    tooltip,
    status: activity.agentStatus ?? undefined,
  };
}

/// Subagent labels come from `agentDescription`, which upstream Claude
/// Code populates with the **full spawn prompt** for some agents — often
/// multiple lines, hundreds of characters. Rendered verbatim, that
/// blows up the right-sidebar layout and leaks prompt content into the
/// section header. Collapse to the first non-empty line, trim, and cap
/// at 80 chars in `label` (the displayed text). When the full collapse
/// differs from the truncated label, also return the full single-line
/// collapse in `tooltip` — TaskList wires that into the section's
/// `title=` so hovering reveals the whole description.
const MAX_SUBAGENT_LABEL_CHARS = 80;
export function formatSubagentLabel(activity: {
  agentDescription?: string | null;
  toolName?: string;
  toolUseId: string;
}): { label: string; tooltip?: string } {
  const raw = activity.agentDescription?.trim() ?? "";
  if (raw) {
    const firstLine =
      raw
        .split(/\r?\n/)
        .map((line) => line.trim())
        .find((line) => line.length > 0) ?? raw;
    const compact = firstLine.replace(/\s+/g, " ");
    const truncated =
      compact.length > MAX_SUBAGENT_LABEL_CHARS
        ? `${compact.slice(0, MAX_SUBAGENT_LABEL_CHARS - 1).trimEnd()}…`
        : compact;
    // Tooltip keeps the full single-line collapse so hovering shows
    // everything when the spawn description was a long prompt; we
    // intentionally don't return raw multi-line text here because a
    // tooltip rendered as plain text on a single line would still look
    // garbled.
    const fullCompact = raw.replace(/\s+/g, " ").trim();
    return {
      label: truncated,
      tooltip: fullCompact !== truncated ? fullCompact : undefined,
    };
  }
  return {
    label:
      activity.toolName ||
      i18n.t("modals:subagent_default_label", {
        id: activity.toolUseId.slice(0, 8),
      }),
  };
}

function deriveTaskStateFromEntries(
  entries: { activities: ToolActivity[]; turnId?: string }[],
): TaskTrackerWithHistory {
  const taskMap = new Map<string, TrackedTask>();
  const todoMap = new Map<string, TrackedTask>();
  const planMap = new Map<string, TrackedTask>();
  const nextSyntheticId = { value: 1 };
  const history: TaskRun[] = [];
  let todoRun: SnapshotRunDraft | null = null;
  let planRun: SnapshotRunDraft | null = null;
  let runSequence = 1;

  // Buffer of tasks deleted via `TaskUpdate({ status: "deleted" })` since
  // the last flush. Upstream Claude Code uses delete-burst + fresh
  // `TaskCreate` instead of TodoWrite's "replace whole list" pattern,
  // so we mirror the same archive flow here: when the agent fully
  // empties `taskMap` and then starts creating again, the cleared
  // batch graduates into `history` as a `TaskRun`. Partial deletions
  // (where some original tasks survive) are treated as refinements,
  // not run boundaries, and the buffer is discarded.
  let pendingTaskDeletions: TrackedTask[] = [];
  let taskRunStartedAt: string | undefined;
  let taskRunUpdatedAt: string | undefined;
  let taskRunTurnId: string | undefined;

  const resetPendingTaskRun = () => {
    pendingTaskDeletions = [];
    taskRunStartedAt = undefined;
    taskRunUpdatedAt = undefined;
    taskRunTurnId = undefined;
  };

  const flushPendingTaskDeletions = () => {
    if (pendingTaskDeletions.length === 0) return;
    const result = taskResult(pendingTaskDeletions);
    history.push({
      ...result,
      id: `task-run-${runSequence}`,
      sequence: runSequence++,
      startedAt: taskRunStartedAt,
      updatedAt: taskRunUpdatedAt,
      turnId: taskRunTurnId,
    });
    resetPendingTaskRun();
  };

  /** "Live" tasks are anything in taskMap that hasn't been cancelled
   *  via TaskStop. If they remain, the deletion/stop activity was a
   *  refinement (some originals still in play) and we drop the buffer
   *  silently; otherwise the batch has been fully cleared and we
   *  archive the pending deletions plus any cancelled survivors as a
   *  single history run. Idempotent — safe to call at every TaskCreate
   *  boundary and again at end-of-stream. */
  const maybeArchivePendingBatch = () => {
    if (pendingTaskDeletions.length === 0) return;
    const live: TrackedTask[] = [];
    const cancelled: TrackedTask[] = [];
    for (const t of taskMap.values()) {
      if (t.status === "cancelled") cancelled.push(t);
      else live.push(t);
    }
    if (live.length > 0) {
      resetPendingTaskRun();
      return;
    }
    // No survivors — fold any cancelled (but-still-in-map) tasks into
    // the same archive run so the user sees the whole batch's final
    // state in history. Skip ids that TaskStop already pushed into
    // `pendingTaskDeletions` so the same task can't show up twice in
    // the archived run. Mutating taskMap is safe here because we'll
    // exit the loop or hit the next TaskCreate immediately after.
    const alreadyPending = new Set(pendingTaskDeletions.map((t) => t.id));
    for (const t of cancelled) {
      if (!alreadyPending.has(t.id)) pendingTaskDeletions.push({ ...t });
      taskMap.delete(t.id);
    }
    flushPendingTaskDeletions();
  };

  for (const entry of entries) {
    for (const act of entry.activities) {
      if (act.toolName === "update_plan") {
        let input: Record<string, unknown>;
        try {
          input = JSON.parse(act.inputJson);
        } catch {
          continue;
        }
        const plan = input.plan;
        if (!Array.isArray(plan)) continue;

        const tasks = parsePlanTasks(plan, nextSyntheticId);
        planMap.clear();
        for (const task of tasks) {
          planMap.set(task.id, task);
        }
        const explanation =
          typeof input.explanation === "string" && input.explanation.trim()
            ? input.explanation.trim()
            : undefined;

        if (tasks.length === 0) {
          if (planRun) {
            history.push(finalizeSnapshotRun(planRun));
            planRun = null;
          }
        } else if (!planRun) {
          planRun = {
            id: `plan-run-${runSequence}`,
            sequence: runSequence++,
            tasks,
            explanation,
            startedAt: act.startedAt,
            updatedAt: act.startedAt,
            turnId: entry.turnId,
          };
        } else if (isReplacedTodoRun(planRun.tasks, tasks)) {
          history.push(finalizeSnapshotRun(planRun));
          planRun = {
            id: `plan-run-${runSequence}`,
            sequence: runSequence++,
            tasks,
            explanation,
            startedAt: act.startedAt,
            updatedAt: act.startedAt,
            turnId: entry.turnId,
          };
        } else {
          planRun = {
            id: planRun.id,
            sequence: planRun.sequence,
            tasks,
            explanation,
            startedAt: planRun.startedAt,
            updatedAt: act.startedAt ?? planRun.updatedAt,
            turnId: entry.turnId,
          };
        }
        continue;
      }

      if (act.toolName === "TodoWrite" || act.toolName === "update_steps") {
        let input: Record<string, unknown>;
        try {
          input = JSON.parse(act.inputJson);
        } catch {
          continue;
        }
        const rawList = act.toolName === "update_steps" ? input.steps : input.todos;
        if (!Array.isArray(rawList)) continue;

        const tasks =
          act.toolName === "update_steps"
            ? parseStepsTasks(rawList, nextSyntheticId)
            : parseTodoTasks(rawList, nextSyntheticId);
        todoMap.clear();
        for (const task of tasks) {
          todoMap.set(task.id, task);
        }

        if (tasks.length === 0) {
          if (todoRun) {
            history.push(finalizeSnapshotRun(todoRun));
            todoRun = null;
          }
          continue;
        }

        if (!todoRun) {
          todoRun = {
            id: `todo-run-${runSequence}`,
            sequence: runSequence++,
            tasks,
            startedAt: act.startedAt,
            updatedAt: act.startedAt,
            turnId: entry.turnId,
          };
          continue;
        }

        if (isReplacedTodoRun(todoRun.tasks, tasks)) {
          history.push(finalizeSnapshotRun(todoRun));
          todoRun = {
            id: `todo-run-${runSequence}`,
            sequence: runSequence++,
            tasks,
            startedAt: act.startedAt,
            updatedAt: act.startedAt,
            turnId: entry.turnId,
          };
        } else {
          todoRun = {
            ...todoRun,
            tasks,
            updatedAt: act.startedAt ?? todoRun.updatedAt,
            turnId: entry.turnId,
          };
        }
        continue;
      }

      if (act.toolName === "TaskUpdate") {
        let input: Record<string, unknown>;
        try {
          input = JSON.parse(act.inputJson);
        } catch {
          continue;
        }
        const rawStatus =
          typeof input.status === "string" ? input.status : undefined;
        if (rawStatus && rawStatus.toLowerCase() === "deleted") {
          const id = extractInputTaskId(input);
          const existing = id ? taskMap.get(id) : undefined;
          if (existing) {
            // Snapshot the task as-of deletion so the history entry
            // shows the user's last-known progress (e.g. completed
            // tasks stay "completed" in the archive).
            pendingTaskDeletions.push({ ...existing });
            taskMap.delete(id);
            if (!taskRunStartedAt) taskRunStartedAt = act.startedAt;
            taskRunUpdatedAt = act.startedAt ?? taskRunUpdatedAt;
            if (!taskRunTurnId) taskRunTurnId = entry.turnId;
          }
          continue;
        }
        // Non-deleted TaskUpdate (status flips, blocked-by edits, etc.)
        // is a plain in-place mutation — delegate to the shared handler.
        processActivities([act], taskMap, todoMap, nextSyntheticId);
        continue;
      }

      if (act.toolName === "TaskStop") {
        // TaskStop is the subagent's "close the list" signal — they
        // rarely call TaskUpdate(deleted). Treat it as a run-boundary
        // contributor the same way deletions are: snapshot the task
        // (preserved as `cancelled`) into the pending buffer for
        // archiving. **Keep** the cancelled task in `taskMap` so a
        // partial TaskStop (sibling tasks still live) still surfaces
        // it in `current` — `maybeArchivePendingBatch` would otherwise
        // discard `pendingTaskDeletions` on partial bursts and the
        // stopped task would disappear from both current and history.
        // The dedup at fold time prevents archive-on-full-burst from
        // double-counting.
        let input: Record<string, unknown>;
        try {
          input = JSON.parse(act.inputJson);
        } catch {
          continue;
        }
        const id = extractInputTaskId(input);
        const existing = id ? taskMap.get(id) : undefined;
        if (existing) {
          const cancelledTask: TrackedTask = {
            ...existing,
            status: "cancelled",
          };
          pendingTaskDeletions.push(cancelledTask);
          taskMap.set(existing.id, cancelledTask);
          if (!taskRunStartedAt) taskRunStartedAt = act.startedAt;
          taskRunUpdatedAt = act.startedAt ?? taskRunUpdatedAt;
          if (!taskRunTurnId) taskRunTurnId = entry.turnId;
        }
        continue;
      }

      if (act.toolName === "TaskCreate") {
        // A fresh TaskCreate arriving while we have pending deletions
        // is the "new batch starting" signal. Archive the deletions
        // only when the previous batch is fully cleared — partial
        // deletions are refinements (the agent dropped one or two
        // tasks but kept working on the rest) and shouldn't pollute
        // history with single-task runs.
        maybeArchivePendingBatch();
        processActivities([act], taskMap, todoMap, nextSyntheticId);
        continue;
      }

      // Other task-related tools — delegate to the shared mutator.
      processActivities([act], taskMap, todoMap, nextSyntheticId);
    }
  }

  // End-of-stream flush mirrors the TaskCreate boundary check so a
  // session that ends on a clearing burst still records history.
  maybeArchivePendingBatch();

  // Per-subagent task buckets. Walk every Agent activity in stream
  // order (past turns first, then current). Running subagents stay in
  // the live `subagents[]` lane so the right-sidebar can render
  // them with progress indicators; everything else (completed,
  // failed, or status-less DB-replayed entries) graduates straight
  // into `history` with a per-subagent label so the user can still
  // find what each subagent did after the fact. Subagents rarely
  // emit `TaskUpdate(deleted)` on their own list before exiting, so
  // status-transition is the only reliable "I'm done" signal we get.
  //
  // De-dupe by `toolUseId`: the same Agent activity could surface in
  // both `completedTurns` and `toolActivities` (`finalizeTurn` clears
  // the latter in practice, but nothing on the data side enforces
  // it). Last write wins — so a transition from "running" in a past
  // turn to "completed" in the current activities collapses to a
  // single history row instead of producing duplicate React keys.
  const latestAgentByToolUseId = new Map<
    string,
    { act: ToolActivity; turnId?: string }
  >();
  const agentToolUseOrder: string[] = [];
  for (const entry of entries) {
    for (const act of entry.activities) {
      if (act.toolName !== "Agent" && act.toolName !== "Task") continue;
      if (!latestAgentByToolUseId.has(act.toolUseId)) {
        agentToolUseOrder.push(act.toolUseId);
      }
      latestAgentByToolUseId.set(act.toolUseId, { act, turnId: entry.turnId });
    }
  }

  const subagents: SubagentTaskRun[] = [];
  for (const toolUseId of agentToolUseOrder) {
    const entry = latestAgentByToolUseId.get(toolUseId)!;
    const run = deriveSubagentRunFromActivity(entry.act, nextSyntheticId);
    const status = run.status?.toLowerCase() ?? (entry.act.agentResultText ? "completed" : entry.turnId ? "unknown" : "delegated");
    run.agent = {
      status,
      nativeId: entry.act.agentTaskId ?? undefined,
      summary: entry.act.agentResultText ?? undefined,
      toolUseId: entry.act.toolUseId,
    };
    run.status = status;
    // Normalize the agent status before deciding live-vs-archived.
    // Upstream emits both `"running"` and `"Running"` depending on the
    // pipeline stage, and the in-flight `"starting"` state also counts
    // as live — archiving it would surface a still-spawning teammate
    // as history. Mirrors `toolActivityGroups.groupHasRunningActivity`.
    if (isLiveSubagentStatus(status)) {
      subagents.push(run);
    } else {
      history.push({
        tasks: run.tasks,
        completedCount: run.completedCount,
        totalCount: run.totalCount,
        agent: run.agent,
        tooltip: run.tooltip,
        id: `subagent-${run.id}`,
        sequence: runSequence++,
        label: run.label,
        turnId: entry.turnId,
      });
    }
  }

  return {
    current: taskResult(
      [...taskMap.values(), ...todoMap.values(), ...planMap.values()],
      planRun?.explanation,
    ),
    history,
    subagents,
  };
}

/**
 * Pure derivation: compute task list from completed turns + current activities.
 * Exported for unit testing; the hook version below wraps this with Zustand selectors.
 */
export function deriveTasks(
  completedTurns: CompletedTurn[],
  toolActivities: ToolActivity[],
): TaskTrackerResult {
  const acc = createTaskAccumulator();
  for (const turn of completedTurns) acc.add(turn.activities);
  acc.add(toolActivities);
  return acc.result();
}

/**
 * Cumulative task state after each completed turn, keyed by turn index, in
 * one O(n) pass. Turns before the first task-touching turn get no entry, so
 * the transcript only shows a progress bar once tasks exist.
 */
export function deriveTaskProgressByTurn(
  completedTurns: readonly CompletedTurn[],
): Map<number, TaskTrackerResult> {
  const byTurn = new Map<number, TaskTrackerResult>();
  const acc = createTaskAccumulator();
  let anyTasksSoFar = false;
  completedTurns.forEach((turn, i) => {
    acc.add(turn.activities);
    anyTasksSoFar ||= turnHasTaskActivity(turn);
    if (anyTasksSoFar) byTurn.set(i, acc.result());
  });
  return byTurn;
}

/** Task/todo/plan state folded forward across activity batches — the shared
 *  core of `deriveTasks` and `deriveTaskProgressByTurn`. */
function createTaskAccumulator() {
  const taskMap = new Map<string, TrackedTask>();
  const todoMap = new Map<string, TrackedTask>();
  const planMap = new Map<string, TrackedTask>();
  const nextSyntheticId = { value: 1 };
  const planMeta: { explanation?: string } = {};
  return {
    add(activities: readonly ToolActivity[]) {
      processActivities(
        activities as ToolActivity[],
        taskMap,
        todoMap,
        nextSyntheticId,
        planMap,
        planMeta,
      );
    },
    result(): TaskTrackerResult {
      return taskResult(
        [...taskMap.values(), ...todoMap.values(), ...planMap.values()],
        planMeta.explanation,
      );
    },
  };
}

/**
 * Graduate a `TaskTrackerWithHistory` for a session that's no longer
 * active — typically because the user closed the chat tab. Anything
 * still in `current` (work the session left mid-list) or `subagents`
 * (a subagent that was still "running" when the session closed) gets
 * folded into `history` as additional `TaskRun`s so the workspace's
 * task panel keeps a complete record of what happened in that
 * session. Idempotent: running it on an already-finalized state is
 * safe (no double-counting).
 *
 * Used by `useWorkspaceTaskHistory` for every non-active session.
 */
export function finalizeTaskState(
  state: TaskTrackerWithHistory,
): TaskTrackerWithHistory {
  const extraRuns: TaskRun[] = [];
  let nextSeq =
    state.history.reduce((max, r) => Math.max(max, r.sequence), 0) + 1;

  if (state.current.tasks.length > 0) {
    extraRuns.push({
      tasks: state.current.tasks,
      completedCount: state.current.completedCount,
      totalCount: state.current.totalCount,
      id: `final-current-${nextSeq}`,
      sequence: nextSeq++,
      label: i18n.t("modals:tasks_open_label"),
    });
  }
  for (const sub of state.subagents) {
    extraRuns.push({
      tasks: sub.tasks,
      completedCount: sub.completedCount,
      totalCount: sub.totalCount,
      agent: sub.agent,
      id: `final-subagent-${sub.id}`,
      sequence: nextSeq++,
      label: sub.label,
      tooltip: sub.tooltip,
    });
  }

  if (extraRuns.length === 0) return state;

  return {
    current: EMPTY_RESULT,
    history: [...state.history, ...extraRuns],
    subagents: EMPTY_SUBAGENTS,
  };
}

export function deriveTaskState(
  completedTurns: TaskActivityTurn[],
  toolActivities: ToolActivity[],
  runs: SubagentRun[] = EMPTY_RUNS,
  prunedIds?: ReadonlySet<string>,
): TaskTrackerWithHistory {
  const state = completedTurns.length || toolActivities.length
    ? deriveTaskStateFromEntries([
        ...completedTurns.map((turn) => ({ activities: turn.activities, turnId: turn.id })),
        { activities: toolActivities },
      ])
    : EMPTY_WITH_HISTORY;
  return mergeSubagentTaskRuns(state, runs, prunedIds);
}

const TASK_TOOL_NAMES = new Set([
  "TaskCreate",
  "TaskUpdate",
  "TaskStop",
  "TodoWrite",
  "update_plan",
  "update_steps",
]);

/** Check whether a completed turn contains any task-related tool calls. */
export function turnHasTaskActivity(turn: CompletedTurn): boolean {
  return turn.activities.some((a) => TASK_TOOL_NAMES.has(a.toolName));
}

/** Check whether an activities array contains any task-related tool calls. */
export function hasTaskActivity(activities: ToolActivity[]): boolean {
  return activities.some((a) => TASK_TOOL_NAMES.has(a.toolName));
}

/**
 * Reactively derive a task list from existing tool activities.
 * Scans both completed turns and current-turn activities for
 * TaskCreate, TaskUpdate, TaskStop, and TodoWrite tool calls.
 */
export function useTaskTracker(sessionId: string | null): TaskTrackerResult {
  return useTaskTrackerWithHistory(sessionId).current;
}

export function useTaskTrackerWithHistory(
  sessionId: string | null,
): TaskTrackerWithHistory {
  const completedTurns = useAppStore(
    (s) => (sessionId ? s.completedTurns[sessionId] : null) ?? EMPTY_TURNS,
  );
  const toolActivities = useAppStore(
    (s) => (sessionId ? s.toolActivities[sessionId] : null) ?? EMPTY_ACTIVITIES,
  );

  const scopeKey = useAppStore((s) => {
    const workspace = s.workspaces.find((ws) => ws.id === s.selectedWorkspaceId);
    return sessionId && workspace?.remote_connection_id !== undefined
      ? subagentSessionKey(workspace.remote_connection_id, sessionId)
      : null;
  });
  const runs = useAppStore((s) => scopeKey ? s.subagentRuns[scopeKey] ?? EMPTY_RUNS : EMPTY_RUNS);
  const pruned = useAppStore((s) => scopeKey ? s.prunedSubagentIds[scopeKey] : undefined);

  return useMemo(
    () =>
      sessionId
        ? deriveTaskState(completedTurns, toolActivities, runs, pruned)
        : EMPTY_WITH_HISTORY,
    [sessionId, completedTurns, toolActivities, runs, pruned],
  );
}
