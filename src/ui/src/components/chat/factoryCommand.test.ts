// @vitest-environment happy-dom
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  clearFactoryProposalRefusal: vi.fn(),
  createFactory: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  loadInitialData: vi.fn(),
}));
vi.mock("../../services/tauri", async (importActual) => ({
  ...(await importActual<typeof import("../../services/tauri")>()),
  ...mocks,
}));

import { useAppStore } from "../../stores/useAppStore";
import type { Repository } from "../../types/repository";
import { makeFactory, makeWorkspace } from "../factory/testFixtures";
import { executeFactoryCommand, parseFactoryArgs } from "./factoryCommand";
import { NATIVE_HANDLERS, resolveNativeHandler, type NativeCommandContext } from "./nativeSlashCommands";

const repo = (id: string, remote: string | null = null) =>
  ({ id, name: id, path: `/tmp/${id}`, remote_connection_id: remote }) as Repository;
const deps = () => ({ sessionId: "chat-1", workspaceId: "w1", addLocalMessage: vi.fn() });

describe("parseFactoryArgs", () => {
  it("reads the text as the goal and `status` as the status view", () => {
    expect(parseFactoryArgs("  work through the audit ")).toEqual({
      kind: "setup",
      goal: "work through the audit",
    });
    expect(parseFactoryArgs("")).toEqual({ kind: "setup", goal: "" });
    expect(parseFactoryArgs("Status")).toEqual({ kind: "status" });
    expect(parseFactoryArgs("status page redesign")).toEqual({
      kind: "setup",
      goal: "status page redesign",
    });
  });
});

describe("/factory", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.clearFactoryProposalRefusal.mockResolvedValue(1);
    mocks.getFactory.mockResolvedValue(makeFactory("f1"));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.loadInitialData.mockResolvedValue({ workspaces: [] });
    useAppStore.setState({
      activeModal: null,
      modalData: {},
      repositories: [repo("r1"), repo("rr", "conn")],
      workspaces: [
        { ...makeWorkspace("w1"), repository_id: "r1", remote_connection_id: null },
        { ...makeWorkspace("w-remote"), repository_id: "rr", remote_connection_id: "conn" },
      ],
      factories: [],
      toasts: [],
    });
  });

  it("is registered as a local action that never expands into a prompt", async () => {
    expect(NATIVE_HANDLERS.map((h) => h.name)).toContain("factory");
    const handler = resolveNativeHandler("factory")!;
    expect(handler.kind).toBe("local_action");
    const ctx = {
      sessionId: "chat-1",
      workspaceId: "w1",
      addLocalMessage: vi.fn(),
    } as unknown as NativeCommandContext;
    for (const args of ["", "do the audit", "status"]) {
      const result = await handler.execute(ctx, args);
      expect(result).toEqual({ kind: "handled", canonicalName: "factory" });
    }
  });

  it("with a goal opens the sheet for this chat's project with the chat as context", async () => {
    await executeFactoryCommand("  do the audit ", deps());
    const s = useAppStore.getState();
    expect(s.activeModal).toBe("createFactory");
    expect(s.modalData).toEqual({
      repoId: "r1",
      goal: "do the audit",
      sourceChatSessionId: "chat-1",
    });
    expect(mocks.createFactory).not.toHaveBeenCalled();
  });

  it("bare opens the sheet with an empty goal and lets the agent propose again", async () => {
    await executeFactoryCommand("", deps());
    expect(useAppStore.getState().modalData).toMatchObject({ goal: "", sourceChatSessionId: "chat-1" });
    expect(mocks.clearFactoryProposalRefusal).toHaveBeenCalledWith("chat-1");
  });

  it("still opens the sheet when clearing the dismissal fails", async () => {
    mocks.clearFactoryProposalRefusal.mockRejectedValue(new Error("down"));
    await executeFactoryCommand("x", deps());
    expect(useAppStore.getState().activeModal).toBe("createFactory");
  });

  it("status opens this project's active factory, and does not open the sheet", async () => {
    const mine = makeFactory("f1", { repository_id: "r1", lead_workspace_id: "lead-1" });
    const other = makeFactory("f2", { repository_id: "r-other" });
    useAppStore.setState({
      factories: [other, mine],
      workspaces: [
        ...useAppStore.getState().workspaces,
        makeWorkspace("lead-1"),
      ],
    });
    await executeFactoryCommand("status", deps());
    const s = useAppStore.getState();
    expect(s.selectedWorkspaceId).toBe("lead-1");
    expect(s.activeModal).toBeNull();
    expect(mocks.clearFactoryProposalRefusal).not.toHaveBeenCalled();
  });

  it("status with no factory in the project says so in a toast", async () => {
    await executeFactoryCommand("status", deps());
    expect(useAppStore.getState().toasts).toHaveLength(1);
    expect(useAppStore.getState().activeModal).toBeNull();
  });

  it("explains that a remote workspace needs a local project, and opens nothing", async () => {
    const d = { ...deps(), workspaceId: "w-remote" };
    await executeFactoryCommand("do it", d);
    expect(d.addLocalMessage).toHaveBeenCalledTimes(1);
    expect(useAppStore.getState().activeModal).toBeNull();
    expect(mocks.clearFactoryProposalRefusal).not.toHaveBeenCalled();
  });

  it("with no workspace selected says so, not that the workspace is remote", async () => {
    const none = { ...deps(), workspaceId: null };
    const remote = { ...deps(), workspaceId: "w-remote" };
    await executeFactoryCommand("x", none);
    await executeFactoryCommand("x", remote);
    expect(none.addLocalMessage).toHaveBeenCalledTimes(1);
    expect(none.addLocalMessage.mock.calls[0][0]).not.toBe(remote.addLocalMessage.mock.calls[0][0]);
    expect(none.addLocalMessage.mock.calls[0][0]).toContain("Open a chat in a project first");
    expect(remote.addLocalMessage.mock.calls[0][0]).toContain("remote");
    expect(useAppStore.getState().activeModal).toBeNull();
  });
});
