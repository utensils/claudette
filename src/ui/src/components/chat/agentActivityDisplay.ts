import type { SubagentRun } from "../../types/subagent";
import type { ToolActivity } from "../../stores/useAppStore";
import { isTerminalBackgroundTaskStatus } from "../../types/backgroundTaskStatus";
import { nonEmptyStringField, parseToolInput } from "../../utils/toolInput";
import type { TaskState } from "./TaskStateIcon";

/** The tool result the CLI returns when it starts an agent in the
 *  background, whether the call asked for it (`run_in_background`) or the
 *  CLI chose to on its own. */
const ASYNC_LAUNCH_PREFIX = "Async agent launched successfully";

/** Whether an Agent call started its subagent in the background, so the
 *  subagent outlives the turn and its tool result is only an
 *  acknowledgement. */
export function isBackgroundAgentLaunch(activity: ToolActivity): boolean {
  if (parseToolInput(activity.inputJson)?.run_in_background === true) return true;
  // The result can arrive as plain text or as JSON content blocks
  // (`[{"type":"text","text":"Async agent launched…"}]`), so look at its
  // opening rather than its first character.
  return (activity.resultText ?? "").slice(0, 64).includes(ASYNC_LAUNCH_PREFIX);
}

/**
 * What the subagent returned. A background launch's tool result only
 * acknowledges the launch ("Async agent launched successfully…"), so for
 * those only the subagent's own reported result counts.
 */
export function agentResultText(activity: ToolActivity): string {
  if (activity.agentResultText) return activity.agentResultText;
  if (isBackgroundAgentLaunch(activity)) return "";
  return activity.resultText ?? "";
}

/**
 * The activity as the host last saw it. A run the host has ended (or marked
 * `disconnected` after its process died with the app) overrides an activity
 * that still says it is running, which would otherwise read "quiet" forever
 * and offer a stop that can only fail. Display only: nothing is persisted.
 */
export function withHostAgentStatus(
  activity: ToolActivity,
  hostStatus: string | null | undefined,
  resume?: { summary?: string | null; updatedAt?: string },
): ToolActivity {
  const host = hostStatus?.toLowerCase();
  if (resume && host) {
    // The old checkpoint belongs to an earlier attempt. Preserve the launch
    // and its tool history, but never offer its result or elapsed time as new.
    const status = host === "disconnected" ? "stopped" : host === "needs_approval" ? "running" : host;
    return {
      ...activity, agentStatus: status, resultText: "",
      agentResultText: isTerminalBackgroundTaskStatus(status) ? resume.summary : null,
      agentLastEventAt: resume.updatedAt, startedAt: undefined, agentDurationMs: null,
    };
  }
  if (!host || isTerminalBackgroundTaskStatus(activity.agentStatus)) return activity;
  if (host === "disconnected") return { ...activity, agentStatus: "stopped" };
  if (isTerminalBackgroundTaskStatus(host)) return { ...activity, agentStatus: host };
  return activity;
}

export function withHostAgentRun(activity: ToolActivity, run?: SubagentRun): ToolActivity {
  return withHostAgentStatus(activity, run?.status, run?.resume_tool_use_id
    ? { summary: run.summary, updatedAt: run.updated_at } : undefined);
}

/**
 * Collapse an Agent activity's raw `agentStatus` (plus whether a result has
 * landed) into the shared `TaskState` the status glyph renders.
 *
 * `live` is whether the enclosing turn is still running. An Agent with no
 * status and no result is "in progress" while its turn runs (the task events
 * simply haven't arrived yet) but merely "queued"/unknown on replay.
 */
export function agentTaskState(activity: ToolActivity, live = false): TaskState {
  const status = (activity.agentStatus ?? "").toLowerCase();
  if (isTerminalBackgroundTaskStatus(status)) {
    if (status === "completed") return "done";
    if (status === "failed" || status === "error") return "error";
    return "stopped";
  }
  if (status === "running" || status === "starting") return "progress";
  // Historical rows (and foreground agents whose task events never
  // reported a status) are finished once a result exists.
  if (agentResultText(activity)) return "done";
  return live ? "progress" : "queued";
}

/** `subagent_type` from the Agent tool input ("Explore", "Plan", …), or
 *  null for the default general-purpose agent / an unparseable input. */
export function agentSubagentType(activity: ToolActivity): string | null {
  const input = parseToolInput(activity.inputJson);
  return nonEmptyStringField(input?.subagent_type) ?? null;
}

export function isAgentRunningState(state: TaskState): boolean {
  return state === "progress";
}
