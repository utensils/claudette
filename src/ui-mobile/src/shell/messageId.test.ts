import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { alreadyStored } from "./messageId";

const KEY_ERROR = "UNIQUE constraint failed: chat_messages.id";
const REFUSED = "That message id is already in use";

describe("alreadyStored", () => {
  it.each([KEY_ERROR, REFUSED])("reads %j as sent only for a repeat of an unanswered attempt", (message) => {
    expect(alreadyStored(message, true)).toBe(true);
    expect(alreadyStored(message, false)).toBe(false);
  });

  it("reads no other host error as sent", () => {
    expect(alreadyStored("The agent could not start", true)).toBe(false);
  });

  it("knows the text the host refuses a taken id with", () => {
    const attribution = readFileSync(join(process.cwd(), "../attribution.rs"), "utf8");
    expect(attribution).toContain(`"${REFUSED}"`);
  });
});
