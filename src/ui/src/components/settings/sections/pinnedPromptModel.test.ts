import { describe, expect, it } from "vitest";
import type { PinnedPrompt } from "../../../services/tauri";
import { pinnedPromptBehaviour } from "../../chat/pinnedPromptPills";
import {
  EMPTY_FIELDS,
  PILL_COUNT,
  behaviourOf,
  buildPinnedList,
  decodeTri,
  duplicateName,
  encodeTri,
  fieldsEqual,
  fieldsOf,
  headBefore,
  moveWithinScope,
  validateFields,
} from "./pinnedPromptModel";

function p(id: number, name: string, over: Partial<PinnedPrompt> = {}): PinnedPrompt {
  return {
    id,
    repo_id: null,
    display_name: name,
    prompt: `body ${name}`,
    auto_send: false,
    plan_mode: null,
    fast_mode: null,
    thinking_enabled: null,
    chrome_enabled: null,
    new_session: false,
    model: null,
    model_provider: null,
    sort_order: id,
    created_at: "2026-01-01T00:00:00Z",
    ...over,
  };
}

describe("buildPinnedList", () => {
  it("lists globals in order with pill slots, then More", () => {
    const globals = Array.from({ length: 7 }, (_, i) => p(i + 1, `g${i}`));
    const list = buildPinnedList([], globals, null);
    expect(list.map((e) => e.slot)).toEqual([1, 2, 3, 4, 5, 0, 0]);
    expect(PILL_COUNT).toBe(5);
    expect(list.every((e) => e.scope === "global")).toBe(true);
  });

  it("puts repository prompts first and drops shadowed globals' slots", () => {
    const repo = [p(10, "Run tests", { repo_id: "r" })];
    const globals = [p(1, "Run tests"), p(2, "Review")];
    const list = buildPinnedList(repo, globals, "r");
    expect(list.map((e) => [e.prompt.id, e.scope, e.slot, e.shadowed])).toEqual([
      [10, "repo", 1, false],
      [2, "global", 2, false],
      [1, "global", null, true],
    ]);
  });
});

describe("headBefore", () => {
  it("marks scope changes, the More cut and the shadowed tail", () => {
    const repo = [p(10, "a", { repo_id: "r" })];
    const globals = [p(1, "b"), p(2, "c"), p(3, "d"), p(4, "e"), p(5, "f"), p(6, "g"), p(7, "a")];
    const list = buildPinnedList(repo, globals, "r");
    const heads = list.map((_, i) => headBefore(list, i, true));
    expect(heads).toEqual(["repo", "global", null, null, null, "more", null, "shadowed"]);
  });

  it("only adds the More cut without a repository scope", () => {
    const list = buildPinnedList([], Array.from({ length: 6 }, (_, i) => p(i + 1, `g${i}`)), null);
    expect(list.map((_, i) => headBefore(list, i, false))).toEqual([null, null, null, null, null, "more"]);
  });
});

describe("behaviour and reorder", () => {
  it("prefers new chat over send over insert", () => {
    expect(behaviourOf({ new_session: true, auto_send: true })).toBe("new-chat");
    expect(behaviourOf({ new_session: false, auto_send: true })).toBe("send");
    expect(behaviourOf({ new_session: false, auto_send: false })).toBe("insert");
  });

  it("moves within one scope and ignores no-ops", () => {
    const list = [p(1, "a"), p(2, "b"), p(3, "c")];
    expect(moveWithinScope(list, 3, 0)?.map((x) => x.id)).toEqual([3, 1, 2]);
    expect(moveWithinScope(list, 1, 0)).toBeNull();
    expect(moveWithinScope(list, 1, 3)).toBeNull();
    expect(moveWithinScope(list, 99, 0)).toBeNull();
  });
});

describe("fields", () => {
  it("round-trips tri-state values", () => {
    for (const v of [null, true, false] as const) expect(decodeTri(encodeTri(v))).toBe(v);
  });

  it("validates name, uniqueness and body", () => {
    const names = new Set(["Taken"]);
    expect(validateFields({ ...EMPTY_FIELDS, prompt: "x" }, names)).toBe("name_required");
    expect(validateFields({ ...EMPTY_FIELDS, display_name: " Taken ", prompt: "x" }, names)).toBe("name_unique");
    expect(validateFields({ ...EMPTY_FIELDS, display_name: "New" }, names)).toBe("prompt_required");
    expect(validateFields({ ...EMPTY_FIELDS, display_name: "New", prompt: "x" }, names)).toBeNull();
  });

  it("compares every persisted field", () => {
    const base = fieldsOf(p(1, "a"));
    expect(fieldsEqual(base, { ...base })).toBe(true);
    expect(fieldsEqual(base, { ...base, model: "opus" })).toBe(false);
    expect(fieldsEqual(base, { ...base, new_session: true })).toBe(false);
    expect(fieldsEqual(base, { ...base, chrome_enabled: false })).toBe(false);
  });

  it("names duplicates without collisions", () => {
    const copy = (n: string) => `${n} copy`;
    expect(duplicateName("A", new Set(), copy)).toBe("A copy");
    expect(duplicateName("A", new Set(["A copy"]), copy)).toBe("A copy 2");
  });
});

describe("behaviourOf shares the composer rule", () => {
  it("is the composer pill function itself", () => {
    expect(behaviourOf).toBe(pinnedPromptBehaviour);
  });
});
