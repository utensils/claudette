import { describe, expect, it } from "vitest";
import i18n from "../../../i18n";
import type { ListedBot } from "../../../types/bots";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { builtins } from "../map/fixtures";
import { readWorkflow } from "../map";
import { botTrouble, localized, rowsOf, summaryOf, swapBot, troubledBots } from "./pageModel";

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

describe("troubled bots", () => {
  it("tells a missing bot from one waiting for approval and a broken one", () => {
    const bots = [
      bot("Planner"),
      bot("waiting", { approval: "needed", access: null }),
      bot("broken", { access: null }),
    ];
    expect(botTrouble(bots, "planner")).toBeNull();
    expect(botTrouble(bots, "nobody")).toBe("missing");
    expect(botTrouble(bots, "waiting")).toBe("approval");
    expect(botTrouble(bots, "broken")).toBe("unusable");
  });

  it("judges a handle by the bot that answers to it, not by an overridden one", () => {
    const bots = [bot("x", { source: "repository", shadowed_by: "app", access: null }), bot("x")];
    expect(botTrouble(bots, "x")).toBeNull();
  });

  it("lists each missing handle of a workflow once", () => {
    const found = troubledBots([bot("planner")], readWorkflow(planToPr));
    expect(found).toEqual([{ handle: "implementer", trouble: "missing" }]);
  });
});

describe("swapBot", () => {
  it("replaces the handle everywhere without repeating one, and leaves the original", () => {
    const swapped = swapBot(planToPr, "Implementer", "planner");
    expect(troubledBots([bot("planner")], readWorkflow(swapped))).toEqual([]);
    expect(troubledBots([bot("planner")], readWorkflow(planToPr))).toHaveLength(1);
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
    expect(summaryOf(readWorkflow(planToPr))).toEqual({ steps: 9, asks: 2, neverEdits: false });
  });

  it("claims no file is edited only when every step says so", () => {
    const read = { type: "agents", agents: [{ use: "reviewer" }], access: "review", on: { clean: "done" } };
    const neverEdits = (steps: Record<string, unknown>) =>
      summaryOf(readWorkflow({ id: "w", start: "review", steps: { ...steps, done: { type: "end" } } })).neverEdits;
    expect(neverEdits({ review: read })).toBe(true);
    expect(
      neverEdits({ review: read, check: { type: "command", command: "make check", on: { passed: "done" } } }),
    ).toBe(false);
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
