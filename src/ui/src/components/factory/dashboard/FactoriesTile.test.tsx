// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getFactoriesOverview: vi.fn(),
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
import type { FactoryOverviewRow, UsageTotals } from "../../../types/factory";
import { makeFactory, makeRun, makeWorkspace } from "../testFixtures";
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

async function render() {
  await act(async () => {
    root.render(<FactoriesTile />);
  });
  // The tile's contents load lazily once a factory runs (T16).
  await act(async () => {
    await import("./FactoriesTileContents");
    await new Promise((r) => setTimeout(r, 0));
  });
  await act(async () => {
    await Promise.resolve();
  });
}

describe("FactoriesTile", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.getFactoriesOverview.mockResolvedValue([]);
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
    expect(mocks.getFactoriesOverview).not.toHaveBeenCalled();
  });

  it("renders nothing when every factory is completed or archived", async () => {
    useAppStore.setState({
      factories: [makeFactory("a", { status: "completed" }), makeFactory("b", { status: "archived" })],
    });
    await render();
    expect(container.innerHTML).toBe("");
    expect(mocks.getFactoriesOverview).not.toHaveBeenCalled();
  });

  it("totals active factories, agents, approvals and today's spend, and asks for the local day", async () => {
    useAppStore.setState({ factories: [makeFactory("a"), makeFactory("b", { status: "paused" })] });
    mocks.getFactoriesOverview.mockResolvedValue([
      row("a", { running_agents: 3, awaiting_approval: 2, today: totals({ turns: 2, cost: 1.5, estimated_cost: 0.5 }) }),
      row("b", { status: "paused", running_agents: 1, today: totals({ turns: 1, unpriced_turns: 1 }) }),
    ]);
    await render();

    expect(mocks.getFactoriesOverview).toHaveBeenCalledWith(localMidnightIso());
    const stats = container.querySelector("ul")!.textContent!;
    // Paused factories are listed but not counted as active.
    expect(stats).toContain('1 tile.active{"count":1}');
    expect(stats).toContain('4 tile.agents{"count":4}');
    expect(stats).toContain('2 tile.approvals{"count":2}');
    expect(stats).toContain('header.spend_estimated{"amount":"$1.50"}');

    const rows = [...container.querySelectorAll<HTMLButtonElement>("button")];
    expect(rows.map((b) => b.querySelector("span")?.textContent)).toEqual(["Factory a", "Factory b"]);
    expect(rows[1].textContent).toContain("status.paused");
    // An all-unpriced day is a dash, never $0.00.
    expect(rows[1].textContent).toContain('tile.row_today{"amount":"header.spend_none"}');
  });

  it("reloads when a factory or run changes, not on an unrelated store update", async () => {
    useAppStore.setState({ factories: [makeFactory("a")], runsByFactory: { a: [] } });
    mocks.getFactoriesOverview.mockResolvedValue([row("a")]);
    await render();
    expect(mocks.getFactoriesOverview).toHaveBeenCalledTimes(1);
    // Same contents, new identities (what a refresh of unchanged rows does).
    await act(async () => {
      useAppStore.setState({ factories: [makeFactory("a")], runsByFactory: { a: [] } });
    });
    expect(mocks.getFactoriesOverview).toHaveBeenCalledTimes(1);
    await act(async () => {
      useAppStore.setState({ runsByFactory: { a: [makeRun("r1", "t1", { status: "running" })] } });
    });
    expect(mocks.getFactoriesOverview).toHaveBeenCalledTimes(2);
  });

  it("opens a factory's board from its row", async () => {
    const factory = makeFactory("a");
    useAppStore.setState({ factories: [factory], workspaces: [makeWorkspace("lead-a")] });
    mocks.getFactory.mockResolvedValue(factory);
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.getFactoriesOverview.mockResolvedValue([row("a")]);
    await render();
    await act(async () => {
      container.querySelector<HTMLButtonElement>("li button")!.click();
    });
    await act(async () => {
      await Promise.resolve();
    });
    expect(useAppStore.getState().selectedWorkspaceId).toBe("lead-a");
    expect(useAppStore.getState().factoryViewTab.a).toBe("board");
  });

  it("shows a failed load as an error", async () => {
    useAppStore.setState({ factories: [makeFactory("a")] });
    mocks.getFactoriesOverview.mockRejectedValue({ code: "invalid", message: "bad since" });
    await render();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('tile.load_error{"message":"bad since"}');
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
