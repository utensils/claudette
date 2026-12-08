import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  Factory,
  FactoryRun,
  FactoryStatusSnapshot,
  FactoryTask,
} from "../../types/factory";

const mocks = vi.hoisted(() => ({
  listFactories: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  getFactoryStatus: vi.fn(),
  getFactoryUsage: vi.fn(),
  getFactoryInsights: vi.fn(),
}));

vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../useAppStore";

function makeFactory(id: string, name = "Factory"): Factory {
  return {
    id,
    repository_id: "r1",
    lead_workspace_id: `lead-${id}`,
    lead_session_id: null,
    name,
    goal: "",
    recipe: { roles: [], guidance: "" },
    permissions: {
      push_branches: false,
      open_prs: false,
      mark_ready: false,
      merge_after_approval: false,
    },
    max_workers: 3,
    budget_usd: null,
    status: "active",
    next_decision_seq: 1,
    created_at: "2026-11-25T00:00:00Z",
    updated_at: "2026-11-25T00:00:00Z",
  };
}

function makeTask(id: string, factoryId: string): FactoryTask {
  return {
    id,
    factory_id: factoryId,
    title: id,
    spec: "",
    acceptance: [],
    out_of_scope: "",
    stage: "backlog",
    blocked_reason: null,
    risk: "routine",
    depends_on: [],
    hot_files: [],
    workspace_id: null,
    issue_number: null,
    issue_url: null,
    pr_number: null,
    pr_url: null,
    sort_order: 0,
    created_at: "2026-11-25T00:00:00Z",
    updated_at: "2026-11-25T00:00:00Z",
  };
}

function makeRun(id: string, factoryId: string): FactoryRun {
  return {
    id,
    factory_id: factoryId,
    task_id: null,
    role: "lead",
    role_kind: "lead",
    parent_run_id: null,
    workspace_id: null,
    chat_session_id: null,
    backend_id: null,
    model: null,
    effort: null,
    permission: null,
    status: "running",
    choice_reason: null,
    deadline_at: null,
    report: null,
    error: null,
    started_at: null,
    finished_at: null,
    created_at: "2026-11-25T00:00:00Z",
  };
}

describe("factorySlice", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    useAppStore.setState({
      factories: [],
      tasksByFactory: {},
      runsByFactory: {},
      factoriesError: null,
      factoryErrors: {},
      statusByFactory: {},
      usageByFactory: {},
      statusErrors: {},
      factoryViewTab: {},
      insightsByFactory: {},
      insightsErrors: {},
    });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("keeps the list and records the error when a load fails, clearing it on success", async () => {
    mocks.listFactories.mockResolvedValueOnce([makeFactory("f1")]);
    await useAppStore.getState().loadFactories();
    expect(useAppStore.getState().factories.map((f) => f.id)).toEqual(["f1"]);
    expect(useAppStore.getState().factoriesError).toBeNull();

    mocks.listFactories.mockRejectedValueOnce(new Error("db locked"));
    await useAppStore.getState().loadFactories();
    expect(useAppStore.getState().factories.map((f) => f.id)).toEqual(["f1"]);
    expect(useAppStore.getState().factoriesError).toBe("db locked");

    mocks.listFactories.mockResolvedValueOnce([makeFactory("f1"), makeFactory("f2")]);
    await useAppStore.getState().loadFactories();
    expect(useAppStore.getState().factories.map((f) => f.id)).toEqual(["f1", "f2"]);
    expect(useAppStore.getState().factoriesError).toBeNull();
  });

  it("records a per-factory load error and clears it on the next success", async () => {
    useAppStore.setState({
      factories: [makeFactory("f1")],
      tasksByFactory: { f1: [makeTask("t1", "f1")] },
    });
    mocks.getFactory.mockResolvedValue(makeFactory("f1"));
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.listFactoryTasks.mockRejectedValueOnce("no such table");

    await useAppStore.getState().loadFactory("f1");
    let s = useAppStore.getState();
    expect(s.factoryErrors).toEqual({ f1: "no such table" });
    expect(s.tasksByFactory.f1.map((t) => t.id)).toEqual(["t1"]);

    mocks.listFactoryTasks.mockResolvedValueOnce([makeTask("t2", "f1")]);
    await useAppStore.getState().loadFactory("f1");
    s = useAppStore.getState();
    expect(s.factoryErrors).toEqual({});
    expect(s.tasksByFactory.f1.map((t) => t.id)).toEqual(["t2"]);
  });

  it("a list snapshot that lands late cannot resurrect a dropped factory or revert a fresher row", async () => {
    useAppStore.setState({ factories: [makeFactory("f1"), makeFactory("f2", "old")] });
    let releaseList: (factories: Factory[]) => void = () => {};
    mocks.listFactories.mockImplementationOnce(() => new Promise((r) => (releaseList = r)));
    const list = useAppStore.getState().loadFactories();

    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.getFactory.mockResolvedValueOnce(null);
    await useAppStore.getState().loadFactory("f1");
    mocks.getFactory.mockResolvedValueOnce(makeFactory("f2", "new"));
    await useAppStore.getState().loadFactory("f2");
    mocks.getFactory.mockResolvedValueOnce(makeFactory("f4", "created"));
    await useAppStore.getState().loadFactory("f4");

    releaseList([makeFactory("f1"), makeFactory("f2", "old"), makeFactory("f3")]);
    await list;

    expect(useAppStore.getState().factories.map((f) => [f.id, f.name])).toEqual([
      ["f2", "new"],
      ["f3", "Factory"],
      ["f4", "created"],
    ]);
  });

  it("loads one factory with its tasks and runs, replacing the cached row", async () => {
    useAppStore.setState({ factories: [makeFactory("f1", "old"), makeFactory("f2")] });
    mocks.getFactory.mockResolvedValue(makeFactory("f1", "new"));
    mocks.listFactoryTasks.mockResolvedValue([makeTask("t1", "f1")]);
    mocks.listFactoryRuns.mockResolvedValue([makeRun("run1", "f1")]);

    await useAppStore.getState().loadFactory("f1");

    const s = useAppStore.getState();
    expect(s.factories.map((f) => [f.id, f.name])).toEqual([["f1", "new"], ["f2", "Factory"]]);
    expect(s.tasksByFactory.f1.map((t) => t.id)).toEqual(["t1"]);
    expect(s.runsByFactory.f1.map((r) => r.id)).toEqual(["run1"]);
    expect(mocks.listFactoryTasks).toHaveBeenCalledWith("f1");
  });

  it("drops a factory that no longer exists", async () => {
    useAppStore.setState({
      factories: [makeFactory("f1")],
      tasksByFactory: { f1: [makeTask("t1", "f1")] },
      runsByFactory: { f1: [makeRun("run1", "f1")] },
    });
    mocks.getFactory.mockResolvedValue(null);
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);

    await useAppStore.getState().loadFactory("f1");

    const s = useAppStore.getState();
    expect(s.factories).toEqual([]);
    expect(s.tasksByFactory).toEqual({});
    expect(s.runsByFactory).toEqual({});
  });

  it("discards a slow response that a newer load for the same factory overtook", async () => {
    let releaseOld: (tasks: FactoryTask[]) => void = () => {};
    mocks.getFactory.mockResolvedValue(makeFactory("f1"));
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.listFactoryTasks
      .mockImplementationOnce(() => new Promise((r) => (releaseOld = r)))
      .mockResolvedValueOnce([makeTask("fresh", "f1")]);

    const old = useAppStore.getState().loadFactory("f1");
    await useAppStore.getState().loadFactory("f1");
    releaseOld([makeTask("stale", "f1")]);
    await old;

    expect(useAppStore.getState().tasksByFactory.f1.map((t) => t.id)).toEqual(["fresh"]);
  });

  it("reloads the named factory on factory-updated", async () => {
    mocks.getFactory.mockResolvedValue(makeFactory("f9"));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);

    await useAppStore.getState().handleFactoryUpdated({ factory_id: "f9" });

    expect(mocks.getFactory).toHaveBeenCalledWith("f9");
    expect(useAppStore.getState().factories.map((f) => f.id)).toEqual(["f9"]);
  });
  function makeSnapshot(id: string, name = "Factory"): FactoryStatusSnapshot {
    return {
      factory_id: id,
      name,
      status: "active",
      lead_workspace_id: `lead-${id}`,
      lead_session_id: null,
      stages: [],
      active_runs: [],
      open_owner_actions: [],
      open_owner_actions_total: 0,
      recent_decisions: [],
      spend: {
        allowed: true,
        blocked_by: null,
        status: "active",
        active_workers: 0,
        max_workers: 3,
        capacity_left: 3,
        spent_usd: 0,
        budget_usd: null,
      },
    };
  }

  function stubReads() {
    mocks.getFactory.mockImplementation(async (id: string) => makeFactory(id));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.getFactoryStatus.mockImplementation(async (id: string) => makeSnapshot(id));
    mocks.getFactoryUsage.mockResolvedValue({});
  }

  it("debounces a burst of factory-updated events into one refresh per factory", async () => {
    vi.useFakeTimers();
    stubReads();
    const { scheduleFactoryRefresh } = useAppStore.getState();

    scheduleFactoryRefresh({ factory_id: "f1" });
    await vi.advanceTimersByTimeAsync(200);
    scheduleFactoryRefresh({ factory_id: "f1" });
    scheduleFactoryRefresh({ factory_id: "f2" });
    await vi.advanceTimersByTimeAsync(299);
    expect(mocks.getFactory).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(1);
    // One load per factory: f1's two events coalesced, and f2 was not
    // swallowed by f1's pending timer.
    expect(mocks.getFactory.mock.calls.map((c) => c[0]).sort()).toEqual(["f1", "f2"]);
  });

  it("refreshes the snapshot and usage only for a factory whose board was opened", async () => {
    stubReads();
    await useAppStore.getState().handleFactoryUpdated({ factory_id: "f1" });
    expect(mocks.getFactoryStatus).not.toHaveBeenCalled();

    await useAppStore.getState().loadFactoryStatus("f1");
    mocks.getFactoryStatus.mockClear();
    await useAppStore.getState().handleFactoryUpdated({ factory_id: "f1" });
    expect(mocks.getFactoryStatus).toHaveBeenCalledWith("f1");
    expect(mocks.getFactoryUsage).toHaveBeenCalledWith("f1");
  });

  it("ignores a snapshot response that a newer request overtook", async () => {
    let releaseOld: (s: FactoryStatusSnapshot) => void = () => {};
    mocks.getFactoryStatus
      .mockImplementationOnce(() => new Promise((r) => (releaseOld = r)))
      .mockResolvedValueOnce(makeSnapshot("f1", "fresh"));

    const old = useAppStore.getState().loadFactoryStatus("f1");
    await useAppStore.getState().loadFactoryStatus("f1");
    releaseOld(makeSnapshot("f1", "stale"));
    await old;

    expect(useAppStore.getState().statusByFactory.f1.name).toBe("fresh");
  });

  it("shows a {code, message} command failure as its message and keeps the old snapshot", async () => {
    mocks.getFactoryStatus.mockResolvedValueOnce(makeSnapshot("f1", "ok"));
    await useAppStore.getState().loadFactoryStatus("f1");
    mocks.getFactoryStatus.mockRejectedValueOnce({ code: "not_found", message: "no such factory" });
    await useAppStore.getState().loadFactoryStatus("f1");

    const s = useAppStore.getState();
    expect(s.statusErrors.f1).toBe("no such factory");
    expect(s.statusByFactory.f1.name).toBe("ok");
  });

  it("keeps the view tab per factory", () => {
    useAppStore.getState().setFactoryViewTab("f1", "chat");
    expect(useAppStore.getState().factoryViewTab).toEqual({ f1: "chat" });
  });

  it("loads insights with the stale-response rule and records a failure as its message", async () => {
    const insights = (id: number) => ({
      factory_id: "f1",
      by_run: [],
      lead_without_run: { turns: id, cost: 0, estimated_cost: 0, unpriced_turns: 0, tokens: 0 },
      spend_by_hour: [],
      timeline: [],
    });
    let releaseOld: (v: ReturnType<typeof insights>) => void = () => {};
    mocks.getFactoryInsights
      .mockImplementationOnce(() => new Promise((r) => (releaseOld = r)))
      .mockResolvedValueOnce(insights(2));
    const old = useAppStore.getState().loadFactoryInsights("f1");
    await useAppStore.getState().loadFactoryInsights("f1");
    releaseOld(insights(1));
    await old;
    expect(useAppStore.getState().insightsByFactory.f1.lead_without_run.turns).toBe(2);

    mocks.getFactoryInsights.mockRejectedValueOnce({ code: "db", message: "locked" });
    await useAppStore.getState().loadFactoryInsights("f1");
    expect(useAppStore.getState().insightsErrors.f1).toBe("locked");
    expect(useAppStore.getState().insightsByFactory.f1.lead_without_run.turns).toBe(2);
  });

  it("refreshes insights on factory-updated only while Tracks or Dashboard shows them, and drops them with the factory", async () => {
    stubReads();
    mocks.getFactoryInsights.mockResolvedValue({
      factory_id: "f1",
      by_run: [],
      lead_without_run: { turns: 0, cost: 0, estimated_cost: 0, unpriced_turns: 0, tokens: 0 },
      spend_by_hour: [],
      timeline: [],
    });
    await useAppStore.getState().handleFactoryUpdated({ factory_id: "f1" });
    expect(mocks.getFactoryInsights).not.toHaveBeenCalled();

    await useAppStore.getState().loadFactoryInsights("f1");
    mocks.getFactoryInsights.mockClear();
    // Loaded but hidden (board tab, or another workspace selected): no refetch.
    useAppStore.setState({ factories: [makeFactory("f1")], selectedWorkspaceId: "lead-f1" });
    useAppStore.getState().setFactoryViewTab("f1", "board");
    await useAppStore.getState().handleFactoryUpdated({ factory_id: "f1" });
    useAppStore.getState().setFactoryViewTab("f1", "dashboard");
    useAppStore.setState({ selectedWorkspaceId: "elsewhere" });
    await useAppStore.getState().handleFactoryUpdated({ factory_id: "f1" });
    expect(mocks.getFactoryInsights).not.toHaveBeenCalled();
    // Showing: refetched.
    useAppStore.setState({ selectedWorkspaceId: "lead-f1" });
    await useAppStore.getState().handleFactoryUpdated({ factory_id: "f1" });
    expect(mocks.getFactoryInsights).toHaveBeenCalledWith("f1");

    mocks.getFactory.mockResolvedValueOnce(null);
    await useAppStore.getState().loadFactory("f1");
    expect(useAppStore.getState().insightsByFactory).toEqual({});
  });

  it("keeps any of the four tabs per factory", () => {
    for (const tab of ["overview", "board", "tracks", "dashboard", "chat"] as const) {
      useAppStore.getState().setFactoryViewTab("f1", tab);
      expect(useAppStore.getState().factoryViewTab.f1).toBe(tab);
    }
  });
});
