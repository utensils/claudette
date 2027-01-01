// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowRunDetail, WorkflowRunUpdated, WorkflowStepStatus } from "../../../types/workflowRuns";
import { CHAT, run, runAgent, session, workspace, WS } from "../../chat/bots/fixtures";
import { atPlanGate, command, DEFINITION, PLAN, stepStates, visit } from "./fixtures";
import { openWorkflowRun } from "./openWorkflowRun";
import { TICK_MS, WorkflowRunPage } from "./WorkflowRunPage";

const mocks = vi.hoisted(() => ({
  getWorkflowRun: vi.fn(),
  answerWorkflowRun: vi.fn(),
  stopWorkflowRun: vi.fn(),
  listener: { current: null as null | ((update: WorkflowRunUpdated) => void) },
  unlisten: vi.fn(),
  listenFails: { current: false },
}));

vi.mock("../../../services/tauri/workflowRuns", () => ({
  getWorkflowRun: mocks.getWorkflowRun,
  answerWorkflowRun: mocks.answerWorkflowRun,
  stopWorkflowRun: mocks.stopWorkflowRun,
  listWorkflowRuns: vi.fn(async () => []),
  onWorkflowRunUpdated: vi.fn(async (handler: (update: WorkflowRunUpdated) => void) => {
    if (mocks.listenFails.current) throw new Error("no events");
    mocks.listener.current = handler;
    return mocks.unlisten;
  }),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLDivElement;

const flush = () => act(async () => {});
const text = () => host.textContent ?? "";
const status = () => host.querySelector('[data-phase] [role="status"]')!.textContent;
const button = (name: string, within: ParentNode = host) =>
  [...within.querySelectorAll("button")].find((b) => b.textContent === name);
const click = async (name: string, within?: ParentNode) => {
  const found = button(name, within);
  expect(found, name).toBeDefined();
  await act(async () => found!.click());
};
const type = async (value: string) => {
  const field = host.querySelector("textarea")!;
  await act(async () => {
    const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
    set.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
};

async function show(detail: WorkflowRunDetail) {
  mocks.getWorkflowRun.mockResolvedValue(detail);
  await act(async () => root.render(<WorkflowRunPage runId={detail.id} />));
  await flush();
}
async function update(detail: WorkflowRunDetail) {
  mocks.getWorkflowRun.mockResolvedValue(detail);
  await act(async () => mocks.listener.current!({ run_id: detail.id, workspace_id: WS }));
  await flush();
}

const answered = (answer: string, comment: string | null = null) =>
  atPlanGate({
    status: "running",
    question: null,
    current_step: "build",
    answers: [{ action_id: "2/approve_plan/gate/1", step: "approve_plan", answer, comment, answered_at: "" }],
  });

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({
    workspaces: [workspace()],
    sessionsByWorkspace: { [WS]: [session(CHAT), session("tab-builder")] },
    selectedWorkspaceId: null,
    workflowsOpen: true,
    workflowsRunId: "run-1",
    workflowsRunFromPage: true,
    workflowsRunDrafts: {},
    agentQuestions: {},
    planApprovals: {},
    agentApprovals: {},
  });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.useRealTimers();
});

describe("WorkflowRunPage", () => {
  it("shows the request, the question, the plan as text and the answers", async () => {
    await show(atPlanGate());
    expect(text()).toContain("Add a CSV export.");
    expect(status()).toBe("Approve the plan Waiting for you.");
    expect(text()).toContain(PLAN);
    expect(host.querySelector("img")).toBeNull();
    expect(button("Approve")).toBeDefined();
    expect(button("Change the plan")).toBeDefined();
  });

  it.each<[WorkflowStepStatus, string]>([
    ["not_reached", "Not reached"],
    ["running", "Working"],
    ["needs_owner", "Waiting for you"],
    ["done", "Done"],
    ["problem", "Did not pass"],
    ["replaced", "Started again"],
    ["stopped", "Stopped"],
  ])("words a step that is %s on the map", async (state, words) => {
    await show(
      atPlanGate({
        status: "running",
        question: null,
        current_step: "build",
        steps: stepStates({ build: { status: state } }),
        history: state === "not_reached" ? [] : [visit(1, "build", { status: state })],
      }),
    );
    expect(host.querySelector('button[data-step="build"]')!.textContent).toContain(words);
  });

  it("says in the list which results were taken", async () => {
    await show(answered("approve"));
    expect(host.querySelector('button[data-step="plan"]')!.parentElement!.textContent).toContain("taken");
  });

  it("keeps the status text, and so what is announced, while time passes", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
    vi.setSystemTime(new Date("2026-12-22T10:01:00Z"));
    const working = atPlanGate({ status: "running", question: null, current_step: "build" });
    await show(working);
    const announced = status();
    const node = host.querySelector('[data-phase] [role="status"] strong')!.firstChild!;
    expect(text()).toContain("1m");
    await act(async () => {
      vi.advanceTimersByTime(TICK_MS * 6);
    });
    await update(working);
    expect(text()).toContain("2m");
    expect(status()).toBe(announced);
    expect(host.querySelector('[data-phase] [role="status"] strong')!.firstChild).toBe(node);
  });

  it.each<[Partial<WorkflowRunDetail>, string]>([
    [{ status: "pending", current_step: null }, "Starting"],
    [{ status: "running", waiting_for: `chat:${CHAT}` }, "Starts when this chat's agent is idle."],
    [{ status: "running", waiting_for: "bot:tab-builder" }, "tab-builder"],
    [{ status: "running", waiting_for: "remote_control:elsewhere" }, "Starts when no other agent works in this workspace."],
    [{ status: "done", ended_at: "2026-12-22T11:00:00Z", history: [visit(1, "done")] }, "It went through to the end."],
    [{ status: "stopped", ended_at: "2026-12-22T11:00:00Z" }, "It was stopped before it finished."],
    [{ status: "failed", ended_at: "2026-12-22T11:00:00Z", error: "disk full" }, "disk full"],
  ])("says how a run stands: %o", async (over, words) => {
    await show(atPlanGate({ question: null, current_step: "build", ...over }));
    expect(status()).toContain(words);
    expect(!!button("Stop")).toBe(!over.ended_at);
  });

  it("says that a sleeping workspace wakes on an answer", async () => {
    useAppStore.setState({ workspaces: [workspace({ sleeping: true })] });
    await show(atPlanGate());
    expect(status()).toContain("Answering wakes it.");
  });

  it("explains a question left by a restart", async () => {
    await show(
      atPlanGate({
        current_step: "checks",
        question: {
          action_id: "3/checks/ask/1",
          answers: ["retry", "stop"],
          problem: { step: "checks", why: "action_failed", reason: "interrupted" },
        },
      }),
    );
    expect(status()).toContain("Claudette closed while the command was at work");
    expect(button("Try again")).toBeDefined();
  });

  it("points to a bot that asks something in its own chat", async () => {
    useAppStore.setState({ agentQuestions: { "tab-builder": {} as never } });
    await show(
      atPlanGate({
        status: "running",
        question: null,
        current_step: "build",
        agents: [runAgent("builder", { step: "build", visit: 3, chat_session_id: "tab-builder" })],
        history: [visit(3, "build", { status: "running", finished_at: null })],
      }),
    );
    expect(status()).toContain("builder is asking you something");
    await click("Open builder’s chat");
    expect(useAppStore.getState().selectedSessionIdByWorkspaceId[WS]).toBe("tab-builder");
    expect(useAppStore.getState().workflowsOpen).toBe(false);
  });

  it("sends an answer with what should change, keeping the text through updates", async () => {
    await show(atPlanGate());
    await click("Change the plan");
    await type("Use tabs.");
    const field = host.querySelector("textarea");
    await update(atPlanGate({ updated_at: "2026-12-22T10:09:00Z" }));
    expect(host.querySelector("textarea")).toBe(field);
    expect(field!.value).toBe("Use tabs.");
    // The update can arrive before the command returns.
    mocks.answerWorkflowRun.mockImplementation(async () => {
      await update(answered("revise", "Use tabs."));
      return answered("revise", "Use tabs.");
    });
    await click("Send");
    await flush();
    expect(mocks.answerWorkflowRun).toHaveBeenCalledWith("run-1", "2/approve_plan/gate/1", "revise", "Use tabs.");
    expect(text()).not.toContain("already answered");
    expect(useAppStore.getState().workflowsRunDrafts).toEqual({});
  });

  it("says what was answered elsewhere, and keeps what was not sent", async () => {
    await show(atPlanGate());
    await click("Change the plan");
    await type("Never mind the header.");
    await update(answered("approve"));
    expect(text()).toContain("This was already answered: Approve");
    expect(text()).toContain("Never mind the header.");
    expect(host.querySelector("textarea")).toBeNull();
  });

  it("says so when its own answer came second", async () => {
    await show(atPlanGate());
    mocks.answerWorkflowRun.mockImplementation(async () => {
      mocks.getWorkflowRun.mockResolvedValue(answered("revise"));
      return answered("revise");
    });
    await click("Approve");
    await flush();
    expect(text()).toContain("This was already answered: Change the plan");
    expect(mocks.answerWorkflowRun).toHaveBeenCalledTimes(1);
  });

  it("keeps what is typed to one run out of another's question", async () => {
    await show(atPlanGate());
    await click("Change the plan");
    await type("Only for the first run.");
    await act(async () => root.unmount());
    root = createRoot(host);
    await show(atPlanGate({ id: "run-2" }));
    expect(host.querySelector("textarea")).toBeNull();
    await click("Change the plan");
    expect(host.querySelector("textarea")!.value).toBe("");
  });

  it("calls an approval that only ran missing checks what its button said", async () => {
    const detail = answered("approve");
    detail.history[1] = visit(2, "approve_plan", { outcome: "approve", shown: { plan: null, results: [], missing: ["checks"] } });
    await show(detail);
    expect(host.querySelector('[data-testid="run-history"]')!.textContent).toContain("You answered: Run the missing checks");
  });

  it("reads again after an answer, in case the run went on meanwhile", async () => {
    await show(atPlanGate());
    const later = { ...answered("approve"), status: "done" as const, ended_at: "2026-12-22T11:00:00Z" };
    mocks.answerWorkflowRun.mockImplementation(async () => {
      mocks.getWorkflowRun.mockResolvedValue(later);
      return answered("approve");
    });
    await click("Approve");
    await flush();
    expect(status()).toContain("Finished");
  });

  it("never calls its own answer someone else's, whatever comes after", async () => {
    await show(atPlanGate());
    mocks.answerWorkflowRun.mockImplementation(async () => {
      mocks.getWorkflowRun.mockResolvedValue(answered("approve"));
      return answered("approve");
    });
    await click("Approve");
    await flush();
    const second = {
      ...answered("approve"),
      status: "needs_owner" as const,
      question: { action_id: "3/build/ask/1", answers: ["retry", "stop"], problem: { step: "build", why: "rounds_exhausted" } },
    };
    await update(second);
    expect(host.querySelector('[data-testid="run-question"]')!.textContent).toContain("All the rounds were used.");
    mocks.answerWorkflowRun.mockRejectedValue({ code: "internal", message: "nope" });
    await click("Try again");
    const stopped = { ...answered("approve"), status: "stopped" as const, ended_at: "2026-12-22T11:00:00Z" };
    mocks.stopWorkflowRun.mockImplementation(async () => {
      mocks.getWorkflowRun.mockResolvedValue(stopped);
      return stopped;
    });
    await click("Stop");
    await click("Stop the run");
    await flush();
    expect(text()).not.toContain("already answered");
    expect(text()).not.toContain("no longer open");
    // The Stop button is gone, and focus is not lost with it.
    expect(document.activeElement).toBe(host.querySelector("h1"));
    expect(text()).not.toContain("Time so far");
  });

  it("drops a read that a later one overtook", async () => {
    await show(atPlanGate());
    let late!: (run: WorkflowRunDetail) => void;
    mocks.getWorkflowRun.mockImplementationOnce(() => new Promise((resolve) => (late = resolve)));
    await act(async () => mocks.listener.current!({ run_id: "run-1", workspace_id: WS }));
    await update(atPlanGate({ message: "newest" }));
    await act(async () => late(atPlanGate({ message: "overtaken" })));
    expect(text()).toContain("newest");
    expect(text()).not.toContain("overtaken");
  });

  it("stops listening and retrying once it is gone", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    mocks.getWorkflowRun.mockRejectedValue({ code: "internal", message: "nope" });
    await act(async () => root.render(<WorkflowRunPage runId="run-1" />));
    await flush();
    const reads = mocks.getWorkflowRun.mock.calls.length;
    await act(async () => root.unmount());
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    expect(mocks.unlisten).toHaveBeenCalledTimes(1);
    expect(mocks.getWorkflowRun).toHaveBeenCalledTimes(reads);
    root = createRoot(host);
  });

  it("says when changes are not arriving, and listens again on reload", async () => {
    mocks.listenFails.current = true;
    await show(atPlanGate());
    expect(text()).toContain("may be out of date");
    mocks.listenFails.current = false;
    await click("Reload");
    await flush();
    expect(text()).not.toContain("may be out of date");
    await update(atPlanGate({ message: "heard" }));
    expect(text()).toContain("heard");
  });

  it("words a run that waits for the workspace the same on the map and in what happened", async () => {
    await show(
      atPlanGate({
        status: "running",
        waiting_for: "chat:elsewhere",
        question: null,
        current_step: "build",
        steps: stepStates({ build: { status: "running" } }),
        history: [visit(3, "build", { status: "running", finished_at: null })],
      }),
    );
    expect(host.querySelector('button[data-step="build"]')!.textContent).toContain("Waiting for the workspace");
    expect(host.querySelector('[data-testid="run-history"]')!.textContent).toContain("Waiting for the workspace");
  });

  it("does not call a stopping end done, and says where an unusual way went", async () => {
    await show(
      atPlanGate({
        status: "done",
        question: null,
        current_step: null,
        ended_at: "2026-12-22T11:00:00Z",
        steps: stepStates({ stopped: { status: "done" }, approve: { status: "done" } }),
        history: [
          visit(1, "approve", { outcome: "approve", next: "stopped", counted: false }),
          visit(2, "stopped"),
        ],
      }),
    );
    expect(host.querySelector('button[data-step="stopped"]')!.textContent).toContain("Stopped");
    expect(host.querySelector('[data-visit="2"]')!.getAttribute("data-status")).toBe("stopped");
    expect(host.querySelector('[data-visit="1"]')!.textContent).toContain("This approval did not count. It went on to: Stopped");
  });

  it("keeps the question and the text when sending fails", async () => {
    await show(atPlanGate());
    await click("Change the plan");
    await type("Shorter.");
    mocks.answerWorkflowRun.mockRejectedValue({ code: "workspace_unavailable", message: "gone" });
    await click("Send");
    expect(text()).toContain("could not be woken");
    expect(host.querySelector("textarea")!.value).toBe("Shorter.");
  });

  it("asks before stopping", async () => {
    await show(atPlanGate());
    await click("Stop");
    expect(mocks.stopWorkflowRun).not.toHaveBeenCalled();
    expect(document.activeElement?.textContent).toBe("Cancel");
    const stopped = atPlanGate({ status: "stopped", question: null, ended_at: "2026-12-22T11:00:00Z" });
    mocks.stopWorkflowRun.mockImplementation(async () => {
      await update(stopped);
      return stopped;
    });
    await click("Stop the run");
    await flush();
    expect(text()).not.toContain("no longer open");
    expect(mocks.stopWorkflowRun).toHaveBeenCalledWith("run-1");
    expect(status()).toContain("Stopped");
  });

  it("opens the run's chat, and goes back where it came from", async () => {
    await show(atPlanGate());
    await click("Open chat");
    expect(useAppStore.getState().selectedSessionIdByWorkspaceId[WS]).toBe(CHAT);
    useAppStore.setState({ workflowsOpen: false, workflowsRunId: null });
    openWorkflowRun("run-1");
    expect(useAppStore.getState().workflowsRunFromPage).toBe(false);
    await act(async () => host.querySelector<HTMLButtonElement>('[data-field="back"]')!.click());
    expect(useAppStore.getState().workflowsOpen).toBe(false);
  });

  it("keeps the picked step through updates, and shows its command output as text", async () => {
    const detail = atPlanGate({
      status: "running",
      question: null,
      current_step: "fix",
      steps: stepStates({ checks: { status: "problem" }, fix: { status: "running" } }),
      history: [
        visit(1, "checks", {
          status: "problem",
          outcome: "failed",
          command: command({
            outcome: { type: "failed", exit_code: 1 },
            output: { text: "<script>bad()</script>", dropped_bytes: 10 },
          }),
        }),
        visit(2, "fix", { status: "running", finished_at: null }),
      ],
    });
    await show(detail);
    await act(async () => host.querySelector<HTMLButtonElement>('button[data-step="checks"]')!.click());
    const panel = () => host.querySelector<HTMLElement>('[data-testid="run-step"]')!;
    await click("Show output", panel());
    await update({ ...detail, updated_at: "later" });
    expect(panel().querySelector("pre")!.textContent).toBe("<script>bad()</script>");
    expect(host.querySelector("script")).toBeNull();
    expect(panel().textContent).toContain("The start of the output was left out.");
    expect(panel().textContent).toContain("Failed with exit code 1");
    expect(panel().textContent).toContain("1m");
  });

  it("still reads a run whose workflow cannot be read", async () => {
    await show(run({ status: "failed", ended_at: "2026-12-22T11:00:00Z", end_reason: "unreadable", history: undefined as never }));
    expect(status()).toContain("What is stored about this run cannot be read.");
    expect(text()).toContain("its steps are not shown");
  });

  it("shows the run's own copy of the workflow", async () => {
    await show(atPlanGate({ workflow: { source: "app", id: "gone", title: "Old name", definition: { ...DEFINITION, title: "Old name" } } }));
    expect(host.querySelector("h1")!.textContent).toBe("Old name");
  });

  it("says when the run cannot be read, and reads it again", async () => {
    mocks.getWorkflowRun.mockRejectedValue({ code: "not_found", message: "no workflow run" });
    await act(async () => root.render(<WorkflowRunPage runId="run-1" />));
    await flush();
    expect(text()).toContain("no workflow run");
    mocks.getWorkflowRun.mockResolvedValue(atPlanGate());
    await click("Reload");
    await flush();
    expect(text()).toContain("Add a CSV export.");
  });
});
