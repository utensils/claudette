import { describe, expect, it } from "vitest";
import i18n from "../../../i18n";
import type { ListedBot } from "../../../types/bots";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { builtins } from "../map/fixtures";
import { readWorkflow } from "../map";
import { botTrouble, localized, rowsOf, summaryOf, swapBot, troubledBots, type BotView } from "./pageModel";

const planToPr = builtins.planToPr as unknown as WorkflowDefinition;

const bot = (handle: string, over: Partial<ListedBot> = {}): ListedBot => ({
  source: "app",
  handle,
  bot: null,
  issues: [],
  shadowed_by: null,
  unavailable: null,
  approval: "not_needed",
  access: "review",
  fingerprint: null,
  ...over,
});

const view = (bots: ListedBot[], partial = false): BotView => ({ bots, partial });

/** A review that only reads, and a check, both well formed. */
const reads = {
  type: "agents",
  stage: "in_flight",
  use: ["reviewer"],
  access: "read",
  report: "findings",
  on: { clean: "done", blocking: "done" },
};
const check = {
  type: "command",
  stage: "in_flight",
  run: ["make", "check"],
  needs_approval: false,
  on: { passed: "done", failed: "done" },
};
const flow = (steps: Record<string, unknown>, then = "ask_owner") =>
  readWorkflow({
    version: 1,
    id: "w",
    start: "review",
    defaults: { failed: { retry: 1, then } },
    steps: { ...steps, done: { type: "end", stage: "done" } },
  });

describe("troubled bots", () => {
  it("tells a missing bot from one waiting for approval and a broken one", () => {
    const bots = view([
      bot("Planner"),
      bot("waiting", { approval: "needed", access: null }),
      bot("broken", { access: null }),
    ]);
    expect(botTrouble(bots, "planner")).toBeNull();
    expect(botTrouble(bots, "nobody")).toBe("missing");
    expect(botTrouble(bots, "waiting")).toBe("approval");
    expect(botTrouble(bots, "broken")).toBe("unusable");
  });

  it("judges a handle by the bot that answers to it, not by an overridden one", () => {
    const bots = view([bot("x", { source: "repository", shadowed_by: "app", access: null }), bot("x")]);
    expect(botTrouble(bots, "x")).toBeNull();
  });

  it("lists each missing handle of a workflow once", () => {
    const found = troubledBots(view([bot("planner")]), readWorkflow(planToPr));
    expect(found).toEqual([{ handle: "implementer", trouble: "missing" }]);
  });

  it("calls no bot missing while the repository's bots cannot be read", () => {
    expect(troubledBots(view([], true), readWorkflow(planToPr))).toEqual([]);
  });
});

describe("swapBot", () => {
  it("replaces the handle everywhere without repeating one, and leaves the original", () => {
    const swapped = swapBot(planToPr, "Implementer", "planner");
    expect(troubledBots(view([bot("planner")]), readWorkflow(swapped))).toEqual([]);
    expect(troubledBots(view([bot("planner")]), readWorkflow(planToPr))).toHaveLength(1);
  });
});

describe("rows and summaries", () => {
  it("keys rows apart even with no id to go by", () => {
    const broken = {
      source: "app" as const,
      id: "",
      definition: null,
      raw_json: "{",
      issues: [],
      shadowed_by: null,
      origin_path: null,
    };
    expect(new Set(rowsOf([broken, broken]).map((r) => r.key)).size).toBe(2);
  });

  it("counts the steps and the questions on the usual path", () => {
    expect(summaryOf(readWorkflow(planToPr), null)).toEqual({
      steps: 9,
      gates: 2,
      asks: "usual",
      neverEdits: false,
    });
  });

  it("claims no file is edited only when every bot is known and can only read", () => {
    const known = (access: ListedBot["access"]) => view([bot("reviewer", { access })]);
    const neverEdits = (steps: Record<string, unknown>, bots: BotView | null) =>
      summaryOf(flow(steps), bots).neverEdits;
    expect(neverEdits({ review: reads }, known("review"))).toBe(true);
    expect(neverEdits({ review: reads }, known("readonly"))).toBe(true);
    expect(neverEdits({ review: reads }, known("standard"))).toBe(false);
    expect(neverEdits({ review: reads }, known("full"))).toBe(false);
    expect(neverEdits({ review: reads }, view([]))).toBe(false);
    expect(neverEdits({ review: reads }, view([], true))).toBe(false);
    expect(neverEdits({ review: reads }, null)).toBe(false);
    const chosen = { ...reads, use: undefined, choose: "lua:router" };
    expect(neverEdits({ review: chosen }, known("review"))).toBe(false);
    expect(neverEdits({ review: reads, check }, known("review"))).toBe(false);
  });

  it("says it never asks only when nothing can", () => {
    const asks = (steps: Record<string, unknown>, then?: string) => summaryOf(flow(steps, then), null).asks;
    // Any failure comes to the owner unless the workflow sends it elsewhere.
    expect(asks({ review: reads })).toBe("trouble");
    expect(asks({ review: reads }, "done")).toBe("never");
    expect(asks({ review: reads, check }, "done")).toBe("never");
    expect(asks({ review: { ...reads, max_rounds: 2 } }, "done")).toBe("trouble");
    expect(asks({ review: { ...reads, on: { clean: "done", blocking: "ask_owner" } } }, "done")).toBe("maybe");
    const gate = { type: "gate", stage: "in_flight", on: { approve: "done" } };
    expect(asks({ review: { ...reads, on: { clean: "done", blocking: "me" } }, me: gate }, "done")).toBe("maybe");
  });
});

describe("localized", () => {
  it("translates a built-in and nothing else, whatever its id", async () => {
    await i18n.changeLanguage("de");
    const t = i18n.getFixedT(null, "workflows");
    expect(localized(t, "builtin", planToPr).title).toBe("Vom Plan zum PR");
    expect(localized(t, "builtin", planToPr).steps.approve_plan.title).toBe("Plan freigeben");
    expect(localized(t, "app", planToPr)).toBe(planToPr);
    expect(localized(t, "repository", planToPr)).toBe(planToPr);
    await i18n.changeLanguage("en");
  });
});
