import { composeMessageWithDocRefs, parseMessageDocRefs } from "./docRefBlock";

/**
 * Queued messages hold the composed text (typed text plus document blocks).
 * The queue shows and edits only the typed text; the blocks ride along.
 */
export function splitQueuedContent(content: string): { text: string; refCount: number } {
  const parsed = parseMessageDocRefs(content);
  return { text: parsed.text, refCount: parsed.refs.length };
}

/** The queued message after its typed text was edited: same references. */
export function rejoinQueuedContent(original: string, editedText: string): string {
  return composeMessageWithDocRefs(editedText, parseMessageDocRefs(original).refs);
}
