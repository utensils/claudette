import type { PinnedPrompt } from "../../services/tauri";

/** How many pinned prompts show as pills before the "+N" overflow menu. */
export const MAX_PINNED_PROMPT_PILLS = 5;

export type PinnedPromptBehaviour = "new-chat" | "send" | "insert";

/** What clicking the pin does; drives the pill's icon and tooltip. A pin
 *  that opens its own chat wins over auto-send (it sends there). */
export function pinnedPromptBehaviour(
  prompt: Pick<PinnedPrompt, "new_session" | "auto_send">,
): PinnedPromptBehaviour {
  if (prompt.new_session) return "new-chat";
  return prompt.auto_send ? "send" : "insert";
}

/** Split the merged prompt list (repo first, then globals: the existing
 *  order) into the leading pills and the rest for the overflow menu. */
export function splitPinnedPromptPills<T>(
  prompts: readonly T[],
  max: number = MAX_PINNED_PROMPT_PILLS,
): { pills: readonly T[]; overflow: readonly T[] } {
  if (prompts.length <= max) return { pills: prompts, overflow: [] };
  return { pills: prompts.slice(0, max), overflow: prompts.slice(max) };
}
