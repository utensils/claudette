/**
 * Who a chat message is for, when it is for bots.
 *
 * The bots travel in the message text as one trailing block, as document
 * references do, so every place that holds a message (the queue, a queued
 * edit, prompt history) keeps them without knowing about bots. Whatever sends
 * a message asks `parseBotMessage` first. The block itself never reaches an
 * agent: the bots get `body`, and the chat's agent gets nothing.
 */
import { encodePayload } from "../documents/docRefBlock";

export const BOTS_OPEN = "<claudette-bots>";
export const BOTS_CLOSE = "</claudette-bots>";

/** The most bots one message may call. */
export const MAX_BOTS_PER_MESSAGE = 5;

export interface BotRef {
  handle: string;
  /** What the bot is called; the handle when it has no name. */
  name: string;
}

export interface BotMessage {
  /** The message for the bots: typed text and any document blocks. */
  body: string;
  bots: BotRef[];
}

const TRAILING = new RegExp(`(?:^|\\n\\n)${BOTS_OPEN}\\n([^\\n]*)\\n${BOTS_CLOSE}$`);

/** Handles ignore case, as in Rust's `handle_key`. */
export function sameBot(a: string, b: string): boolean {
  return a.toLowerCase() === b.toLowerCase();
}

/** `body` addressed to `bots`; without bots, `body` unchanged. */
export function composeBotMessage(body: string, bots: readonly BotRef[]): string {
  if (bots.length === 0) return body;
  const payload = encodePayload({ bots: bots.map(({ handle, name }) => ({ handle, name })) });
  const block = `${BOTS_OPEN}\n${payload}\n${BOTS_CLOSE}`;
  const text = body.replace(/\s+$/, "");
  return text === "" ? block : `${text}\n\n${block}`;
}

function parseBots(line: string): BotRef[] | null {
  let raw: unknown;
  try {
    raw = JSON.parse(line);
  } catch {
    return null;
  }
  const list = (raw as { bots?: unknown } | null)?.bots;
  if (!Array.isArray(list) || list.length === 0) return null;
  const bots: BotRef[] = [];
  for (const item of list as unknown[]) {
    const { handle, name } = (item ?? {}) as { handle?: unknown; name?: unknown };
    if (typeof handle !== "string" || handle === "" || typeof name !== "string") return null;
    bots.push({ handle, name });
  }
  return bots;
}

/** The message and its bots, or null for a message to the chat's agent. */
export function parseBotMessage(content: string): BotMessage | null {
  const trimmed = content.trim();
  if (!trimmed.endsWith(BOTS_CLOSE)) return null;
  const match = TRAILING.exec(trimmed);
  const bots = match && parseBots(match[1]);
  if (!match || !bots) return null;
  return { body: trimmed.slice(0, match.index), bots };
}

export function isBotMessage(content: string): boolean {
  return parseBotMessage(content) !== null;
}
