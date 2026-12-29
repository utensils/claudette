import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { alreadyStored, failed, freshIdState, takeId } from "./messageId";

// What the host answers a repeated message id with. Phones already released match on these texts, so they are
// wire format. `src-server/tests/message_id_retries.rs` pins which case gives which text.
const STORED = "UNIQUE constraint failed: chat_messages.id";
const RUNNING = "A send with this message_id is still in progress; retry in a moment";
const REFUSED = "That message id is already in use";

const OFFLINE = { kind: "offline", connection_id: "saved-1", message: "The connection dropped" };

it("the host still says exactly these texts", () => {
  const source = (path: string) => readFileSync(join(process.cwd(), "..", path), "utf8");
  expect(source("attribution.rs")).toContain(`f.write_str("${STORED}")`);
  expect(source("attribution.rs")).toContain("ClaimError::InProgress => f.write_str(SEND_IN_PROGRESS)");
  expect(source("ops/photos.rs")).toContain(`"${RUNNING}"`);
  expect(source("attribution.rs")).toContain(`f.write_str("${REFUSED}")`);
});

describe("the released phone (TestFlight build 4, commit 7abf6f499)", () => {
  // Copied from `src/ui-mobile/src/shell/messageId.ts` at 7abf6f499. Do NOT update with the current rule: a
  // released phone keeps these, and the host must keep answering in a way they read correctly.
  const BUILD_4_SENT = /UNIQUE constraint failed: chat_messages\.id/;
  const BUILD_4_KEEPS_ID = /still in progress/i;

  it("reads a stored message as sent", () => {
    expect(BUILD_4_SENT.test(STORED)).toBe(true);
  });

  it("keeps the id while the first send runs, and does not read it as sent", () => {
    expect(BUILD_4_KEEPS_ID.test(RUNNING)).toBe(true);
    expect(BUILD_4_SENT.test(RUNNING)).toBe(false);
  });

  it("reads a refused id as neither", () => {
    expect(BUILD_4_SENT.test(REFUSED)).toBe(false);
    expect(BUILD_4_KEEPS_ID.test(REFUSED)).toBe(false);
  });
});

describe("alreadyStored", () => {
  it("reads a stored message as sent only for a repeat of an unanswered attempt", () => {
    expect(alreadyStored(STORED, true)).toBe(true);
    expect(alreadyStored(STORED, false)).toBe(false);
  });

  it.each([RUNNING, REFUSED, "The agent could not start"])("never reads %j as sent", (message) => {
    expect(alreadyStored(message, true)).toBe(false);
  });
});

it("keeps the id through a lost reply and an 'in progress' answer, and takes a new one after a refusal", () => {
  const state = freshIdState();
  const { id } = takeId(state);
  failed(state, OFFLINE);
  expect(takeId(state)).toEqual({ id, repeat: true });
  failed(state, RUNNING);
  expect(takeId(state)).toEqual({ id, repeat: true });
  failed(state, REFUSED);
  expect(takeId(state).id).not.toBe(id);
});
