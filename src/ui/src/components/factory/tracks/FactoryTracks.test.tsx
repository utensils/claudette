// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getFactoryInsights: vi.fn(),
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
import type { FactoryInsights, FactoryRun, FactoryTask } from "../../../types/factory";
import { makeRun, makeTask, makeWorkspace } from "../testFixtures";
import { FactoryTracks } from "./FactoryTracks";

let root: Root;
let container: HTMLElement;
const NOW = Date.parse("2026-11-27T12:00:00Z");
const iso = (minutesAgo: number) => new Date(NOW - minutesAgo * 60_000).toISOString();

function insights(over: Partial<FactoryInsights> = {}): FactoryInsights {
  return {
    factory_id: "f1",
    by_run: [],
    lead_without_run: { turns: 0, cost: 0, estimated_cost: 0, unpriced_turns: 0, tokens: 0 },
    spend_by_hour: [],
    timeline: [],
    ...over,
  };
}

async function render(tasks: FactoryTask[], runs: FactoryRun[], visible = true) {
  useAppStore.setState({
    tasksByFactory: { f1: tasks },
    runsByFactory: { f1: runs },
  });
  await act(async () => {
    root.render(<FactoryTracks factoryId="f1" visible={visible} />);
  });
  await act(async () => {
    await Promise.resolve();
  });
}

const segment = (id: string) => container.querySelector<HTMLButtonElement>(`[data-run-id="${id}"]`)!;
const zoom = (label: string) =>
  [...container.querySelectorAll<HTMLButtonElement>("[aria-pressed]")].find((b) => b.textContent === label)!;

describe("FactoryTracks", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
    vi.setSystemTime(NOW);
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.getFactoryInsights.mockResolvedValue(insights());
    useAppStore.setState({
      selectedWorkspaceId: null,
      workspaces: [makeWorkspace("ws-live")],
      insightsByFactory: {},
      insightsErrors: {},
      factoryErrors: {},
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

  it("draws a row per task with a labelled segment per run and loads the insights", async () => {
    mocks.getFactoryInsights.mockResolvedValue(
      insights({ by_run: [{ run_id: "r1", turns: 1, cost: 2, estimated_cost: 2, unpriced_turns: 0, tokens: 5 }] }),
    );
    await render(
      [makeTask("t1", "f1", { title: "Sidebar" }), makeTask("t2", "f1", { title: "Never ran" })],
      [
        makeRun("r1", "t1", { started_at: iso(90), finished_at: iso(60), workspace_id: "ws-live" }),
        makeRun("r2", "t1", { role_kind: "fix", status: "running", started_at: iso(30), finished_at: null }),
      ],
    );
    expect(mocks.getFactoryInsights).toHaveBeenCalledWith("f1");
    const rows = [...container.querySelectorAll("li[data-task-id]")].map((li) => li.getAttribute("data-task-id"));
    expect(rows).toEqual(["t1", "t2"]);
    expect(segment("r1").textContent).toContain("tracks.role_short.implement");
    expect(segment("r2").textContent).toContain('tracks.fix_round{"count":1}');
    // Spend is in the accessible description, marked estimated.
    expect(segment("r1").getAttribute("aria-label")).toContain("header.spend_estimated");
  });

  it("opens a run's session on click, and does nothing once its workspace is gone", async () => {
    await render(
      [makeTask("t1")],
      [
        makeRun("live", "t1", { started_at: iso(50), workspace_id: "ws-live", chat_session_id: "s-live" }),
        makeRun("gone", "t1", { started_at: iso(20), workspace_id: "ws-gone", chat_session_id: "s-gone" }),
      ],
    );
    await act(async () => segment("gone").click());
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
    expect(segment("gone").getAttribute("aria-disabled")).toBe("true");
    expect(segment("gone").getAttribute("aria-label")).toContain("tracks.workspace_gone");

    await act(async () => segment("live").click());
    expect(useAppStore.getState().selectedWorkspaceId).toBe("ws-live");
    expect(useAppStore.getState().selectedSessionIdByWorkspaceId["ws-live"]).toBe("s-live");
  });

  it("does not call a queued run's workspace gone: it has none yet", async () => {
    await render(
      [makeTask("t1")],
      [makeRun("q", "t1", { status: "queued", started_at: null, finished_at: null, workspace_id: null, chat_session_id: null })],
    );
    expect(segment("q").getAttribute("aria-label")).not.toContain("tracks.workspace_gone");
    expect(segment("q").getAttribute("aria-disabled")).toBe("true");
  });

  it("shows role, agent, duration, cost and outcome on hover", async () => {
    await render([makeTask("t1")], [makeRun("r1", "t1", { started_at: iso(90), finished_at: iso(60), status: "failed" })]);
    expect(container.querySelector('[role="tooltip"]')).toBeNull();
    await act(async () => {
      segment("r1").dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    });
    const tip = container.querySelector('[role="tooltip"]')!;
    expect(tip.textContent).toContain("role_kind.implement");
    expect(tip.textContent).toContain('tracks.model{"model":"opus"}');
    expect(tip.textContent).toContain("duration.m");
    expect(tip.textContent).toContain("header.spend_none");
    expect(tip.textContent).toContain("run_status.failed");
    await act(async () => {
      segment("r1").dispatchEvent(new MouseEvent("mouseout", { bubbles: true }));
    });
    expect(container.querySelector('[role="tooltip"]')).toBeNull();
  });

  it("zooms with the presets: a run from two hours ago is only drawn at 6 h and wider", async () => {
    await render([makeTask("t1")], [makeRun("old", "t1", { started_at: iso(180), finished_at: iso(120) })]);
    expect(zoom('tracks.zoom.6h').getAttribute("aria-pressed")).toBe("true");
    expect(segment("old")).not.toBeNull();
    await act(async () => zoom("tracks.zoom.1h").click());
    expect(zoom("tracks.zoom.1h").getAttribute("aria-pressed")).toBe("true");
    expect(segment("old")).toBeNull();
    await act(async () => zoom("tracks.zoom.all").click());
    expect(segment("old")).not.toBeNull();
  });

  it("caps the rows at fifty and shows more on request", async () => {
    const tasks = Array.from({ length: 120 }, (_, i) => makeTask(`t${i}`, "f1", { sort_order: i }));
    await render(tasks, []);
    expect(container.querySelectorAll("li[data-task-id]")).toHaveLength(50);
    const more = [...container.querySelectorAll("button")].find((b) => b.textContent?.startsWith("tracks.show_more"))!;
    await act(async () => more.click());
    expect(container.querySelectorAll("li[data-task-id]")).toHaveLength(100);
  });

  it("shows a failed load with a retry and still draws the runs it has", async () => {
    mocks.getFactoryInsights.mockRejectedValue({ code: "db", message: "locked" });
    await render([makeTask("t1")], [makeRun("r1", "t1", { started_at: iso(10) })]);
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('tracks.load_error{"message":"locked"}');
    expect(segment("r1")).not.toBeNull();
    mocks.getFactoryInsights.mockResolvedValue(insights());
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[role="alert"] button')!.click();
    });
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("does not load or tick while hidden behind another tab", async () => {
    await render([makeTask("t1")], [], false);
    expect(mocks.getFactoryInsights).not.toHaveBeenCalled();
  });
});
