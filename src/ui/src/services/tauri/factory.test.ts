import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import type { FactoryEvent } from "../../types/factory";
import {
  TASK_EVENTS_PAGE,
  getFactoriesPortfolio,
  getFactoryOverview,
  getFactoryTaskStory,
  linkFactoryPr,
  listFactoryEventsPage,
  listFactoryTaskEvents,
} from "./factory";

const event = (id: number): FactoryEvent => ({
  id,
  factory_id: "f1",
  task_id: "t",
  run_id: null,
  kind: "note",
  seq: null,
  body: "",
  data: null,
  created_at: "2026-11-25T00:00:00Z",
});
const range = (from: number, count: number) => Array.from({ length: count }, (_, i) => event(from + i));

describe("factory events reads", () => {
  beforeEach(() => invoke.mockReset());

  it("passes the task filter to the paged read, and null when there is none", async () => {
    invoke.mockResolvedValue([]);
    await listFactoryEventsPage("f1", 5, 50, "t");
    await listFactoryEventsPage("f1");
    expect(invoke.mock.calls).toEqual([
      ["list_factory_events_page", { factoryId: "f1", afterId: 5, limit: 50, taskId: "t" }],
      ["list_factory_events_page", { factoryId: "f1", afterId: null, limit: null, taskId: null }],
    ]);
  });

  it("reads a task's events from the first one, page after page, until a short page", async () => {
    invoke
      .mockResolvedValueOnce(range(1, TASK_EVENTS_PAGE))
      .mockResolvedValueOnce(range(TASK_EVENTS_PAGE + 1, TASK_EVENTS_PAGE))
      .mockResolvedValueOnce(range(2 * TASK_EVENTS_PAGE + 1, 3));
    const events = await listFactoryTaskEvents("f1", "t");
    expect(events.map((e) => e.id)).toEqual(range(1, 2 * TASK_EVENTS_PAGE + 3).map((e) => e.id));
    // From 0, never null: a null `afterId` asks the command for the newest page only.
    expect(invoke.mock.calls.map(([, args]) => args)).toEqual([
      { factoryId: "f1", afterId: 0, limit: TASK_EVENTS_PAGE, taskId: "t" },
      { factoryId: "f1", afterId: TASK_EVENTS_PAGE, limit: TASK_EVENTS_PAGE, taskId: "t" },
      { factoryId: "f1", afterId: 2 * TASK_EVENTS_PAGE, limit: TASK_EVENTS_PAGE, taskId: "t" },
    ]);
  });

  it("follows from the last id held, and an empty page ends it", async () => {
    invoke.mockResolvedValue([]);
    expect(await listFactoryTaskEvents("f1", "t", 41)).toEqual([]);
    expect(invoke.mock.calls).toEqual([
      ["list_factory_events_page", { factoryId: "f1", afterId: 41, limit: TASK_EVENTS_PAGE, taskId: "t" }],
    ]);
  });
});

describe("overview reads", () => {
  beforeEach(() => invoke.mockReset());

  it("names the commands and sends null for a missing since", async () => {
    invoke.mockResolvedValue({});
    await getFactoryOverview("f1");
    await getFactoryOverview("f1", "2026-12-07T00:00:00+01:00");
    await getFactoryTaskStory("t1");
    await getFactoriesPortfolio();
    await linkFactoryPr("f1", 42, "https://github.com/org/repo/pull/42");
    await linkFactoryPr("f1");
    expect(invoke.mock.calls).toEqual([
      ["get_factory_overview", { factoryId: "f1", since: null }],
      ["get_factory_overview", { factoryId: "f1", since: "2026-12-07T00:00:00+01:00" }],
      ["get_factory_task_story", { taskId: "t1" }],
      ["get_factories_portfolio", { since: null }],
      ["link_factory_pr", { factoryId: "f1", prNumber: 42, prUrl: "https://github.com/org/repo/pull/42" }],
      ["link_factory_pr", { factoryId: "f1", prNumber: null, prUrl: null }],
    ]);
  });
});
