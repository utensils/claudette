// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getFactoryStatus: vi.fn(),
  getFactoryUsage: vi.fn(),
  getFactoryOverview: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  getFactoryInsights: vi.fn(),
}));

vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import { useOverviewLoad } from "../board/useBoardOverview";
import { FactoryBoard } from "../FactoryBoard";
import { FactoryHeader } from "../FactoryHeader";
import { makeFactory, makeSnapshot } from "../testFixtures";
import { FactoryOverview } from "./FactoryOverview";
import { makeOverview } from "./overviewFixtures";
import { resetOverviewCache } from "./useFactoryOverview";

const snap = makeSnapshot();
let root: Root;
let container: HTMLElement;

/** What the Tracks tab reads: the same hook the board uses. */
function TracksProbe() {
  const snapshot = useAppStore((s) => s.statusByFactory.f1);
  const { overview, unavailable } = useOverviewLoad("f1", snapshot);
  return <i data-probe={overview ? "loaded" : unavailable ? "unavailable" : "loading"} />;
}

async function flush() {
  for (let i = 0; i < 6; i++) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

describe("one overview load for the header, Overview, Board and Tracks", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    for (const fn of Object.values(mocks)) fn.mockReset();
    resetOverviewCache();
    mocks.getFactoryOverview.mockResolvedValue(makeOverview());
    mocks.getFactoryStatus.mockResolvedValue(snap);
    mocks.getFactoryUsage.mockResolvedValue({
      spent_usd: 0,
      estimated_usd: 0,
      input_tokens: 0,
      output_tokens: 0,
      cache_read_tokens: 0,
      by_role: [],
      by_task: [],
    });
    mocks.getFactory.mockResolvedValue(makeFactory("f1"));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.getFactoryInsights.mockResolvedValue(null);
    useAppStore.setState({
      factories: [makeFactory("f1")],
      tasksByFactory: {},
      runsByFactory: {},
      statusByFactory: { f1: snap },
      factoryViewTab: { f1: "overview" },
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

  it("makes one getFactoryOverview call on mount and one per refresh", async () => {
    await act(async () => {
      root.render(
        <>
          <FactoryHeader factory={makeFactory("f1")} tab="overview" onTab={() => {}} />
          <FactoryOverview factoryId="f1" />
          <FactoryBoard factoryId="f1" />
          <TracksProbe />
        </>,
      );
    });
    await flush();
    expect(mocks.getFactoryOverview).toHaveBeenCalledTimes(1);
    expect(container.querySelector("[data-probe]")?.getAttribute("data-probe")).toBe("loaded");

    // A `factory-updated` replaces the status snapshot: every reader reloads, once.
    await act(async () => {
      useAppStore.setState({ statusByFactory: { f1: makeSnapshot() } });
    });
    await flush();
    expect(mocks.getFactoryOverview).toHaveBeenCalledTimes(2);
  });
});
