import type { ToolActivity } from "../../stores/useAppStore";
import type { AgentStatusState } from "../../utils/agentStatusState";

/**
 * Status glyph for one row of a grouped tool-call block. A completed turn
 * is done throughout; in the live turn a call is running until its result
 * lands. There is no per-call error flag on ToolActivity, so a failed call
 * reads as done (its result text says what went wrong).
 */
export function toolCallRowStatus(
  activity: Pick<ToolActivity, "resultText">,
  live: boolean,
): AgentStatusState {
  if (!live) return "done";
  return activity.resultText ? "done" : "running";
}

/**
 * Lines a Read call returned, for the row's meta column. Null for other
 * tools and for a Read whose result hasn't landed, so the row shows no
 * guess. Edit churn is shown by the row's own edit summary instead.
 */
export function toolCallReadLines(
  activity: Pick<ToolActivity, "toolName" | "resultText">,
): number | null {
  if (activity.toolName !== "Read" || !activity.resultText) return null;
  const text = activity.resultText.replace(/\n+$/, "");
  if (!text) return null;
  return text.split("\n").length;
}
