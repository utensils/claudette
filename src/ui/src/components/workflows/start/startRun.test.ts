// @vitest-environment happy-dom
import { readFileSync } from "node:fs";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "../../../i18n";
import de from "../../../locales/de/workflows.json";
import en from "../../../locales/en/workflows.json";
import es from "../../../locales/es/workflows.json";
import fr from "../../../locales/fr/workflows.json";
import ja from "../../../locales/ja/workflows.json";
import ptBR from "../../../locales/pt-BR/workflows.json";
import zhCN from "../../../locales/zh-CN/workflows.json";
import { NEW_WORKSPACE } from "../../../stores/slices/workflowStartSlice";
import { useAppStore } from "../../../stores/useAppStore";
import type { ListedWorkflow } from "../../../types/workflowDefinitions";

const mocks = vi.hoisted(() => ({
  preflightWorkflowRun: vi.fn(),
  startWorkflowRun: vi.fn(),
  listActiveWorkflowRuns: vi.fn(async () => []),
  onWorkflowRunUpdated: vi.fn(),
  createChatSession: vi.fn(),
  archiveChatSession: vi.fn(async (_id: string, _force: boolean) => undefined),
  createWorkspaceOrchestrated: vi.fn(),
}));

vi.mock("../../../services/tauri/workflowRuns", () => mocks);
vi.mock("../../../services/tauri/chatSessions", () => mocks);
vi.mock("../../../hooks/useCreateWorkspace", () => mocks);

import { resolveNativeHandler } from "../../chat/nativeSlashCommands";
import { openStartFormFromChat } from "./openStartForm";
import { FIXES, problemText } from "./problems";
import { commandText, startable } from "./startModel";
import { startFromForm } from "./startRun";

const listed = {
  source: "app",
  id: "careful",
  shown_revision: "r7",
  definition: {},
  issues: [],
  shadowed_by: null,
} as unknown as ListedWorkflow;

const CLEAN = { problems: [], approval: null, check_commands: [] };
const DIRTY = {
  ...CLEAN,
  problems: [{ code: "uncommitted_changes", message: "m", step: "build", bot: null }],
};

const form = () => useAppStore.getState().workflowStart;

beforeEach(() => {
  vi.clearAllMocks();
  mocks.preflightWorkflowRun.mockResolvedValue(CLEAN);
  mocks.startWorkflowRun.mockResolvedValue({ result: "started", run_id: "run-1" });
  mocks.createChatSession.mockResolvedValue({ id: "new-chat", workspace_id: "w1" });
  mocks.createWorkspaceOrchestrated.mockResolvedValue({ workspaceId: "w2", sessionId: "w2-chat" });
  useAppStore.setState({
    workflowStart: null,
    unsavedEditors: [],
    activeModal: "startWorkflow",
    workspaces: [{ id: "w1", repository_id: "repo", remote_connection_id: null }] as never,
    sessionsByWorkspace: {},
    toasts: [],
    addChatSession: vi.fn(),
    selectWorkspace: vi.fn(),
    selectSession: vi.fn(),
  } as never);
});

function fill(where: string) {
  useAppStore.getState().setUpWorkflowStart({
    workflow: { source: "app", id: "careful" },
    repositoryId: "repo",
    where,
    request: "Tidy the parser",
  });
}

describe("starting in a workspace that exists", () => {
  it("checks, makes a chat, and starts what was shown", async () => {
    fill("w1");
    await startFromForm(listed);
    expect(mocks.startWorkflowRun).toHaveBeenCalledWith(
      expect.objectContaining({
        workspace_id: "w1",
        chat_session_id: "new-chat",
        shown_revision: "r7",
        request: "Tidy the parser",
      }),
    );
    expect(form()).toBeNull();
    expect(useAppStore.getState().activeModal).toBeNull();
    expect(useAppStore.getState().selectSession).toHaveBeenCalledWith("w1", "new-chat");
    expect(useAppStore.getState().unsavedEditors).not.toContain("workflow-start");
  });

  it("starts once for two presses, and keeps the form it started from", async () => {
    fill("w1");
    const first = startFromForm(listed);
    const second = startFromForm(listed);
    useAppStore.getState().setUpWorkflowStart({ request: "Something else" });
    expect(form()?.request).toBe("Tidy the parser");
    await Promise.all([first, second]);
    expect(mocks.startWorkflowRun).toHaveBeenCalledTimes(1);
  });

  it("makes no chat when the check is not clean", async () => {
    mocks.preflightWorkflowRun.mockResolvedValue(DIRTY);
    fill("w1");
    await startFromForm(listed);
    expect(mocks.createChatSession).not.toHaveBeenCalled();
    expect(mocks.startWorkflowRun).not.toHaveBeenCalled();
    expect(form()?.refused?.problems).toEqual(DIRTY.problems);
    expect(form()?.request).toBe("Tidy the parser");
  });

  it.each([
    ["is refused", () => mocks.startWorkflowRun.mockResolvedValue({ result: "refused", ...DIRTY })],
    ["fails", () => mocks.startWorkflowRun.mockRejectedValue(new Error("no"))],
  ])("removes the chat it made when the start %s, and keeps the request", async (_, fail) => {
    fail();
    fill("w1");
    await startFromForm(listed);
    expect(mocks.archiveChatSession).toHaveBeenCalledExactlyOnceWith("new-chat", false);
    expect(form()?.request).toBe("Tidy the parser");
    expect(form()?.starting).toBe(false);
    expect(useAppStore.getState().unsavedEditors).toContain("workflow-start");
  });

  it("never removes the chat it was typed in", async () => {
    mocks.startWorkflowRun.mockResolvedValue({ result: "refused", ...DIRTY });
    openStartFormFromChat(
      { workspaceId: "w1", sessionId: "typed-here", addLocalMessage: vi.fn() },
      "  Tidy the parser ",
    );
    expect(form()).toMatchObject({ where: "w1", repositoryId: "repo", request: "Tidy the parser" });
    useAppStore.getState().updateWorkflowStart({ workflow: { source: "app", id: "careful" } });
    await startFromForm(listed);
    expect(mocks.startWorkflowRun).toHaveBeenCalledWith(
      expect.objectContaining({ chat_session_id: "typed-here" }),
    );
    expect(mocks.createChatSession).not.toHaveBeenCalled();
    expect(mocks.archiveChatSession).not.toHaveBeenCalled();
  });

  it("opens from /workflow as the chat's input runs it", async () => {
    const handler = resolveNativeHandler("workflow")!;
    const ctx = { workspaceId: "w1", sessionId: "typed-here", addLocalMessage: vi.fn() };
    await handler.execute(ctx as never, "Tidy the parser");
    expect(useAppStore.getState().activeModal).toBe("startWorkflow");
    expect(form()).toMatchObject({
      where: "w1",
      chat: { workspaceId: "w1", sessionId: "typed-here" },
      request: "Tidy the parser",
    });
  });

  it("starts nothing without a request", async () => {
    fill("w1");
    useAppStore.getState().updateWorkflowStart({ request: " " });
    await startFromForm(listed);
    expect(mocks.startWorkflowRun).not.toHaveBeenCalled();
    expect(mocks.createChatSession).not.toHaveBeenCalled();
  });

  it("does not offer /workflow for a workspace on another computer", () => {
    useAppStore.setState({ workspaces: [{ id: "w1", remote_connection_id: "x" }] as never });
    const say = vi.fn();
    openStartFormFromChat({ workspaceId: "w1", sessionId: "s", addLocalMessage: say }, "x");
    expect(form()).toBeNull();
    expect(say).toHaveBeenCalledWith(i18n.t("workflows:start.local_only"));
  });
});

describe("starting in a new workspace", () => {
  it("makes no workspace when the repository's check is not clean", async () => {
    mocks.preflightWorkflowRun.mockResolvedValue(DIRTY);
    fill(NEW_WORKSPACE);
    await startFromForm(listed);
    expect(mocks.preflightWorkflowRun).toHaveBeenCalledWith(
      expect.objectContaining({ repository_id: "repo", shown_revision: "r7" }),
    );
    expect(mocks.createWorkspaceOrchestrated).not.toHaveBeenCalled();
    expect(form()?.refused?.problems).toEqual(DIRTY.problems);
  });

  it("creates it, then starts in its chat", async () => {
    fill(NEW_WORKSPACE);
    await startFromForm(listed);
    expect(mocks.createWorkspaceOrchestrated).toHaveBeenCalledWith("repo", expect.anything());
    expect(mocks.startWorkflowRun).toHaveBeenCalledWith(
      expect.objectContaining({ workspace_id: "w2", chat_session_id: "w2-chat" }),
    );
    expect(form()).toBeNull();
  });

  it("keeps the form, the request and the workspace when the start is refused", async () => {
    mocks.startWorkflowRun.mockResolvedValue({ result: "refused", ...DIRTY });
    fill(NEW_WORKSPACE);
    await startFromForm(listed);
    expect(form()).toMatchObject({ where: "w2", madeWorkspaceId: "w2", request: "Tidy the parser" });
    expect(mocks.archiveChatSession).not.toHaveBeenCalled();
    // Pressing Run again makes no second workspace.
    mocks.startWorkflowRun.mockResolvedValue({ result: "started", run_id: "run-1" });
    await startFromForm(listed);
    expect(mocks.createWorkspaceOrchestrated).toHaveBeenCalledTimes(1);
  });

  it("keeps everything when making the workspace is cancelled", async () => {
    mocks.createWorkspaceOrchestrated.mockResolvedValue(null);
    fill(NEW_WORKSPACE);
    await startFromForm(listed);
    expect(mocks.startWorkflowRun).not.toHaveBeenCalled();
    expect(form()).toMatchObject({ where: NEW_WORKSPACE, request: "Tidy the parser", starting: false });
  });
});

describe("a form that is opened again", () => {
  const open = (over = {}) =>
    useAppStore.getState().setUpWorkflowStart({ repositoryId: "repo", where: NEW_WORKSPACE, ...over });

  it("uses the workspace it made, and names it when the form cannot come back", async () => {
    useAppStore.setState({
      workspaces: [{ id: "w2", name: "fix-parser", status: "Active", repository_id: "repo" }] as never,
    });
    // The setup question is up when the start fails.
    mocks.createWorkspaceOrchestrated.mockImplementation(async () => {
      useAppStore.setState({ activeModal: "confirmSetupScript" });
      return { workspaceId: "w2", sessionId: "w2-chat" };
    });
    mocks.startWorkflowRun.mockRejectedValue(new Error("no"));
    fill(NEW_WORKSPACE);
    await startFromForm(listed);
    expect(useAppStore.getState().toasts.at(-1)?.message).toContain("fix-parser");
    open();
    expect(form()).toMatchObject({ where: "w2", madeWorkspaceId: "w2" });
    await startFromForm(listed).catch(() => {});
    expect(mocks.createWorkspaceOrchestrated).toHaveBeenCalledTimes(1);
    open({ repositoryId: "another" });
    expect(form()).toMatchObject({ where: NEW_WORKSPACE, madeWorkspaceId: null });
  });
});

describe("the reasons not to start", () => {
  const rust = readFileSync("../workflow/executor/preflight.rs", "utf8");
  const codes = [...rust.split("pub mod code {")[1].split("pub const ALL")[0].matchAll(/= "(\w+)";/g)].map(
    (m) => m[1],
  );

  it("knows every code the backend has", () => {
    expect(codes.length).toBeGreaterThan(20);
    expect([...codes].sort()).toEqual(Object.keys(FIXES).sort());
  });

  it("words every code in every language, each with a fix or a reason", () => {
    for (const locale of [de, en, es, fr, ja, ptBR, zhCN]) {
      expect(Object.keys(locale.problem).sort()).toEqual(Object.keys(FIXES).sort());
    }
  });

  it("shows the app's own message for a code it does not know", () => {
    const t = i18n.getFixedT("en", "workflows");
    const problem = { code: "from_the_future", message: "Something new.", step: null, bot: null };
    expect(problemText(t, problem as never, (id) => id)).toBe("Something new.");
  });
});

describe("what can be started and how a command reads", () => {
  it("offers only a workflow that can be used", () => {
    expect(startable(listed)).toBe(true);
    expect(startable({ ...listed, shadowed_by: "app" })).toBe(false);
    expect(startable({ ...listed, definition: null })).toBe(false);
    expect(startable({ ...listed, issues: [{ code: "x", message: "y" }] as never })).toBe(false);
  });

  it("shows where each argument starts and ends, and characters that hide", () => {
    expect(commandText(["sh", "-c", "a b"])).toBe("sh -c 'a b'");
    expect(commandText(["x\u202e"])).not.toContain("\u202e");
  });
});
