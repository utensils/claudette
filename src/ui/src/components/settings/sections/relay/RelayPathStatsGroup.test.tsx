// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../../ui/test-render";
import type { RelayPathStats } from "../../../../types/relay";

const services = vi.hoisted(() => ({
  getRelayPathStats: vi.fn(),
}));
vi.mock("../../../../services/tauri", () => services);
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, values?: Record<string, unknown>) =>
      values ? `${key} ${JSON.stringify(values)}` : key,
    i18n: { language: "en" },
  }),
}));

import { RelayPathStatsGroup } from "./RelayPathStatsGroup";

function stats(overrides: Partial<RelayPathStats> = {}): RelayPathStats {
  return {
    retention: { days: 90, max_sessions: 5000 },
    since_ms: Date.UTC(2026, 11, 1),
    sessions: 3,
    host_sessions: 2,
    guest_sessions: 1,
    paths: [
      { path: "pipe", sessions: 3, duration_ms: 125_000, bytes_in: 2_500, bytes_out: 999 },
      { path: "direct", sessions: 2, duration_ms: 7_380_000, bytes_in: 3_400_000, bytes_out: 12_000 },
      { path: "iroh", sessions: 0, duration_ms: 0, bytes_in: 0, bytes_out: 0 },
    ],
    upgrades: { offers: 3, attempts: 3, succeeded: 2, failed: 1, fallbacks: 1 },
    ...overrides,
  };
}

afterEach(async () => {
  await cleanupUi();
  vi.restoreAllMocks();
  vi.clearAllMocks();
});

async function render() {
  const view = await renderUi(<RelayPathStatsGroup />);
  await actUi(async () => {
    await Promise.resolve();
  });
  return view.container;
}

describe("RelayPathStatsGroup", () => {
  it("shows every path, iroh as not available, and the upgrades", async () => {
    services.getRelayPathStats.mockResolvedValue(stats());
    const c = await render();
    const text = c.textContent ?? "";
    expect(text).toContain("relay_stats_group");
    expect(text).toContain("relay_stats_privacy");
    expect(c.querySelector('[data-path="pipe"]')?.textContent).toContain('"count":3');
    expect(c.querySelector('[data-path="pipe"]')?.textContent).toContain("2.5 kB");
    expect(c.querySelector('[data-path="direct"]')?.textContent).toContain("3.4 MB");
    expect(c.querySelector('[data-path="iroh"]')?.textContent).toBe("relay_stats_path_none");
    expect(text).toContain("relay_stats_path_iroh_desc");
    expect(text).toContain('"fallbacks":1');
  });

  it("has an empty state that still says nothing leaves the machine", async () => {
    services.getRelayPathStats.mockResolvedValue(stats({ sessions: 0, since_ms: null }));
    const c = await render();
    expect(c.textContent).toContain("relay_stats_empty");
    expect(c.textContent).toContain("relay_stats_privacy");
    expect(c.querySelector("[data-path]")).toBeNull();
  });

  it("says so when the counters cannot be read, and can retry", async () => {
    services.getRelayPathStats.mockRejectedValueOnce(new Error("locked"));
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const c = await render();
    expect(c.textContent).toContain("relay_stats_failed");
    services.getRelayPathStats.mockResolvedValue(stats());
    const retry = [...c.querySelectorAll("button")].find((b) => b.textContent === "relay_stats_refresh");
    expect(retry).toBeDefined();
    await actUi(async () => {
      retry?.click();
      await Promise.resolve();
    });
    expect(services.getRelayPathStats).toHaveBeenCalledTimes(2);
    expect(c.querySelector('[data-path="pipe"]')).not.toBeNull();
  });

  it("keeps the loaded totals when a refresh fails, and says it failed", async () => {
    services.getRelayPathStats.mockResolvedValueOnce(stats());
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const c = await render();
    expect(c.textContent).not.toContain("relay_stats_failed");
    services.getRelayPathStats.mockRejectedValueOnce(new Error("locked"));
    const refresh = [...c.querySelectorAll("button")].find((b) => b.textContent === "relay_stats_refresh");
    await actUi(async () => {
      refresh?.click();
      await Promise.resolve();
    });
    expect(c.querySelector('[role="alert"]')?.textContent).toBe("relay_stats_failed");
    expect(c.querySelector('[data-path="pipe"]')?.textContent).toContain('"count":3');
    expect([...c.querySelectorAll("button")].filter((b) => b.textContent === "relay_stats_refresh")).toHaveLength(1);
  });
});
