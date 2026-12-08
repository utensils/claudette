import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore, type ToolActivity } from "../stores/useAppStore";
import type { SubagentRun } from "../types/subagent";
import { workspaceRowBadge } from "../components/sidebar/workspaceRowState";
import {
  noteAgentTaskEvent,
  sessionHasLiveAgents,
  sessionsHaveLiveAgents,
} from "./liveAgentTasks";

const SID = "s-1";

function activity(toolName: string, input: Record<string, unknown>, id = "toolu_1"): ToolActivity {
  return {
    toolUseId: id,
    toolName,
    inputJson: JSON.stringify(input),
    resultText: "",
    collapsed: true,
    summary: "",
  };
}

function run(status: string, toolUseId = "toolu_1"): SubagentRun {
  return {
    session_id: SID,
    run_id: "run-1",
    linked_session_id: null,
    harness: "claude",
    parent_run_id: null,
    assignment: null,
    status,
    summary: null,
    tool_use_id: toolUseId,
    report_kind: null,
    report_summary: null,
    updated_at: "2026-12-07T00:00:00Z",
    revision: 2,
  };
}

function note(subtype: string, status?: string, id = "toolu_1") {
  noteAgentTaskEvent(useAppStore.getState(), SID, id, subtype, status);
}

const live = () => sessionHasLiveAgents(useAppStore.getState(), SID);

beforeEach(() => {
  useAppStore.setState({ toolActivities: {}, completedTurns: {}, liveAgentTasks: {}, subagentRuns: {} });
});

describe("noteAgentTaskEvent", () => {
  it("counts a background Agent until a final status", () => {
    useAppStore.setState({ toolActivities: { [SID]: [activity("Agent", { run_in_background: true })] } });
    note("task_started");
    note("task_progress", "running");
    expect(live()).toBe(true);
    note("task_progress", "failed");
    expect(live()).toBe(false);
  });

  it("ends the task on any notification, with or without a status", () => {
    useAppStore.setState({ toolActivities: { [SID]: [activity("Agent", { run_in_background: true })] } });
    note("task_started");
    note("task_notification");
    expect(live()).toBe(false);
  });

  it("counts a Workflow, which always runs in the background", () => {
    useAppStore.setState({ toolActivities: { [SID]: [activity("Workflow", {})] } });
    note("task_started");
    expect(live()).toBe(true);
  });

  it("ignores foreground agents, background Bash and unknown tool calls", () => {
    useAppStore.setState({
      toolActivities: {
        [SID]: [
          activity("Agent", { description: "fg" }, "toolu_fg"),
          activity("Bash", { command: "bun dev", run_in_background: true }, "toolu_bash"),
        ],
      },
    });
    note("task_started", undefined, "toolu_fg");
    note("task_started", undefined, "toolu_bash");
    note("task_started", undefined, "toolu_missing");
    expect(live()).toBe(false);
  });
});

describe("host run updates", () => {
  beforeEach(() => {
    useAppStore.setState({ liveAgentTasks: { [SID]: ["toolu_1"] } });
  });

  it.each(["stopped", "disconnected", "completed", "failed"])(
    "end a task the host marks %s, which the CLI may never report",
    (status) => {
      useAppStore.getState().mergeSubagentRuns(null, [run(status)]);
      expect(live()).toBe(false);
    },
  );

  it.each(["running", "needs_approval"])("leave a %s run live", (status) => {
    useAppStore.getState().mergeSubagentRuns(null, [run(status)]);
    expect(live()).toBe(true);
  });
});

describe("sessionsHaveLiveAgents", () => {
  it("only counts open sessions", () => {
    const tasks = { a: ["t"], b: ["t"] };
    expect(sessionsHaveLiveAgents(tasks, [{ id: "a", status: "Active" }])).toBe(true);
    expect(sessionsHaveLiveAgents(tasks, [{ id: "b", status: "Archived" }])).toBe(false);
    expect(sessionsHaveLiveAgents(tasks, [{ id: "c", status: "Active" }])).toBe(false);
    expect(sessionsHaveLiveAgents(undefined, [{ id: "a", status: "Active" }])).toBe(false);
  });
});

describe("workspaceRowBadge", () => {
  it("holds the done badge while background agents work", () => {
    expect(workspaceRowBadge([], true, "Idle", true)).toBeNull();
    expect(workspaceRowBadge([], true, "Idle")).toBe("done");
  });
});
