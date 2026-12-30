// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  pauseFactory: vi.fn(),
  resumeFactory: vi.fn(),
  completeFactory: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  getFactoryStatus: vi.fn(),
  getFactoryUsage: vi.fn(),
  getFactoryOverview: vi.fn(),
  openUrl: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) =>
      opts ? `${key}${JSON.stringify(opts)}` : key,
    i18n: { language: "en" },
  }),
}));
vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../stores/useAppStore";
import type { FactoryViewTab } from "../../stores/slices/factorySlice";
import type { Factory, FactoryStatusSnapshot, FactoryUsage } from "../../types/factory";
import { FactoryHeader } from "./FactoryHeader";
import { makeNext, makeOverview } from "./overview/overviewFixtures";
import { resetOverviewCache } from "./overview/useFactoryOverview";
import { makeFactory, makeRunSummary, makeSnapshot, makeSummary } from "./testFixtures";

let root: Root;
let container: HTMLElement;

function usage(over: Partial<FactoryUsage>): FactoryUsage {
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

async function render(
  snapshot?: FactoryStatusSnapshot,
  u?: FactoryUsage,
  tab: FactoryViewTab = "board",
  factoryOver: Partial<Factory> = {},
) {
  useAppStore.setState({
    statusByFactory: snapshot ? { f1: snapshot } : {},
    usageByFactory: u ? { f1: u } : {},
  });
  const onTab = vi.fn();
  await act(async () => {
    root.render(<FactoryHeader factory={makeFactory("f1", factoryOver)} tab={tab} onTab={onTab} />);
  });
  return onTab;
}

/** The overview the tile reads, with this spend: the header shows the same figure. */
function overviewSpending(spent_usd: number) {
  mocks.getFactoryOverview.mockResolvedValue(
    makeOverview({ spend: { spent_usd, budget_usd: null, projected_usd: null, over_budget: false } }),
  );
}

const stats = () => container.querySelector("ul")?.textContent ?? "";
const stat = (name: string) => (container.querySelector(`[data-stat="${name}"]`)?.textContent ?? "").trim();

describe("FactoryHeader", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    resetOverviewCache();
    mocks.getFactoryOverview.mockResolvedValue(makeOverview({ lead: { ...makeOverview().lead, state: "working" } }));
    mocks.getFactory.mockResolvedValue(makeFactory("f1"));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    useAppStore.setState({ factories: [makeFactory("f1")], factoryErrors: {}, statusErrors: {} });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("counts workers against max_workers, tasks done of total, and a dash while nothing is priced", async () => {
    const snap = makeSnapshot(
      { backlog: [makeSummary("a")], in_flight: [makeSummary("b")], done: [makeSummary("c"), makeSummary("d")] },
      { active_runs: [makeRunSummary("r", "b"), makeRunSummary("lead", null, { role_kind: "lead" })] },
    );
    snap.spend.active_workers = 1;
    snap.spend.max_workers = 4;
    await render(snap);

    // One number for the workers, the same one the capacity limit uses: no
    // "1 agent running" beside "0 / 4 workers". The lead is its own item.
    expect(stat("agents")).toBe('header.workers_busy{"busy":1,"max":4}');
    expect(stat("done")).toBe('header.done{"done":2,"total":4}');
    expect(stat("spend")).toBe("header.spend_none");
    expect(stats()).not.toContain("header.agents_running");
    expect(stat("lead")).toContain("header.lead_working");
  });

  it("shows no busy workers when only the lead is running, and says the lead is held", async () => {
    await render(
      makeSnapshot({}, { active_runs: [makeRunSummary("lead", null, { role: "lead", role_kind: "lead" })], lead_wakes_held: true }),
    );
    expect(stat("agents")).toBe('header.workers_busy{"busy":0,"max":3}');
    expect(stat("lead")).toContain("header.lead_held");
  });

  it("names the lead's state for a draft, a paused and an ended factory", async () => {
    await render(makeSnapshot({}, { status: "paused", never_started: true }));
    expect(stat("lead")).toContain("header.lead_not_started");
    await act(async () => root.unmount());
    root = createRoot(container);
    await render(makeSnapshot({}, { status: "paused" }));
    expect(stat("lead")).toContain("header.lead_paused");
    await act(async () => root.unmount());
    root = createRoot(container);
    await render(makeSnapshot({}, { status: "completed" }));
    expect(stat("lead")).toContain("header.lead_ended");
    expect(stats()).not.toContain("header.lead_stopped");
  });

  it("says spend against the budget when there is one", async () => {
    const snap = makeSnapshot();
    snap.spend.budget_usd = 60;
    overviewSpending(28.52);
    await render(snap, usage({ spent_usd: 28.52 }));
    expect(stat("spend")).toContain("$28.52");
    expect(stat("spend")).toContain("$60.00");
    expect(stat("spend")).toContain("header.spend_of");
  });

  it("shows the overview's spend, the figure the Spend tile reads, not an older usage read", async () => {
    mocks.getFactoryOverview.mockResolvedValue(
      makeOverview({ spend: { spent_usd: 0.87, budget_usd: 20, projected_usd: null, over_budget: false } }),
    );
    await render(makeSnapshot(), usage({ spent_usd: 0.43 }));
    expect(stat("spend")).toContain("$0.87");
    expect(stat("spend")).not.toContain("$0.43");
  });

  it("falls back to the usage spend while the overview is not loaded", async () => {
    mocks.getFactoryOverview.mockRejectedValue(new Error("not yet"));
    await render(makeSnapshot(), usage({ spent_usd: 3.21 }));
    expect(stat("spend")).toContain("$3.21");
  });

  it("does not say the lead is idle while something is queued for a slot", async () => {
    mocks.getFactoryOverview.mockResolvedValue(makeOverview({ up_next: [makeNext("q1", { kind: "slot" })] }));
    await render(makeSnapshot());
    expect(stat("lead")).toContain("header.lead_waiting_for_run");
    expect(stat("lead")).not.toContain("header.lead_idle");
  });

  it("says the lead is idle, not waiting for a run, when nothing runs or is queued", async () => {
    mocks.getFactoryOverview.mockResolvedValue(makeOverview());
    await render(makeSnapshot());
    expect(stat("lead")).toContain("header.lead_idle");
    expect(stat("lead")).not.toContain("header.lead_waiting_for_run");
  });

  it("marks spend estimated when any part of it is, and plain when none is", async () => {
    overviewSpending(12.5);
    await render(makeSnapshot(), usage({ spent_usd: 12.5, estimated_usd: 2 }));
    expect(stats()).toContain("header.spend_estimated");
    expect(stats()).toContain("$12.50");

    await render(makeSnapshot(), usage({ spent_usd: 12.5, estimated_usd: 0 }));
    expect(stats()).not.toContain("header.spend_estimated");
    expect(stats()).toContain("$12.50");
  });

  it("says in words why new work is not starting", async () => {
    for (const blocked_by of ["not_active", "at_capacity", "over_budget"] as const) {
      const snap = makeSnapshot();
      snap.spend.allowed = false;
      snap.spend.blocked_by = blocked_by;
      await render(snap);
      expect(container.querySelector('[role="status"]')?.textContent).toContain(`blocked.${blocked_by}`);
    }
    await render(makeSnapshot());
    expect(container.querySelector('[role="status"]')).toBeNull();
  });

  it("says the lead's wakes are held after the owner stopped it", async () => {
    await render(makeSnapshot({}, { lead_wakes_held: true }));
    expect(container.querySelector('[data-testid="wakes-held"]')?.textContent).toBe("header.wakes_held");
    await render(makeSnapshot({}, { lead_wakes_held: false }));
    expect(container.querySelector('[data-testid="wakes-held"]')).toBeNull();
  });

  it("says a paused factory paused because the person who started it lost access", async () => {
    const note = () => container.querySelector('[data-testid="paused-starter-removed"]');
    await render(makeSnapshot({}, { status: "paused", pause_reason: "starter_removed" }));
    expect(note()?.textContent).toBe("header.paused_starter_removed");
    await render(makeSnapshot({}, { status: "paused" }));
    expect(note()).toBeNull();
    await render(makeSnapshot({}, { status: "active", pause_reason: "starter_removed" }));
    expect(note()).toBeNull();
  });

  it("says the budget is reached, the lead is not woken, and how to raise it", async () => {
    const held = makeSnapshot({}, { budget_wakes_held: true });
    held.spend = { ...held.spend, allowed: false, blocked_by: "over_budget", spent_usd: 12, budget_usd: 10 };
    await render(held);
    const note = container.querySelector('[data-testid="budget-held-header"]')!;
    expect(note.textContent).toContain('header.budget_held{"spent":"$12.00","budget":"$10.00"}');
    expect(note.textContent).toContain("claudette factory settings f1 --budget <USD>");
    expect(note.textContent).toContain("--clear-budget");
    // It replaces the shorter "budget reached" line; one status, not two.
    expect(container.querySelectorAll('[role="status"]')).toHaveLength(1);

    // A paused factory at its budget says both.
    held.spend.blocked_by = "not_active";
    await render(held);
    const lines = [...container.querySelectorAll('[role="status"]')].map((n) => n.textContent ?? "");
    expect(lines).toHaveLength(2);
    expect(lines.some((l) => l.includes("blocked.not_active"))).toBe(true);

    // An older backend, or a factory under its budget, shows the old line only.
    const old = makeSnapshot();
    old.spend = { ...old.spend, allowed: false, blocked_by: "over_budget" };
    await render(old);
    expect(container.querySelector('[data-testid="budget-held-header"]')).toBeNull();
    expect(container.querySelector('[role="status"]')?.textContent).toContain("blocked.over_budget");
  });

  it("pauses an active factory and resumes a paused one, then refreshes", async () => {
    mocks.pauseFactory.mockResolvedValue(makeFactory("f1"));
    mocks.resumeFactory.mockResolvedValue(makeFactory("f1"));
    await render(makeSnapshot());
    const action = () => container.querySelector<HTMLButtonElement>(".headerActions button, header button")!;

    expect(action().textContent).toBe("header.pause");
    await act(async () => {
      action().click();
    });
    expect(mocks.pauseFactory).toHaveBeenCalledWith("f1");
    expect(mocks.getFactory).toHaveBeenCalledWith("f1");

    await render(makeSnapshot({}, { status: "paused" }));
    expect(action().textContent).toBe("header.resume");
    await act(async () => {
      action().click();
    });
    expect(mocks.resumeFactory).toHaveBeenCalledWith("f1");
  });

  it("offers neither Pause, Resume nor Complete once the factory is completed or archived", async () => {
    for (const status of ["completed", "archived"] as const) {
      await render(makeSnapshot({}, { status }), undefined, "board", { status });
      expect(container.textContent).not.toContain("header.pause");
      expect(container.textContent).not.toContain("header.resume");
      expect(container.querySelector('[data-testid="factory-complete-btn"]')).toBeNull();
    }
  });

  it("asks to confirm before completing a factory, supports cancel, and refreshes on confirm", async () => {
    mocks.completeFactory.mockResolvedValue(makeFactory("f1", { status: "completed" }));
    await render(makeSnapshot({}, { active_runs: [makeRunSummary("lead", null, { role_kind: "lead" })] }));

    const completeBtn = () => container.querySelector<HTMLButtonElement>('[data-testid="factory-complete-btn"]');
    const confirmBtn = () => container.querySelector<HTMLButtonElement>('[data-testid="factory-complete-confirm"]');

    expect(completeBtn()?.disabled).toBe(false);
    await act(async () => {
      completeBtn()!.click();
    });
    expect(mocks.completeFactory).not.toHaveBeenCalled();
    expect(confirmBtn()).not.toBeNull();

    // Cancel dismisses the inline confirmation without completing.
    const cancel = [...container.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent === "common.cancel",
    )!;
    await act(async () => {
      cancel.click();
    });
    expect(mocks.completeFactory).not.toHaveBeenCalled();
    expect(confirmBtn()).toBeNull();

    // Confirming calls completeFactory once and refreshes.
    await act(async () => {
      completeBtn()!.click();
    });
    await act(async () => {
      confirmBtn()!.click();
    });
    expect(mocks.completeFactory).toHaveBeenCalledWith("f1");
    expect(mocks.getFactory).toHaveBeenCalledWith("f1");
  });

  it("disables Complete while any non-lead run is active and explains why", async () => {
    await render(
      makeSnapshot(
        {},
        {
          active_runs: [
            makeRunSummary("lead", null, { role_kind: "lead" }),
            makeRunSummary("w1", "t1", { role_kind: "implement" }),
          ],
        },
      ),
    );
    const completeBtn = container.querySelector<HTMLButtonElement>('[data-testid="factory-complete-btn"]')!;
    expect(completeBtn.disabled).toBe(true);
    expect(completeBtn.title).toBe("header.complete_active_runs");
  });

  it("shows a failed complete as the command's message and prevents double submit", async () => {
    let rejectComplete: (err: unknown) => void = () => {};
    mocks.completeFactory.mockReturnValue(new Promise((_, reject) => (rejectComplete = reject)));
    await render(makeSnapshot());

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="factory-complete-btn"]')!.click();
    });
    const confirm = container.querySelector<HTMLButtonElement>('[data-testid="factory-complete-confirm"]')!;
    await act(async () => {
      confirm.click();
      confirm.click();
    });
    expect(mocks.completeFactory).toHaveBeenCalledTimes(1);

    await act(async () => {
      rejectComplete({ code: "factory_has_active_runs", message: "factory f1 has 1 unsettled run(s); settle them first" });
    });
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(
      "factory f1 has 1 unsettled run(s); settle them first",
    );
  });

  it("shows a failed pause as the command's message", async () => {
    mocks.pauseFactory.mockRejectedValue({ code: "illegal_factory_status", message: "already paused" });
    await render(makeSnapshot());
    await act(async () => {
      container.querySelector<HTMLButtonElement>("header button")!.click();
    });
    expect(container.querySelector('[role="alert"]')?.textContent).toBe("already paused");
  });

  // The strip is Overview, Board, Tracks, Dashboard, Lead chat (T13). ArrowRight goes
  // to the next tab and ArrowLeft to the previous one, wrapping at both ends;
  // with two tabs both keys used to reach the other one.
  it("moves between the Overview, Board, Tracks, Dashboard and Lead chat tabs with the arrow keys and exposes selection", async () => {
    const onTab = await render(makeSnapshot(), undefined, "board");
    const tabs = [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
    expect(tabs.map((t) => t.getAttribute("data-tab"))).toEqual(["overview", "board", "tracks", "dashboard", "chat"]);
    expect(tabs.map((t) => t.getAttribute("aria-selected"))).toEqual(["false", "true", "false", "false", "false"]);
    expect(tabs.map((t) => t.tabIndex)).toEqual([-1, 0, -1, -1, -1]);
    expect(tabs.map((t) => t.getAttribute("aria-controls"))).toEqual([
      "factory-overview-panel",
      "factory-board-panel",
      "factory-tracks-panel",
      "factory-dashboard-panel",
      null,
    ]);

    const press = async (el: HTMLButtonElement, key: string) =>
      act(async () => {
        el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
      });
    await press(tabs[1], "ArrowRight");
    expect(onTab).toHaveBeenLastCalledWith("tracks");
    await press(tabs[1], "ArrowLeft");
    expect(onTab).toHaveBeenLastCalledWith("overview");

    const fromOverview = await render(makeSnapshot(), undefined, "overview");
    const overviewTabs = [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
    expect(overviewTabs.map((t) => t.getAttribute("aria-selected"))).toEqual(["true", "false", "false", "false", "false"]);
    await press(overviewTabs[0], "ArrowLeft");
    expect(fromOverview).toHaveBeenLastCalledWith("chat");

    const fromChat = await render(makeSnapshot(), undefined, "chat");
    const chatTabs = [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
    await press(chatTabs[4], "ArrowRight");
    expect(fromChat).toHaveBeenLastCalledWith("overview");
    await press(chatTabs[4], "ArrowLeft");
    expect(fromChat).toHaveBeenLastCalledWith("dashboard");
  });

  it("shows the integration branch pill and clickable PR button only in integration_branch mode", async () => {
    mocks.openUrl.mockResolvedValue(undefined);
    await render(makeSnapshot());
    expect(container.querySelector('[data-testid="integration-branch-pill"]')).toBeNull();
    expect(container.querySelector('[data-testid="integration-pr-link"]')).toBeNull();

    await render(
      makeSnapshot({}, {
        delivery_mode: "integration_branch",
        integration_branch: "feat/release",
        pr_number: 42,
        pr_url: "https://github.com/org/repo/pull/42",
      }),
      undefined,
      "board",
      {
        delivery_mode: "integration_branch",
        integration_branch: "feat/release",
        pr_number: 42,
        pr_url: "https://github.com/org/repo/pull/42",
      },
    );

    const branchPill = container.querySelector('[data-testid="integration-branch-pill"]');
    expect(branchPill?.textContent).toBe("feat/release");
    const prLink = container.querySelector<HTMLButtonElement>('[data-testid="integration-pr-link"]')!;
    expect(prLink.textContent).toBe('card.pr{"number":42}');
    await act(async () => {
      prLink.click();
    });
    expect(mocks.openUrl).toHaveBeenCalledWith("https://github.com/org/repo/pull/42");
  });

  it("renders the right sidebar toggle and collapses/expands the right sidebar", async () => {
    useAppStore.setState({ rightSidebarVisible: true });
    await render(makeSnapshot());
    const toggle = container.querySelector<HTMLButtonElement>('button[aria-label="panel_toggle_changes"]');
    expect(toggle).not.toBeNull();
    expect(toggle?.getAttribute("aria-pressed")).toBe("true");

    await act(async () => {
      toggle!.click();
    });
    expect(useAppStore.getState().rightSidebarVisible).toBe(false);
    expect(toggle?.getAttribute("aria-pressed")).toBe("false");

    await act(async () => {
      toggle!.click();
    });
    expect(useAppStore.getState().rightSidebarVisible).toBe(true);
    expect(toggle?.getAttribute("aria-pressed")).toBe("true");
  });
});
