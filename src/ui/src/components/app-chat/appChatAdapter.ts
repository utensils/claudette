import { extractToolSummary } from "../../hooks/toolSummary";
import type {
  AppChatMessage,
  AppChatPendingQuestion,
  AppChatToolCall,
} from "../../services/tauri/appChat";
import type {
  AgentQuestion,
  CompletedTurn,
  ToolActivity,
} from "../../stores/useAppStore";
import type { ChatMessage, ChatRole } from "../../types/chat";

/**
 * Dedicated synthetic session key used to plug Claudette Chat into the
 * workspace chat components' per-session Zustand slices (tool-group collapse
 * overrides, elapsed timer, model/reasoning selectors).
 */
export const APP_CHAT_SESSION_ID = "__claudette_app_chat__";

function serializeToolInput(input: unknown): string {
  if (typeof input === "string") return input;
  if (input == null) return "{}";
  try {
    return JSON.stringify(input);
  } catch {
    return "{}";
  }
}

/**
 * Adapt an ephemeral Claudette Chat tool call into the workspace chat
 * `ToolActivity` shape consumed by `ToolActivitiesSection`, `TurnSummary`,
 * and `ToolActivityRow`.
 */
export function toToolActivity(tc: AppChatToolCall): ToolActivity {
  const inputJson = serializeToolInput(tc.input);
  // `toolCallRowStatus` treats a non-empty `resultText` as `"done"` during a
  // live turn. A finished tool call with empty/null output still needs a
  // truthy sentinel so its live row doesn't stay stuck in `"running"` — a
  // single space passes the truthy check without matching `toolCallReadLines`.
  const resultText =
    tc.output != null && tc.output.length > 0
      ? tc.output
      : tc.status === "running"
        ? ""
        : " ";

  return {
    toolUseId: tc.tool_use_id,
    toolName: tc.name,
    inputJson,
    resultText,
    collapsed: true,
    summary: extractToolSummary(tc.name, inputJson),
  };
}

function toChatRole(role: AppChatMessage["role"]): ChatRole {
  if (role === "user") return "User";
  if (role === "assistant") return "Assistant";
  return "System";
}

/**
 * Adapt an `AppChatMessage` into the workspace chat `ChatMessage` shape
 * consumed by `ChatMessageBubble`.
 */
export function toChatMessage(msg: AppChatMessage): ChatMessage {
  return {
    id: msg.id,
    workspace_id: APP_CHAT_SESSION_ID,
    chat_session_id: APP_CHAT_SESSION_ID,
    role: toChatRole(msg.role),
    content: msg.content,
    cost_usd: null,
    duration_ms: null,
    created_at: msg.created_at,
    thinking: msg.thinking,
    input_tokens: null,
    output_tokens: null,
    cache_read_tokens: null,
    cache_creation_tokens: null,
  };
}

/**
 * Build a `CompletedTurn` wrapper for a finalized `AppChatMessage`'s tool
 * calls so `TurnSummary` renders them identically to workspace chat turns.
 */
export function toCompletedTurn(
  msg: AppChatMessage,
  afterMessageIndex: number,
): CompletedTurn {
  return {
    id: msg.id,
    activities: msg.tool_calls.map(toToolActivity),
    messageCount: 0,
    collapsed: true,
    afterMessageIndex,
  };
}

/**
 * Adapt an `AppChatPendingQuestion` into the `AgentQuestion` shape consumed
 * by workspace chat's `AgentQuestionCard`.
 *
 * Security boundary: an option's `optionId` and `kind` (e.g. `allow_always`)
 * are only trusted when `acp_method` is present on the pending question —
 * i.e. when the host itself created an ACP permission prompt. Non-permission
 * agents cannot spoof durable permission options.
 */
export function toAgentQuestion(
  pending: AppChatPendingQuestion,
): AgentQuestion {
  const isPermission = typeof pending.acp_method === "string";
  return {
    sessionId: APP_CHAT_SESSION_ID,
    toolUseId: pending.tool_use_id,
    questions: pending.questions.map((item) => ({
      header: item.header,
      question: item.question,
      multiSelect: item.multiSelect,
      options: isPermission
        ? item.options
        : item.options.map(({ label, description }) => ({
            label,
            ...(description !== undefined ? { description } : {}),
          })),
    })),
  };
}
