import { describe, expect, it, vi } from "vitest";
import type { TerminalTab } from "../../types/terminal";
import enCommon from "../../locales/en/common.json";
import {
  agentsTabIsEmpty,
  agentsTabStatusLine,
  deriveAgentProcesses,
  formatElapsedSince,
  openAgentProcess,
  processElapsed,
  subagentStatusState,
  taskListIsEmpty,
  type TaskListContents,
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
    agent_task_id: `task-${id}`,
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

  it("skips foreground commands that aren't bound to a background task", () => {
    const rows = deriveAgentProcesses(
      {
        s: [
          tab(1, { agent_task_id: null, task_status: "completed", task_summary: "Command completed" }),
          tab(2, { agent_task_id: undefined, task_status: "starting" }),
        ],
        t: [tab(3)],
      },
      "ws-1",
    );
    expect(rows.map((r) => r.tabId)).toEqual([3]);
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
    expect(formatElapsedSince(start, at(2 * 3600))).toBe("2h 0m");
    expect(formatElapsedSince(start, at(50 * 3600))).toBe("50h 0m");
  });
  it("clamps clock skew to zero and rejects bad timestamps", () => {
    expect(formatElapsedSince(start, at(-5))).toBe("0s");
    expect(formatElapsedSince("not a date", at(0))).toBeNull();
  });
});

describe("processElapsed", () => {
  const now = Date.parse("2026-12-05T10:10:00Z");
  const row = (status: "running" | "done" | "stopped") => ({
    tabId: 1,
    command: "cmd",
    status,
    statusText: null,
    createdAt: "2026-12-05T10:05:00Z",
    summary: null,
  });

  it("shows elapsed time for a running process", () => {
    expect(processElapsed(row("running"), now)).toBe("5m");
  });

  it("shows nothing for a completed or stopped process", () => {
    expect(processElapsed(row("done"), now)).toBeNull();
    expect(processElapsed(row("stopped"), now)).toBeNull();
  });
});

describe("openAgentProcess", () => {
  it("selects the process's terminal tab in the tab strip", () => {
    const store = { selectTerminalTab: vi.fn() };
    openAgentProcess(store, "ws-1", 7);
    expect(store.selectTerminalTab).toHaveBeenCalledWith("ws-1", 7);
  });
});

describe("agentsTabIsEmpty", () => {
  function history(overrides: Partial<TaskListContents> = {}): TaskListContents {
    return {
      current: { tasks: [], completedCount: 0, totalCount: 0 },
      sessions: [],
      siblings: [],
      subagents: [],
      loading: false,
      ...overrides,
    };
  }
  const withTask = history({
    current: {
      tasks: [{ id: "t1", description: "Ship it", status: "in_progress", source: "todo" }],
      completedCount: 0,
      totalCount: 1,
    },
  });
  const none = { backgroundProcesses: 0, childRuns: 0, childProcesses: 0 };

  it("names what the Agents tab lists in its empty line", () => {
    expect(enCommon.tasks_none).toBe("No agents or processes yet");
  });

  it("is empty only when the history and every other source are empty", () => {
    expect(taskListIsEmpty(history())).toBe(true);
    expect(agentsTabIsEmpty(history(), none)).toBe(true);
    expect(taskListIsEmpty(withTask)).toBe(false);
    expect(agentsTabIsEmpty(withTask, none)).toBe(false);
  });

  it("is not empty while background processes are listed, so the empty line can't claim nothing runs", () => {
    expect(agentsTabIsEmpty(history(), { ...none, backgroundProcesses: 2 })).toBe(false);
    expect(agentsTabStatusLine(history(), { ...none, backgroundProcesses: 2 })).toBeNull();
  });

  it("keeps the loading line while history loads, even under process rows", () => {
    expect(agentsTabStatusLine(history({ loading: true }), none)).toBe("loading");
    expect(agentsTabStatusLine(history({ loading: true }), { ...none, backgroundProcesses: 2 })).toBe("loading");
    expect(agentsTabStatusLine(history({ loading: true }), { ...none, childRuns: 1 })).toBe("loading");
    expect(agentsTabStatusLine({ ...withTask, loading: true }, none)).toBeNull();
  });

  it("shows the empty line only when everything is empty", () => {
    expect(agentsTabStatusLine(history(), none)).toBe("empty");
    expect(agentsTabStatusLine(withTask, none)).toBeNull();
    expect(agentsTabStatusLine(history(), { ...none, childProcesses: 1 })).toBeNull();
  });

  it("is not empty with only launched agents or only a live process snapshot", () => {
    expect(agentsTabIsEmpty(history(), { ...none, childRuns: 1 })).toBe(false);
    expect(agentsTabIsEmpty(history(), { ...none, childProcesses: 3 })).toBe(false);
    expect(agentsTabIsEmpty(history(), { backgroundProcesses: 1, childRuns: 1, childProcesses: 0 })).toBe(false);
  });
});
