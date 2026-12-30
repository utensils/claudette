// Pure helper extracted from useAgentStream's `case "system"` branch so
// the first-emit-wins / persist semantics for `command_line` events can
// be tested without rendering the hook.

import type { ContentBlock, StreamEvent } from "../types/agent-events";

export interface CommandLineEvent {
  subtype: string;
  command_line?: string | null;
}

export interface CommandLineApplyDeps {
  /// Returns the session's currently-stored cli_invocation, or null if
  /// none is recorded yet.
  getCurrent: (sessionId: string) => string | null;
  /// Update the session record in the store with the new invocation.
  updateSession: (sessionId: string, line: string) => void;
  /// Persist via the Tauri command. Errors logged + dropped (banner is
  /// UX-cosmetic).
  persist: (sessionId: string, line: string) => Promise<void>;
}

/// Returns true iff the event was a `command_line` event AND triggered
/// (or short-circuited) one of the apply branches. Returns false when
/// the event isn't a `command_line` event at all (so the caller can
/// fall through to other System subtypes).
export function applyCommandLineEvent(
  event: CommandLineEvent,
  sessionId: string,
  deps: CommandLineApplyDeps,
): boolean {
  if (event.subtype !== "command_line") return false;
  if (typeof event.command_line !== "string") return false;
  const line = event.command_line;
  // First-emit-wins: don't overwrite a captured invocation with a later
  // respawn's argv.
  const current = deps.getCurrent(sessionId);
  if (current !== null && current !== "") return true;
  deps.updateSession(sessionId, line);
  void deps.persist(sessionId, line).catch((e) => {
    console.warn("[stream] persist cli_invocation failed:", e);
  });
  return true;
}

export function approvalDetailValue(value: unknown): string | null {
  if (typeof value === "string") {
    return approvalDetailString(value);
  }
  if (Array.isArray(value) && value.every((item) => typeof item === "string")) {
    const joined = value
      .map((item) => item.trim())
      .filter(Boolean)
      .join(", ");
    return joined || null;
  }
  return null;
}

function approvalDetailString(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed ? trimmed : null;
}

export function firstApprovalDetailString(
  input: Record<string, unknown>,
  keys: readonly string[],
): string | null {
  for (const key of keys) {
    const value = approvalDetailString(input[key]);
    if (value) return value;
  }
  return null;
}

/** The permission options an ACP agent offers. Kinds are lower-cased, as the
 *  host compares them; one the agent left out is empty. The id and the name
 *  (`label`) are as the agent sent them. */
export function parseAcpApprovalOptions(
  raw: unknown,
): Array<{ optionId: string; label: string; kind: string }> {
  if (!Array.isArray(raw)) return [];
  const out: Array<{ optionId: string; label: string; kind: string }> = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const rec = item as Record<string, unknown>;
    const optionId = typeof rec.optionId === "string" ? rec.optionId : "";
    const kind = typeof rec.kind === "string" ? rec.kind.trim().toLowerCase() : "";
    if (!optionId.trim()) continue;
    const label = typeof rec.name === "string" ? rec.name : "";
    out.push({ optionId, label, kind });
  }
  return out;
}

export function initialToolInputJson(input: unknown): string {
  if (input == null) return "";
  if (
    typeof input === "object" &&
    !Array.isArray(input) &&
    Object.keys(input as Record<string, unknown>).length === 0
  ) {
    return "";
  }
  try {
    return JSON.stringify(input);
  } catch {
    return "";
  }
}

export function extractAssistantMessageParts(content: ContentBlock[]): {
  text: string;
  thinking: string;
} {
  return content.reduce(
    (parts, block) => {
      if (block.type === "text") {
        parts.text += block.text;
      } else if (block.type === "thinking") {
        parts.thinking += block.thinking;
      }
      return parts;
    },
    { text: "", thinking: "" },
  );
}

/// True for assistant messages and partial stream events that Claude Code
/// produced inside a sub-agent (`Agent`/`Task` tool), i.e. that carry a
/// non-empty `parent_tool_use_id`. The main transcript skips them: a
/// sub-agent's text, including its final report, belongs to the Agent
/// widget, and letting it through renders it as the primary agent's reply
/// and wipes the parent's in-flight streaming text. User events (tool
/// results) are not matched; they only update tool activities by id.
export function isSubagentTranscriptEvent(event: StreamEvent): boolean {
  if (event.type !== "assistant" && event.type !== "stream_event") {
    return false;
  }
  return (
    typeof event.parent_tool_use_id === "string" &&
    event.parent_tool_use_id !== ""
  );
}
