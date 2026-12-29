// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getFactoriesPortfolio: vi.fn(),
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
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../../stores/useAppStore";
import type { FactoriesPortfolio, FactoryOverviewRow, UsageTotals } from "../../../types/factory";
import { makeFactory, makeWorkspace } from "../testFixtures";
import { FactoriesTile, localMidnightIso, sumOverview } from "./FactoriesTile";

let root: Root;
let container: HTMLElement;

const totals = (over: Partial<UsageTotals> = {}): UsageTotals => ({
  turns: 0,
  cost: 0,
  estimated_cost: 0,
  unpriced_turns: 0,
  tokens: 0,
  ...over,
});

const portfolio = (rows: FactoryOverviewRow[]): FactoriesPortfolio => ({
  rows,
  needs_you_total: 0,
  needs_you_oldest_seconds: null,
});

function row(id: string, over: Partial<FactoryOverviewRow> = {}): FactoryOverviewRow {
  return {
    factory_id: id,
    name: `Factory ${id}`,
    status: "active",
    lead_workspace_id: `lead-${id}`,
    running_agents: 0,
    awaiting_approval: 0,
    open_owner_actions: 0,
    today: totals(),
    ...over,
  };
}

async function render(props?: { repositoryId?: string; className?: string }) {
  await act(async () => {
    root.render(<FactoriesTile {...props} />);
  });
  // The tile's contents load lazily once a factory runs (T16).
  await act(async () => {
    await import("../portfolio/PortfolioView");
    await new Promise((r) => setTimeout(r, 0));
  });
  await act(async () => {
    await Promise.resolve();
  });
}

describe("FactoriesTile", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.getFactoriesPortfolio.mockResolvedValue(portfolio([]));
    useAppStore.setState({ factories: [], runsByFactory: {}, selectedWorkspaceId: null, workspaces: [] });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("renders nothing and asks the backend nothing with no factories", async () => {
    await render();
    expect(container.innerHTML).toBe("");
    expect(mocks.getFactoriesPortfolio).not.toHaveBeenCalled();
  });

  it("renders nothing when every factory is completed or archived", async () => {
    useAppStore.setState({
      factories: [makeFactory("a", { status: "completed" }), makeFactory("b", { status: "archived" })],
    });
    await render();
    expect(container.innerHTML).toBe("");
    expect(mocks.getFactoriesPortfolio).not.toHaveBeenCalled();
  });

  it("shows the all-factories table once a factory is active or paused", async () => {
    useAppStore.setState({ factories: [makeFactory("a"), makeFactory("b", { status: "paused" })] });
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([row("a"), row("b", { status: "paused" })]),
    );
    await render();
    expect(mocks.getFactoriesPortfolio).toHaveBeenCalledTimes(1);
    expect(container.querySelectorAll("tbody tr").length).toBe(2);
  });

  it("opens a factory's Overview from its row", async () => {
    const factory = makeFactory("a");
    useAppStore.setState({ factories: [factory], workspaces: [makeWorkspace("lead-a")] });
    mocks.getFactory.mockResolvedValue(factory);
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.getFactoriesPortfolio.mockResolvedValue(portfolio([row("a")]));
    await render();
    await act(async () => {
      container.querySelector<HTMLTableRowElement>("tbody tr")!.click();
    });
    await act(async () => {
      await Promise.resolve();
    });
    expect(useAppStore.getState().selectedWorkspaceId).toBe("lead-a");
    expect(useAppStore.getState().factoryViewTab.a).toBe("overview");
  });

  it("shows a failed load as an error", async () => {
    useAppStore.setState({ factories: [makeFactory("a")] });
    mocks.getFactoriesPortfolio.mockRejectedValue({ code: "invalid", message: "bad since" });
    await render();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('load_error{"message":"bad since"}');
  });

  it("renders nothing when scoped to a repository with no active or paused factories", async () => {
    useAppStore.setState({
      factories: [
        makeFactory("other", { repository_id: "repo-2", status: "active" }),
        makeFactory("done", { repository_id: "repo-1", status: "completed" }),
      ],
    });
    await render({ repositoryId: "repo-1" });
    expect(container.innerHTML).toBe("");
    expect(mocks.getFactoriesPortfolio).not.toHaveBeenCalled();
  });

  it("shows only that repository's factories when scoped to a repository", async () => {
    useAppStore.setState({
      factories: [
        makeFactory("a", { repository_id: "repo-1", status: "active" }),
        makeFactory("b", { repository_id: "repo-2", status: "active" }),
      ],
    });
    mocks.getFactoriesPortfolio.mockResolvedValue(
      portfolio([
        row("a", { repository_id: "repo-1" }),
        row("b", { repository_id: "repo-2" }),
      ]),
    );
    await render({ repositoryId: "repo-1" });
    const rows = [...container.querySelectorAll<HTMLElement>("tbody tr")];
    expect(rows.map((r) => r.dataset.factoryId)).toEqual(["a"]);
  });
});

describe("sumOverview and localMidnightIso", () => {
  it("sums every row", () => {
    const s = sumOverview([
      row("a", { running_agents: 1, awaiting_approval: 1, today: totals({ turns: 1, cost: 1 }) }),
      row("b", { running_agents: 2, today: totals({ turns: 2, cost: 2, estimated_cost: 2 }) }),
    ]);
    expect(s).toEqual({
      active: 2,
      agents: 3,
      approvals: 1,
      today: { turns: 3, cost: 3, estimated_cost: 2, unpriced_turns: 0, tokens: 0 },
    });
  });

  it("is the local midnight as an instant", () => {
    const at = new Date(2026, 10, 27, 15, 30);
    const midnight = new Date(localMidnightIso(at));
    expect([midnight.getFullYear(), midnight.getMonth(), midnight.getDate(), midnight.getHours(), midnight.getMinutes()]).toEqual([
      2026, 10, 27, 0, 0,
    ]);
  });
});
