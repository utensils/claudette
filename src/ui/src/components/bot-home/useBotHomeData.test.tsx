// @vitest-environment happy-dom

import { StrictMode, useEffect } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../stores/useAppStore";
import type { ChatSession } from "../../types";
import type { WorkflowRunDetail, WorkflowRunUpdated } from "../../types/workflowRuns";
import { run, runAgent, session, workspace, WS } from "../chat/bots/fixtures";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { useBotHomeData } from "./useBotHomeData";

const mocks = vi.hoisted(() => ({
  listWorkflowRuns: vi.fn<(id: string) => Promise<WorkflowRunDetail[]>>(),
  getWorkflowRun: vi.fn<(id: string) => Promise<WorkflowRunDetail>>(),
  listChatSessions: vi.fn<(id: string) => Promise<ChatSession[]>>(),
  onWorkflowRunUpdated: vi.fn<(handler: (update: WorkflowRunUpdated) => void) => Promise<() => void>>(),
  stop: vi.fn(),
}));
vi.mock("../../services/tauri/workflowRuns", () => mocks);
vi.mock("../../services/tauri/chatSessions", async (original) => ({
  ...(await original<typeof import("../../services/tauri/chatSessions")>()),
  listChatSessions: mocks.listChatSessions,
}));

function pending<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

let data: ReturnType<typeof useBotHomeData>;
function Probe() {
  const snapshot = useBotHomeData();
  useEffect(() => { data = snapshot; }, [snapshot]);
  return null;
}

const event = (id: string | null, runId = "run-1") =>
  mocks.onWorkflowRunUpdated.mock.calls.at(-1)![0]({ workspace_id: id, run_id: runId });

describe("the live Bot home overview", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    mocks.onWorkflowRunUpdated.mockResolvedValue(mocks.stop);
    mocks.listWorkflowRuns.mockResolvedValue([]);
    mocks.listChatSessions.mockResolvedValue([]);
    useAppStore.setState({
      workspaces: [workspace()],
      workflowRuns: {},
      workflowRunsFailed: {},
      sessionsByWorkspace: {},
      sessionsLoadedByWorkspace: {},
      agentQuestions: {},
      planApprovals: {},
      agentApprovals: {},
    });
  });
  afterEach(async () => {
    await cleanupUi();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("reads active local workspaces only, ignores stale event listeners and holds onto partial results", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    useAppStore.setState({
      workspaces: [
        workspace(),
        workspace({ id: "remote", remote_connection_id: "paired" }),
        workspace({ id: "closed", status: "Archived" }),
        workspace({ id: "asleep", sleeping: true }),
      ],
      workflowRuns: {
        remote: [run({ workspace_id: "remote" })],
        closed: [run({ workspace_id: "closed" })],
      },
    });
    mocks.listWorkflowRuns.mockImplementation(async (id) => {
      if (id === "asleep") throw new Error("locked");
      return [run()];
    });
    await renderUi(<StrictMode><Probe /></StrictMode>);
    expect(mocks.listWorkflowRuns.mock.calls.flat().sort()).toEqual(["asleep", WS]);
    expect(data.tasks.map((task) => task.workspace.id)).toEqual([WS]);
    expect(data.failedWorkspaceIds).toEqual(["asleep"]);
    expect(data.loading).toBe(false);
    await actUi(() => {
      mocks.onWorkflowRunUpdated.mock.calls[0]![0]({ workspace_id: WS, run_id: "old" });
      event("remote");
      event("closed");
    });
    expect(mocks.getWorkflowRun).not.toHaveBeenCalled();
    mocks.listWorkflowRuns.mockResolvedValue([]);
    await actUi(data.refresh);
    expect(data.failedWorkspaceIds).toEqual([]);
  });

  it("hydrates the live attention of an unopened workspace without switching to it", async () => {
    useAppStore.setState({ selectedWorkspaceId: null });
    mocks.listWorkflowRuns.mockResolvedValue([run()]);
    mocks.listChatSessions.mockResolvedValue([session("tab-reviewer", { needs_attention: true })]);
    await renderUi(<Probe />);
    expect(data.tasks[0].state).toBe("needs_you");
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
    await actUi(() => useAppStore.getState().updateChatSession("tab-reviewer", { needs_attention: false }));
    expect(data.tasks[0].state).toBe("working");
    expect(mocks.listWorkflowRuns).toHaveBeenCalledTimes(1);
  });

  it("flags incomplete attention and recovers on refresh", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    mocks.listWorkflowRuns.mockResolvedValue([run()]);
    mocks.listChatSessions.mockRejectedValueOnce(new Error("busy"));
    await renderUi(<Probe />);
    expect(data.failedWorkspaceIds).toEqual([WS]);
    mocks.listChatSessions.mockResolvedValue([session("tab-reviewer", { needs_attention: true })]);
    await actUi(data.refresh);
    expect(data.failedWorkspaceIds).toEqual([]);
    expect(data.tasks[0].state).toBe("needs_you");
  });

  it("does not overwrite a session list loaded during a read", async () => {
    const sessions = pending<ChatSession[]>();
    mocks.listWorkflowRuns.mockResolvedValue([run()]);
    mocks.listChatSessions.mockReturnValue(sessions.promise);
    await renderUi(<Probe />);
    expect(mocks.listChatSessions).toHaveBeenCalledOnce();
    await actUi(() => {
      useAppStore.getState().setSessionsForWorkspace(WS, [session("tab-reviewer")]);
      sessions.resolve([session("tab-reviewer", { needs_attention: true })]);
    });
    expect(data.tasks[0].state).toBe("working");
  });

  it("listens before reading and keeps an update that overtook a stale list", async () => {
    const listening = pending<() => void>();
    const listing = pending<WorkflowRunDetail[]>();
    mocks.onWorkflowRunUpdated.mockReturnValue(listening.promise);
    mocks.listWorkflowRuns.mockReturnValue(listing.promise);
    mocks.getWorkflowRun.mockResolvedValue(run({ status: "needs_owner" }));
    await renderUi(<Probe />);
    expect(mocks.listWorkflowRuns).not.toHaveBeenCalled();
    await actUi(() => listening.resolve(mocks.stop));
    expect(data.loading).toBe(true);
    await actUi(() => event(null));
    expect(data.tasks[0].state).toBe("needs_you");
    await actUi(() => listing.resolve([run()]));
    expect(data.loading).toBe(false);
    expect(data.tasks.map((task) => task.state)).toEqual(["needs_you"]);
  });

  it("sorts a panel as one task with the latest attempts, and distinguishes failed and stopped runs", async () => {
    const end = "2026-12-22 11:00:00";
    const current = runAgent("reviewer", { attempt: 2 });
    const peer = runAgent("security-reviewer");
    mocks.listWorkflowRuns.mockResolvedValue([
      run({ id: "done", ended_at: end, status: "done", agents: [runAgent("docs", { status: "finished" })] }),
      run({ id: "wait", waiting_for: "bot:chat" }),
      run({ id: "failed", status: "done", ended_at: end, agents: [runAgent("docs", { status: "failed" })] }),
      run({ id: "stop", status: "stopped", ended_at: end, agents: [runAgent("docs", { status: "cancelled" })] }),
      run({
        id: "panel", updated_at: end,
        agents: [runAgent("old", { visit: 0 }), runAgent("reviewer", { status: "failed" }), current, peer],
      }),
    ]);
    await renderUi(<Probe />);
    expect(data.tasks.map((task) => task.state)).toEqual(["working", "done", "failed", "stopped", "waiting"]);
    expect(data.tasks[0].agents).toEqual([current, peer]);
  });

  it("drops archived workspaces immediately and ignores a late session read", async () => {
    const sessions = pending<ChatSession[]>();
    mocks.listWorkflowRuns.mockResolvedValue([run()]);
    mocks.listChatSessions.mockReturnValue(sessions.promise);
    await renderUi(<Probe />);
    expect(data.tasks).toHaveLength(1);
    await actUi(() => useAppStore.setState({ workspaces: [workspace({ status: "Archived" })] }));
    expect(data.tasks).toEqual([]);
    expect(data.loading).toBe(false);
    expect(mocks.stop).toHaveBeenCalledOnce();
    await actUi(() => sessions.resolve([session("tab-reviewer")]));
    expect(useAppStore.getState().sessionsLoadedByWorkspace[WS]).toBeUndefined();
  });

  it("limits outstanding lists and abandons queued work on unmount", async () => {
    const listing = pending<WorkflowRunDetail[]>();
    mocks.listWorkflowRuns.mockReturnValue(listing.promise);
    useAppStore.setState({ workspaces: Array.from({ length: 12 }, (_, i) => workspace({ id: "ws-" + i })) });
    await renderUi(<Probe />);
    await actUi(data.refresh);
    expect(mocks.listWorkflowRuns).toHaveBeenCalledTimes(4);
    await cleanupUi();
    expect(mocks.stop).toHaveBeenCalledOnce();
    await actUi(() => listing.resolve([]));
    expect(mocks.listWorkflowRuns).toHaveBeenCalledTimes(4);
  });
});
