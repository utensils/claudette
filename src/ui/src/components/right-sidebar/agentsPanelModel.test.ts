import { describe, expect, it } from "vitest";
import type { TerminalTab } from "../../types/terminal";
import {
  deriveAgentProcesses,
  formatElapsedSince,
  subagentStatusState,
} from "./agentsPanelModel";

function tab(id: number, overrides: Partial<TerminalTab> = {}): TerminalTab {
  return {
    id,
    workspace_id: "ws-1",
    title: `cmd ${id}`,
    kind: "agent_task",
    is_script_output: false,
    sort_order: id,
    created_at: `2026-12-05T10:0${id}:00Z`,
    agent_chat_session_id: "s-1",
    task_status: "running",
    task_summary: null,
    ...overrides,
  };
}

describe("deriveAgentProcesses", () => {
  it("flattens every session's tasks for the workspace, newest first", () => {
    const rows = deriveAgentProcesses(
      {
        "s-1": [tab(1), tab(3, { workspace_id: "ws-2" })],
        "s-2": [tab(2, { task_status: "completed", task_summary: "built" })],
      },
      "ws-1",
    );
    expect(rows.map((r) => r.tabId)).toEqual([2, 1]);
    expect(rows[0]).toMatchObject({
      command: "cmd 2",
      status: "done",
      statusText: "completed",
      summary: "built",
    });
    expect(rows[1].status).toBe("running");
  });

  it("maps ended statuses to stopped and a missing status to running", () => {
    const rows = deriveAgentProcesses(
      { s: [tab(1, { task_status: "failed" }), tab(2, { task_status: null })] },
      "ws-1",
    );
    expect(rows.find((r) => r.tabId === 1)?.status).toBe("stopped");
    expect(rows.find((r) => r.tabId === 2)?.status).toBe("running");
  });

  it("is empty when the workspace has no processes", () => {
    expect(deriveAgentProcesses({}, "ws-1")).toEqual([]);
  });
});

describe("subagentStatusState", () => {
  it("maps run statuses to glyph states", () => {
    expect(subagentStatusState("running")).toBe("running");
    expect(subagentStatusState("delegated")).toBe("running");
    expect(subagentStatusState("needs_approval")).toBe("needs-you");
    expect(subagentStatusState("completed")).toBe("done");
    expect(subagentStatusState("failed")).toBe("stopped");
    expect(subagentStatusState(undefined)).toBe("idle");
  });
});

describe("formatElapsedSince", () => {
  const start = "2026-12-05T10:00:00Z";
  const at = (s: number) => Date.parse(start) + s * 1000;
  it("formats seconds, minutes, hours and days", () => {
    expect(formatElapsedSince(start, at(42))).toBe("42s");
    expect(formatElapsedSince(start, at(12 * 60 + 5))).toBe("12m");
    expect(formatElapsedSince(start, at(3 * 3600 + 5 * 60))).toBe("3h 5m");
    expect(formatElapsedSince(start, at(2 * 3600))).toBe("2h");
    expect(formatElapsedSince(start, at(50 * 3600))).toBe("2d");
  });
  it("clamps clock skew to zero and rejects bad timestamps", () => {
    expect(formatElapsedSince(start, at(-5))).toBe("0s");
    expect(formatElapsedSince("not a date", at(0))).toBeNull();
  });
});
