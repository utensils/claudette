// @vitest-environment happy-dom

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { BotCopy, WorkflowRunDetail } from "../../../types/workflowRuns";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { answerForChat } from "./botAnswer";
import { BotRunCard } from "./BotRunCard";
import { bot, run, runAgent, workspace, WS } from "./fixtures";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>(),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<object>()),
  invoke: mocks.invoke,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));

const END = "2026-12-22T10:05:00.000Z";
const t = (key: string, values = {}) => i18n.t(`chat:${key}` as never, values as never) as unknown as string;
const card = () => document.querySelector("section[data-state]") as HTMLElement;
const button = (key: string) =>
  [...document.querySelectorAll("button")].find((b) => b.textContent === t(key));

const copy = (handle: string, name: string): BotCopy => ({
  bot: bot(handle, name),
  source: "app",
  agent: {} as BotCopy["agent"],
  instructions: "",
});
const claude = { bot_config: copy("claude", "Claude reviewer") };
const codex = { bot_config: copy("codex", "Codex reviewer") };
const review = (scenario: string) => ({
  verdict: "changes_requested",
  blocking: [{ path: "src/a.rs", line: 3, scenario, fix: "Check it", priority: "P1" }],
  nits: [],
  summary: `${scenario} summary`,
});

function Card() {
  const shown = useAppStore((s) => s.workflowRuns[WS]?.[0]);
  return shown ? <BotRunCard run={shown} /> : null;
}
async function show(value: WorkflowRunDetail) {
  useAppStore.setState({ workflowRuns: { [WS]: [value] } });
  await renderUi(<Card />);
}

const asks = (problem: NonNullable<WorkflowRunDetail["question"]>["problem"]) =>
  run({
    status: "needs_owner",
    agents: [
      runAgent("claude", { ...claude, status: "finished", report: { text: "Fine" } }),
      runAgent("codex", { ...codex, status: "failed", error: "turn_error" }),
      runAgent("codex", { ...codex, action_id: "a2", attempt: 2, status: "failed", error: "time_limit" }),
    ],
    question: { action_id: "1/ask/ask_owner", answers: ["retry", "stop"], problem },
  });

describe("a card with several bots in one step", () => {
  beforeEach(() => {
    mocks.invoke.mockReset().mockResolvedValue(null);
    useAppStore.setState({
      workspaces: [workspace()],
      sessionsByWorkspace: {},
      botAnswersSent: {},
      queuedMessages: {},
    });
  });
  afterEach(cleanupUi);

  it("shows a finding two reviewers share once, with both names and both wordings", async () => {
    const raised = (reviewer: string, scenario: string) => ({
      reviewer,
      source: `${reviewer}-1`,
      priority: "P1",
      scenario,
      fix: "Check it",
    });
    await show(
      run({
        status: "done",
        ended_at: END,
        agents: [
          runAgent("claude", { ...claude, status: "finished", report: review("Empty list") }),
          runAgent("codex", { ...codex, status: "finished", report: review("No items") }),
        ],
        combined: {
          outcome: "blocking",
          findings: [
            {
              id: "F1-1",
              path: "src/a.rs",
              line: 3,
              priority: "P1",
              blocking: true,
              raised_by: ["claude", "codex"],
              raised: [raised("claude", "Empty list"), raised("codex", "No items")],
            },
          ],
          unexplained: [],
        },
      }),
    );
    const findings = document.querySelectorAll<HTMLElement>("[data-finding]");
    expect(findings).toHaveLength(1);
    const text = findings[0]!.textContent!;
    expect(text).toContain("src/a.rs:3");
    expect(text).toContain(t("bot_combined_raised_by", { names: "Claude reviewer, Codex reviewer" }));
    expect(text).toContain("Empty list");
    expect(text).toContain("No items");
    // Each bot keeps its state and summary, without its findings again.
    const own = document.querySelector<HTMLElement>('[data-bot="claude"]')!;
    expect(own.dataset.state).toBe("done");
    expect(own.textContent).toContain("Empty list summary");
    expect(own.textContent).not.toContain("src/a.rs");
  });

  it("names the reviewer that asked for changes without a blocking finding", async () => {
    const report = { verdict: "changes_requested", blocking: [], nits: [], summary: "Not yet" };
    await show(
      run({
        status: "done",
        ended_at: END,
        agents: [
          runAgent("claude", { ...claude, status: "finished", report }),
          runAgent("codex", { ...codex, status: "finished", report: { ...report, verdict: "approve" } }),
        ],
        combined: { outcome: "changes_without_findings", findings: [], unexplained: ["claude"] },
      }),
    );
    const combined = document.querySelector('[data-outcome="changes_without_findings"]')!;
    expect(combined.textContent).toContain(t("bot_combined_unexplained", { names: "Claude reviewer" }));
    expect(combined.textContent).not.toContain("Codex reviewer");
    expect(combined.textContent).not.toContain(t("bot_combined_blocking"));
  });

  it("shows how each bot is doing with the status glyph", async () => {
    await show(
      run({
        agents: [
          runAgent("claude", { ...claude, status: "finished", report: { text: "Fine" } }),
          runAgent("codex", codex),
        ],
      }),
    );
    const glyph = (at: string) => document.querySelector<HTMLElement>(`${at} [data-state][data-size]`)?.dataset.state;
    expect(glyph("header")).toBe("running");
    expect(glyph('[data-bot="claude"]')).toBe("done");
    expect(glyph('[data-bot="codex"]')).toBe("running");
  });

  it("names the bot that did not answer, and runs the step again on request", async () => {
    await show(asks({ step: "ask", why: "agents_failed", agents: { codex: "time_limit" } }));
    expect(card().dataset.state).toBe("needs_you");
    expect(card().textContent).toContain(t("bot_question_agents_failed", { names: "Codex reviewer" }));
    expect(card().textContent).toContain(t("bot_failed_time_limit"));
    expect(card().textContent).not.toContain(t("bot_combined_clean"));
    expect(button("bot_stop")).toBeDefined();

    mocks.invoke.mockResolvedValue(run({ agents: [runAgent("claude", claude), runAgent("codex", codex)] }));
    await act(async () => button("bot_question_retry")!.click());
    expect(mocks.invoke).toHaveBeenCalledWith("answer_workflow_run", {
      runId: "run-1",
      actionId: "1/ask/ask_owner",
      answer: "retry",
    });
    expect(card().dataset.state).toBe("working");
    expect(button("bot_question_retry")).toBeUndefined();
  });

  it("shows who chose the bots and why, and only the bots chosen for the present commit", async () => {
    const choice = {
      plugin: "review-router",
      version: "1.0.0",
      bots: ["codex"],
      reason: "Only <b>documentation</b> changed.",
      commit: "c2",
    };
    const old = runAgent("claude", { ...claude, status: "finished", report: { text: "About c1" } });
    const now = runAgent("codex", { ...codex, action_id: "b", visit: 2, round: 2 });
    await show(run({ agents: [old, now], choice }));
    const text = card().textContent!;
    expect(text).toContain(t("bot_choice", { plugin: "review-router 1.0.0" }));
    expect(text).toContain("Only <b>documentation</b> changed.");
    expect(document.querySelector('[data-bot="codex"]')).not.toBeNull();
    expect(document.querySelector('[data-bot="claude"]')).toBeNull();
    expect(document.querySelector('[data-earlier="claude"]')).not.toBeNull();
    // The plugin is asked about a new commit: nobody works, and it goes on.
    await cleanupUi();
    await show(run({ agents: [old], choice: null }));
    expect(card().dataset.state).toBe("working");
  });

  it("says why no bots were chosen", async () => {
    const reason = "review-router: The answer names no bots";
    await show(
      run({
        status: "needs_owner",
        agents: [],
        question: {
          action_id: "2/ask/ask_owner",
          answers: ["retry", "stop"],
          problem: { step: "ask", why: "choice_failed", reason },
        },
      }),
    );
    expect(card().dataset.state).toBe("needs_you");
    expect(card().textContent).toContain(t("bot_question_choice_failed", { reason }));
    expect(button("bot_question_retry")).toBeDefined();
  });

  it("names the bot that can edit files under every bot", async () => {
    const failed = { status: "failed", error: "not_read_only: codex" } as const;
    await show(
      run({ agents: [runAgent("claude", { ...claude, ...failed }), runAgent("codex", { ...codex, ...failed })] }),
    );
    for (const handle of ["claude", "codex"]) {
      const text = document.querySelector(`[data-bot="${handle}"]`)!.textContent;
      expect(text).toContain(t("bot_failed_not_read_only", { name: "Codex reviewer" }));
    }
  });

  it("tells the chat's agent when the answers may be about different commits", () => {
    const answered = (handle: string, asked: string, at: string) =>
      runAgent(handle, { status: "finished", report: { text: "Fine" }, commit: asked, result_commit: at });
    const sent = (agents: WorkflowRunDetail["agents"]) =>
      answerForChat(run({ status: "stopped", ended_at: END, agents }), i18n.getFixedT(null, "chat"));
    const note = "may be about different commits";
    expect(sent([answered("claude", "c1", "c1"), answered("codex", "c1", "c1")])).not.toContain(note);
    expect(sent([answered("claude", "c1", "c1"), answered("codex", "c1", "c2")])).toContain(note);
    expect(sent([answered("codex", "c1", "c2")])).toContain(note);
  });

  it("says when the commit kept moving, and when a retry could not be sent", async () => {
    await show(asks({ step: "ask", why: "commit_kept_moving" }));
    expect(card().textContent).toContain(t("bot_question_commit_moved"));
    mocks.invoke.mockRejectedValue({ code: "database", message: "database is locked" });
    await act(async () => button("bot_question_retry")!.click());
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("database is locked");
    expect(button("bot_question_retry")!.disabled).toBe(false);
  });

  it("keeps answers about an earlier commit apart, to read", async () => {
    await show(
      run({
        agents: [
          runAgent("claude", { ...claude, status: "finished", report: { text: "Old answer" } }),
          runAgent("codex", { ...codex, status: "cancelled" }),
          runAgent("claude", { ...claude, action_id: "b1", round: 2 }),
          runAgent("codex", { ...codex, action_id: "b2", round: 2, attempt: 2 }),
        ],
      }),
    );
    expect(card().dataset.state).toBe("working");
    const earlier = document.querySelector("details")!;
    expect(earlier.open).toBe(false);
    expect(earlier.textContent).toContain("Old answer");
    expect(document.querySelector('[data-bot="claude"]')!.textContent).not.toContain("Old answer");
    expect(document.querySelector('[data-bot="codex"]')!.textContent).toContain(t("bot_attempt", { count: 2 }));
  });
});
