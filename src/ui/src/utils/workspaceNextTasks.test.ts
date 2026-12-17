import { describe, expect, it } from "vitest";
import type { ScheduledTask } from "../services/tauri";
import { nextRunAtForWorkspace } from "./workspaceNextRun";
import { upcomingTasksForWorkspace } from "./workspaceNextTasks";

const ws = { id: "w1", status: "Active" as const, remote_connection_id: null };

function task(id: string, over: Partial<ScheduledTask> = {}): ScheduledTask {
  return {
    id,
    workspace_id: "w1",
    enabled: true,
    create_new_workspace: false,
    next_fire_at: "2026-12-17T09:00:00Z",
    ...over,
  } as ScheduledTask;
}

describe("upcomingTasksForWorkspace", () => {
  it("sorts soonest first and agrees with the Waiting selector", () => {
    const tasks = [
      task("late", { next_fire_at: "2026-12-18T09:00:00Z" }),
      task("soon", { next_fire_at: "2026-12-17T08:00:00Z" }),
    ];
    const out = upcomingTasksForWorkspace(tasks, ws);
    expect(out.map((x) => x.task.id)).toEqual(["soon", "late"]);
    expect(new Date(out[0].atMs).toISOString()).toBe(
      new Date(nextRunAtForWorkspace(tasks, ws) as string).toISOString(),
    );
  });

  it("skips paused, new-workspace, fire-less and other-workspace tasks", () => {
    const tasks = [
      task("paused", { enabled: false }),
      task("new", { create_new_workspace: true }),
      task("none", { next_fire_at: null }),
      task("other", { workspace_id: "w2" }),
    ];
    expect(upcomingTasksForWorkspace(tasks, ws)).toEqual([]);
  });

  it("is empty for archived and remote workspaces", () => {
    const tasks = [task("a")];
    expect(upcomingTasksForWorkspace(tasks, { ...ws, status: "Archived" })).toEqual([]);
    expect(upcomingTasksForWorkspace(tasks, { ...ws, remote_connection_id: "c1" })).toEqual([]);
  });
});
