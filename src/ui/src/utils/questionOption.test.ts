import type { TFunction } from "i18next";
import { describe, expect, it } from "vitest";
import { questionOptionLabel } from "./questionOption";

const t = ((key: string) => key) as unknown as TFunction<"chat">;

describe("questionOptionLabel", () => {
  it.each([
    ["allow_always", "agent_approval_always: Allow once"],
    ["something_new", "agent_approval_lasting: Allow once"],
    ["", "agent_approval_lasting: Allow once"],
    [undefined, "agent_approval_lasting: Allow once"],
    ["allow_once", "Allow once"],
    ["reject_once", "Allow once"],
    ["reject_always", "Allow once"],
  ])("says what an option of kind %s grants", (kind, shown) => {
    expect(questionOptionLabel(t, { label: "Allow once", optionId: "a", kind })).toBe(shown);
  });

  it("leaves an ordinary question's option alone", () => {
    expect(questionOptionLabel(t, { label: "Always" })).toBe("Always");
  });
});
