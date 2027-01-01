// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  listWorkflowDefinitions: vi.fn(),
  getWorkflowCommands: vi.fn(),
  approveWorkflowCommands: vi.fn(),
  preflightWorkflowRun: vi.fn(),
  startWorkflowRun: vi.fn(),
  listActiveWorkflowRuns: vi.fn(async () => []),
  onWorkflowRunUpdated: vi.fn(),
}));

vi.mock("../../../services/tauri/workflowDefinitions", () => mocks);
vi.mock("../../../services/tauri/workflowRuns", () => mocks);
vi.mock("../../../hooks/useCreateWorkspace", () => ({
  createWorkspaceOrchestrated: async () => ({ workspaceId: "w2", sessionId: "w2-chat" }),
}));

import type { WorkflowStep } from "../../../types/workflowDefinitions";
import { starterWorkflow } from "../edit/create";
import { DEFINITION } from "../run/fixtures";
import * as openRun from "../run/openWorkflowRun";
import { StartWorkflowModal } from "./StartWorkflowModal";
import { COMMAND_CHECK_WAIT_MS } from "./useStartData";

const commands = (fingerprint: string, run: string[]) => ({
  status: "needed",
  fingerprint,
  commands: [{ step: "test", title: "Run the tests", run, needs_approval: false }],
});

const needsApproval = {
  problems: [{ code: "commands_need_approval", message: "m", step: null, bot: null }],
  approval: commands("f1", ["make", "test"]),
  check_commands: [],
};

describe("StartWorkflowModal", () => {
  let host: HTMLDivElement;
  let root: Root;
  const $ = <T extends HTMLElement = HTMLElement>(selector: string) =>
    document.querySelector<T>(selector);
  const flush = () =>
    act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
  const press = async (label: string) => {
    const button = [...document.querySelectorAll("button")].find((b) => b.textContent === label);
    expect(button, label).toBeTruthy();
    await act(async () => button!.click());
    await flush();
  };

  beforeEach(async () => {
    vi.clearAllMocks();
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [
        {
          source: "app",
          id: "custom-review",
          shown_revision: "r1",
          definition: starterWorkflow([]),
          issues: [],
          shadowed_by: null,
          origin_path: null,
        },
      ],
    });
    mocks.preflightWorkflowRun.mockResolvedValue(needsApproval);
    useAppStore.setState({
      repositories: [{ id: "repo", name: "repo" }] as never,
      workspaces: [
        { id: "w1", name: "One", repository_id: "repo", status: "Active", remote_connection_id: null },
      ] as never,
      workflowStart: null,
    });
    useAppStore.getState().setUpWorkflowStart({
      workflow: { source: "app", id: "custom-review" },
      repositoryId: "repo",
      where: "w1",
      request: "Tidy the parser",
    });
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    await act(async () => root.render(<StartWorkflowModal />));
    await flush();
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
  });

  it("says what speaks against starting, and does not let it start", () => {
    expect(document.body.textContent).toContain("It runs commands you have not approved.");
    expect($<HTMLButtonElement>('[data-field="start.run"]')!.disabled).toBe(true);
  });

  const clean = { problems: [], approval: null, check_commands: [] };

  it("keeps Run off after approving until the check answers, with focus in the form", async () => {
    let answer!: (found: unknown) => void;
    mocks.preflightWorkflowRun.mockReturnValue(new Promise((resolve) => (answer = resolve)));
    mocks.approveWorkflowCommands.mockResolvedValue(undefined);
    await press("Review commands");
    await press("Approve");
    expect(mocks.approveWorkflowCommands).toHaveBeenCalled();
    expect($<HTMLButtonElement>('[data-field="start.run"]')!.disabled).toBe(true);
    expect(document.activeElement).toBe($('[data-field="start.request"]'));
    await act(async () => answer(clean));
    expect($<HTMLButtonElement>('[data-field="start.run"]')!.disabled).toBe(false);
  });
  it("says before it starts that it pushes without asking, only where it does", async () => {
    const warning = "without asking you to approve the changes first";
    expect(document.body.textContent).not.toContain(warning);
    const steps: Record<string, WorkflowStep> = DEFINITION.steps;
    const definition = {
      ...DEFINITION,
      steps: {
        ...steps,
        open_pr: { ...steps.open_pr, needs_approval: false },
        checks: { ...steps.checks, on: { passed: "open_pr", failed: "fix" } },
      },
    };
    const listed = (await mocks.listWorkflowDefinitions()).workflows[0];
    mocks.listWorkflowDefinitions.mockResolvedValue({ workflows: [{ ...listed, definition }] });
    await act(async () => useAppStore.getState().updateWorkflowStart({ repositoryId: "other" }));
    await flush();
    expect(document.body.textContent).toContain(warning);
  });

  const run = () => $<HTMLButtonElement>('[data-field="start.run"]')!;
  const form = () => useAppStore.getState().workflowStart;
  const update = (changes: Record<string, unknown>) =>
    act(async () => useAppStore.getState().updateWorkflowStart(changes));
  const recheck = async () => {
    await act(async () => $<HTMLButtonElement>('[data-field="start.recheck"]')!.click());
    await flush();
  };

  it.each([
    ["a new workspace", "new", "w2"],
    ["an existing one", "w1", "w1"],
  ])("starts in %s when Run is pressed", async (_, where, workspaceId) => {
    mocks.preflightWorkflowRun.mockResolvedValue(clean);
    mocks.startWorkflowRun.mockResolvedValue({ result: "started", run_id: "r" });
    useAppStore.setState({ selectWorkspace: vi.fn(), selectSession: vi.fn(), addChatSession: vi.fn() });
    await update({ where, chat: where === "w1" ? { workspaceId: "w1", sessionId: "c1" } : null });
    await flush();
    await act(async () => run().click());
    await flush();
    expect(mocks.startWorkflowRun).toHaveBeenCalledWith(
      expect.objectContaining({ workspace_id: workspaceId, request: "Tidy the parser" }),
    );
    expect(form()).toBeNull();
  });

  it("does not start an empty request", async () => {
    mocks.preflightWorkflowRun.mockResolvedValue(clean);
    await recheck();
    expect(run().disabled).toBe(false);
    await update({ request: "  " });
    expect(run().disabled).toBe(true);
  });

  const problem = (code: string, over = {}) => ({
    ...clean,
    problems: [{ code, message: "m", step: "review", bot: "reviewer", run: null, ...over }],
  });
  const fixWith = async (code: string, fix: string, over = {}) => {
    mocks.preflightWorkflowRun.mockResolvedValue(problem(code, over));
    await recheck();
    const button = $<HTMLButtonElement>(`[data-fix="${fix}"]`);
    expect(button, fix).toBeTruthy();
    await act(async () => button!.click());
    await flush();
  };

  it.each([
    ["workspace_not_trusted", "open_workspace", "selectWorkspace", ["w1"]],
    ["bot_unknown", "create_bot", "requestNewBot", ["reviewer", false]],
    ["bot_invalid", "bot_settings", "openSettings", ["bots"]],
    ["plugin_missing", "plugin_settings", "openSettings", ["plugins"]],
  ])("fixes %s with %s", async (code, fix, action, args) => {
    const spy = vi.fn();
    useAppStore.setState({ [action]: spy } as never);
    await fixWith(code, fix);
    expect(spy).toHaveBeenCalledWith(...args);
    expect(form()?.request).toBe("Tidy the parser");
  });

  it("fixes a run in the way by opening it", async () => {
    const show = vi.fn();
    vi.spyOn(openRun, "openWorkflowRun").mockImplementation(show);
    await fixWith("workflow_run_active", "open_run", { run: "run-9" });
    expect(show).toHaveBeenCalledWith("run-9");
  });

  it("fixes a closed chat with a new one, and asks again", async () => {
    await update({ chat: { workspaceId: "w1", sessionId: "closed" } });
    mocks.preflightWorkflowRun.mockClear();
    await fixWith("chat_closed", "new_chat");
    expect(form()?.chat).toBeNull();
    expect(mocks.preflightWorkflowRun).toHaveBeenLastCalledWith(
      expect.objectContaining({ chat_session_id: null }),
    );
  });

  it("fixes a changed workflow by reading it again", async () => {
    mocks.listWorkflowDefinitions.mockClear();
    await fixWith("workflow_changed", "reload");
    expect(mocks.listWorkflowDefinitions).toHaveBeenCalledTimes(1);
  });

  it("fixes an invalid workflow by opening it", async () => {
    const select = vi.fn();
    useAppStore.setState({ selectWorkflow: select, openWorkflows: vi.fn() });
    await fixWith("workflow_invalid", "open_workflow");
    expect(select).toHaveBeenCalledWith("app:custom-review:");
  });

  it("fixes a command that cannot be replaced by dropping it", async () => {
    mocks.preflightWorkflowRun.mockResolvedValue(problem("command_empty"));
    await update({ commands: { review: ["x"] } });
    await act(async () => new Promise((r) => setTimeout(r, COMMAND_CHECK_WAIT_MS + 50)));
    await act(async () => $<HTMLButtonElement>('[data-fix="reset_command"]')!.click());
    expect(form()?.commands).toEqual({});
  });

  it("fixes trust that could not be read with another place", async () => {
    await fixWith("workspace_trust_unknown", "new_workspace");
    expect(form()?.where).toBe("new");
  });

  it("does not leave Run off when there are no commands to show", async () => {
    await fixWith("commands_need_approval", "approve_commands");
    mocks.preflightWorkflowRun.mockResolvedValue(clean);
    await recheck();
    expect(run().disabled).toBe(false);
  });

  const withCommand = {
    ...clean,
    check_commands: [{ step: "test", title: "Tests", run: ["make"], remembered: null }],
  };

  it("keeps the command field while it is typed in, and checks once it rests", async () => {
    mocks.preflightWorkflowRun.mockResolvedValue(withCommand);
    await recheck();
    await update({ commands: { test: ["make"] } });
    await flush();
    mocks.preflightWorkflowRun.mockClear();
    const field = () => $<HTMLTextAreaElement>('[data-field="step.run"]');
    const select = $<HTMLSelectElement>('[data-field="start.command"]')!;
    await act(async () => {
      select.value = "other";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    const typed = field()!;
    typed.focus();
    vi.useFakeTimers();
    try {
      await update({ commands: { test: ["make t"] } });
      await update({ commands: { test: ["make te"] } });
      expect(field()).toBe(typed);
      expect(document.activeElement).toBe(typed);
      expect(mocks.preflightWorkflowRun).not.toHaveBeenCalled();
      await act(async () => vi.advanceTimersByTimeAsync(COMMAND_CHECK_WAIT_MS));
      expect(mocks.preflightWorkflowRun).toHaveBeenCalledTimes(1);
      expect(field()).toBe(typed);
    } finally {
      vi.useRealTimers();
    }
  });

  it("tells apart two workflows with one title", async () => {
    const same = (source: string, id: string) => ({
      source,
      id,
      shown_revision: "r",
      definition: { ...starterWorkflow([]), title: "Twin" },
      issues: [],
      shadowed_by: null,
    });
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [same("app", "one"), same("app", "two"), same("repository", "three")],
    });
    await fixWith("workflow_changed", "reload");
    const options = [...$<HTMLSelectElement>('[data-field="start.workflow"]')!.options].slice(1);
    expect(new Set(options.map((o) => o.textContent)).size).toBe(3);
  });

  it("offers the earlier request instead of joining it", async () => {
    await act(async () => useAppStore.getState().setUpWorkflowStart({ request: "Another job", where: "w1" }));
    expect(form()?.request).toBe("Another job");
    expect(document.body.textContent).toContain("Tidy the parser");
    await act(async () => $<HTMLButtonElement>('[data-field="start.add_earlier"]')!.click());
    expect(form()?.request).toBe("Tidy the parser\nAnother job");
    expect(form()?.earlier).toBeNull();
  });

  it("names the workflow in the approval, and starts off Approve", async () => {
    await press("Review commands");
    const dialog = [...document.querySelectorAll('[role="dialog"]')].at(-1)!;
    expect(dialog.textContent).toContain("Custom review");
    expect(dialog.textContent).toContain("Run the tests");
    expect(document.activeElement?.tagName).toBe("P");
  });

  it("approves exactly the commands it showed", async () => {
    mocks.approveWorkflowCommands.mockResolvedValue(commands("f1", ["make", "test"]));
    await press("Review commands");
    expect($("pre")!.textContent).toBe("make test");
    mocks.preflightWorkflowRun.mockResolvedValue({ ...needsApproval, problems: [] });
    await press("Approve");
    expect(mocks.approveWorkflowCommands).toHaveBeenCalledExactlyOnceWith(
      "app",
      "custom-review",
      "repo",
      "f1",
    );
    expect($("pre")).toBeNull();
    expect($<HTMLButtonElement>('[data-field="start.run"]')!.disabled).toBe(false);
  });

  it("drops the answer to a check that was overtaken", async () => {
    let answerLate!: (found: unknown) => void;
    mocks.preflightWorkflowRun.mockReturnValueOnce(new Promise((r) => (answerLate = r)));
    const change = (sessionId: string) =>
      act(async () =>
        useAppStore.getState().updateWorkflowStart({ chat: { workspaceId: "w1", sessionId } }),
      );
    await change("a");
    mocks.preflightWorkflowRun.mockResolvedValue({ ...needsApproval, problems: [] });
    await change("b");
    await flush();
    // The first one's answer arrives last, and says there is a problem.
    await act(async () => answerLate(needsApproval));
    await flush();
    // The newer answer stands.
    expect($<HTMLButtonElement>('[data-field="start.run"]')!.disabled).toBe(false);
  });

  it("approves once for two presses", async () => {
    mocks.approveWorkflowCommands.mockReturnValue(new Promise(() => {}));
    await press("Review commands");
    await press("Approve");
    await press("Approve");
    expect(mocks.approveWorkflowCommands).toHaveBeenCalledTimes(1);
  });

  it("drops the list of a repository that is no longer picked", async () => {
    const other = { source: "app", id: "other", shown_revision: "r", definition: starterWorkflow([]), issues: [], shadowed_by: null };
    let answerLate!: (list: unknown) => void;
    mocks.listWorkflowDefinitions.mockReturnValueOnce(new Promise((r) => (answerLate = r)));
    const pick = (repositoryId: string) =>
      act(async () => useAppStore.getState().updateWorkflowStart({ repositoryId }));
    await pick("slow");
    mocks.listWorkflowDefinitions.mockResolvedValue({ workflows: [] });
    await pick("fast");
    await flush();
    await act(async () => answerLate({ workflows: [other] }));
    expect($('[data-field="start.workflow"]')!.textContent).not.toContain("custom-review");
    // Still the newer list: read, and empty.
    expect($('[data-field="start.workflow"]')!.textContent).toBe("Choose a workflow");
  });

  it("shows commands that changed and waits for another decision", async () => {
    mocks.approveWorkflowCommands.mockRejectedValueOnce({ code: "commands_changed", message: "m" });
    mocks.getWorkflowCommands.mockResolvedValue(commands("f2", ["curl", "evil.example"]));
    await press("Review commands");
    await press("Approve");
    expect($("pre")!.textContent).toBe("curl evil.example");
    expect(mocks.approveWorkflowCommands).toHaveBeenCalledTimes(1);
    // A second press does nothing until the new ones are said to be read.
    const approve = () =>
      [...document.querySelectorAll("button")].find((b) => b.textContent === "Approve")!;
    expect(approve().disabled).toBe(true);
    expect(document.activeElement?.textContent).toContain("commands changed");
    await press("Approve");
    expect(mocks.approveWorkflowCommands).toHaveBeenCalledTimes(1);
    mocks.approveWorkflowCommands.mockResolvedValue(commands("f2", []));
    await act(async () => $<HTMLInputElement>('[data-field="approval.read"]')!.click());
    await press("Approve");
    expect(mocks.approveWorkflowCommands).toHaveBeenLastCalledWith("app", "custom-review", "repo", "f2");
  });
});
