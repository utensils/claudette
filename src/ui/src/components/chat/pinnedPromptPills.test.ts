import { describe, expect, it } from "vitest";
import {
  MAX_PINNED_PROMPT_PILLS,
  pinnedPromptBehaviour,
  splitPinnedPromptPills,
} from "./pinnedPromptPills";

describe("splitPinnedPromptPills", () => {
  it("shows every prompt as a pill up to the limit", () => {
    expect(splitPinnedPromptPills([1, 2, 3])).toEqual({ pills: [1, 2, 3], overflow: [] });
    const five = [1, 2, 3, 4, 5];
    expect(splitPinnedPromptPills(five)).toEqual({ pills: five, overflow: [] });
  });

  it("moves the rest to the overflow, keeping their order", () => {
    const list = [1, 2, 3, 4, 5, 6, 7, 8];
    expect(MAX_PINNED_PROMPT_PILLS).toBe(5);
    expect(splitPinnedPromptPills(list)).toEqual({
      pills: [1, 2, 3, 4, 5],
      overflow: [6, 7, 8],
    });
    expect(splitPinnedPromptPills(list, 2).overflow).toEqual([3, 4, 5, 6, 7, 8]);
  });
});

describe("pinnedPromptBehaviour", () => {
  it("maps the pin's flags to the click behaviour", () => {
    expect(pinnedPromptBehaviour({ new_session: true, auto_send: true })).toBe("new-chat");
    expect(pinnedPromptBehaviour({ new_session: true, auto_send: false })).toBe("new-chat");
    expect(pinnedPromptBehaviour({ new_session: false, auto_send: true })).toBe("send");
    expect(pinnedPromptBehaviour({ new_session: false, auto_send: false })).toBe("insert");
  });
});
