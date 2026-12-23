import { composeBotMessage, parseBotMessage, type BotRef } from "../bots/botMessage";
import { composeMessageWithRefs, isChoiceRef, parseMessageRefs } from "./composerRefs";

/**
 * Queued messages hold the composed text (typed text plus document blocks).
 * The queue shows and edits only the typed text; the blocks ride along, and so
 * do the bots a message is for.
 */
export function splitQueuedContent(content: string): { text: string; refCount: number } {
  const parsed = parseMessageRefs(parseBotMessage(content)?.body ?? content);
  return { text: parsed.text, refCount: parsed.refs.length };
}

/** The bots a queued message is for; none for the chat's agent. */
export function queuedBots(content: string): BotRef[] {
  return parseBotMessage(content)?.bots ?? [];
}

/** How many of a queued message's references are choices. */
export function countQueuedChoices(content: string): number {
  return parseMessageRefs(parseBotMessage(content)?.body ?? content).refs.filter(isChoiceRef).length;
}

/** The queued message after its typed text was edited: same references, and
 *  still for the same bots. */
export function rejoinQueuedContent(original: string, editedText: string): string {
  const forBots = parseBotMessage(original);
  const { refs } = parseMessageRefs(forBots?.body ?? original);
  return composeBotMessage(composeMessageWithRefs(editedText, refs), forBots?.bots ?? []);
}
