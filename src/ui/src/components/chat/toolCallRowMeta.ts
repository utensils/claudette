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

/** A numbered source line in Claude Code's Read output (`   12→text`,
 *  or a tab after the number) or Antigravity's read_file output (`12: text`). */
const READ_LINE = /^\s*\d+(?:→|\t|: )/;

/**
 * Lines a Read call returned, for the row's meta column: the numbered
 * source lines only, so reminders or notes appended to the result don't
 * count. Null for other tools, for a Read whose result hasn't landed, and
 * for output without numbered lines, so the row never shows a guess.
 * Edit churn is shown by the row's own edit summary instead.
 */
export function toolCallReadLines(
  activity: Pick<ToolActivity, "toolName" | "resultText">,
): number | null {
  if (activity.toolName !== "Read" || !activity.resultText) return null;
  let count = 0;
  for (const line of activity.resultText.split("\n")) {
    if (READ_LINE.test(line)) count += 1;
  }
  return count > 0 ? count : null;
}
