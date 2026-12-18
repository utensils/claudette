import { describe, expect, it } from "vitest";
import type { ScheduledTask } from "../services/tauri";
import { nextRunAtByWorkspace, nextRunAtForWorkspace, type NextRunWorkspace } from "./workspaceNextRun";

function task(over: Partial<ScheduledTask> = {}): ScheduledTask {
  return {
    id: "t-1",
    chat_session_id: null,
    workspace_id: "ws-1",
    repository_id: "repo-1",
    create_new_session: false,
    create_new_workspace: false,
    kind: "cron",
    name: null,
    prompt: "go",
    reason: null,
    fire_at: null,
    cron_expr: "0 9 * * *",
    recurring: true,
    enabled: true,
    created_at: "2026-12-01T00:00:00Z",
    updated_at: "2026-12-01T00:00:00Z",
    last_fired_at: null,
    next_fire_at: "2026-12-18T09:00:00Z",
    failure_count: 0,
    last_failed_at: null,
    last_error: null,
    disabled_reason: null,
    backend_id: null,
    ...over,
  } as ScheduledTask;
}

const active: NextRunWorkspace = { id: "ws-1", status: "Active", remote_connection_id: null };

describe("nextRunAtByWorkspace", () => {
  it("picks the soonest fire per workspace", () => {
    const m = nextRunAtByWorkspace(
      [
        task({ id: "a", next_fire_at: "2026-12-19T09:00:00Z" }),
        task({ id: "b", next_fire_at: "2026-12-18T07:00:00Z" }),
        task({ id: "c", next_fire_at: "2026-12-20T09:00:00Z" }),
      ],
      [active],
    );
    expect(m.get("ws-1")).toBe("2026-12-18T07:00:00Z");
  });

  it("compares SQLite-style timestamps as UTC against ISO ones", () => {
    const m = nextRunAtByWorkspace(
      [
        task({ id: "a", next_fire_at: "2026-12-18 08:00:00" }),
        task({ id: "b", next_fire_at: "2026-12-18T09:00:00Z" }),
      ],
      [active],
    );
    expect(m.get("ws-1")).toBe("2026-12-18 08:00:00");
  });

  it("excludes paused tasks and tasks with no pending fire", () => {
    expect(nextRunAtByWorkspace([task({ enabled: false })], [active]).size).toBe(0);
    expect(nextRunAtByWorkspace([task({ next_fire_at: null })], [active]).size).toBe(0);
    const m = nextRunAtByWorkspace(
      [task({ id: "p", enabled: false, next_fire_at: "2026-12-18T01:00:00Z" }), task({ id: "q" })],
      [active],
    );
    expect(m.get("ws-1")).toBe("2026-12-18T09:00:00Z");
  });

  it("excludes tasks that create a new workspace each run", () => {
    const m = nextRunAtByWorkspace(
      [task({ create_new_workspace: true, workspace_id: "ws-1" }), task({ create_new_workspace: true, workspace_id: null })],
      [active],
    );
    expect(m.size).toBe(0);
  });

  it("excludes archived and remote workspaces and unknown ids", () => {
    const tasks = [task()];
    expect(nextRunAtByWorkspace(tasks, [{ ...active, status: "Archived" }]).size).toBe(0);
    expect(nextRunAtByWorkspace(tasks, [{ ...active, remote_connection_id: "conn" }]).size).toBe(0);
    expect(nextRunAtByWorkspace(tasks, []).size).toBe(0);
  });

  it("keeps workspaces apart", () => {
    const m = nextRunAtByWorkspace(
      [task({ workspace_id: "ws-1" }), task({ id: "x", workspace_id: "ws-2", next_fire_at: "2026-12-18T05:00:00Z" })],
      [active, { id: "ws-2", status: "Active", remote_connection_id: null }],
    );
    expect(m.get("ws-1")).toBe("2026-12-18T09:00:00Z");
    expect(m.get("ws-2")).toBe("2026-12-18T05:00:00Z");
  });
});

describe("nextRunAtForWorkspace", () => {
  it("returns the primitive or null", () => {
    expect(nextRunAtForWorkspace([task()], active)).toBe("2026-12-18T09:00:00Z");
    expect(nextRunAtForWorkspace([], active)).toBeNull();
  });
});
