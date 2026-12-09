// @vitest-environment happy-dom

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));

const getMetricDetail = vi.fn((..._args: unknown[]): Promise<unknown> => Promise.reject("unset"));
vi.mock("../../../services/tauri/metrics", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../services/tauri/metrics")>()),
  getMetricDetail: (...args: unknown[]) => getMetricDetail(...args),
}));

// Navigation (restoring archived chats) is covered in openDetailChat.test.tsx.
const openDetailChat = vi.fn((_workspaceId: string, _chatId: string) => Promise.resolve(true));
vi.mock("./openDetailChat", () => ({
  openDetailChat: (workspaceId: string, chatId: string) => openDetailChat(workspaceId, chatId),
}));

import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type {
  CostDetail,
  DashboardMetrics,
  FailedSessionRow,
  SuccessDetail,
  UsageSessionRow,
} from "../../../types/metrics";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { MetricDetailModal } from "./MetricDetailModal";
import { METRIC_DETAIL_MODAL } from "./types";

const metrics: DashboardMetrics = {
  activeSessions: 2,
  sessionsToday: 29,
  commitsToday: 78,
  additions7d: 48000,
  deletions7d: 5200,
  cost30dUsd: 63.5,
  successRate30d: 0.67,
  commitsDaily14d: [1, 2],
  costDaily30d: [1, 4.25],
  totalInputTokens30d: 5400,
  totalOutputTokens30d: 400,
  cacheHitRate30d: 0.98,
  tokensDaily30d: [3, 4],
};

// ---- fixtures, from the real types -------------------------------------------

function failed(over: Partial<FailedSessionRow> = {}): FailedSessionRow {
  return {
    agentSessionId: "a1",
    chatSessionId: "c1",
    workspaceId: "w1",
    workspaceName: "Refund reason codes",
    workspaceDeleted: false,
    repositoryId: "r1",
    repositoryName: "seed-shop",
    startedAt: "2026-12-01T12:00:00Z",
    endedAt: "2026-12-01T12:22:00Z",
    turnCount: 14,
    completedOk: false,
    endReason: null,
    ...over,
  };
}

function success(over: Partial<SuccessDetail> = {}): SuccessDetail {
  return {
    average: { completedOk: 18, ended: 27, rate: 18 / 27 },
    runningCount: 2,
    daily: [
      {
        date: "2026-12-01",
        value: { completedOk: 6, ended: 10, rate: 0.6 },
        splits: {
          r1: { completedOk: 4, ended: 6, rate: 4 / 6 },
          r2: { completedOk: 2, ended: 4, rate: 0.5 },
        },
      },
      {
        date: "2026-12-02",
        value: { completedOk: 12, ended: 17, rate: 12 / 17 },
        splits: { r1: { completedOk: 12, ended: 17, rate: 12 / 17 } },
      },
    ],
    repositories: [
      { repositoryId: "r1", name: "seed-shop", value: { completedOk: 16, ended: 23, rate: 16 / 23 }, share: 0.85 },
      { repositoryId: "r2", name: null, value: { completedOk: 2, ended: 4, rate: 0.5 }, share: 0.15 },
    ],
    reasons: [],
    failedSessions: {
      rows: [
        failed(),
        failed({
          agentSessionId: "a2",
          chatSessionId: null,
          workspaceId: null,
          workspaceName: null,
          workspaceDeleted: true,
          startedAt: "2026-12-02T12:00:00Z",
          endedAt: "2026-12-02T13:08:00Z",
        }),
      ],
      total: 2,
    },
    ...over,
  };
}

function usage(over: Partial<UsageSessionRow> = {}): UsageSessionRow {
  return {
    agentSessionId: "u1",
    chatSessionId: "c1",
    workspaceId: "w1",
    workspaceName: "Lead: Checkout revamp",
    workspaceDeleted: false,
    repositoryId: "r1",
    repositoryName: "seed-shop",
    models: ["Opus 5.5"],
    turnCount: 412,
    costSource: "reported",
    costUsd: 612.4,
    totalTokens: 1000,
    day: "2026-12-02",
    ...over,
  };
}

function cost(over: Partial<CostDetail> = {}): CostDetail {
  return {
    totalUsd: 1000,
    reportedShare: 0.82,
    estimatedShare: 0.18,
    noModelUsd: 300,
    firstTurnUsageDate: "2026-12-02",
    daily: [
      { date: "2026-12-01", value: 300, splits: {} },
      { date: "2026-12-02", value: 400, splits: { "Opus 5.5": 300, "Haiku 5.5": 100 } },
      { date: "2026-12-03", value: 300, splits: { "Opus 5.5": 300 } },
    ],
    repositories: [
      { repositoryId: "r1", name: "seed-shop", value: 610, share: 0.61 },
      { repositoryId: "r2", name: "claudette", value: 390, share: 0.39 },
    ],
    topSessions: {
      rows: [
        usage(),
        usage({
          agentSessionId: "u2",
          chatSessionId: "c2",
          workspaceId: "w2",
          workspaceName: "Rich data blocks",
          repositoryName: "claudette",
          models: ["Opus 5.5", "Haiku 5.5"],
          costSource: "estimated",
          costUsd: 344.18,
          day: "2026-12-03",
        }),
        usage({
          agentSessionId: "u3",
          chatSessionId: null,
          workspaceId: null,
          workspaceName: null,
          workspaceDeleted: true,
          models: [],
          costSource: "none",
          costUsd: 20,
          day: null,
        }),
      ],
      total: 3,
    },
    ...over,
  };
}

// ---- helpers ---------------------------------------------------------------

const dialogText = () => document.body.textContent ?? "";
const headers = () => [...document.querySelectorAll("th")].map((th) => th.textContent);
const bodyRows = () => [...document.querySelectorAll<HTMLElement>("tbody tr")];
const radio = (label: string) =>
  [...document.querySelectorAll<HTMLButtonElement>("[role=radio]")].find((b) => b.textContent === label)!;
const settle = () => actUi(() => undefined);

async function open(metric: "success" | "cost", range = "30d") {
  useAppStore.setState({ activeModal: METRIC_DETAIL_MODAL, modalData: { metric, range } });
  await renderUi(<MetricDetailModal />);
  await settle();
}


beforeEach(() => {
  getMetricDetail.mockReset();
  openDetailChat.mockClear();
  useAppStore.setState({
    dashboardMetrics: metrics,
    dashboardRange: "30d",
    activeModal: null,
    modalData: {},
  });
});

afterEach(cleanupUi);

// ---- Success ---------------------------------------------------------------

describe("success detail", () => {
  beforeEach(() => {
    getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "success", ...success() }));
  });

  it("shows the rate, ended and running counts, the daily rate with its average line and per-repo rates", async () => {
    await open("success");
    expect(getMetricDetail).toHaveBeenCalledWith("success", "30d", "none");
    expect(document.querySelector("[data-testid=detail-value]")?.textContent).toBe("67%");
    expect(dialogText()).toContain("18 of 27 ended sessions finished cleanly");
    expect(dialogText()).toContain("2 still running, not counted");
    expect(document.querySelector("[data-testid=chart-average]")).not.toBeNull();
    expect(dialogText()).toContain("67% average");
    // A 0-100% scale: 60% fills 60 of the chart's 100 units, not the full height.
    expect(Number(document.querySelector('g[data-date="2026-12-01"] rect')?.getAttribute("height"))).toBeCloseTo(60);
    // A rate's legend total is the range rate, not the sum of daily rates.
    const legend = document.querySelector('li[data-series="rate"]')!;
    expect(legend.textContent).toBe("Finished cleanly67%");
    const repos = document.querySelector("[data-testid=success-repos]")!;
    expect(repos.textContent).toContain("seed-shop70% · 16 of 23");
    expect(repos.textContent).toContain("Removed repository50% · 2 of 4");
    expect(dialogText()).toContain("Didn't finish cleanly");
  });

  it("omits the running line when nothing is running", async () => {
    getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "success", ...success({ runningCount: 0 }) }));
    await open("success");
    expect(dialogText()).not.toContain("still running");
  });

  it("splits by repository: each repo's segment adds up to the day's rate", async () => {
    await open("success");
    await actUi(() => radio("Repository").click());
    await settle();
    expect(getMetricDetail).toHaveBeenLastCalledWith("success", "30d", "repository");
    const day = document.querySelector('[data-day="2026-12-01"]')!;
    expect(day.getAttribute("aria-label")).toBe("2026-12-01: 60%");
    expect(document.querySelector('li[data-series="r1"]')?.textContent).toBe("seed-shop70%");
  });

  it("merges every removed repository into one series, legend rate and repository line", async () => {
    const detail = success({
      daily: [
        {
          date: "2026-12-01",
          value: { completedOk: 6, ended: 10, rate: 0.6 },
          splits: {
            r1: { completedOk: 4, ended: 6, rate: 4 / 6 },
            r2: { completedOk: 1, ended: 2, rate: 0.5 },
            r3: { completedOk: 1, ended: 2, rate: 0.5 },
          },
        },
      ],
      repositories: [
        { repositoryId: "r1", name: "seed-shop", value: { completedOk: 4, ended: 6, rate: 4 / 6 }, share: 0.6 },
        { repositoryId: "r2", name: null, value: { completedOk: 1, ended: 2, rate: 0.5 }, share: 0.2 },
        { repositoryId: "r3", name: null, value: { completedOk: 0, ended: 2, rate: 0 }, share: 0.2 },
      ],
    });
    getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "success", ...detail }));
    await open("success");
    await actUi(() => radio("Repository").click());
    await settle();
    const legend = [...document.querySelectorAll("li[data-series]")].map((li) => li.textContent);
    // Removed: 1 of 4 ended sessions finished cleanly, pooled rather than averaged.
    expect(legend).toEqual(["seed-shop67%", "Removed repository25%"]);
    // One segment for both removed repos: their 2 clean finishes of the day's 10 ended.
    const segments = document.querySelectorAll('g[data-date="2026-12-01"] rect');
    expect(segments).toHaveLength(2);
    expect(Number(segments[1].getAttribute("height"))).toBeCloseTo(20);
    const repos = document.querySelector("[data-testid=success-repos]")!;
    expect(repos.textContent?.match(/Removed repository/g)).toHaveLength(1);
    expect(repos.textContent).toContain("Removed repository25% · 1 of 4");
  });

  it("marks a day whose ended sessions all failed, unlike a day nothing ended, in both splits", async () => {
    const detail = success({
      daily: [
        { date: "2026-12-01", value: { completedOk: 0, ended: 3, rate: 0 }, splits: { r1: { completedOk: 0, ended: 3, rate: 0 } } },
        { date: "2026-12-02", value: { completedOk: 0, ended: 0, rate: 0 }, splits: {} },
      ],
    });
    getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "success", ...detail }));
    const marked = () =>
      [...document.querySelectorAll("[data-testid=chart-zero]")].map((el) => el.closest("g")?.getAttribute("data-date"));
    await open("success");
    expect(marked()).toEqual(["2026-12-01"]);
    expect(document.querySelector('[data-day="2026-12-01"]')?.getAttribute("aria-label")).toBe("2026-12-01: 0%");
    await actUi(() => radio("Repository").click());
    await settle();
    expect(marked()).toEqual(["2026-12-01"]);
  });

  it("lists when each session started, the day a clicked bar filters on", async () => {
    // Started on Dec 1, ended on Dec 2: it belongs to Dec 1's bar.
    const detail = success({
      failedSessions: {
        rows: [failed({ startedAt: "2026-12-01T12:00:00Z", endedAt: "2026-12-02T12:00:00Z" })],
        total: 1,
      },
    });
    getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "success", ...detail }));
    await open("success");
    await actUi(() =>
      document.querySelector('[data-day="2026-12-01"]')!.dispatchEvent(new MouseEvent("click", { bubbles: true })),
    );
    expect(bodyRows()).toHaveLength(1);
    const cells = [...bodyRows()[0].querySelectorAll("td")].map((td) => td.textContent);
    const started = headers().indexOf("Started");
    const ended = headers().indexOf("Ended");
    expect(started).toBeGreaterThan(-1);
    expect(cells[started]).not.toBe(cells[ended]);
  });

  it("hides the Why column, the reason chips and the breakdown while every end reason is null", async () => {
    await open("success");
    expect(headers()).toEqual(["Session", "Repository", "Turns", "Started", "Length", "Ended"]);
    expect(document.querySelector("[role=radiogroup][aria-label='Filter by reason']")).toBeNull();
    expect(document.querySelector("[data-testid=success-reasons]")).toBeNull();
    expect(dialogText()).not.toContain("Why sessions didn't finish");
  });

  it("shows the Why column, reason chips and breakdown when rows carry reasons", async () => {
    const detail = success({
      reasons: [
        { reason: "error", count: 4 },
        { reason: "stopped", count: 2 },
      ],
      failedSessions: {
        rows: [
          failed({ endReason: "error" }),
          failed({ agentSessionId: "a2", chatSessionId: "c2", endReason: "stopped" }),
          failed({ agentSessionId: "a3", chatSessionId: "c3", endReason: "error" }),
        ],
        total: 3,
      },
    });
    getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "success", ...detail }));
    await open("success");
    expect(headers()).toContain("Why");
    expect(bodyRows()[0].textContent).toContain("Error");
    const breakdown = document.querySelector("[data-testid=success-reasons]")!;
    expect(breakdown.textContent).toContain("Why sessions didn't finish");
    expect(breakdown.textContent).toContain("Stopped by you");
    const chips = document.querySelector("[role=radiogroup][aria-label='Filter by reason']")!;
    expect(chips).not.toBeNull();
    const stopped = [...chips.querySelectorAll<HTMLButtonElement>("[role=radio]")].find((b) =>
      b.textContent?.startsWith("Stopped by you"),
    )!;
    await actUi(() => stopped.click());
    expect(bodyRows()).toHaveLength(1);
    expect(bodyRows()[0].getAttribute("data-row-id")).toBe("a2");
    const all = [...chips.querySelectorAll<HTMLButtonElement>("[role=radio]")].find((b) => b.textContent === "All")!;
    await actUi(() => all.click());
    expect(bodyRows()).toHaveLength(3);
  });

  it("hides the breakdown when reasons are counted but no listed row carries one", async () => {
    getMetricDetail.mockImplementation(() =>
      Promise.resolve({ metric: "success", ...success({ reasons: [{ reason: "error", count: 4 }] }) }),
    );
    await open("success");
    expect(document.querySelector("[data-testid=success-reasons]")).toBeNull();
    expect(headers()).not.toContain("Why");
  });

  it("shows the Why column and chips, but no breakdown, when reasons is empty", async () => {
    const detail = success({ reasons: [], failedSessions: { rows: [failed({ endReason: "limit" })], total: 1 } });
    getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "success", ...detail }));
    await open("success");
    expect(headers()).toContain("Why");
    expect(document.querySelector("[role=radiogroup][aria-label='Filter by reason']")).not.toBeNull();
    expect(document.querySelector("[data-testid=success-reasons]")).toBeNull();
  });

  it("opens a row's chat by chatSessionId; a row without one is listed but not clickable, with a hint", async () => {
    await open("success");
    const [live, gone] = bodyRows();
    expect(gone.getAttribute("aria-disabled")).toBe("true");
    expect(gone.hasAttribute("tabindex")).toBe(false);
    expect(gone.textContent).toContain("Its workspace was deleted, so it can't be opened");
    expect(gone.textContent).toContain("Deleted workspace");
    await actUi(() => gone.click());
    expect(openDetailChat).not.toHaveBeenCalled();
    expect(useAppStore.getState().activeModal).toBe(METRIC_DETAIL_MODAL);

    expect(live.getAttribute("tabindex")).toBe("0");
    await actUi(() => live.click());
    expect(openDetailChat).toHaveBeenCalledWith("w1", "c1");
    expect(useAppStore.getState().activeModal).toBeNull();
  });

  it("labels and filters the rolled_back and interrupted reasons", async () => {
    const detail = success({
      reasons: [
        { reason: "rolled_back", count: 1 },
        { reason: "interrupted", count: 1 },
      ],
      failedSessions: {
        rows: [
          failed({ endReason: "rolled_back" }),
          failed({ agentSessionId: "a2", chatSessionId: "c2", endReason: "interrupted" }),
        ],
        total: 2,
      },
    });
    getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "success", ...detail }));
    await open("success");
    expect(bodyRows()[0].textContent).toContain("Rolled back");
    expect(bodyRows()[1].textContent).toContain("Interrupted");
    expect(document.querySelector("[data-testid=success-reasons]")?.textContent).toContain("Rolled back");
    const chips = document.querySelector("[role=radiogroup][aria-label='Filter by reason']")!;
    const chip = (label: string) =>
      [...chips.querySelectorAll<HTMLButtonElement>("[role=radio]")].find((b) => b.textContent?.startsWith(label))!;
    await actUi(() => chip("Interrupted").click());
    expect(bodyRows().map((r) => r.getAttribute("data-row-id"))).toEqual(["a2"]);
    await actUi(() => chip("Rolled back").click());
    expect(bodyRows().map((r) => r.getAttribute("data-row-id"))).toEqual(["a1"]);
  });

  it("counts against the full total when the list is capped, and says filters cover the loaded rows", async () => {
    const capped = success();
    getMetricDetail.mockImplementation(() =>
      Promise.resolve({ metric: "success", ...capped, failedSessions: { ...capped.failedSessions, total: 350 } }),
    );
    await open("success");
    const count = () => document.querySelector("section[aria-labelledby] h4 + span")?.textContent;
    expect(count()).toBe("2 of 350");
    expect(document.querySelector("[data-testid=detail-rows-capped]")?.textContent).toBe(
      "Showing the 2 most recent of 350 sessions. Day and reason filters cover only these.",
    );
    await actUi(() =>
      document.querySelector('[data-day="2026-12-02"]')!.dispatchEvent(new MouseEvent("click", { bubbles: true })),
    );
    // A day filter only sees the loaded rows: counted against those.
    expect(count()).toBe("1 of 2");
  });

  it("shows no capped note when every matching row is loaded", async () => {
    await open("success");
    expect(document.querySelector("section[aria-labelledby] h4 + span")?.textContent).toBe("2 of 2");
    expect(document.querySelector("[data-testid=detail-rows-capped]")).toBeNull();
  });

  it("says a row whose chat moved on can't be opened", async () => {
    const detail = success({ failedSessions: { rows: [failed({ chatSessionId: null })], total: 1 } });
    getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "success", ...detail }));
    await open("success");
    expect(bodyRows()[0].textContent).toContain("Its chat has moved on, so it can't be opened");
  });

  it("refetches on range changes, sending no range for All", async () => {
    await open("success");
    await actUi(() => radio("7 days").click());
    await settle();
    expect(getMetricDetail).toHaveBeenLastCalledWith("success", "7d", "none");
    await actUi(() => radio("All").click());
    await settle();
    expect(getMetricDetail).toHaveBeenLastCalledWith("success", undefined, "none");
    expect(getMetricDetail).toHaveBeenCalledTimes(3);
  });
});

// ---- Cost ------------------------------------------------------------------

describe("cost detail", () => {
  it("shows an unavailable state, and the tile's number, while cost isn't served", async () => {
    getMetricDetail.mockImplementation(() => Promise.reject("metric detail not available yet for 'cost'"));
    await open("cost");
    expect(getMetricDetail).toHaveBeenCalledWith("cost", "30d", "model");
    expect(dialogText()).toContain("Cost per session isn't recorded yet.");
    expect(document.querySelector("[data-testid=detail-value]")?.textContent).toBe("$63.50");
    expect(document.querySelector("table")).toBeNull();
    expect(document.querySelector("section[aria-labelledby]")?.hasAttribute("hidden")).toBe(true);
    expect(document.querySelector("li[data-series], [data-day]")).toBeNull();
    expect(dialogText()).not.toContain("Most expensive sessions");
    expect(dialogText()).not.toContain("Couldn't load these numbers.");
  });

  it("keeps the generic error for other failures", async () => {
    getMetricDetail.mockImplementation(() => Promise.reject("database is locked"));
    await open("cost");
    expect(dialogText()).toContain("Couldn't load these numbers.");
    expect(dialogText()).not.toContain("Cost per session isn't recorded yet.");
  });

  describe("with data", () => {
    beforeEach(() => {
      getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "cost", ...cost() }));
    });

    it("stacks by model with the no-model series, legend totals and the per-turn marker", async () => {
      await open("cost");
      expect(document.querySelector("[data-testid=detail-value]")?.textContent).toBe("$1.0k");
      const legend = [...document.querySelectorAll("li[data-series]")].map((li) => li.textContent);
      expect(legend).toEqual(["Opus 5.5$600.00", "Haiku 5.5$100.00", "No model recorded$300.00"]);
      expect(document.querySelector("[data-testid=chart-marker]")).not.toBeNull();
      expect(dialogText()).toContain("Model recorded per turn from here");
      expect(document.querySelector("[data-testid=chart-average]")).not.toBeNull();
      expect(dialogText()).toContain("$333.33 / day average");
    });

    it("lists the most expensive sessions, hiding no column of dashes", async () => {
      await open("cost");
      expect(dialogText()).toContain("Most expensive sessions");
      expect(headers()).toEqual(["Session", "Repository", "Models", "Turns", "Cost source", "Cost"]);
      expect(bodyRows()[1].textContent).toContain("Estimated");
      expect(bodyRows()[2].getAttribute("aria-disabled")).toBe("true");
    });

    it("filters the sessions to a clicked day, and clears the filter", async () => {
      await open("cost");
      expect(bodyRows()).toHaveLength(3);
      await actUi(() =>
        document.querySelector('[data-day="2026-12-03"]')!.dispatchEvent(new MouseEvent("click", { bubbles: true })),
      );
      expect(bodyRows().map((r) => r.getAttribute("data-row-id"))).toEqual(["u2"]);
      const clear = [...document.querySelectorAll("button")].find((b) => b.textContent === "Show all days")!;
      await actUi(() => clear.click());
      expect(bodyRows()).toHaveLength(3);
    });

    it("shows the filtered-empty state for a day with no listed sessions", async () => {
      await open("cost");
      await actUi(() =>
        document.querySelector('[data-day="2026-12-01"]')!.dispatchEvent(new MouseEvent("click", { bubbles: true })),
      );
      expect(bodyRows()).toHaveLength(0);
      expect(dialogText()).toContain("No sessions to list.");
    });

    it("shows the repository share and how the numbers are made", async () => {
      await open("cost");
      const repos = document.querySelector("[data-testid=cost-repos]")!;
      expect(repos.textContent).toContain("seed-shop$610.00 · 61%");
      expect(repos.textContent).toContain("claudette$390.00 · 39%");
      const note = document.querySelector("[data-testid=cost-note]")!;
      expect(note.textContent).toContain("How these numbers are made");
      expect(note.textContent).toContain(
        "82% reported by the backend, 18% estimated from token counts and list prices.",
      );
      expect(note.textContent).toMatch(/\$300\.00 is from before .+ or from deleted workspaces, so it has no model\./);
    });

    it("names the unplaced spend 'Not recorded' for other splits, and refetches with the wire split", async () => {
      await open("cost");
      await actUi(() => radio("Backend").click());
      await settle();
      expect(getMetricDetail).toHaveBeenLastCalledWith("cost", "30d", "backend_kind");
      expect(document.querySelector(`li[data-series="__unsplit__"]`)?.textContent).toContain("Not recorded");
      await actUi(() => radio("Effort").click());
      await settle();
      expect(getMetricDetail).toHaveBeenLastCalledWith("cost", "30d", "effort");
      await actUi(() => radio("Today").click());
      await settle();
      expect(getMetricDetail).toHaveBeenLastCalledWith("cost", "today", "effort");
    });

    it("keeps sub-cent spend: the chart and legend add up to the header", async () => {
      const daily = Array.from({ length: 30 }, (_, i) => ({
        date: `2026-11-${String(i + 1).padStart(2, "0")}`,
        value: 0.004,
        splits: {},
      }));
      getMetricDetail.mockImplementation(() =>
        Promise.resolve({ metric: "cost", ...cost({ totalUsd: 0.12, noModelUsd: 0.12, daily, firstTurnUsageDate: null }) }),
      );
      await open("cost");
      expect(document.querySelector("[data-testid=detail-value]")?.textContent).toBe("$0.12");
      expect(document.querySelector('li[data-series="__unsplit__"]')?.textContent).toBe("No model recorded$0.12");
      expect(document.querySelectorAll('rect[data-series="__unsplit__"]')).toHaveLength(30);
      expect(document.querySelector("[data-testid=cost-note]")?.textContent).toContain("$0.12 is from older turns");
    });

    it("treats float noise in the remainder as zero", async () => {
      // Both orders: 0.1 + 0.2 overshoots 0.3, and 0.7 + 0.2 + 0.1 falls
      // short of 1 by ~1e-16, which must not become a "No model" sliver.
      expect(1 - (0.7 + 0.2 + 0.1)).toBeGreaterThan(0);
      const daily: CostDetail["daily"] = [
        { date: "2026-12-01", value: 0.3, splits: { a: 0.1, b: 0.2 } },
        { date: "2026-12-02", value: 1, splits: { c: 0.7, b: 0.2, a: 0.1 } },
      ];
      getMetricDetail.mockImplementation(() =>
        Promise.resolve({ metric: "cost", ...cost({ totalUsd: 1.3, noModelUsd: 0, daily }) }),
      );
      await open("cost");
      const legend = [...document.querySelectorAll("li[data-series]")].map((li) => li.getAttribute("data-series"));
      expect(legend).toEqual(["c", "b", "a"]);
    });

    it("counts top sessions against the full total when capped", async () => {
      const base = cost();
      getMetricDetail.mockImplementation(() =>
        Promise.resolve({ metric: "cost", ...base, topSessions: { ...base.topSessions, total: 350 } }),
      );
      await open("cost");
      expect(document.querySelector("section[aria-labelledby] h4 + span")?.textContent).toBe("3 of 350");
      expect(document.querySelector("[data-testid=detail-rows-capped]")?.textContent).toContain(
        "Showing the 3 most expensive of 350 sessions.",
      );
    });

    it("names repository series by name for the repository split", async () => {
      const detail = cost({
        daily: [{ date: "2026-12-02", value: 1000, splits: { r1: 610, r2: 390 } }],
        noModelUsd: 0,
      });
      getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "cost", ...detail }));
      await open("cost");
      await actUi(() => radio("Repository").click());
      await settle();
      const legend = [...document.querySelectorAll("li[data-series]")].map((li) => li.textContent);
      expect(legend).toEqual(["seed-shop$610.00", "claudette$390.00"]);
      expect(document.querySelector("[data-testid=cost-note]")?.textContent).not.toContain("no model");
    });

    it("pools every removed repository into one series and one repository line", async () => {
      const detail = cost({
        daily: [{ date: "2026-12-02", value: 1000, splits: { r1: 600, r2: 250, r3: 150 } }],
        repositories: [
          { repositoryId: "r1", name: "seed-shop", value: 600, share: 0.6 },
          { repositoryId: "r2", name: null, value: 250, share: 0.25 },
          { repositoryId: "r3", name: null, value: 150, share: 0.15 },
        ],
        noModelUsd: 0,
      });
      getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "cost", ...detail }));
      await open("cost");
      await actUi(() => radio("Repository").click());
      await settle();
      const legend = [...document.querySelectorAll("li[data-series]")].map((li) => li.textContent);
      expect(legend).toEqual(["seed-shop$600.00", "Removed repository$400.00"]);
      const repos = document.querySelector("[data-testid=cost-repos]")!;
      expect(repos.textContent?.match(/Removed repository/g)).toHaveLength(1);
      expect(repos.textContent).toContain("Removed repository$400.00 · 40%");
    });
  });
});

describe("detail section styles", () => {
  it("draw share bars in the neutral data swatch, never the accent", () => {
    const css = readFileSync(join(__dirname, "DetailSections.module.css"), "utf8");
    expect(css).toMatch(/background:\s*var\(--data-base\)/);
    expect(css).not.toMatch(/--accent-primary|--data-highlight|--accent-text/);
  });
});
