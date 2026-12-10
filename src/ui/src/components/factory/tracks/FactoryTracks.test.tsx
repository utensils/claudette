// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getFactoryInsights: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  getFactoryOverview: vi.fn(),
  getFactoryStatus: vi.fn(),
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

import { resetOverviewCache } from "../overview/useFactoryOverview";
import { useAppStore } from "../../../stores/useAppStore";
import type { FactoryInsights, FactoryRun, FactoryTask } from "../../../types/factory";
import { makeOverview, makeRun, makeSnapshot, makeStall, makeTask, makeWorkspace } from "../testFixtures";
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

const radio = (label: string) =>
  [...container.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find((b) => b.textContent === label)!;

/** Renders the tab; the older tests exercise the by-task layout, so it is selected unless asked otherwise. */
async function render(tasks: FactoryTask[], runs: FactoryRun[], visible = true, layout: "task" | "worker" = "task") {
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
  if (layout === "task" && visible) await act(async () => radio("tracks.layout.task").click());
}

const segment = (id: string) => container.querySelector<HTMLButtonElement>(`[data-run-id="${id}"]`)!;
const zoom = (label: string) =>
  [...container.querySelectorAll<HTMLButtonElement>("[aria-pressed]")].find((b) => b.textContent === label)!;

describe("FactoryTracks", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
    vi.setSystemTime(NOW);
    for (const fn of Object.values(mocks)) fn.mockReset();
    resetOverviewCache();
    mocks.getFactoryInsights.mockResolvedValue(insights());
    mocks.getFactoryOverview.mockResolvedValue(makeOverview());
    mocks.getFactoryStatus.mockResolvedValue(makeSnapshot());
    useAppStore.setState({
      statusByFactory: { f1: makeSnapshot() },
      factoryViewTab: {},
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
    // A task with no runs in the window is no longer a row of its own (U3): it is counted in one line.
    expect(rows).toEqual(["t1"]);
    expect(container.querySelector('[data-testid="idle-tasks"]')?.textContent).toBe('tracks.idle_tasks{"count":1}');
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
    await render(
      tasks,
      tasks.map((x) => makeRun(`r-${x.id}`, x.id, { started_at: iso(30), finished_at: iso(20) })),
    );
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

  describe("by worker", () => {
    const bar = (id: string) => container.querySelector<HTMLButtonElement>(`[data-run-id="${id}"]`)!;
    const slotOf = (id: string) => bar(id)?.closest("li")?.getAttribute("data-slot");

    it("is the default, and the control switches to the by-task rows and back", async () => {
      await render([makeTask("t1")], [makeRun("r1", "t1", { started_at: iso(30), finished_at: iso(20) })], true, "worker");
      expect(radio("tracks.layout.worker").getAttribute("aria-checked")).toBe("true");
      expect(container.querySelector("li[data-slot]")).not.toBeNull();
      expect(container.querySelector("li[data-task-id]")).toBeNull();
      await act(async () => radio("tracks.layout.task").click());
      expect(container.querySelector("li[data-task-id]")).not.toBeNull();
      expect(container.querySelector("li[data-slot]")).toBeNull();
      await act(async () => radio("tracks.layout.worker").click());
      expect(container.querySelector("li[data-slot]")).not.toBeNull();
    });

    it("draws a row per worker slot from max_workers, then the lead and you, and the busy strip", async () => {
      mocks.getFactoryOverview.mockResolvedValue(makeOverview({ max_workers: 4 }));
      await render([], [makeRun("l", null, { role_kind: "lead", started_at: iso(30), finished_at: iso(25) })], true, "worker");
      // No tasks: the tab says so instead of drawing capacity.
      expect(container.textContent).toContain("tracks.empty");
      await render([makeTask("t1")], [makeRun("l", null, { role_kind: "lead", started_at: iso(30), finished_at: iso(25) })], true, "worker");
      expect([...container.querySelectorAll("li[data-slot]")]).toHaveLength(4);
      expect(container.querySelector('li[data-lane="lead"] [data-run-id="l"]')).not.toBeNull();
      expect(container.querySelector('li[data-lane="you"]')).not.toBeNull();
      expect(container.querySelector('li[data-lane="busy"]')).not.toBeNull();
    });

    it("names the legend entries of this layout", async () => {
      await render([makeTask("t1")], [], true, "worker");
      const legend = container.querySelector("ul[aria-label='tracks.legend_aria']")!.textContent!;
      for (const key of ["finished", "running", "stalled", "waiting", "next"]) {
        expect(legend).toContain(`tracks.legend_${key}`);
      }
    });

    it("labels a bar with task, role, agent, duration and state, and marks review and fix runs", async () => {
      await render(
        [makeTask("t1", "f1", { title: "Alpha" })],
        [
          makeRun("fin", "t1", { started_at: iso(90), finished_at: iso(60) }),
          makeRun("rev", "t1", { role_kind: "review", started_at: iso(55), finished_at: iso(50) }),
        ],
        true,
        "worker",
      );
      const label = bar("fin").getAttribute("aria-label")!;
      expect(label).toContain("Alpha");
      expect(label).toContain("role_kind.implement");
      expect(label).toContain("duration.m");
      expect(label).toContain("tracks.state.finished");
      expect(bar("rev").textContent).toBe('tracks.bar_title{"task":"Alpha","suffix":"tracks.bar_suffix.review"}');
    });

    it("carries stalled and waiting-on-you in the bar's state, and a live run's tip", async () => {
      mocks.getFactoryOverview.mockResolvedValue(
        makeOverview({
          lanes: [{ slot: 1, run: { run_id: "slow", stall: makeStall("run_silent") } }] as never,
        }),
      );
      await render(
        [makeTask("t1"), makeTask("t2")],
        [
          makeRun("slow", "t1", { status: "running", started_at: iso(40), finished_at: null }),
          makeRun("ask", "t2", { status: "needs_attention", started_at: iso(35), finished_at: null }),
        ],
        true,
        "worker",
      );
      expect(bar("slow").dataset.state).toBe("stalled");
      expect(bar("slow").getAttribute("aria-label")).toContain("tracks.state.stalled");
      expect(bar("ask").dataset.state).toBe("waiting");
      expect(slotOf("slow")).toBe("1");
      expect(slotOf("ask")).toBe("2");
    });

    it("sketches the ready tasks after now, as up next", async () => {
      mocks.getFactoryOverview.mockResolvedValue(
        makeOverview({
          max_workers: 2,
          up_next: [{ task_id: "n1", title: "Rate-limit", waits_on: { kind: "ready", position: 1 } }] as never,
        }),
      );
      await render([makeTask("t1")], [makeRun("a", "t1", { status: "running", started_at: iso(10), finished_at: null })], true, "worker");
      const next = container.querySelector('[data-up-next="n1"]')!;
      expect(next.textContent).toBe('tracks.next_bar{"task":"Rate-limit"}');
      expect(next.closest("li")?.getAttribute("data-slot")).toBe("2");
    });

    it("opens a run's session on click, and a You bar opens the Overview tab", async () => {
      mocks.getFactoryOverview.mockResolvedValue(
        makeOverview({
          needs_you: [{ kind: "approval", event_id: 7, task_id: "t1", summary: "Approve Alpha", since: iso(130) }] as never,
        }),
      );
      mocks.getFactoryInsights.mockResolvedValue(
        insights({
          timeline: [
            {
              id: 7,
              kind: "owner_action",
              task_id: "t1",
              run_id: null,
              created_at: iso(130),
              from: null,
              to: null,
              action_id: null,
              summary: "Approve Alpha",
            },
          ],
        }),
      );
      useAppStore.setState({ factoryViewTab: { f1: "tracks" } });
      await render(
        [makeTask("t1")],
        [makeRun("live", "t1", { started_at: iso(50), workspace_id: "ws-live", chat_session_id: "s-live" })],
        true,
        "worker",
      );
      await act(async () => bar("live").click());
      expect(useAppStore.getState().selectedWorkspaceId).toBe("ws-live");
      const you = container.querySelector<HTMLButtonElement>("[data-you]")!;
      expect(you.getAttribute("aria-label")).toContain("Approve Alpha");
      await act(async () => you.click());
      expect(useAppStore.getState().factoryViewTab.f1).toBe("overview");
    });

    it.each([
      ["a rejected call", () => mocks.getFactoryOverview.mockRejectedValue({ code: "db", message: "no" })],
      ["an older app's null", () => mocks.getFactoryOverview.mockResolvedValue(null)],
    ])("%s: says live lane data is unavailable and still draws the runs", async (_name, arrange) => {
      arrange();
      await render([makeTask("t1")], [makeRun("r1", "t1", { started_at: iso(30), finished_at: iso(20) })], true, "worker");
      expect(container.querySelector('[data-testid="lanes-unavailable"]')?.textContent).toBe("tracks.lanes_unavailable");
      expect(container.querySelector('[data-run-id="r1"]')).not.toBeNull();
      expect(container.querySelector("[data-up-next]")).toBeNull();
    });

    it("says nothing while the overview is fine, and sizes a bar longer than the window exactly", async () => {
      await render(
        [makeTask("t1")],
        [makeRun("long", "t1", { status: "running", started_at: iso(300), finished_at: null })],
        true,
        "worker",
      );
      expect(container.querySelector('[data-testid="lanes-unavailable"]')).toBeNull();
      await act(async () => zoom("tracks.zoom.1h").click());
      const style = container.querySelector<HTMLElement>('[data-run-id="long"]')!.style;
      expect(style.left).toBe("0%");
      expect(parseFloat(style.width)).toBeCloseTo(100 / 1.15, 4);
    });
  });
});
