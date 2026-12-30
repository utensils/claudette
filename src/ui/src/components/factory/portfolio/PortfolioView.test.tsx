// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getFactoriesPortfolio: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  getFactoryOverview: vi.fn(),
  getFactoryStatus: vi.fn(),
  listen: vi.fn(),
}));
let onUpdated: (() => void) | null = null;

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}${JSON.stringify(opts)}` : key),
    i18n: { language: "en" },
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../../stores/useAppStore";
import type { FactoryOverviewRow } from "../../../types/factory";
import { makeFactory, makeWorkspace } from "../testFixtures";
import { health, portfolioRow } from "./portfolioFixtures";
import { localMidnightIso } from "../dashboard/factoriesTileModel";
import { PortfolioView } from "./PortfolioView";
import { PORTFOLIO_REFRESH_DEBOUNCE_MS } from "./usePortfolio";

let root: Root;
let container: HTMLElement;

async function render(props: { repositoryId?: string } = {}) {
  await act(async () => {
    root.render(<PortfolioView {...props} />);
  });
  await act(async () => {
    await Promise.resolve();
  });
}

const portfolio = (rows: FactoryOverviewRow[]) => ({ rows, needs_you_total: 0, needs_you_oldest_seconds: null });
const names = () => [...container.querySelectorAll("tbody tr button")].map((b) => b.textContent);
const text = () => container.textContent ?? "";

describe("PortfolioView", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    onUpdated = null;
    mocks.listen.mockImplementation((_event: string, handler: () => void) => {
      onUpdated = handler;
      return Promise.resolve(() => {});
    });
    mocks.getFactoriesPortfolio.mockResolvedValue(portfolio([]));
    useAppStore.setState({
      factories: [],
      workspaces: [],
      repositories: [],
      tasksByFactory: {},
      runsByFactory: {},
      selectedWorkspaceId: null,
      activeModal: null,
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

  it("with no factories shows the empty line and a New factory button, no table", async () => {
    await render();
    expect(container.querySelector("table")).toBeNull();
    expect(text()).toContain("empty");
    expect(text()).toContain("new_factory");
  });

  it("New factory opens the create modal, for the repository when scoped", async () => {
    await render({ repositoryId: "repo-9" });
    const button = [...container.querySelectorAll("button")].find((b) => b.textContent === "new_factory")!;
    await act(async () => button.click());
    expect(useAppStore.getState().activeModal).toBe("createFactory");
    expect(useAppStore.getState().modalData).toEqual({ repoId: "repo-9" });
  });

  it("shows one row of each health kind with its sentence, and never lists an ended factory", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([
        portfolioRow("ontrack", { health: health("on_track"), workers_busy: 1 }),
        portfolioRow("wait", { health: health("waiting_on_you", { count: 3 }), needs_you: 3 }),
        portfolioRow("budget", { health: health("budget", { spent_usd: 60, budget_usd: 60 }) }),
        portfolioRow("stall", { health: health("stalled", { cause: "run_silent", longest_seconds: 2400 }), workers_busy: 1 }),
        portfolioRow("paused", { status: "paused", health: health("paused", { seconds: 100 }) }),
        portfolioRow("draft", { health: health("never_started"), never_started: true }),
        portfolioRow("ended", { status: "completed", health: health("done") }),
      ]),
    );
    await render();
    const rows = [...container.querySelectorAll<HTMLElement>("tbody tr")];
    expect(rows).toHaveLength(6);
    const t = (id: string) => rows.find((r) => r.dataset.factoryId === id)!.textContent!;
    expect(t("ontrack")).toContain("health.on_track");
    expect(t("wait")).toContain('health.waiting_on_you{"count":3}');
    expect(t("budget")).toContain("health.budget");
    expect(t("stall")).toContain("health.stalled_cause.run_silent");
    expect(t("paused")).toContain("health.paused_for");
    expect(t("draft")).toContain("health.never_started");
    expect(container.querySelector('[data-factory-id="ended"]')).toBeNull();
    // A draft shows no busy workers and the draft glyph is not "running".
    expect(rows.find((r) => r.dataset.factoryId === "draft")!.querySelector('[role="img"]')!.getAttribute("aria-label")).toBe("agent_status_idle");
    expect(text()).toContain('count_active{"count":4}');
    expect(text()).toContain('count_paused{"count":1}');
    expect(text()).toContain('count_not_started{"count":1}');
  });

  it("shows workers against max_workers (never lanes), spend with and without a budget", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([
        portfolioRow("a", { workers_busy: 2, lanes_busy: 6, max_workers: 3, spent_usd: 28.52, budget_usd: 60 }),
        portfolioRow("b", { spent_usd: 12.1, budget_usd: null }),
      ]),
    );
    await render();
    const a = container.querySelector('[data-factory-id="a"]')!.textContent!;
    expect(a).toContain("2/3");
    expect(a).not.toContain("6/3");
    expect(a).toContain("$28.52");
    expect(a).toContain("$60");
    expect(a).toContain("48%");
    const b = container.querySelector('[data-factory-id="b"]')!.textContent!;
    expect(b).toContain("$12.10");
    expect(b).toContain("none");
    expect(b).not.toContain("%");
  });

  it("shows what the busy workers are working on from the loaded tasks and runs", async () => {
    useAppStore.setState({
      tasksByFactory: { a: [{ id: "t1", title: "Webhook signature check" } as never] },
      runsByFactory: { a: [{ id: "r1", task_id: "t1", role_kind: "implement", status: "running" } as never] },
    });
    mocks.getFactoriesPortfolio.mockResolvedValue(portfolio([portfolioRow("a", { workers_busy: 1 })]));
    await render();
    expect(text()).toContain('working_on{"tasks":"Webhook signature check"}');
  });

  it("has a totals row", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([
        portfolioRow("a", { workers_busy: 2, max_workers: 3, needs_you: 3, done: 3, total: 14, spent_usd: 28.5, budget_usd: 60 }),
        portfolioRow("b", { workers_busy: 1, max_workers: 2, done: 4, total: 9, spent_usd: 12, budget_usd: null }),
      ]),
    );
    await render();
    const totals = container.querySelector('[data-testid="portfolio-totals"]')!.textContent!;
    expect(totals).toContain("3/5");
    expect(totals).toContain("7/23");
    expect(totals).toContain("$40.50");
  });

  it("sorts when a header is clicked, and again to reverse; this is not persisted", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([
        portfolioRow("b", { name: "Bravo", spent_usd: 5 }),
        portfolioRow("a", { name: "Alpha", spent_usd: 50 }),
        portfolioRow("c", { name: "Charlie", spent_usd: 20 }),
      ]),
    );
    await render();
    const header = (label: string) =>
      [...container.querySelectorAll<HTMLButtonElement>("thead button")].find((b) => b.textContent!.startsWith(label))!;
    await act(async () => header("col.factory").click());
    expect(names()).toEqual(["Alpha", "Bravo", "Charlie"]);
    await act(async () => header("col.factory").click());
    expect(names()).toEqual(["Charlie", "Bravo", "Alpha"]);
    await act(async () => header("col.spend").click());
    expect(names()).toEqual(["Alpha", "Charlie", "Bravo"]);
    expect(localStorage.length).toBe(0);
  });

  it("filters to what needs you", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([portfolioRow("a", { name: "Alpha" }), portfolioRow("b", { name: "Bravo", needs_you: 2 })]),
    );
    await render();
    const chip = [...container.querySelectorAll("button")].find((b) => b.textContent === "filter_needs_you")!;
    await act(async () => chip.click());
    expect(names()).toEqual(["Bravo"]);
  });

  it("writes the inbox line for nothing, one factory and several", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(portfolio([portfolioRow("a", { name: "Checkout" })]));
    await render();
    expect(container.querySelector('[data-testid="portfolio-inbox"]')!.textContent).toBe("inbox_none");
    expect(container.querySelector('[data-testid="portfolio-inbox"] button')).toBeNull();
  });

  it("names the one factory with everything waiting and opens it from Review them", async () => {
    const factory = makeFactory("a", { lead_workspace_id: "lead-a" });
    useAppStore.setState({ factories: [factory], workspaces: [makeWorkspace("lead-a")] });
    mocks.getFactory.mockResolvedValue(factory);
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([
        portfolioRow("a", { name: "Checkout", needs_you: 3, needs_you_oldest_seconds: 7800 }),
        portfolioRow("b", { name: "Docs" }),
      ]),
    );
    await render();
    const inbox = container.querySelector('[data-testid="portfolio-inbox"]')!;
    expect(inbox.textContent).toContain('inbox_one_factory{"count":3,"name":"Checkout"}');
    // 7800 s is 2 h 10 min.
    expect(inbox.textContent).toContain('inbox_oldest{"duration":"duration.h_m{\\"h\\":2,\\"m\\":10}"}');
    await act(async () => inbox.querySelector("button")!.click());
    await act(async () => {
      await Promise.resolve();
    });
    expect(useAppStore.getState().selectedWorkspaceId).toBe("lead-a");
    expect(useAppStore.getState().factoryViewTab.a).toBe("overview");
  });

  it("counts per factory when several need you", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([
        portfolioRow("a", { name: "Checkout", needs_you: 3 }),
        portfolioRow("b", { name: "Docs", needs_you: 1 }),
      ]),
    );
    await render();
    const inbox = container.querySelector('[data-testid="portfolio-inbox"]')!.textContent!;
    expect(inbox).toContain('inbox_many{"count":4');
    expect(inbox).toContain('inbox_in{\\"count\\":3,\\"name\\":\\"Checkout\\"}');
    expect(inbox).toContain('inbox_in{\\"count\\":1,\\"name\\":\\"Docs\\"}');
  });

  it("opens a row's factory Overview", async () => {
    const factory = makeFactory("a", { lead_workspace_id: "lead-a" });
    useAppStore.setState({ factories: [factory], workspaces: [makeWorkspace("lead-a")] });
    mocks.getFactory.mockResolvedValue(factory);
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.getFactoriesPortfolio.mockResolvedValue(portfolio([portfolioRow("a")]));
    await render();
    await act(async () => container.querySelector<HTMLElement>("tbody tr")!.click());
    await act(async () => {
      await Promise.resolve();
    });
    expect(useAppStore.getState().selectedWorkspaceId).toBe("lead-a");
    expect(useAppStore.getState().factoryViewTab.a).toBe("overview");
  });

  it("scopes to one repository, uses the project title, and omits the redundant repository name", async () => {
    useAppStore.setState({
      repositories: [
        { id: "repo-1", name: "Repo One" } as never,
        { id: "repo-2", name: "Repo Two" } as never,
      ],
    });
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([
        portfolioRow("a", { name: "Alpha", repository_id: "repo-1" }),
        portfolioRow("b", { name: "Bravo", repository_id: "repo-2" }),
      ]),
    );
    await render({ repositoryId: "repo-2" });
    expect(names()).toEqual(["Bravo"]);
    expect(container.querySelector("#factories-portfolio-title")?.textContent).toBe("title_project");
    expect(container.querySelector('[data-factory-id="b"]')?.textContent).not.toContain("Repo Two");
  });

  it("refreshes with one portfolio read on factory-updated, not one per row", async () => {
    vi.useFakeTimers();
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([portfolioRow("a"), portfolioRow("b"), portfolioRow("c")]),
    );
    await render();
    expect(mocks.getFactoriesPortfolio).toHaveBeenCalledTimes(1);
    // A burst of events from several factories folds into one read.
    await act(async () => {
      onUpdated!();
      onUpdated!();
      onUpdated!();
      await vi.advanceTimersByTimeAsync(PORTFOLIO_REFRESH_DEBOUNCE_MS + 1);
    });
    expect(mocks.getFactoriesPortfolio).toHaveBeenCalledTimes(2);
    expect(mocks.getFactoryOverview).not.toHaveBeenCalled();
    expect(mocks.getFactoryStatus).not.toHaveBeenCalled();
    expect(mocks.getFactory).not.toHaveBeenCalled();
  });

  it("keeps the last rows and shows an error when a refresh fails", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValueOnce(portfolio([portfolioRow("a", { name: "Alpha" })]));
    await render();
    mocks.getFactoriesPortfolio.mockRejectedValue({ code: "internal", message: "boom" });
    vi.useFakeTimers();
    await act(async () => {
      onUpdated!();
      await vi.advanceTimersByTimeAsync(PORTFOLIO_REFRESH_DEBOUNCE_MS + 1);
    });
    expect(names()).toEqual(["Alpha"]);
    expect(container.querySelector('[role="alert"]')!.textContent).toContain("boom");
  });

  it("asks for the local day's spend, once", async () => {
    await render();
    expect(mocks.getFactoriesPortfolio).toHaveBeenCalledWith(localMidnightIso());
    expect(mocks.getFactoriesPortfolio).toHaveBeenCalledTimes(1);
  });

  it("shows spend today in the header and on each row, a dash for an unpriced day (never $0.00)", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([
        portfolioRow("a", { today: { turns: 2, cost: 1.5, estimated_cost: 0.5, unpriced_turns: 0, tokens: 0 } }),
        portfolioRow("b", { today: { turns: 1, cost: 0, estimated_cost: 0, unpriced_turns: 1, tokens: 0 } }),
      ]),
    );
    await render();
    expect(text()).toContain('spend_today{"amount":"header.spend_estimated{\\"amount\\":\\"$1.50\\"}"}');
    expect(container.querySelector('[data-factory-id="a"]')!.textContent).toContain("today");
    expect(container.querySelector('[data-factory-id="a"]')!.textContent).toContain("$1.50");
    const b = container.querySelector('[data-factory-id="b"]')!.textContent!;
    expect(b).toContain('today{"amount":"header.spend_none"}');
    expect(b).not.toContain("$0.00 today");
  });

  it("shows an all-unpriced day in the header as a dash", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([portfolioRow("a", { today: { turns: 1, cost: 0, estimated_cost: 0, unpriced_turns: 1, tokens: 0 } })]),
    );
    await render();
    expect(text()).toContain('spend_today{"amount":"none"}');
  });

  it("labels a paused row as paused", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([portfolioRow("p", { status: "paused", health: health("paused") })]),
    );
    await render();
    expect(container.querySelector('[data-factory-id="p"]')!.textContent).toContain("health.paused");
  });

  it("does not read again on an unrelated store update", async () => {
    useAppStore.setState({ factories: [makeFactory("a")], runsByFactory: { a: [] } });
    mocks.getFactoriesPortfolio.mockResolvedValue(portfolio([portfolioRow("a")]));
    await render();
    expect(mocks.getFactoriesPortfolio).toHaveBeenCalledTimes(1);
    await act(async () => {
      useAppStore.setState({ factories: [makeFactory("a")], runsByFactory: { a: [] } });
    });
    expect(mocks.getFactoriesPortfolio).toHaveBeenCalledTimes(1);
  });

  it("shows no 'working on' line when no worker is busy, even with a running run in the store", async () => {
    useAppStore.setState({
      tasksByFactory: { a: [{ id: "t1", title: "Webhook signature check" } as never] },
      runsByFactory: { a: [{ id: "r1", task_id: "t1", role_kind: "implement", status: "running" } as never] },
    });
    mocks.getFactoriesPortfolio.mockResolvedValue(portfolio([portfolioRow("a", { workers_busy: 0 })]));
    await render();
    expect(text()).not.toContain("working_on");
  });

  it("surfaces integration branch and factory PR on integration_branch rows without affecting name buttons", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([
        portfolioRow("int", {
          name: "Release",
          delivery_mode: "integration_branch",
          integration_branch: "feat/release",
          pr_number: 42,
          pr_url: "https://github.com/org/repo/pull/42",
        }),
        portfolioRow("per", {
          name: "Standard",
          delivery_mode: "per_task_pr",
        }),
      ]),
    );
    await render();
    const intRow = container.querySelector('[data-factory-id="int"]')!.textContent!;
    expect(intRow).toContain("feat/release");
    expect(intRow).toContain('pr{"number":42}');
    const perRow = container.querySelector('[data-factory-id="per"]')!.textContent!;
    expect(perRow).not.toContain("feat/release");
    expect(perRow).not.toContain('pr{"number":');
    expect(names()).toEqual(["Release", "Standard"]);
  });
});
