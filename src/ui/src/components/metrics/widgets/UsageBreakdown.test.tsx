// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { UsageBreakdown as Breakdown, UsageBreakdownRow } from "../../../types/metrics";

const mocks = vi.hoisted(() => ({
  getUsageBreakdown: vi.fn(),
  listeners: [] as Array<() => void>,
  unlisten: vi.fn(),
}));

vi.mock("../../../services/tauri", () => ({
  getUsageBreakdown: mocks.getUsageBreakdown,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((_name: string, cb: () => void) => {
    mocks.listeners.push(cb);
    return Promise.resolve(mocks.unlisten);
  }),
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, o?: Record<string, unknown>) =>
      o ? `${key}${JSON.stringify(o)}` : key,
  }),
}));

import { UsageBreakdown } from "./UsageBreakdown";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

function row(over: Partial<UsageBreakdownRow>): UsageBreakdownRow {
  return {
    harness: "claude_code",
    backendKind: "anthropic",
    model: "opus",
    turns: 2,
    inputTokens: 1000,
    outputTokens: 500,
    cacheReadTokens: 0,
    cacheCreationTokens: 0,
    subagentTokens: 0,
    cost: 1.5,
    estimatedCost: 0,
    estimatedTurns: 0,
    unpricedTurns: 0,
    ...over,
  };
}

function breakdown(rows: UsageBreakdownRow[], range = "7d" as const): Breakdown {
  return { range, rows };
}

let root: Root;
let container: HTMLElement;

async function mount() {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root.render(<UsageBreakdown />);
  });
  await act(async () => {
    await Promise.resolve();
  });
}

async function emit() {
  await act(async () => {
    for (const cb of mocks.listeners) cb();
  });
}

beforeEach(() => {
  mocks.getUsageBreakdown.mockReset();
  mocks.getUsageBreakdown.mockResolvedValue(breakdown([]));
  mocks.listeners.length = 0;
  mocks.unlisten.mockReset();
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
});

describe("UsageBreakdown", () => {
  it("renders one row per group with tokens and cost", async () => {
    mocks.getUsageBreakdown.mockResolvedValue(
      breakdown([
        row({}),
        row({ model: "gpt-5.4", harness: "codex_app_server", cost: 0, turns: 1 }),
      ]),
    );
    await mount();
    const rows = container.querySelectorAll("[data-testid=usage-row]");
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain("opus");
    expect(rows[0].textContent).toContain("metrics_usage_harness_claude_code");
    expect(rows[0].textContent).toContain("$1.50");
    expect(rows[0].textContent).toContain('"tokens":"1.5k"');
    expect(rows[1].textContent).toContain("gpt-5.4");
    expect(container.textContent).not.toContain("metrics_usage_est");
  });

  it("marks a row est. with the public-prices tooltip when any part is estimated", async () => {
    mocks.getUsageBreakdown.mockResolvedValue(
      breakdown([row({ cost: 0.75, estimatedCost: 0.25, estimatedTurns: 1 })]),
    );
    await mount();
    const cost = container.querySelector("[title=metrics_usage_est_tooltip]");
    expect(cost).not.toBeNull();
    expect(cost?.textContent).toBe("metrics_usage_est $0.75");
  });

  it("shows a dash with a no-price tooltip when every turn is unpriced", async () => {
    mocks.getUsageBreakdown.mockResolvedValue(
      breakdown([row({ cost: null, unpricedTurns: 2 })]),
    );
    await mount();
    const cost = container.querySelector("[title=metrics_usage_unpriced_tooltip]");
    expect(cost?.textContent).toBe("\u2014");
    expect(container.textContent).not.toContain("$");
    expect(container.textContent).not.toContain("metrics_usage_partly_unpriced");
  });

  it("shows the cost plus an unpriced-turns note when only some turns are unpriced", async () => {
    mocks.getUsageBreakdown.mockResolvedValue(
      breakdown([row({ cost: 1.5, unpricedTurns: 1 })]),
    );
    await mount();
    expect(container.textContent).toContain("$1.50");
    expect(container.textContent).toContain('metrics_usage_partly_unpriced{"count":1}');
  });

  it("shows no unpriced marker when every turn is priced", async () => {
    mocks.getUsageBreakdown.mockResolvedValue(breakdown([row({})]));
    await mount();
    expect(container.textContent).toContain("$1.50");
    expect(container.textContent).not.toContain("unpriced");
  });

  it("marks est. for a $0 estimate and falls back to the raw id for unknown harnesses", async () => {
    mocks.getUsageBreakdown.mockResolvedValue(
      breakdown([row({ cost: 0, estimatedCost: 0, estimatedTurns: 1, harness: "new_harness" })]),
    );
    await mount();
    expect(container.querySelector("[title=metrics_usage_est_tooltip]")?.textContent).toBe(
      "metrics_usage_est $0.00",
    );
    expect(container.textContent).toContain("new_harness");
  });

  it("labels a NULL model as unknown", async () => {
    mocks.getUsageBreakdown.mockResolvedValue(
      breakdown([row({ model: "unknown", harness: null })]),
    );
    await mount();
    expect(container.textContent).toContain("metrics_usage_unknown_model");
    expect(container.textContent).toContain("metrics_usage_unknown_harness");
  });

  it("shows the empty state when there are no rows", async () => {
    await mount();
    expect(container.textContent).toContain("metrics_usage_empty");
    expect(container.querySelectorAll("[data-testid=usage-row]")).toHaveLength(0);
  });

  it("refetches with the new range when the switch is used", async () => {
    await mount();
    expect(mocks.getUsageBreakdown).toHaveBeenLastCalledWith("7d");
    const btn = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "metrics_usage_range_24h",
    )!;
    await act(async () => {
      btn.click();
    });
    expect(mocks.getUsageBreakdown).toHaveBeenLastCalledWith("24h");
    expect(btn.getAttribute("aria-pressed")).toBe("true");
  });

  it("does not let a slow response for an old range overwrite the new one", async () => {
    let resolveOld!: (b: Breakdown) => void;
    mocks.getUsageBreakdown.mockImplementationOnce(
      () => new Promise<Breakdown>((r) => (resolveOld = r)),
    );
    mocks.getUsageBreakdown.mockResolvedValueOnce(
      breakdown([row({ model: "new-range" })], "7d"),
    );
    await mount();
    const btn = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "metrics_usage_range_30d",
    )!;
    await act(async () => {
      btn.click();
    });
    await act(async () => {
      resolveOld(breakdown([row({ model: "old-range" })]));
    });
    expect(container.textContent).toContain("new-range");
    expect(container.textContent).not.toContain("old-range");
  });

  it("refetches on metrics-updated at most once every 2 s", async () => {
    vi.useFakeTimers();
    await mount();
    expect(mocks.getUsageBreakdown).toHaveBeenCalledTimes(1);

    // A burst inside the window collapses into one trailing fetch.
    await emit();
    await emit();
    await emit();
    expect(mocks.getUsageBreakdown).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1999);
    });
    expect(mocks.getUsageBreakdown).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(mocks.getUsageBreakdown).toHaveBeenCalledTimes(2);

    // After the window has passed, an event fetches immediately.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2500);
    });
    await emit();
    expect(mocks.getUsageBreakdown).toHaveBeenCalledTimes(3);
  });

  it("keeps the 30 s poll and stops listening on unmount", async () => {
    vi.useFakeTimers();
    await mount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30_000);
    });
    expect(mocks.getUsageBreakdown).toHaveBeenCalledTimes(2);
    await act(async () => root.unmount());
    expect(mocks.unlisten).toHaveBeenCalled();
    root = createRoot(container); // so afterEach can unmount
  });
  it("draws each bar at a fixed height, scaled only in width", async () => {
    // An SVG with a viewBox and height:auto grew taller with the panel's
    // width (about 180 px tall on a wide window).
    mocks.getUsageBreakdown.mockResolvedValue(
      breakdown([row({}), row({ model: "sonnet", inputTokens: 250, outputTokens: 125 })]),
    );
    await mount();
    const bars = [...container.querySelectorAll("[data-testid=usage-bar]")] as HTMLElement[];
    expect(bars).toHaveLength(2);
    for (const bar of bars) {
      expect(bar.tagName).toBe("DIV");
      expect(bar.querySelector("svg")).toBeNull();
      expect(bar.getAttribute("role")).toBe("img");
      expect(bar.getAttribute("aria-label")).toContain("metrics_usage_bar_aria");
    }
    expect(bars[0].style.width).toBe("100%");
    expect(bars[1].style.width).toBe("25%");
  });
});
