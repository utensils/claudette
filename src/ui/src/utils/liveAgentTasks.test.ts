import { beforeEach, describe, expect, it, vi } from "vitest";

const getSubagentRuns = vi.hoisted(() => vi.fn());
vi.mock("../services/tauri/subagentRuns", () => ({ getSubagentRuns }));

import { useAppStore, type ToolActivity } from "../stores/useAppStore";
import type { SubagentRun } from "../types/subagent";
import { workspaceRowBadge } from "../components/sidebar/workspaceRowState";
import {
  noteAgentTaskEvent,
  pruneForegroundAgentTasks,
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

  it("ignores background Bash and unknown tool calls", () => {
    useAppStore.setState({
      toolActivities: {
        [SID]: [activity("Bash", { command: "bun dev", run_in_background: true }, "toolu_bash")],
      },
    });
    note("task_started", undefined, "toolu_bash");
    note("task_started", undefined, "toolu_missing");
    expect(live()).toBe(false);
  });
});

describe("pruneForegroundAgentTasks", () => {
  it("drops agents that ran in the foreground when the turn ends", () => {
    const fg = { ...activity("Agent", { description: "fg" }, "toolu_fg"), resultText: "Found 3 call sites." };
    const asked = activity("Agent", { run_in_background: true }, "toolu_asked");
    // The CLI can background an agent on its own: no `run_in_background`,
    // only the launch acknowledgement says so.
    const auto = {
      ...activity("Agent", { description: "auto" }, "toolu_auto"),
      resultText: "Async agent launched successfully. (internal metadata)",
    };
    const workflow = activity("Workflow", {}, "toolu_wf");
    useAppStore.setState({ toolActivities: { [SID]: [fg, asked, auto, workflow] } });
    for (const id of ["toolu_fg", "toolu_asked", "toolu_auto", "toolu_wf"]) note("task_started", undefined, id);
    expect(useAppStore.getState().liveAgentTasks[SID]).toHaveLength(4);

    pruneForegroundAgentTasks(useAppStore.getState(), SID);

    expect(useAppStore.getState().liveAgentTasks[SID]).toEqual(["toolu_asked", "toolu_auto", "toolu_wf"]);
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

  it("end a task the host ended while its update was missed (snapshot reload)", async () => {
    getSubagentRuns.mockResolvedValueOnce([run("disconnected")]);
    await useAppStore.getState().reloadSubagentRuns(null, SID);
    expect(live()).toBe(false);
  });

  it.each(["running", "needs_approval", "queued", "unknown", ""])("leave a %s run live", (status) => {
    useAppStore.getState().mergeSubagentRuns(null, [run(status)]);
    expect(live()).toBe(true);
  });
});

describe("a progress tick after the host ended the run", () => {
  it("does not bring the task back", () => {
    useAppStore.setState({
      toolActivities: { [SID]: [activity("Agent", { run_in_background: true })] },
      liveAgentTasks: { [SID]: ["toolu_1"] },
    });
    useAppStore.getState().mergeSubagentRuns(null, [run("stopped")]);
    note("task_progress");
    expect(live()).toBe(false);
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

  it("counts live Codex and ACP subagent runs alongside Claude tasks", () => {
    const codexLive: SubagentRun = { ...run("running"), session_id: "a", harness: "codex" };
    const codexDone: SubagentRun = { ...run("completed"), session_id: "b", harness: "codex" };
    const claudeLive: SubagentRun = { ...run("running"), session_id: "c", harness: "claude" };
    const runs = {
      "local:a": [codexLive],
      "local:b": [codexDone],
      "local:c": [claudeLive],
    };
    expect(sessionsHaveLiveAgents({}, [{ id: "a", status: "Active" }], runs)).toBe(true);
    expect(sessionsHaveLiveAgents({}, [{ id: "a", status: "Archived" }], runs)).toBe(false);
    expect(sessionsHaveLiveAgents({}, [{ id: "b", status: "Active" }], runs)).toBe(false);
    // Claude runs are tracked via liveAgentTasks so foreground calls prune cleanly.
    expect(sessionsHaveLiveAgents({}, [{ id: "c", status: "Active" }], runs)).toBe(false);

    useAppStore.setState({ subagentRuns: runs });
    expect(sessionHasLiveAgents(useAppStore.getState(), "a")).toBe(true);
    expect(sessionHasLiveAgents(useAppStore.getState(), "b")).toBe(false);
  });
});

describe("workspaceRowBadge", () => {
  it("holds the done badge while background agents work", () => {
    expect(workspaceRowBadge([], true, "Idle", true)).toBeNull();
    expect(workspaceRowBadge([], true, "Idle")).toBe("done");
  });
});

it("rejects a stale completion before it can clear a newer live task", () => {
  const store = useAppStore.getState();
  store.mergeSubagentRuns(null, [run("running")]);
  store.setAgentTaskLive(SID, "toolu_1", true);
  store.mergeSubagentRuns(null, [{ ...run("completed"), revision: 1 }]);
  expect(live()).toBe(true);
});

it("counts a confirmed Claude resume from a snapshot without a new launch", async () => {
  const resumed = { ...run("running"), resume_tool_use_id: "send" };
  getSubagentRuns.mockResolvedValueOnce([resumed]);
  await useAppStore.getState().reloadSubagentRuns(null, SID);
  pruneForegroundAgentTasks(useAppStore.getState(), SID);
  expect(live()).toBe(true);
  useAppStore.getState().mergeSubagentRuns(null, [{ ...resumed, status: "completed", revision: 3 }]);
  expect(live()).toBe(false);
});
