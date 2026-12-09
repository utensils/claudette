// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MetricDetail, MetricKind, MetricSplit, MetricsRange } from "../../../types/metrics";

type Call = [MetricKind, MetricsRange | undefined, MetricSplit | undefined];
const getMetricDetail = vi.fn<(...args: Call) => Promise<MetricDetail>>();
vi.mock("../../../services/tauri/metrics", () => ({
  getMetricDetail: (...args: Call) => getMetricDetail(...args),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));

import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { MetricDetailModal } from "./MetricDetailModal";
import { METRIC_DETAIL_MODAL } from "./types";
import { churnDetail, commitsDetail, sessionsDetail, tokensDetail } from "./metricDetailFixtures";

const settle = () => actUi(() => undefined);
const dialog = () => document.querySelector<HTMLElement>("[role=dialog]")!;
const radio = (label: string) =>
  [...dialog().querySelectorAll<HTMLButtonElement>("[role=radio]")].find((b) => b.textContent === label)!;
const headers = () => [...document.querySelectorAll("th")].map((th) => th.textContent);
const selectWorkspace = vi.fn();
const selectSession = vi.fn();

async function open(metric: MetricKind, range: MetricsRange | "all" = "7d") {
  useAppStore.setState({ activeModal: METRIC_DETAIL_MODAL, modalData: { metric, range } });
  await renderUi(<MetricDetailModal />);
  await settle();
}

beforeEach(() => {
  getMetricDetail.mockReset();
  selectWorkspace.mockClear();
  selectSession.mockClear();
  useAppStore.setState({
    dashboardMetrics: null,
    dashboardRange: "30d",
    activeModal: null,
    modalData: {},
    selectWorkspace,
    selectSession,
  });
});

afterEach(cleanupUi);

const FIXTURES = {
  sessions: sessionsDetail,
  commits: commitsDetail,
  churn: churnDetail,
} as const;

describe.each(["sessions", "commits", "churn"] as const)("%s modal", (metric) => {
  beforeEach(() => getMetricDetail.mockImplementation(() => Promise.resolve(FIXTURES[metric]())));

  it("loads unsplit at the opening range, then refetches per split and range", async () => {
    await open(metric);
    expect(getMetricDetail).toHaveBeenLastCalledWith(metric, "7d", "none");
    expect(radio("Total").getAttribute("aria-checked")).toBe("true");
    expect(document.querySelectorAll("tbody tr").length).toBeGreaterThan(0);

    await actUi(() => radio("Repository").click());
    await settle();
    expect(getMetricDetail).toHaveBeenLastCalledWith(metric, "7d", "repository");
    expect(dialog().textContent).toContain("seed-shop");
    expect(dialog().textContent).toContain("Removed repository");

    await actUi(() => radio("30 days").click());
    await settle();
    expect(getMetricDetail).toHaveBeenLastCalledWith(metric, "30d", "repository");

    // "All" sends no range: all time.
    await actUi(() => radio("All").click());
    await settle();
    expect(getMetricDetail).toHaveBeenLastCalledWith(metric, undefined, "repository");
  });

  it("shows the response's number in the header", async () => {
    await open(metric, "all");
    const value = document.querySelector("[data-testid=detail-value]")?.textContent;
    expect(value).toBe(metric === "churn" ? "+140" : metric === "sessions" ? "4" : "2");
  });

  it("opens a row's chat by chatSessionId and ignores rows without one", async () => {
    await open(metric);
    const rows = [...document.querySelectorAll<HTMLElement>("tbody tr")];
    const hinted = rows.find((r) => /can't be opened|workspace deleted/.test(r.textContent ?? ""))!;
    expect(hinted).toBeDefined();
    await actUi(() => hinted.click());
    expect(selectSession).not.toHaveBeenCalled();
    expect(useAppStore.getState().activeModal).toBe(METRIC_DETAIL_MODAL);

    await actUi(() => rows[0].click());
    expect(selectWorkspace).toHaveBeenCalledWith("ws-1");
    expect(selectSession).toHaveBeenCalledWith("ws-1", "chat-1");
    expect(useAppStore.getState().activeModal).toBeNull();
  });

  it("draws no column of dashes and no cap note when the list is whole", async () => {
    await open(metric);
    for (const cell of document.querySelectorAll("td")) expect(cell.textContent).not.toBe("—");
    expect(document.querySelector("[data-testid=detail-cap]")).toBeNull();
  });
});

describe("column sets", () => {
  it("sessions: workspace, repository, status, turns, started", async () => {
    getMetricDetail.mockResolvedValue(sessionsDetail());
    await open("sessions");
    expect(headers()).toEqual(["Workspace", "Repository", "Status", "Turns", "Started"]);
  });

  it("commits: commit, workspace, repository, time, added, removed", async () => {
    getMetricDetail.mockResolvedValue(commitsDetail());
    await open("commits");
    expect(headers()).toEqual(["Commit", "Workspace", "Repository", "Committed", "Added", "Removed"]);
    expect(document.querySelector("td")?.textContent).toBe("abcdef12");
  });
});

describe("capped lists", () => {
  it("say N of M from the response total", async () => {
    const detail = sessionsDetail();
    if (detail.metric !== "sessions") throw new Error("fixture");
    detail.sessions.total = 312;
    getMetricDetail.mockResolvedValue(detail);
    await open("sessions");
    expect(document.querySelector("[data-testid=detail-cap]")?.textContent).toBe(
      "Showing the newest 3 of 312 sessions",
    );
  });

  it("drop a stale answer's cap when a newer range lands", async () => {
    let resolveSlow: (d: MetricDetail) => void = () => undefined;
    const capped = commitsDetail();
    if (capped.metric !== "commits") throw new Error("fixture");
    capped.commits.total = 500;
    getMetricDetail
      .mockResolvedValueOnce(commitsDetail())
      .mockImplementationOnce(() => new Promise((r) => (resolveSlow = r)))
      .mockResolvedValueOnce(commitsDetail());
    await open("commits");
    await actUi(() => radio("30 days").click());
    await actUi(() => radio("All").click());
    await settle();
    await actUi(() => resolveSlow(capped));
    await settle();
    expect(document.querySelector("[data-testid=detail-cap]")).toBeNull();
  });
});

describe("tokens modal", () => {
  it("shows the unavailable state and the tile's number on not-available", async () => {
    useAppStore.setState({
      dashboardMetrics: {
        activeSessions: 0,
        sessionsToday: 0,
        commitsToday: 0,
        additions7d: 0,
        deletions7d: 0,
        cost30dUsd: 0,
        successRate30d: 0,
        commitsDaily14d: [],
        costDaily30d: [],
        totalInputTokens30d: 5400,
        totalOutputTokens30d: 400,
        cacheHitRate30d: 0.98,
        tokensDaily30d: [],
      },
    });
    getMetricDetail.mockRejectedValue("metric detail not available yet for 'tokens'");
    await open("tokens", "30d");
    expect(getMetricDetail).toHaveBeenLastCalledWith("tokens", "30d", "model");
    expect(document.querySelector("[data-testid=detail-unavailable]")).not.toBeNull();
    expect(document.querySelector("[data-testid=detail-value]")?.textContent).toBe("5.8k");
    expect(dialog().textContent).toContain("The token breakdown isn't recorded yet.");
    expect(dialog().textContent).not.toContain("Couldn't load these numbers.");
    expect(document.querySelector("table")).toBeNull();
    // Focus stays inside the dialog.
    expect(dialog().contains(document.activeElement)).toBe(true);
  });

  it("keeps the ordinary error state for other failures", async () => {
    getMetricDetail.mockRejectedValue(new Error("database is locked"));
    await open("tokens");
    expect(document.querySelector("[data-testid=detail-unavailable]")).toBeNull();
    expect(dialog().textContent).toContain("Couldn't load these numbers.");
  });

  it("draws the fixture layout: model split, no-model bucket, marker, capped list", async () => {
    getMetricDetail.mockResolvedValue(tokensDetail());
    await open("tokens");
    expect(radio("Model").getAttribute("aria-checked")).toBe("true");
    expect(dialog().textContent).toContain("No model recorded");
    expect(dialog().textContent).toContain("Per-turn usage starts");
    expect(headers()).toEqual(["Workspace", "Repository", "Models", "Turns", "Tokens"]);
    expect(document.querySelector("[data-testid=detail-cap]")?.textContent).toBe(
      "Showing the top 2 of 9 sessions",
    );
    await actUi(() => radio("Backend").click());
    await settle();
    expect(getMetricDetail).toHaveBeenLastCalledWith("tokens", "7d", "backend_kind");
    await actUi(() => radio("Effort").click());
    await settle();
    expect(getMetricDetail).toHaveBeenLastCalledWith("tokens", "7d", "effort");
  });
});
