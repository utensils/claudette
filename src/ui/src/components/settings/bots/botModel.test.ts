import { describe, expect, it } from "vitest";
import type { Bot, BotPermission, ListedBot } from "../../../types/bots";
import {
  canChange,
  commandWarning,
  copyHandle,
  draftOf,
  draftProblems,
  duplicateOf,
  isValidHandle,
  levelsUpTo,
  needsConfirmation,
  newBot,
  promptParts,
  toSave,
} from "./botModel";

const bot = (over: Partial<Bot> = {}): Bot => ({
  ...newBot(),
  handle: "sec",
  instructions: { inline: "Look.", skill: null, command: null, builtin: null, append: null },
  ...over,
});
const listed = (b: Bot, over: Partial<ListedBot> = {}): ListedBot & { bot: Bot } => ({
  source: "app",
  handle: b.handle,
  issues: [],
  shadowed_by: null,
  unavailable: null,
  approval: "not_needed",
  access: b.permission,
  fingerprint: null,
  ...over,
  bot: b,
});
const ok = { otherHandles: [], builtins: ["reviewer"], accessConfirmed: true };

describe("handles", () => {
  it.each(["a", "Sec-2", "9lives", "a".repeat(64)])("accepts %s", (h) => expect(isValidHandle(h)).toBe(true));
  it.each(["", "-a", "a b", "a_b", "é", "a\n", "a".repeat(65)])("refuses %j", (h) =>
    expect(isValidHandle(h)).toBe(false),
  );

  it("copies to a free handle, ignoring case and keeping the length limit", () => {
    expect(copyHandle("sec", ["sec"])).toBe("sec-copy");
    expect(copyHandle("sec", ["SEC-COPY", "sec-copy-2"])).toBe("sec-copy-3");
    expect(copyHandle("no good", [])).toBe("bot-copy");
    const long = copyHandle("a".repeat(64), []);
    expect(isValidHandle(long)).toBe(true);
  });
});

describe("access", () => {
  it("asks for confirmation only above read-only and above what the bot had", () => {
    const cases: [BotPermission, BotPermission, boolean][] = [
      ["readonly", "readonly", false],
      ["review", "readonly", false],
      ["standard", "review", true],
      ["full", "review", true],
      ["full", "standard", true],
      ["full", "full", false],
      ["standard", "full", false],
    ];
    for (const [next, had, expected] of cases) expect(needsConfirmation(next, had), `${had}->${next}`).toBe(expected);
  });

  it("offers no level above the one asked for", () => {
    expect(levelsUpTo("readonly")).toEqual(["readonly"]);
    expect(levelsUpTo("standard")).toEqual(["readonly", "review", "standard"]);
  });
});

describe("duplicateOf", () => {
  it("does not carry a repository bot's raised access into an app bot", () => {
    const source = { source: "repository" } as const;
    expect(duplicateOf(listed(bot({ permission: "full" }), source), "n", []).permission).toBe("review");
    expect(duplicateOf(listed(bot({ permission: "readonly" }), source), "n", []).permission).toBe("readonly");
    expect(duplicateOf(listed(bot({ permission: "full" })), "n", []).permission).toBe("full");
  });
});

describe("draftProblems", () => {
  it("finds nothing wrong with a usable bot", () => expect(draftProblems(bot(), ok)).toEqual([]));

  it("reports each problem against its field, in form order", () => {
    const bad = bot({
      handle: "no good",
      instructions: { inline: " ", skill: null, command: null, builtin: null, append: "more" },
      timeout_minutes: 0,
    });
    expect(draftProblems(bad, { ...ok, accessConfirmed: false })).toEqual([
      { field: "handle", problem: "invalid" },
      { field: "instructions", problem: "missing" },
      { field: "access", problem: "unconfirmed" },
      { field: "timeout", problem: "zero" },
    ]);
  });

  it("compares handles ignoring case", () => {
    expect(draftProblems(bot(), { ...ok, otherHandles: ["SEC"] })).toEqual([{ field: "handle", problem: "taken" }]);
  });

  it("checks built-in briefs in both places one can be named, once the names are known", () => {
    const b = bot({
      instructions: { inline: null, skill: null, command: null, builtin: "nope", append: "builtin: gone" },
    });
    expect(draftProblems(b, ok)).toEqual([
      { field: "instructions", problem: "unknown_builtin", name: "nope" },
      { field: "instructions", problem: "unknown_builtin", name: "gone" },
    ]);
    expect(draftProblems(b, { ...ok, builtins: [] })).toEqual([]);
  });
});

describe("drafts", () => {
  it("drops an agent's own prompt, which the form cannot show", () => {
    const prompt = bot().instructions;
    const agent = { backend_id: "codex", model: "m", effort: "high" };
    const draft = draftOf(bot({ agent: { ...agent, prompt }, fallback: [{ ...agent, prompt }] }));
    expect(draft.agent).toEqual(agent);
    expect(draft.fallback).toEqual([agent]);
  });

  it("sends no picture for a blank one, and trims text", () => {
    expect(toSave(bot({ picture: { icon: "" } })).picture).toBeNull();
    expect(toSave(bot({ picture: { emoji: " 🔒 " } })).picture).toEqual({ emoji: "🔒" });
    expect(toSave(bot({ handle: " sec " })).handle).toBe("sec");
  });
});

it("lists every source a prompt names, so none is hidden from a review", () => {
  expect(
    promptParts({ inline: "a", skill: "b", command: null, builtin: " ", append: "c" }).map((p) => p.kind),
  ).toEqual(["inline", "skill", "append"]);
});

it("matches a slash-command warning to its agent", () => {
  const warnings = [{ issue: "command_prompt_not_native" as const, fallback: 1, name: "x" }];
  expect(commandWarning(warnings, null)).toBeNull();
  expect(commandWarning(warnings, 0)).toBeNull();
  expect(commandWarning(warnings, 1)).toBe("x");
  expect(commandWarning([{ issue: "command_prompt_not_native", name: "y" }], null)).toBe("y");
});

it("does not offer to change a duplicate, because that would change the first bot with its handle", () => {
  expect(canChange(listed(bot()))).toBe(true);
  expect(canChange(listed(bot(), { issues: [{ issue: "duplicate_handle", handle: "sec" }] }))).toBe(false);
  expect(canChange(listed(bot(), { source: "builtin" }))).toBe(false);
  expect(canChange(listed(bot(), { source: "repository" }))).toBe(false);
});
