import type {
  AdvisorResultContent,
  ContentBlock,
  StartContentBlock,
} from "../types/agent-events";
import type { ToolActivity } from "../stores/useAppStore";

/** `name` of the advisor's `server_tool_use` block, and the `toolName` its
 *  `ToolActivity` carries. Claude Code's own tools are capitalized and MCP
 *  tools are `mcp__`-prefixed, so no client tool shares this name. */
export const ADVISOR_TOOL_NAME = "advisor";

export interface AdvisorActivityOps {
  hasActivity: (toolUseId: string) => boolean;
  add: (activity: ToolActivity) => void;
  update: (toolUseId: string, updates: Partial<ToolActivity>) => void;
}

/**
 * Record advisor consultations from a stream's content blocks.
 *
 * A `server_tool_use` named `advisor` opens a `ToolActivity`; the matching
 * `advisor_tool_result` completes it. Unlike client tools, the result never
 * arrives as a `user` `tool_result`, so without this the activity would
 * read as running until the turn ends.
 *
 * Idempotent: the same blocks reach us twice, once from
 * `content_block_start` and again in the full `assistant` message, and the
 * second pass changes nothing. An activity is only created when missing,
 * which also covers a CLI that skips partial stream events.
 */
export function applyAdvisorBlocks(
  blocks: readonly (StartContentBlock | ContentBlock)[],
  ops: AdvisorActivityOps,
  assistantMessageOrdinal: number,
): void {
  for (const block of blocks) {
    if (block.type === "server_tool_use") {
      if (block.name !== ADVISOR_TOOL_NAME || ops.hasActivity(block.id)) {
        continue;
      }
      ops.add({
        toolUseId: block.id,
        toolName: ADVISOR_TOOL_NAME,
        inputJson: "",
        resultText: "",
        collapsed: true,
        summary: "",
        startedAt: new Date().toISOString(),
        assistantMessageOrdinal,
      });
    } else if (block.type === "advisor_tool_result") {
      if (!ops.hasActivity(block.tool_use_id)) continue;
      ops.update(block.tool_use_id, {
        resultText: serializeAdvisorResult(block.content),
      });
    }
  }
}

/** The advisor result as stored in `ToolActivity.resultText`. JSON, so the
 *  outcome survives persistence and turn replay, and never empty, because
 *  an empty `resultText` means "still running". */
export function serializeAdvisorResult(content: AdvisorResultContent): string {
  return JSON.stringify(content ?? { type: "Unknown" });
}

export type AdvisorOutcome =
  | { state: "consulting" }
  | { state: "stopped" }
  | { state: "consulted"; advice: string | null }
  | { state: "failed"; errorCode: string };

/** Read back what `serializeAdvisorResult` stored. `live` says whether the
 *  activity's turn is still running: without a result, a consultation is
 *  in progress during the turn and was cut off (the user stopped the turn)
 *  after it. */
export function parseAdvisorOutcome(
  resultText: string,
  live = true,
): AdvisorOutcome {
  if (!resultText) return live ? { state: "consulting" } : { state: "stopped" };
  let content: unknown;
  try {
    content = JSON.parse(resultText);
  } catch {
    return { state: "consulted", advice: null };
  }
  if (!content || typeof content !== "object") {
    return { state: "consulted", advice: null };
  }
  const record = content as Record<string, unknown>;
  if (record.type === "advisor_tool_result_error") {
    const code = typeof record.error_code === "string" ? record.error_code : "";
    return { state: "failed", errorCode: code };
  }
  if (record.type === "advisor_result" && typeof record.text === "string") {
    const advice = record.text.trim();
    return { state: "consulted", advice: advice || null };
  }
  return { state: "consulted", advice: null };
}
