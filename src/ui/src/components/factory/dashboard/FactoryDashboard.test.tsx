// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getFactoryInsights: vi.fn(),
  getFactoryStatus: vi.fn(),
  getFactoryUsage: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) =>
      opts ? `${key}${JSON.stringify(opts)}` : key,
    i18n: { language: "en" },
  }),
}));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../../stores/useAppStore";
import type { FactoryInsights, FactoryUsage } from "../../../types/factory";
import { makeFactory, makeRun, makeRunSummary, makeSnapshot, makeSummary, makeTask } from "../testFixtures";
import { FactoryDashboard } from "./FactoryDashboard";

let root: Root;
let container: HTMLElement;
const NOW = Date.parse("2026-11-27T12:00:00Z");
const iso = (minutesAgo: number) => new Date(NOW - minutesAgo * 60_000).toISOString();

function usage(over: Partial<FactoryUsage> = {}): FactoryUsage {
  return {
    spent_usd: 0,
    estimated_usd: 0,
    input_tokens: 0,
    output_tokens: 0,
    cache_read_tokens: 0,
    by_role: [],
    by_task: [],
    ...over,
  };
}

function insights(over: Partial<FactoryInsights> = {}): FactoryInsights {
  return {
    factory_id: "f1",
    by_run: [],
    lead_without_run: { turns: 0, cost: 0, estimated_cost: 0, unpriced_turns: 0, tokens: 0 },
    spend_by_hour: [],
    timeline: [],
    ...over,
  };
}

async function flush() {
  for (let i = 0; i < 3; i++) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

async function render(visible = true) {
  await act(async () => {
    root.render(<FactoryDashboard factoryId="f1" visible={visible} />);
  });
  await flush();
}

const text = () => container.textContent ?? "";

describe("FactoryDashboard", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
    vi.setSystemTime(NOW);
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.getFactoryStatus.mockResolvedValue(makeSnapshot());
    mocks.getFactoryUsage.mockResolvedValue(usage());
    mocks.getFactoryInsights.mockResolvedValue(insights());
    useAppStore.setState({
      factories: [makeFactory("f1")],
      tasksByFactory: { f1: [] },
      runsByFactory: { f1: [] },
      statusByFactory: {},
      usageByFactory: {},
      insightsByFactory: {},
      insightsErrors: {},
      usageErrors: {},
      statusErrors: {},
      factoryErrors: {},
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.useRealTimers();
  });

  it("shows loading until the snapshot, usage and insights arrive", async () => {
    mocks.getFactoryInsights.mockReturnValue(new Promise(() => {}));
    await render();
    expect(container.querySelector('[role="status"]')?.textContent).toBe("loading");
    expect(mocks.getFactoryStatus).toHaveBeenCalledWith("f1");
    expect(mocks.getFactoryUsage).toHaveBeenCalledWith("f1");
  });

  it("shows a failed load with a retry that reloads", async () => {
    mocks.getFactoryInsights.mockRejectedValue({ code: "db", message: "locked" });
    await render();
    const alert = container.querySelector('[role="alert"]')!;
    expect(alert.textContent).toContain('dashboard.load_error{"message":"locked"}');
    mocks.getFactoryInsights.mockResolvedValue(insights());
    await act(async () => alert.querySelector("button")!.click());
    await flush();
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(text()).toContain("dashboard.progress");
  });

  it("shows a failed usage load instead of loading forever", async () => {
    mocks.getFactoryUsage.mockRejectedValue({ code: "db", message: "usage locked" });
    await render();
    const alert = container.querySelector('[role="alert"]')!;
    expect(alert.textContent).toContain('dashboard.load_error{"message":"usage locked"}');
    expect(container.querySelector('[role="status"]')).toBeNull();
    mocks.getFactoryUsage.mockResolvedValue(usage());
    await act(async () => alert.querySelector("button")!.click());
    await flush();
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(text()).toContain("dashboard.progress");
  });

  it("says nothing has run yet and prices nothing as a dash, not $0.00", async () => {
    await render();
    expect(text()).toContain("dashboard.empty");
    expect(text()).toContain("header.spend_none");
    expect(text()).toContain("dashboard.spend_unpriced");
    expect(text()).not.toContain("$0.00");
  });

  it("counts running workers against the worker limit, never the lead", async () => {
    const snap = makeSnapshot({}, {
      active_runs: [
        makeRunSummary("lead", null, { role_kind: "lead", status: "running" }),
        makeRunSummary("w", "t1", { role_kind: "implement", status: "running" }),
      ],
    });
    snap.spend.active_workers = 1;
    snap.spend.max_workers = 4;
    mocks.getFactoryStatus.mockResolvedValue(snap);
    await render();
    const first = container.querySelector("ul[aria-label='dashboard.tiles_aria'] li")!.textContent;
    expect(first).toContain("1 / 4");
    expect(first).toContain('dashboard.tile_workers{"count":1}');
  });

  it("derives the tiles, marks the estimated part, and draws the budget line", async () => {
    useAppStore.setState({
      factories: [makeFactory("f1", { budget_usd: 50 })],
      tasksByFactory: {
        f1: [
          makeTask("a", "f1", { title: "Alpha", stage: "done", created_at: iso(120) }),
          makeTask("b", "f1", { title: "Beta", stage: "in_flight", created_at: iso(120) }),
        ],
      },
      runsByFactory: {
        f1: [
          makeRun("ia", "a", { created_at: iso(100), started_at: iso(100), finished_at: iso(80) }),
          makeRun("ra", "a", {
            role_kind: "review",
            created_at: iso(79),
            started_at: iso(79),
            finished_at: iso(70),
            report: { verdict: "approve", blocking: [], nits: [], risksChecked: [], summary: "" },
          }),
          makeRun("ib", "b", { created_at: iso(60), started_at: iso(60), finished_at: null, status: "running" }),
          makeRun("fb", "b", { role_kind: "fix", created_at: iso(30), started_at: iso(30), finished_at: iso(20) }),
        ],
      },
    });
    mocks.getFactoryStatus.mockResolvedValue(
      makeSnapshot({ in_flight: [makeSummary("b")], done: [makeSummary("a")] }),
    );
    mocks.getFactoryUsage.mockResolvedValue(
      usage({
        spent_usd: 12.5,
        estimated_usd: 2.5,
        input_tokens: 1000,
        output_tokens: 500,
        cache_read_tokens: 3000,
        by_role: [
          { role_kind: "implement", model: "gpt", harness: "codex_app_server", turns: 3, cost: 2.5, estimated_cost: 2.5, tokens: 900 },
          { role_kind: "lead", model: "opus", harness: "claude_code", turns: 2, cost: 10, estimated_cost: 0, tokens: 600 },
        ],
        by_task: [{ task_id: "a", cost: 2.5, estimated_cost: 2.5, tokens: 900, runs: 2, fix_rounds: 0 }],
      }),
    );
    mocks.getFactoryInsights.mockResolvedValue(
      insights({
        spend_by_hour: [
          { hour: "2026-11-27T10:00:00Z", turns: 2, cost: 10, estimated_cost: 0, unpriced_turns: 0, tokens: 600 },
          { hour: "2026-11-27T11:00:00Z", turns: 3, cost: 2.5, estimated_cost: 2.5, unpriced_turns: 0, tokens: 900 },
        ],
        timeline: [
          { id: 1, kind: "stage_changed", task_id: "a", run_id: null, created_at: iso(100), from: "backlog", to: "in_flight", action_id: null, summary: "" },
          { id: 2, kind: "stage_changed", task_id: "a", run_id: null, created_at: iso(70), from: "in_review", to: "awaiting_approval", action_id: null, summary: "" },
          { id: 3, kind: "stage_changed", task_id: "a", run_id: null, created_at: iso(65), from: "awaiting_approval", to: "done", action_id: null, summary: "" },
        ],
      }),
    );
    await render();

    const tiles = [...container.querySelectorAll("ul[aria-label='dashboard.tiles_aria'] li")].map((li) => li.textContent);
    expect(tiles[1]).toContain("1 / 2");
    expect(tiles[2]).toContain("$12.50");
    expect(tiles[2]).toContain('dashboard.tile_spent_estimated{"amount":"$2.50"}');
    expect(tiles[3]).toContain('dashboard.tile_tokens_cached{"share":"75%"}');
    expect(tiles[4]).toContain("0.5");
    expect(tiles[5]).toContain('duration.m{"m":30}');
    expect(tiles[6]).toContain("100%");

    // The estimated row is marked "est.", the reported one is not.
    expect(text()).toContain('header.spend_estimated{"amount":"$2.50"}');
    expect(text()).toContain("dashboard.harness_codex · gpt");
    expect(container.querySelector("[data-budget-line]")).not.toBeNull();
    expect(text()).toContain('dashboard.budget{"amount":"$50.00"}');
    // Per-task progress row.
    const alpha = container.querySelector('tr[data-task-id="a"]')!.textContent!;
    expect(alpha).toContain('duration.m{"m":30}');
    expect(alpha).toContain("dashboard.first_pass_passed");
    // An estimated task cost is marked in the table and in the top-tasks bars.
    expect(alpha).toContain('header.spend_estimated{"amount":"$2.50"}');
    const topTasks = [...container.querySelectorAll("ul[aria-label='dashboard.top_tasks'] li")].map((li) => li.textContent);
    expect(topTasks).toEqual(['Alphaheader.spend_estimated{"amount":"$2.50"}']);
    // The agents table counts stopped and still-running runs so rows add up.
    expect(text()).toContain("run_status.stopped");
    expect(text()).toContain("dashboard.col_active");
    // The agents table groups by role and model.
    expect(text()).toContain("dashboard.agents");
    expect(text()).not.toContain("dashboard.empty");
  });

  it("does not load while hidden behind another tab", async () => {
    await render(false);
    expect(mocks.getFactoryInsights).not.toHaveBeenCalled();
  });
});
