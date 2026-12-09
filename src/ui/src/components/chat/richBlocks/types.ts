import type { RichBlockKind } from "../../blocks/types";

export * from "../../blocks/types";

/**
 * The fence tags the transcript draws today. The kit knows more kinds
 * (callout, choice, …); the chat wiring (the chat-wiring issue) adds them here once the
 * composer and markdown routing are ready for them.
 */
export const CHAT_RICH_BLOCK_KINDS = ["metrics", "chart", "table", "status"] as const;

export function isRichBlockKind(value: string): value is RichBlockKind {
  return (CHAT_RICH_BLOCK_KINDS as readonly string[]).includes(value);
}
