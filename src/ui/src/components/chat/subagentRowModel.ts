import type { ToolActivity, AgentToolCall } from "../../stores/useAppStore";
import { nonEmptyStringField, parseToolInput } from "../../utils/toolInput";
import {
  formatAgentAction,
  resultFirstLine,
  type AgentAction,
} from "../../utils/agentLatestAction";
import { latestTimestamp } from "../../utils/agentSilence";
import {
  isSubagentModelSource,
  type SubagentModelSource,
} from "../../utils/subagentModel";
import { MODELS } from "./modelRegistry";
import {
  agentResultText,
  agentSubagentType,
  agentTaskState,
  isAgentRunningState,
} from "./agentActivityDisplay";
import type { TaskState } from "./TaskStateIcon";

/** Bars in the tool-calls-over-time sparkline. */
export const SPARKLINE_BINS = 8;

export interface SubagentModelInfo {
  id: string;
  /** Null for older rows that recorded a model without its source. */
  source: SubagentModelSource | null;
}

/** Everything a subagent row shows, derived from its Agent activity. */
export interface SubagentRow {
  title: string;
  subagentType: string | null;
  model: SubagentModelInfo | null;
  state: TaskState;
  running: boolean;
  callCount: number | null;
  tokens: number | null;
  elapsedMs: number | null;
  /** Epoch ms of the last thing the agent emitted. */
  lastEventAt: number | null;
  /** The latest tool call as tool + target, while running. */
  latest: AgentAction | null;
  /** First line of the result, once finished. */
  resultLine: string | null;
  /** The CLI's plain-language progress line ("Reading session.rs…"), when
   *  it says more than the title. */
  progressText: string | null;
  /** Tool calls per time bin, oldest first; null when there is nothing to
   *  plot (no calls, or the agent is finished). */
  sparkline: number[] | null;
  /** The model's context window size, when reported by the CLI or registry.
   *  Shown separately from cumulative `tokens` so multi-turn token sums are
   *  never misread as current context-window fill. */
  contextWindow: number | null;
}

/** The agent's own description: what it was asked to do. */
export function subagentTitle(activity: ToolActivity): string {
  const input = parseToolInput(activity.inputJson);
  return (
    nonEmptyStringField(input?.description) ||
    activity.agentDescription ||
    activity.summary ||
    activity.toolName
  );
}

export function subagentModelInfo(activity: ToolActivity): SubagentModelInfo | null {
  if (!activity.agentModel) return null;
  const source = activity.agentModelSource;
  return { id: activity.agentModel, source: isSubagentModelSource(source) ? source : null };
}

/** Context window for a model: the one the CLI reported, else the model
 *  registry's for that exact id. Null when neither knows it. */
export function contextWindowFor(activity: ToolActivity): number | null {
  if (typeof activity.agentContextWindow === "number" && activity.agentContextWindow > 0) {
    return activity.agentContextWindow;
  }
  const entry = activity.agentModel
    ? MODELS.find((m) => m.id === activity.agentModel)
    : undefined;
  return entry?.contextWindowTokens ?? null;
}

function parseTime(value: string | null | undefined): number | null {
  if (!value) return null;
  const at = Date.parse(value);
  return Number.isFinite(at) ? at : null;
}

/** Calls per bin across [start, end]; the last bin is the most recent. */
export function toolCallSparkline(
  calls: readonly Pick<AgentToolCall, "startedAt">[],
  start: number,
  end: number,
  bins: number = SPARKLINE_BINS,
): number[] {
  const counts = new Array<number>(bins).fill(0);
  const span = Math.max(1, end - start);
  for (const call of calls) {
    const at = parseTime(call.startedAt);
    if (at === null) continue;
    const index = Math.min(bins - 1, Math.max(0, Math.floor(((at - start) / span) * bins)));
    counts[index] += 1;
  }
  return counts;
}

export function deriveSubagentRow(
  activity: ToolActivity,
  options: { live?: boolean; now: number; worktreePath?: string | null },
): SubagentRow {
  const { live = false, now, worktreePath } = options;
  const state = agentTaskState(activity, live);
  const running = isAgentRunningState(state);
  const calls = activity.agentToolCalls ?? [];
  const title = subagentTitle(activity);

  const startedAt = parseTime(activity.startedAt);
  const reported = typeof activity.agentDurationMs === "number" && activity.agentDurationMs > 0
    ? activity.agentDurationMs
    : null;
  const elapsedMs = running && startedAt !== null
    ? Math.max(reported ?? 0, now - startedAt)
    : reported;

  const lastCall = calls.length > 0 ? calls[calls.length - 1] : null;
  const lastEventAt = latestTimestamp(
    activity.agentLastEventAt,
    lastCall?.completedAt,
    lastCall?.startedAt,
  );

  let latest: AgentAction | null = null;
  if (running) {
    if (lastCall) latest = formatAgentAction(lastCall.toolName, lastCall.input, worktreePath);
    else if (activity.agentLastToolName) latest = { tool: activity.agentLastToolName, target: "" };
  }
  const resultText = agentResultText(activity);
  const resultLine = !running && resultText ? resultFirstLine(resultText) : null;

  const progress = activity.agentDescription?.trim();
  const progressText = progress && progress !== title ? progress : null;

  const firstCallAt = calls.length > 0 ? parseTime(calls[0].startedAt) : null;
  const sparkStart = startedAt ?? firstCallAt;
  const sparkline = running && calls.length > 0 && sparkStart !== null
    ? toolCallSparkline(calls, sparkStart, Math.max(now, sparkStart + 1))
    : null;

  const used = typeof activity.agentTotalTokens === "number" ? activity.agentTotalTokens : null;
  const window = contextWindowFor(activity);

  return {
    title,
    subagentType: agentSubagentType(activity),
    model: subagentModelInfo(activity),
    state,
    running,
    callCount: typeof activity.agentToolUseCount === "number" ? activity.agentToolUseCount : calls.length || null,
    tokens: used,
    elapsedMs,
    lastEventAt,
    latest,
    resultLine,
    progressText,
    sparkline,
    contextWindow: window,
  };
}
