// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));

const getMetricDetail = vi.fn((..._args: unknown[]): Promise<unknown> => Promise.reject("unset"));
vi.mock("../../../services/tauri/metrics", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../services/tauri/metrics")>()),
  getMetricDetail: (...args: unknown[]) => getMetricDetail(...args),
}));

const openDetailChat = vi.fn((_workspaceId: string, _chatId: string) => Promise.resolve(true));
vi.mock("./openDetailChat", () => ({
  openDetailChat: (workspaceId: string, chatId: string) => openDetailChat(workspaceId, chatId),
}));

import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { CommitsDetail, SessionsDetail } from "../../../types/metrics";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { MetricDetailModal } from "./MetricDetailModal";
import { METRIC_DETAIL_MODAL } from "./types";

const sessions: SessionsDetail = {
  total: 3,
  daily: [{ date: "2026-12-20", value: 3, splits: {} }],
  repositories: [{ repositoryId: "r1", name: "seed-shop", value: 3, share: 1 }],
  sessions: {
    rows: [
      {
        agentSessionId: "a1",
        chatSessionId: "c1",
        workspaceId: "w1",
        workspaceName: "Refund reason codes",
        workspaceDeleted: false,
        repositoryId: "r1",
        repositoryName: "seed-shop",
        startedAt: "2026-12-20T12:00:00Z",
        endedAt: null,
        turnCount: 9,
        completedOk: false,
      },
    ],
    total: 3,
  },
};

const commits: CommitsDetail = {
  total: 2,
  daily: [{ date: "2026-12-20", value: 2, splits: {} }],
  repositories: [],
  commits: { rows: [], total: 2 },
  sessions: {
    rows: [
      {
        agentSessionId: "a1",
        chatSessionId: "c1",
        workspaceId: "w1",
        workspaceName: "Refund reason codes",
        workspaceDeleted: false,
        repositoryId: "r1",
        repositoryName: "seed-shop",
        day: "2026-12-20",
        commits: 2,
        additions: 30,
        deletions: 4,
        lastCommittedAt: "2026-12-20T13:00:00Z",
      },
    ],
    total: 1,
  },
  workspaces: [],
};

const radio = (label: string) =>
  [...document.querySelectorAll<HTMLButtonElement>("[role=radio]")].find((b) => b.textContent === label)!;
const bodyRows = () => [...document.querySelectorAll<HTMLElement>("tbody tr")];
const settle = () => actUi(() => undefined);

async function open(metric: "sessions" | "commits") {
  useAppStore.setState({ activeModal: METRIC_DETAIL_MODAL, modalData: { metric, range: "30d" } });
  await renderUi(<MetricDetailModal />);
  await settle();
}

beforeEach(() => {
  getMetricDetail.mockReset();
  openDetailChat.mockClear();
  useAppStore.setState({ dashboardMetrics: null, dashboardRange: "30d", activeModal: null, modalData: {} });
});

afterEach(cleanupUi);

describe("sessions and commits detail modals", () => {
  it("loads sessions, lists them, splits by backend on the wire and opens a row's chat", async () => {
    getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "sessions", ...sessions }));
    await open("sessions");
    expect(getMetricDetail).toHaveBeenCalledWith("sessions", "30d", "repository");
    expect(document.querySelector("[data-testid=detail-value]")?.textContent).toBe("3");
    expect(bodyRows()).toHaveLength(1);
    expect(bodyRows()[0].textContent).toContain("Refund reason codes");

    await actUi(() => radio("Backend").click());
    await settle();
    expect(getMetricDetail).toHaveBeenLastCalledWith("sessions", "30d", "backend_kind");
    await actUi(() => radio("Model").click());
    await settle();
    expect(getMetricDetail).toHaveBeenLastCalledWith("sessions", "30d", "model");

    await actUi(() => bodyRows()[0].click());
    expect(openDetailChat).toHaveBeenCalledWith("w1", "c1");
  });

  it("loads commits per session and day and splits by workspace on the wire", async () => {
    getMetricDetail.mockImplementation(() => Promise.resolve({ metric: "commits", ...commits }));
    await open("commits");
    expect(getMetricDetail).toHaveBeenCalledWith("commits", "30d", "repository");
    expect(bodyRows()).toHaveLength(1);
    expect(bodyRows()[0].textContent).toContain("Refund reason codes");
    await actUi(() => radio("Workspace").click());
    await settle();
    expect(getMetricDetail).toHaveBeenLastCalledWith("commits", "30d", "workspace");
    expect(document.body.textContent).not.toContain("Nothing recorded for this range yet.");
  });
});
