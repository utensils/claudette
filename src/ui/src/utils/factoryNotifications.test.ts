import { describe, expect, it } from "vitest";
import type { Factory, FactoryStatus, FactoryTask } from "../types/factory";
import { shouldSuppressFactoryUnread } from "./factoryNotifications";

function makeFactory(
  id: string,
  status: FactoryStatus,
  leadWorkspaceId = "ws-lead",
): Factory {
  return {
    id,
    repository_id: "repo-1",
    lead_workspace_id: leadWorkspaceId,
    lead_session_id: "sess-lead",
    name: "Test Factory",
    goal: "Ship feature",
    recipe: { roles: [], guidance: "" },
    permissions: {
      push_branches: false,
      open_prs: false,
      mark_ready: false,
      merge_after_approval: false,
    },
    max_workers: 2,
    budget_usd: null,
    status,
    next_decision_seq: 1,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
  };
}

function makeTask(
  id: string,
  factoryId: string,
  workspaceId: string | null,
): FactoryTask {
  return {
    id,
    factory_id: factoryId,
    title: "Task",
    spec: "",
    acceptance: [],
    out_of_scope: "",
    stage: "in_flight",
    blocked_reason: null,
    risk: "routine",
    depends_on: [],
    hot_files: [],
    workspace_id: workspaceId,
    issue_number: null,
    issue_url: null,
    pr_number: null,
    pr_url: null,
    sort_order: 0,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
  };
}

describe("shouldSuppressFactoryUnread", () => {
  it("suppresses worker workspaces of active and paused factories when setting is off", () => {
    const active = makeFactory("f-active", "active", "ws-lead-1");
    const paused = makeFactory("f-paused", "paused", "ws-lead-2");
    const tasks = {
      "f-active": [makeTask("t1", "f-active", "ws-worker-1")],
      "f-paused": [makeTask("t2", "f-paused", "ws-worker-2")],
    };

    expect(
      shouldSuppressFactoryUnread("ws-worker-1", [active, paused], tasks, false),
    ).toBe(true);
    expect(
      shouldSuppressFactoryUnread("ws-worker-2", [active, paused], tasks, false),
    ).toBe(true);
  });

  it("does not suppress lead workspaces or standalone workspaces", () => {
    const active = makeFactory("f-active", "active", "ws-lead");
    const tasks = {
      "f-active": [makeTask("t1", "f-active", "ws-worker")],
    };

    expect(shouldSuppressFactoryUnread("ws-lead", [active], tasks, false)).toBe(
      false,
    );
    expect(
      shouldSuppressFactoryUnread("ws-standalone", [active], tasks, false),
    ).toBe(false);
  });

  it("does not suppress worker workspaces of completed or archived factories", () => {
    const completed = makeFactory("f-done", "completed", "ws-lead-1");
    const archived = makeFactory("f-arch", "archived", "ws-lead-2");
    const tasks = {
      "f-done": [makeTask("t1", "f-done", "ws-worker-done")],
      "f-arch": [makeTask("t2", "f-arch", "ws-worker-arch")],
    };

    expect(
      shouldSuppressFactoryUnread(
        "ws-worker-done",
        [completed, archived],
        tasks,
        false,
      ),
    ).toBe(false);
    expect(
      shouldSuppressFactoryUnread(
        "ws-worker-arch",
        [completed, archived],
        tasks,
        false,
      ),
    ).toBe(false);
  });

  it("does not suppress when factorySubagentNotifications is enabled", () => {
    const active = makeFactory("f-active", "active", "ws-lead");
    const tasks = {
      "f-active": [makeTask("t1", "f-active", "ws-worker")],
    };

    expect(
      shouldSuppressFactoryUnread("ws-worker", [active], tasks, true),
    ).toBe(false);
  });
});
