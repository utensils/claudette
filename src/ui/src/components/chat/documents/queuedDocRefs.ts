import { composeMessageWithRefs, isChoiceRef, parseMessageRefs } from "./composerRefs";

/**
 * Queued messages hold the composed text (typed text plus document blocks).
 * The queue shows and edits only the typed text; the blocks ride along.
 */
export function splitQueuedContent(content: string): { text: string; refCount: number } {
  const parsed = parseMessageRefs(content);
  return { text: parsed.text, refCount: parsed.refs.length };
}

/** How many of a queued message's references are choices. */
export function countQueuedChoices(content: string): number {
  return parseMessageRefs(content).refs.filter(isChoiceRef).length;
}

/** The queued message after its typed text was edited: same references. */
export function rejoinQueuedContent(original: string, editedText: string): string {
  return composeMessageWithRefs(editedText, parseMessageRefs(original).refs);
}
