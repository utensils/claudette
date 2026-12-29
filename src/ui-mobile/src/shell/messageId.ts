import { newMessageId, toRpcError } from "../client";

/**
 * The id a send carries, and whether a retry may reuse it. The host saves the message under the client's id,
 * so the same id again is answered "already stored" when the first attempt landed. That is only safe to
 * read as "sent" when the outcome of the first attempt was unknown (no reply came back). After any error
 * the host did reply with, the message may be stored but its agent never ran, so a retry takes a new id.
 */
export interface MessageIdState {
  id: string | null;
  /** The last attempt got no reply: it may or may not have landed. */
  unknown: boolean;
}

export const freshIdState = (): MessageIdState => ({ id: null, unknown: false });

/** The id for the next attempt, and whether this attempt repeats an earlier one of unknown outcome. */
export function takeId(state: MessageIdState): { id: string; repeat: boolean } {
  if (state.id !== null && state.unknown) return { id: state.id, repeat: true };
  state.id = newMessageId();
  state.unknown = false;
  return { id: state.id, repeat: false };
}

/** The host's wording while the first photo send with this id is still running (A3): retry shortly, same id. */
const STILL_RUNNING = /still in progress/i;

/** Record how an attempt failed, so the next one reuses the id only when it should. */
export function failed(state: MessageIdState, error: unknown): void {
  const e = toRpcError(error);
  state.unknown = e.kind === "offline" || STILL_RUNNING.test(e.message);
}

/** The attempt went through (or was recognised as having): the next message starts afresh. */
export function settled(state: MessageIdState): void {
  state.id = null;
  state.unknown = false;
}

/**
 * The host's two ways to say a message id is taken: the key error of a host from before messages had
 * authors, and the refusal of one that records who sent each message (`ClaimError::MessageIdTaken` in
 * `src/attribution.rs`), which answers before it tries to store the row.
 */
const ID_TAKEN = /UNIQUE constraint failed: chat_messages\.id|That message id is already in use/;

/**
 * Whether a plain `send_chat_message` failure only says the first attempt already reached the host. Counts
 * only for a repeat of an attempt whose outcome was unknown, and only for the host's exact texts.
 */
export function alreadyStored(error: unknown, repeat: boolean): boolean {
  return repeat && ID_TAKEN.test(toRpcError(error).message);
}
