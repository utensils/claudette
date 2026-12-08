import type { CompletedTurn } from "../stores/useAppStore";
import type { ChatMessage } from "../types/chat";
import type { CompletedTurnData } from "../types/checkpoint";
import {
  isWorkflowProgressEntry,
  type WorkflowProgressEntry,
} from "../types/workflow";
import { debugChat } from "./chatDebug";

/**
 * Reconstruct CompletedTurn[] from persisted turn data and loaded messages.
 * Resolves afterMessageIndex by finding the checkpoint's message_id in the
 * messages array and setting it to (local index + 1) + globalOffset.
 *
 * `globalOffset` is the number of older messages that exist in the session
 * but aren't in `messages` because of pagination — pass it so the returned
 * `afterMessageIndex` values are global session positions, matching the rest
 * of the rendering pipeline. Defaults to 0 for fully-loaded sessions.
 */
export function reconstructCompletedTurns(
  messages: ChatMessage[],
  turnData: CompletedTurnData[],
  globalOffset = 0,
): CompletedTurn[] {
  const msgIdToIndex = new Map(messages.map((m, i) => [m.id, i]));
  const droppedTurnIds = turnData
    .filter((td) => !msgIdToIndex.has(td.message_id))
    .map((td) => ({
      checkpointId: td.checkpoint_id,
      messageId: td.message_id,
    }));

  if (droppedTurnIds.length > 0) {
    debugChat("reconstructTurns", "dropped-turns", {
      messageIds: messages.map((message) => message.id),
      droppedTurnIds,
    });
  }

  const valid = turnData.filter((td) => msgIdToIndex.has(td.message_id));

  return valid.map((td, i) => {
    const localAfter = msgIdToIndex.get(td.message_id)! + 1;
    const afterMessageIndex = localAfter + globalOffset;
    const priorBoundary =
      i > 0 ? msgIdToIndex.get(valid[i - 1].message_id)! + 1 : 0;
    // Slice bounds are LOCAL — `afterMessageIndex` is global and would over-
    // run into the next turn's range when the slice clamps.
    const turnAssistantMessages = messages
      .slice(priorBoundary, localAfter)
      .filter((m) => m.role === "Assistant");
    const durationMs =
      turnAssistantMessages.reduce(
        (sum, m) => sum + (m.duration_ms ?? 0),
        0,
      ) || undefined;
    const inputTokens =
      turnAssistantMessages.reduce(
        (sum, m) => sum + (m.input_tokens ?? 0),
        0,
      ) || undefined;
    const outputTokens =
      turnAssistantMessages.reduce(
        (sum, m) => sum + (m.output_tokens ?? 0),
        0,
      ) || undefined;
    // Cache tokens on each assistant message row represent cumulative-per-
    // API-call usage, not per-message deltas. Summing across a multi-message
    // (tool-use) turn double-counts the shared prompt prefix that each call
    // re-reads from cache. Using max approximates the turn's actual cache
    // footprint more faithfully — matches what `result.usage` reports live.
    const cacheReadTokens =
      turnAssistantMessages.reduce(
        (maxSeen, m) => Math.max(maxSeen, m.cache_read_tokens ?? 0),
        0,
      ) || undefined;
    const cacheCreationTokens =
      turnAssistantMessages.reduce(
        (maxSeen, m) => Math.max(maxSeen, m.cache_creation_tokens ?? 0),
        0,
      ) || undefined;

    return {
      id: td.checkpoint_id,
      activities: td.activities.map((a) => ({
        toolUseId: a.tool_use_id,
        toolName: a.tool_name,
        inputJson: a.input_json,
        resultText: a.result_text,
        collapsed: true,
        summary: a.summary,
        assistantMessageOrdinal: a.assistant_message_ordinal,
        agentTaskId: a.agent_task_id,
        agentDescription: a.agent_description,
        agentLastToolName: a.agent_last_tool_name,
        agentToolUseCount: a.agent_tool_use_count,
        agentStatus: a.agent_status,
        agentToolCalls: parseAgentToolCalls(a.agent_tool_calls_json),
        agentThinkingBlocks: parseStringArray(a.agent_thinking_blocks_json),
        agentResultText: a.agent_result_text,
        agentTotalTokens: a.agent_total_tokens ?? null,
        agentDurationMs: a.agent_duration_ms ?? null,
        agentModel: a.agent_model ?? null,
        agentModelSource: a.agent_model_source ?? null,
        agentContextWindow: a.agent_context_window ?? null,
        workflowProgress: parseWorkflowProgress(a.workflow_progress_json),
      })),
      messageCount: td.message_count,
      collapsed: true,
      afterMessageIndex,
      commitHash: td.commit_hash,
      durationMs,
      inputTokens,
      outputTokens,
      cacheReadTokens,
      cacheCreationTokens,
    };
  });
}

function parseAgentToolCalls(value: string | null | undefined) {
  if (!value) return undefined;
  try {
    const parsed = JSON.parse(value);
    return Array.isArray(parsed) ? parsed : undefined;
  } catch {
    return undefined;
  }
}

/** Rehydrate a persisted `Workflow` progress tree.
 *
 *  Returns `undefined` rather than `[]` when nothing valid is stored, so
 *  "no tree was ever recorded" stays distinguishable from "a tree that
 *  reported no agents". Rendering does not need that distinction —
 *  `summarizeWorkflowProgress` coerces both to the same empty summary, and
 *  whether a card renders at all is decided by `toolName === "Workflow"`
 *  (`isWorkflowActivity`), not by this field.
 *
 *  The terminal-notification write in `useAgentStream` is what needs it:
 *  it sends `null` for an absent tree so the stored column is COALESCEd
 *  instead of overwritten with `"[]"`. Collapsing the two here would let a
 *  run whose activity was rehydrated without a tree blank the good row that
 *  a prior write had already put in the database.
 *
 *  Entries are filtered through `isWorkflowProgressEntry`, which admits only
 *  the kinds the union models — including `Unknown`, which Rust writes for
 *  any incoming kind it doesn't recognize. Anything else in the column is
 *  foreign or corrupt data and is dropped here rather than being asserted
 *  into the type and skipped later by each consumer in turn. */
function parseWorkflowProgress(
  value: string | null | undefined,
): WorkflowProgressEntry[] | undefined {
  if (!value) return undefined;
  try {
    const parsed = JSON.parse(value);
    if (!Array.isArray(parsed) || parsed.length === 0) return undefined;
    const entries = parsed.filter(isWorkflowProgressEntry);
    return entries.length > 0 ? entries : undefined;
  } catch {
    return undefined;
  }
}

function parseStringArray(value: string | null | undefined) {
  if (!value) return undefined;
  try {
    const parsed = JSON.parse(value);
    return Array.isArray(parsed)
      ? parsed.filter((item): item is string => typeof item === "string")
      : undefined;
  } catch {
    return undefined;
  }
}
