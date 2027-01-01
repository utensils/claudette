// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import type { WorkflowRunDetail } from "../../../types/workflowRuns";
import { CHAT, run, WS } from "../../chat/bots/fixtures";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  answerWorkflowRun: vi.fn(),
  stopWorkflowRun: vi.fn(),
}));

vi.mock("../../../services/tauri/workflowRuns", () => mocks);

import { WorkflowRunCard } from "./WorkflowRunCard";

const definition: WorkflowDefinition = {
  version: 1,
  id: "careful",
  title: "Careful change",
  start: "plan",
  steps: {
    plan: { type: "agents", stage: "planning", use: ["planner"], access: "read", report: "text", wait: "all", on: { done: "check_plan" } },
    check_plan: { type: "gate", title: "Check the plan", stage: "planning", on: { approve: "done", revise: "plan" } },
    done: { type: "end", stage: "done" },
  },
} as never;

const PLAN = "1. Do <b>this</b>\u202e";

function gate(over: Partial<WorkflowRunDetail> = {}): WorkflowRunDetail {
  return run({
    message: null,
    agents: [],
    status: "needs_owner",
    current_step: "check_plan",
    workflow: { source: "app", id: "careful", title: "Careful change", definition },
    question: { action_id: "q1", answers: ["approve", "revise", "stop"], problem: null },
    history: [
      { visit: 2, step: "check_plan", kind: "gate", round: 0, status: "needs_owner", outcome: null, shown: { plan: PLAN, results: null, missing: [] } },
    ] as never,
    ...over,
  });
}

const answered = (answer: string): WorkflowRunDetail =>
  gate({
    status: "running",
    current_step: "plan",
    question: null,
    answers: [{ action_id: "q1", step: "check_plan", answer, comment: null, answered_at: "2026-12-22T10:01:00.000Z" }],
  });

describe("WorkflowRunCard", () => {
  let host: HTMLDivElement;
  let root: Root;

  const $ = <T extends HTMLElement = HTMLElement>(selector: string) => host.querySelector<T>(selector);
  const click = async (selector: string) => {
    const target = $(selector);
    expect(target, selector).toBeTruthy();
    await act(async () => target!.click());
  };
  const render = async (detail: WorkflowRunDetail) => {
    await act(async () => root.render(<WorkflowRunCard run={detail} workflow={detail.workflow!} />));
  };

  beforeEach(() => {
    vi.clearAllMocks();
    useAppStore.setState({ workflowComments: {}, unsavedEditors: [], workflowRuns: {} } as never);
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
  });

  it("says its name, state, progress and what is asked", async () => {
    await render(gate({ steps: [{ step: "plan", status: "done", round: 1 }] as never }));
    expect($("section")!.getAttribute("aria-label")).toBe("Workflow Careful change");
    expect($('[role="status"]')!.textContent).toBe("Waiting for you");
    expect(host.querySelectorAll("li[data-status]")).toHaveLength(2);
    expect($('li[data-status="done"]')).toBeTruthy();
    expect(host.textContent).toContain("“Check the plan” needs your answer.");
  });

  it("shows an agent's plan as text", async () => {
    await render(gate());
    const plan = $("pre")!;
    expect(plan.querySelector("b")).toBeNull();
    expect(plan.textContent).toContain("<b>this</b>");
    expect(plan.textContent).not.toContain("\u202e");
  });

  it("answers the question it showed", async () => {
    mocks.answerWorkflowRun.mockResolvedValue(answered("approve"));
    await render(gate());
    await click('[data-answer="approve"]');
    expect(mocks.answerWorkflowRun).toHaveBeenCalledExactlyOnceWith("run-1", "q1", "approve", undefined);
    expect(host.textContent).not.toContain("already answered");
  });

  it("asks what to change, keeps it as unsaved, and sends it", async () => {
    mocks.answerWorkflowRun.mockResolvedValue(answered("revise"));
    await render(gate());
    await click('[data-answer="revise"]');
    expect(mocks.answerWorkflowRun).not.toHaveBeenCalled();
    const area = $<HTMLTextAreaElement>("textarea")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, "Smaller steps");
      area.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(useAppStore.getState().unsavedEditors).toContain("workflow-answer");
    await click('button[type="submit"]');
    expect(mocks.answerWorkflowRun).toHaveBeenCalledWith("run-1", "q1", "revise", "Smaller steps");
    expect(useAppStore.getState().unsavedEditors).not.toContain("workflow-answer");
  });

  it("keeps the words when the answer could not be saved", async () => {
    mocks.answerWorkflowRun.mockRejectedValue(new Error("disk full"));
    useAppStore.getState().setWorkflowComment("q1", "run-1", "Smaller steps");
    await render(gate());
    await click('[data-answer="revise"]');
    await click('button[type="submit"]');
    expect($('[role="alert"]')!.textContent).toContain("disk full");
    expect($<HTMLTextAreaElement>("textarea")!.value).toBe("Smaller steps");
  });

  it("keeps what was written, to copy, when the question is answered elsewhere", async () => {
    useAppStore.getState().setWorkflowComment("q1", "run-1", "Smaller steps");
    await render(gate());
    expect(useAppStore.getState().unsavedEditors).toContain("workflow-answer");
    await render(answered("approve"));
    expect($('[data-testid="unsent-comment"]')!.textContent).toContain("Smaller steps");
    expect(useAppStore.getState().unsavedEditors).not.toContain("workflow-answer");
    await click('[data-field="card.discard"]');
    expect($('[data-testid="unsent-comment"]')).toBeNull();
  });

  it("says what was answered elsewhere instead of answering again", async () => {
    mocks.answerWorkflowRun.mockResolvedValue(answered("revise"));
    await render(gate());
    await click('[data-answer="approve"]');
    expect(host.textContent).toContain("This was already answered: Change the plan.");
  });

  it("sends one answer for two presses", async () => {
    mocks.answerWorkflowRun.mockReturnValue(new Promise(() => {}));
    await render(gate());
    await click('[data-answer="approve"]');
    await click('[data-answer="approve"]');
    expect(mocks.answerWorkflowRun).toHaveBeenCalledTimes(1);
  });

  it("does not call its own answer one given elsewhere", async () => {
    mocks.answerWorkflowRun.mockResolvedValueOnce(answered("approve"));
    await render(gate());
    await click('[data-answer="approve"]');
    // An older read brings the question back, and another button is pressed.
    mocks.answerWorkflowRun.mockResolvedValueOnce(answered("approve"));
    await render(gate({ question: null }));
    await render(gate());
    await click('[data-answer="revise"]');
    await click('button[type="submit"]');
    expect(host.textContent).not.toContain("already answered");
  });

  it("keeps focus on the card after an answer and after Stop", async () => {
    mocks.answerWorkflowRun.mockRejectedValue(new Error("no"));
    await render(gate());
    $('[data-answer="approve"]')!.focus();
    await click('[data-answer="approve"]');
    expect(document.activeElement).toBe($("section"));
    mocks.stopWorkflowRun.mockResolvedValue(gate({ status: "stopped", question: null, ended_at: "x" }));
    await click('[data-field="card.stop"]');
    await click('[data-field="card.stop_confirm"]');
    expect(document.activeElement).toBe($("section"));
  });

  it("does not show an earlier question's answer beside the next one", async () => {
    mocks.answerWorkflowRun.mockResolvedValue(answered("revise"));
    await render(gate());
    await click('[data-answer="approve"]');
    expect(host.textContent).toContain("already answered");
    await render(gate({ question: { action_id: "q2", answers: ["approve"], problem: null } }));
    expect(host.textContent).not.toContain("already answered");
  });

  it("keeps running when Stop is pressed twice", async () => {
    await render(gate());
    await click('[data-field="card.stop"]');
    // The second press lands where Stop was, which is where focus is.
    expect(document.activeElement).toBe($('[data-field="card.keep"]'));
    const order = [...host.querySelectorAll<HTMLElement>("[data-field^='card.']")].map((b) => b.dataset.field);
    expect(order).toEqual(["card.open", "card.keep", "card.stop_confirm"]);
    await click('[data-field="card.keep"]');
    expect(document.activeElement).toBe($('[data-field="card.stop"]'));
    expect(mocks.stopWorkflowRun).not.toHaveBeenCalled();
  });

  it("stops only after a second press", async () => {
    mocks.stopWorkflowRun.mockResolvedValue(gate({ status: "stopped", question: null, ended_at: "x" }));
    await render(gate());
    await click('[data-field="card.stop"]');
    expect(mocks.stopWorkflowRun).not.toHaveBeenCalled();
    await click('[data-field="card.stop_confirm"]');
    expect(mocks.stopWorkflowRun).toHaveBeenCalledExactlyOnceWith("run-1");
  });

  it("points to the chat of a bot that has a question of its own", async () => {
    const detail = gate({
      status: "running",
      question: null,
      current_step: "plan",
      agents: [{ action_id: "a", step: "plan", bot: "planner", chat_session_id: "tab", status: "running", attempt: 1, round: 1, visit: 1 } as never],
    });
    useAppStore.setState({
      agentQuestions: { tab: { sessionId: "tab", workspaceId: WS, toolUseId: "t", questions: [] } },
    } as never);
    const select = vi.fn();
    useAppStore.setState({ selectSession: select });
    await render(detail);
    const answer = [...host.querySelectorAll("button")].find((b) => b.textContent === "Answer");
    expect(answer).toBeTruthy();
    await act(async () => answer!.click());
    expect(select).toHaveBeenCalledWith(WS, "tab");
    expect(CHAT).not.toBe("tab");
  });
});
