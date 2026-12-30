import { describe, expect, it } from "vitest";
import { MAX_OPTION_NAME, agentOptionName, lastingOptionLabel } from "./agentOptionName";

describe("agentOptionName", () => {
  it("shows hidden characters and keeps to one line", () => {
    expect(agentOptionName(" Allow\n git push ")).toBe("Allow git push");
    expect(agentOptionName("Allow \u202eecno")).toBe("Allow \u27e8U+202E\u27e9ecno");
  });

  it("is empty when nothing would show", () => {
    for (const name of [null, undefined, "", "  ", "\u200b\u2060", "\u3164 \u2800"]) expect(agentOptionName(name)).toBe("");
  });

  it("is cut when long", () => {
    expect(agentOptionName("a".repeat(MAX_OPTION_NAME))).toBe("a".repeat(MAX_OPTION_NAME));
    expect(agentOptionName("a".repeat(5000))).toBe(`${"a".repeat(MAX_OPTION_NAME - 1)}…`);
  });
});

describe("lastingOptionLabel", () => {
  it("says what the option grants before the agent's name for it", () => {
    expect(lastingOptionLabel("Always allow", "Allow once")).toBe("Always allow: Allow once");
    expect(lastingOptionLabel("Always allow", "always allow")).toBe("Always allow");
    expect(lastingOptionLabel("Always allow", "\u200b")).toBe("Always allow");
  });
});
