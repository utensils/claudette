import { RICH_BLOCK_KINDS, type RichBlockKind } from "../../blocks/types";

export * from "../../blocks/types";

/** The fence tags the transcript draws: every kind the kit knows. */
export const CHAT_RICH_BLOCK_KINDS = RICH_BLOCK_KINDS;

export function isRichBlockKind(value: string): value is RichBlockKind {
  return (CHAT_RICH_BLOCK_KINDS as readonly string[]).includes(value);
}
