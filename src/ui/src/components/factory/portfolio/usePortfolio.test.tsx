// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ getFactoriesPortfolio: vi.fn(), listen: vi.fn(), unlisten: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, getFactoriesPortfolio: mocks.getFactoriesPortfolio };
});

import type { FactoriesPortfolio } from "../../../types/factory";
import { portfolioRow } from "./portfolioFixtures";
import { PORTFOLIO_POLL_MS, PORTFOLIO_REFRESH_DEBOUNCE_MS, usePortfolio } from "./usePortfolio";

const result = (name: string): FactoriesPortfolio => ({
  rows: [portfolioRow("a", { name })],
  needs_you_total: 0,
  needs_you_oldest_seconds: null,
});

let root: Root;
let container: HTMLElement;
let seen: FactoriesPortfolio | null = null;
let onUpdated: () => void = () => {};

function Probe({ onValue }: { onValue: (p: FactoriesPortfolio | null) => void }) {
  onValue(usePortfolio().portfolio);
  return null;
}

describe("usePortfolio", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    for (const fn of Object.values(mocks)) fn.mockReset();
    seen = null;
    mocks.listen.mockImplementation((_e: string, handler: () => void) => {
      onUpdated = handler;
      return Promise.resolve(mocks.unlisten);
    });
    container = document.createElement("div");
    root = createRoot(container);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  async function mount() {
    await act(async () => {
      root.render(<Probe onValue={(p) => (seen = p)} />);
    });
  }

  it("drops a response that lands after a newer request started", async () => {
    let resolveFirst: (p: FactoriesPortfolio) => void = () => {};
    mocks.getFactoriesPortfolio
      .mockImplementationOnce(() => new Promise<FactoriesPortfolio>((r) => (resolveFirst = r)))
      .mockResolvedValueOnce(result("new"));
    await mount();
    await act(async () => {
      onUpdated();
      await vi.advanceTimersByTimeAsync(PORTFOLIO_REFRESH_DEBOUNCE_MS + 1);
    });
    expect(seen?.rows[0].name).toBe("new");
    await act(async () => resolveFirst(result("stale")));
    expect(seen?.rows[0].name).toBe("new");
  });

  it("reads again every 30 s", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(result("x"));
    await mount();
    expect(mocks.getFactoriesPortfolio).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(PORTFOLIO_POLL_MS);
    });
    expect(mocks.getFactoriesPortfolio).toHaveBeenCalledTimes(2);
  });

  it("on unmount clears the timer, the interval and the listener", async () => {
    mocks.getFactoriesPortfolio.mockResolvedValue(result("x"));
    await mount();
    await act(async () => {
      onUpdated();
    });
    await act(async () => root.unmount());
    await act(async () => {
      await vi.advanceTimersByTimeAsync(PORTFOLIO_POLL_MS * 2);
    });
    expect(mocks.getFactoriesPortfolio).toHaveBeenCalledTimes(1);
    expect(mocks.unlisten).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  });
});
