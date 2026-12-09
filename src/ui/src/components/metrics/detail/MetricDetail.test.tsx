// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const writeText = vi.fn((_text: string) => Promise.resolve());
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: (t: string) => writeText(t) }));

// The real loaders call get_metric_detail; no Tauri here.
const getMetricDetail = vi.fn((metric: string, ..._rest: unknown[]): Promise<unknown> =>
  metric === "cost"
    ? Promise.reject("metric detail not available yet for 'cost'")
    : Promise.resolve({
        metric,
        average: { completedOk: 0, ended: 0, rate: 0 },
        runningCount: 0,
        daily: [],
        repositories: [],
        reasons: [],
        failedSessions: { rows: [], total: 0 },
      }),
);
vi.mock("../../../services/tauri/metrics", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../services/tauri/metrics")>()),
  getMetricDetail: (metric: string, ...rest: unknown[]) => getMetricDetail(metric, ...rest),
}));

// Navigation (restoring archived chats) is covered in openDetailChat.test.tsx.
const openDetailChat = vi.fn((_workspaceId: string, _chatId: string) => Promise.resolve(true));
vi.mock("./openDetailChat", () => ({
  openDetailChat: (workspaceId: string, chatId: string) => openDetailChat(workspaceId, chatId),
}));

import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { DashboardMetrics } from "../../../types/metrics";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { ModalRouter } from "../../modals/ModalRouter";
import { StatsStrip } from "../widgets/StatsStrip";
import { MetricDetailModal } from "./MetricDetailModal";
import { METRIC_DETAIL_MODAL, METRIC_KEYS, type MetricDetailData, type MetricDetailLoader } from "./types";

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

function Harness() {
  const range = useAppStore((s) => s.dashboardRange);
  return (
    <>
      <StatsStrip range={range} />
      <ModalRouter />
    </>
  );
}

const tile = (metric: string) => document.querySelector<HTMLButtonElement>(`[data-metric-tile="${metric}"]`)!;
const dialog = () => document.querySelector<HTMLElement>("[role=dialog]");
const press = (el: Element, type: "keydown" | "keyup", key: string) =>
  el.dispatchEvent(new KeyboardEvent(type, { key, bubbles: true, cancelable: true }));
/** Let the loader's promise settle. */
const settle = () => actUi(() => undefined);

beforeEach(() => {
  writeText.mockClear();
  useAppStore.setState({
    dashboardMetrics: metrics,
    dashboardRange: "30d",
    activeModal: null,
    modalData: {},
    selectedWorkspaceId: null,
  });
});

afterEach(cleanupUi);

describe("stat tiles open the metric detail modal", () => {
  it("makes all six tiles buttons with the open arrow", async () => {
    await renderUi(<Harness />);
    for (const metric of METRIC_KEYS) {
      expect(tile(metric).tagName).toBe("BUTTON");
      expect(tile(metric).querySelector('[data-icon="arrow-up-right"]')).not.toBeNull();
    }
  });

  it("keeps the loading tiles as they were: static sections, no buttons", async () => {
    const { container } = await renderUi(<StatsStrip range="30d" loading />);
    expect(container.querySelector("button")).toBeNull();
    expect(container.querySelectorAll("section section")).toHaveLength(6);
  });

  it("opens with Enter, at the dashboard's range, and shows the tile's number", async () => {
    await renderUi(<Harness />);
    tile("cost").focus();
    await actUi(() => press(tile("cost"), "keydown", "Enter"));
    await settle();
    expect(useAppStore.getState().activeModal).toBe(METRIC_DETAIL_MODAL);
    expect(useAppStore.getState().modalData).toEqual({ metric: "cost", range: "30d" });
    expect(dialog()?.textContent).toContain("Cost");
    expect(document.querySelector("[data-testid=detail-value]")?.textContent).toBe("$63.50");
    const picked = dialog()!.querySelector('[role=radio][aria-checked="true"]');
    expect(picked?.textContent).toBe("30 days");
  });

  it("opens with Space", async () => {
    await renderUi(<Harness />);
    tile("tokens").focus();
    await actUi(() => press(tile("tokens"), "keydown", " "));
    expect(dialog()).toBeNull();
    await actUi(() => press(tile("tokens"), "keyup", " "));
    await settle();
    expect(useAppStore.getState().modalData).toMatchObject({ metric: "tokens" });
    expect(dialog()).not.toBeNull();
  });

  it("closes on Escape and returns focus to the tile that opened it", async () => {
    await renderUi(<Harness />);
    tile("success").focus();
    await actUi(() => press(tile("success"), "keydown", "Enter"));
    await settle();
    // Focus moved into the dialog, so the return below is real.
    expect(dialog()!.contains(document.activeElement)).toBe(true);
    await actUi(() => press(document.activeElement!, "keydown", "Escape"));
    expect(useAppStore.getState().activeModal).toBeNull();
    expect(dialog()).toBeNull();
    expect(document.activeElement).toBe(tile("success"));
  });

  it("changes only the modal's range, never the dashboard's", async () => {
    await renderUi(<Harness />);
    await actUi(() => tile("sessions").click());
    await settle();
    const option = (label: string) =>
      [...dialog()!.querySelectorAll<HTMLButtonElement>("[role=radio]")].find((b) => b.textContent === label)!;
    await actUi(() => option("7 days").click());
    await settle();
    expect(option("7 days").getAttribute("aria-checked")).toBe("true");
    expect(useAppStore.getState().dashboardRange).toBe("30d");
    await actUi(() => option("All").click());
    await settle();
    expect(option("All").getAttribute("aria-checked")).toBe("true");
    expect(useAppStore.getState().dashboardRange).toBe("30d");
    expect(tile("sessions").textContent).toContain("Sessions · 30 days");
    // The dashboard's number belongs to its own range: no stale value.
    expect(document.querySelector("[data-testid=detail-value]")?.textContent).toBe("—");
  });

  it("opens every tile with a placeholder: header number and an empty state", async () => {
    await renderUi(<Harness />);
    for (const metric of METRIC_KEYS) {
      await actUi(() => tile(metric).click());
      await settle();
      expect(dialog()).not.toBeNull();
      expect(document.querySelector("[data-testid=detail-value]")?.textContent).not.toBe("");
      expect(dialog()!.querySelector("table")).toBeNull();
      await actUi(() => useAppStore.getState().closeModal());
    }
  });
});

describe("detail table", () => {
  const data: MetricDetailData = {
    series: [{ key: "opus", label: "Opus" }],
    days: [
      { date: "2026-12-01", values: { opus: 5 } },
      { date: "2026-12-02", values: { opus: 2 } },
    ],
    rows: [
      { id: "1", workspaceId: "w1", sessionId: "s1", date: "2026-12-01", cells: { session: "Checkout", repository: "shop", cost: 5, cost_source: null, models: "Opus" } },
      { id: "2", workspaceId: "w2", sessionId: "s2", date: "2026-12-02", cells: { session: "Docs", repository: "site", cost: 2, cost_source: "" } },
    ],
  };
  const load: MetricDetailLoader = () => Promise.resolve(data);

  async function open() {
    useAppStore.setState({ activeModal: METRIC_DETAIL_MODAL, modalData: { metric: "cost", range: "7d" } });
    await renderUi(<MetricDetailModal load={load} />);
    await settle();
  }

  it("hides a column that is empty in every row", async () => {
    await open();
    const headers = [...document.querySelectorAll("th")].map((th) => th.textContent);
    expect(headers).toEqual(["Session", "Repository", "Models", "Cost"]);
    expect(document.querySelector("td")?.textContent).toBe("Checkout");
  });

  it("opens the row's session and closes the modal", async () => {
    openDetailChat.mockClear();
    await open();
    await actUi(() => document.querySelector<HTMLElement>('[data-row-id="2"]')!.click());
    expect(useAppStore.getState().activeModal).toBeNull();
    expect(openDetailChat).toHaveBeenCalledWith("w2", "s2");
  });

  it("copies the visible rows as CSV, following the day filter", async () => {
    await open();
    const copy = [...document.querySelectorAll("button")].find((b) => b.textContent === "Copy CSV")!;
    await actUi(() => copy.click());
    expect(writeText).toHaveBeenLastCalledWith(
      "Session,Repository,Models,Cost\r\nCheckout,shop,Opus,$5.00\r\nDocs,site,,$2.00",
    );
    const day = document.querySelector('[data-day="2026-12-02"]')!;
    await actUi(() => day.dispatchEvent(new MouseEvent("click", { bubbles: true })));
    expect(document.querySelectorAll("tbody tr")).toHaveLength(1);
    // Day 2 has no models: the column goes, from the table and the CSV.
    expect([...document.querySelectorAll("th")].map((th) => th.textContent)).toEqual([
      "Session",
      "Repository",
      "Cost",
    ]);
    expect(document.body.textContent).not.toContain("—");
    const copyAgain = [...document.querySelectorAll("button")].find((b) => /Copy CSV|Copied/.test(b.textContent ?? ""))!;
    await actUi(() => copyAgain.click());
    expect(writeText).toHaveBeenLastCalledWith("Session,Repository,Cost\r\nDocs,site,$2.00");
  });

  it("says when the clipboard write fails, without claiming it copied", async () => {
    writeText.mockImplementationOnce(() => Promise.reject(new Error("denied")));
    await open();
    const copy = [...document.querySelectorAll("button")].find((b) => b.textContent === "Copy CSV")!;
    await actUi(() => copy.click());
    await settle();
    expect(document.querySelector("[role=alert]")?.textContent).toBe("Couldn't copy to the clipboard.");
    expect(copy.textContent).toBe("Copy CSV");
  });
});
