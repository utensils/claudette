// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getFactoryTaskStory: vi.fn(),
  getFactoryTaskReviewRounds: vi.fn(),
  listFactoryTaskEvents: vi.fn(),
  answerFactoryReviewLoop: vi.fn(),
  setFactoryTaskReviewLoop: vi.fn(),
  stopFactoryRun: vi.fn(),
  nudgeFactoryRun: vi.fn(),
  resumeFactoryRun: vi.fn(),
  completeFactoryOwnerAction: vi.fn(),
  openUrl: vi.fn(),
}));

vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

// The real English strings: the tests assert what the owner reads.
import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { FactoryTask, ReviewLoop, RunSummary, StallCause, StoryEntry, TaskStory, TaskSummary } from "../../../types/factory";
import { NeedItemExtra } from "../overview/NeedItemExtra";
import { makeNeed } from "../overview/overviewFixtures";
import { TaskDrawer } from "../TaskDrawer";
import { makeFactory, makeRun, makeRunSummary, makeSnapshot, makeStall, makeSummary, makeTask } from "../testFixtures";
import {
  LOOP,
  decisionEntry,
  makeFinding,
  makeLaneRun,
  makeReviewer,
  makeRound,
  makeStory,
  waitingRound,
} from "./drawerFixtures";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLElement;

async function flush() {
  for (let i = 0; i < 4; i++) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

interface Setup {
  task?: Partial<FactoryTask>;
  story?: TaskStory | Error;
  rounds?: ReturnType<typeof makeRound>[] | Error;
  summary?: Partial<TaskSummary>;
  active?: RunSummary[];
}

async function open(setup: Setup = {}) {
  const task = makeTask("t", "f1", { stage: "in_review", title: "Webhook signature check", ...setup.task });
  const summary = makeSummary("t", { review_round: 2, ...setup.summary });
  const snapshot = makeSnapshot({ [task.stage]: [summary] }, { active_runs: setup.active ?? [] });
  useAppStore.setState({
    runsByFactory: { f1: [] },
    tasksByFactory: { f1: [task] },
    statusByFactory: { f1: snapshot },
    agentBackends: [],
    factories: [makeFactory("f1")],
    toolActivities: {},
    handleFactoryUpdated: vi.fn().mockResolvedValue(undefined),
  });
  mocks.listFactoryTaskEvents.mockResolvedValue([]);
  const story = setup.story ?? makeStory();
  if (story instanceof Error) mocks.getFactoryTaskStory.mockRejectedValue(story);
  else mocks.getFactoryTaskStory.mockResolvedValue(story);
  const rounds = setup.rounds ?? [];
  if (rounds instanceof Error) mocks.getFactoryTaskReviewRounds.mockRejectedValue(rounds);
  else mocks.getFactoryTaskReviewRounds.mockResolvedValue(rounds);
  await act(async () => {
    root.render(<TaskDrawer factoryId="f1" task={task} onClose={() => {}} />);
  });
  await flush();
}

const text = (scope: ParentNode = container) => scope.textContent ?? "";
const section = (name: string) => container.querySelector<HTMLElement>(`[data-section="${name}"]`)!;
const buttons = (scope: ParentNode = document) => [...scope.querySelectorAll("button")];
const button = (label: string, scope: ParentNode = document) =>
  buttons(scope).find((b) => b.textContent?.trim() === label) ?? null;

async function click(el: Element | null) {
  expect(el, "button not found").not.toBeNull();
  await act(async () => {
    (el as HTMLElement).click();
  });
  await flush();
}

const saved = () => ({ ...LOOP, auto_rounds: 5 });

describe("TaskDrawer sections", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    document.body.innerHTML = "";
  });

  describe("right now", () => {
    it("an idle task says what it waits on", async () => {
      await open({ story: makeStory({ next: { kind: "dependencies", owner_asked: true, merge_after_approval: false, risky: false } }) });
      expect(text(section("right-now"))).toContain("Waiting for the tasks it depends on.");
      expect(container.querySelector("[data-lane-run]")).toBeNull();
    });

    it("an active run shows its agent and model", async () => {
      await open({
        story: makeStory({
          right_now: [makeLaneRun("r1", { role_label: "Implement", backend_id: "claude", model: "sonnet", age_seconds: 600 })],
        }),
      });
      const card = container.querySelector('[data-lane-run="r1"]')!;
      expect(text(card)).toContain("Implement");
      expect(text(card)).toContain("claude · sonnet");
      expect(text(card)).toContain("10 min");
      expect(text(section("right-now"))).not.toContain("Waiting for");
    });

    it("a review panel lists each reviewer: done with its verdict, reading with the live last action", async () => {
      const round = makeRound(2, {
        resolved: false,
        reviewers: [
          // What the backend sends for a round in flight: a label and a run id, no verdict yet.
          makeReviewer("Claude Code opus", { run_id: "m1", verdict: undefined }),
          makeReviewer("Codex gpt-6-sol", { run_id: "m2", verdict: undefined }),
        ],
      });
      await open({
        rounds: [makeRound(1), round],
        story: makeStory({
          right_now: [
            makeLaneRun("m1", {
              role_kind: "review",
              role_label: "Review",
              review_round: 2,
              review: { reviewers: 2, reported: 1, approve: 1, changes_requested: 0, reading: 1, failed: 0, blocking: 0, verdict: null },
            }),
          ],
        }),
      });
      useAppStore.setState({
        runsByFactory: {
          f1: [
            makeRun("m1", "t", { role_kind: "review", status: "completed", report: { verdict: "approve", summary: "ok", blocking: [], nits: [], risksChecked: [] } }),
            makeRun("m2", "t", { role_kind: "review", status: "running", chat_session_id: "sess-m2", started_at: new Date(Date.now() - 9 * 60_000).toISOString() }),
          ],
        },
        toolActivities: {
          "sess-m2": [
            { toolUseId: "u", toolName: "Read", inputJson: "", resultText: "", collapsed: true, summary: "src/payments/webhook.ts" },
          ],
        },
      });
      await flush();
      const card = container.querySelector('[data-lane-run="m1"]')!;
      expect(text(card)).toContain("Review round 2");
      expect(text(card)).toContain("2 reviewers");
      expect(text(card.querySelector('[data-reviewer="Claude Code opus"]')!)).toContain("Approved, 0 blocking · done");
      const reading = text(card.querySelector('[data-reviewer="Codex gpt-6-sol"]')!);
      expect(reading).toContain("Read src/payments/webhook.ts");
      expect(reading).toContain("9 min");
      // The rounds table reads the same reports: the finished reviewer is not "reading".
      const row = container.querySelector('[data-round-row="2"]')!;
      expect(text(row)).toContain("approve");
      expect(text(row)).toContain("reading");
    });

    const causes: { cause: StallCause; detail: Parameters<typeof makeStall>[1]; says: string }[] = [
      { cause: "run_silent", detail: { detail: { run_id: "r1", silent_seconds: 840 }, actions: ["nudge", "stop"] }, says: "Looks stalled: no output for 14 min." },
      { cause: "no_run", detail: { detail: { last_run_end: "failed" }, actions: ["resume"] }, says: "the last run failed" },
      { cause: "waiting_on_lease", detail: { detail: { lease_resource: "src/a.ts" } }, says: "Waiting for src/a.ts" },
      { cause: "waiting_on_owner", detail: { detail: { approval: true } }, says: "Waiting for your approval" },
      { cause: "waiting_on_lead", detail: { actions: ["open_session"] }, says: "Waiting on the lead to decide a request" },
    ];
    it.each(causes)("a stalled $cause run shows its cause sentence", async ({ cause, detail, says }) => {
      await open({
        story: makeStory({ right_now: [makeLaneRun("r1", { stall: makeStall(cause, detail) })] }),
      });
      const line = container.querySelector(`[data-stall-cause="${cause}"]`)!;
      expect(line, cause).not.toBeNull();
      expect(text(line)).toContain(says);
    });

    it("stall actions are the Overview's: Nudge nudges that run", async () => {
      mocks.nudgeFactoryRun.mockResolvedValue({ run_id: "r1", sent: true });
      await open({
        story: makeStory({
          right_now: [makeLaneRun("r1", { stall: makeStall("run_silent", { detail: { run_id: "r1", silent_seconds: 900 }, actions: ["nudge", "stop"] }) })],
        }),
      });
      await click(button("Nudge", section("right-now")));
      expect(mocks.nudgeFactoryRun).toHaveBeenCalledWith("r1");
    });

    it("a task stalled with no run shows its stall from the snapshot", async () => {
      await open({ summary: { stall: makeStall("no_run", { detail: { last_run_end: "stopped" }, actions: ["resume"] }) } });
      expect(text(section("right-now"))).toContain("the last run was stopped");
      expect(text(section("right-now"))).not.toContain("Nothing is running");
    });
  });

  describe("acceptance", () => {
    it("is a checklist with the count, unmet ones muted", async () => {
      await open({
        story: makeStory({
          acceptance_items: [
            { text: "Rejects bad signatures", met: true },
            { text: "Docs page", met: false },
          ],
        }),
        task: { acceptance: ["Rejects bad signatures", "Docs page"] },
      });
      const s = section("acceptance");
      expect(text(s)).toContain("Acceptance criteria · 1 of 2 met");
      const items = [...s.querySelectorAll("li")];
      expect(items.map((li) => li.getAttribute("data-met"))).toEqual(["true", "false"]);
      expect(items[1].className).toContain("criterionUnmet");
    });

    it("is hidden when the task has no criteria", async () => {
      await open();
      expect(container.querySelector('[data-section="acceptance"]')).toBeNull();
    });

    it("lists the bullets as before when the story could not be read", async () => {
      await open({ story: new Error("no story"), task: { acceptance: ["One", "Two"] } });
      const s = section("acceptance");
      expect(text(s)).toContain("One");
      expect(text(s)).not.toContain("of 2 met");
    });
  });

  describe("story", () => {
    const entries: StoryEntry[] = [
      decisionEntry(1, 3, "Planned it", "touches payments"),
      {
        kind: "run",
        run_id: "w",
        role: "implement",
        role_kind: "implement",
        fix_round: null,
        backend_id: "claude",
        model: "sonnet",
        status: "completed",
        checks_passed: 5,
        checks_total: 5,
        unverified: 1,
        finished_at: null,
        at: "2026-12-08T13:00:00Z",
      },
      {
        kind: "review_round",
        round: 1,
        run_ids: ["a"],
        tally: { reviewers: 2, reported: 2, approve: 0, changes_requested: 2, reading: 0, failed: 0, blocking: 2, verdict: "changes_requested" },
        findings: [{ priority: "P1", path: "webhook.ts", line: 88, scenario: "old secret accepted" }],
        finished_at: "2026-12-08T14:40:00Z",
        at: "2026-12-08T14:00:00Z",
      },
    ];

    it("is one timeline in order, with the lead's reason quoted, findings inline and a Next line last", async () => {
      await open({ story: makeStory({ entries }) });
      const rows = [...section("story").querySelectorAll("li")];
      expect(rows.map((li) => li.getAttribute("data-story-kind") ?? `next:${li.getAttribute("data-story-next")}`)).toEqual([
        "decision",
        "run_completed",
        "round_changes",
        "next:review",
      ]);
      expect(text(rows[0])).toContain("D3");
      expect(text(rows[0])).toContain("“touches payments”");
      expect(text(rows[1])).toContain("5 of 5 checks passed");
      expect(text(rows[1])).toContain("1 not verified");
      expect(text(rows[2])).toContain("P1");
      expect(text(rows[2])).toContain("webhook.ts:88");
      expect(text(rows[2])).toContain("old secret accepted");
      expect(text(rows[3])).toContain("Next: reviewers read the change");
    });

    it("shows a member's ask: raised, decided with the lead's reason, and escalated to the owner", async () => {
      const ask = (event_id: number, over: Partial<Extract<StoryEntry, { kind: "member_ask" }>>): StoryEntry => ({
        kind: "member_ask",
        event_id,
        ask_id: "a1",
        run_id: "r1",
        at: "2026-12-08T13:00:00Z",
        subject: "cargo test",
        ask_kind: "command",
        phase: "raised",
        ...over,
      });
      await open({
        story: makeStory({
          entries: [
            ask(1, {}),
            ask(2, { phase: "decided", decision: "allow_once", reason: "read-only check" }),
            ask(3, { phase: "escalated", decision: "timeout", outcome: "owner" }),
          ],
        }),
      });
      const rows = [...section("story").querySelectorAll("li[data-story-kind]")];
      expect(rows.map((li) => li.getAttribute("data-story-kind"))).toEqual([
        "ask_raised_command",
        "ask_decided_allow_once",
        "ask_escalated_owner_timeout",
      ]);
      expect(text(rows[0])).toContain("Asked the lead to allow: cargo test");
      expect(text(rows[1])).toContain("The lead allowed it once: cargo test");
      expect(text(rows[1])).toContain("“read-only check”");
      expect(text(rows[2])).toContain("The lead did not decide in time, so it came to you: cargo test");
    });

    it("says older entries are left out when the story was cut", async () => {
      await open({ story: makeStory({ entries, truncated: true }) });
      expect(text(section("story"))).toContain("Only the newest 3 entries are shown");
    });

    it("is not shown as a fact that the owner will be asked", async () => {
      await open({ story: makeStory({ entries: [], next: { kind: "implement", owner_asked: true, merge_after_approval: false, risky: true } }) });
      expect(text(section("story"))).toContain("Next: a worker implements it.");
      expect(text(section("story"))).not.toContain("you");
    });

    it("an approval that merges says so", async () => {
      await open({ story: makeStory({ next: { kind: "approve", owner_asked: true, merge_after_approval: true, risky: false } }) });
      expect(text(section("story"))).toContain("the pull request is merged after");
    });

    it("says so when the story could not be read", async () => {
      await open({ story: Object.assign(new Error("boom"), { code: "x" }) });
      expect(section("story").querySelector('[role="alert"]')?.textContent).toContain("boom");
    });
  });

  describe("cost", () => {
    it("shows a bar and an amount per run", async () => {
      await open({
        story: makeStory({
          cost_by_run: [
            { label: "Implement", role_kind: "implement", round: null, runs: 1, usd: 1.83 },
            { label: "Review 1 ×2", role_kind: "review", round: 1, runs: 2, usd: 1.17 },
          ],
        }),
      });
      const s = section("cost");
      expect([...s.querySelectorAll("li")].map((li) => text(li))).toEqual(["Implement$1.83", "Review 1 ×2$1.17"]);
      expect(s.querySelectorAll('[role="meter"]')).toHaveLength(2);
    });

    it("is hidden when nothing was priced", async () => {
      await open();
      expect(container.querySelector('[data-section="cost"]')).toBeNull();
    });
  });

  describe("review rounds", () => {
    it("with no records there is no table, and the legacy history is still there", async () => {
      await open();
      expect(container.querySelector("[data-rounds-table]")).toBeNull();
      expect(container.querySelector('section[aria-label="Run history"]')).not.toBeNull();
    });

    it("labels three reviewers and Merged apart: default models drop their suffix, the full label is the title", async () => {
      await open({
        rounds: [
          makeRound(1, {
            reviewers: [
              makeReviewer("codex/default", { verdict: "approve", blocking: 0 }),
              makeReviewer("antigravity/default", { verdict: "approve", blocking: 0 }),
              makeReviewer("anthropic/opus", { verdict: "approve", blocking: 0 }),
            ],
            merged: { blocking: 0, nits: 0, dropped: 0 },
          }),
        ],
      });
      const cols = [...container.querySelectorAll<HTMLElement>("[data-reviewer-column]")];
      expect(cols.map((c) => c.textContent)).toEqual(["codex", "antigravity", "anthropic/opus"]);
      expect(cols.map((c) => c.title)).toEqual(["codex/default", "antigravity/default", "anthropic/opus"]);
      expect(text(container.querySelector("[data-rounds-table]")!)).toContain("Merged");
    });

    it("rounds in flight: one row per round, one column per reviewer, merged last", async () => {
      await open({
        rounds: [
          makeRound(1, {
            reviewers: [
              makeReviewer("Codex", { verdict: "changes_requested", blocking: 2 }),
              makeReviewer("Claude · security", { verdict: "changes_requested", blocking: 1, categories: ["auth"] }),
            ],
            merged: { blocking: 3, nits: 0, dropped: 0 },
            findings: ["F1", "F2", "F3"],
            ledger: [
              makeFinding("F1", { raised_by: ["Codex", "Claude · security"], outcome: "fixed" }),
              makeFinding("F2", { outcome: "fixed" }),
              makeFinding("F3", { outcome: "fixed" }),
            ],
          }),
          makeRound(2, { resolved: false, reviewers: [makeReviewer("Codex", { verdict: undefined }), makeReviewer("Claude · security", { verdict: undefined })] }),
        ],
      });
      const table = container.querySelector("[data-rounds-table]")!;
      const r1 = table.querySelector('[data-round-row="1"]')!;
      expect(text(r1)).toContain("2 blocking");
      expect(text(r1)).toContain("1 blocking · auth");
      expect(text(r1)).toContain("3 blocking (1 raised by two) → fixed");
      expect(r1.getAttribute("data-round-state")).toBe("done");
      const r2 = table.querySelector('[data-round-row="2"]')!;
      expect(r2.getAttribute("data-round-state")).toBe("running");
      expect(text(r2)).toContain("reading");
    });

    it("expanding a round shows its ledger: id, priority, path:line, who raised it, dissent, outcome and which fix, and the growth numbers", async () => {
      await open({
        rounds: [
          makeRound(2, {
            ledger: [
              makeFinding("F1", {
                raised_by: ["Codex", "Claude"],
                dissent: [{ reviewer: "Antigravity", priority: "P2", dropped: false }, { reviewer: "Gemini", dropped: true, reason: "no failure" }],
              }),
            ],
            finding_details: [{ id: "F1", priority: "P1", outcome: "fixed", addressed_after_round: 1 }],
            growth: { original_lines: 412, fix_lines: 188, blocking: 1, blocking_on_fix_code: 1, preexisting_p0: 0 },
            round_cost_usd: 1.2,
          }),
        ],
      });
      expect(container.querySelector("[data-round-ledger]")).toBeNull();
      await click(button("Round 2", container));
      const ledger = container.querySelector('[data-round-ledger="2"]')!;
      const item = ledger.querySelector('[data-finding-id="F1"]')!;
      const t = text(item);
      expect(t).toContain("F1");
      expect(t).toContain("P1");
      expect(t).toContain("src/payments/webhook.ts:88");
      expect(t).toContain("Raised by Codex, Claude");
      expect(t).toContain("Antigravity filed it lower, as P2");
      expect(t).toContain("Gemini dropped it: no failure");
      expect(t).toContain("fixed");
      expect(t).toContain("by the fix after round 1");
      expect(text(ledger)).toContain("412 lines");
      expect(text(ledger)).toContain("188 lines");
      expect(text(ledger)).toContain("1 of 1");
      expect(text(ledger)).toContain("$1.20");
    });

    it("an open finding the loop does not block on reads 'not blocking', not open", async () => {
      await open({
        rounds: [
          makeRound(1, {
            ledger: [makeFinding("F1", { outcome: "open" }), makeFinding("F2", { outcome: "open" })],
            finding_details: [
              { id: "F1", priority: "P2", outcome: "open", blocking: false },
              { id: "F2", priority: "P1", outcome: "open" },
            ],
          }),
        ],
      });
      await click(button("Round 1", container));
      const ledger = container.querySelector('[data-round-ledger="1"]')!;
      expect(text(ledger.querySelector('[data-finding-id="F1"]')!)).toContain("not blocking");
      expect(text(ledger.querySelector('[data-finding-id="F2"]')!)).not.toContain("not blocking");
    });

    it("a round's detail shows the lead's take on it", async () => {
      await open({ rounds: [makeRound(2, { lead_take: { event_id: 3, text: "one more round is fine" } })] });
      await click(button("Round 2", container));
      expect(text(container.querySelector('[data-round-ledger="2"]')!)).toContain("Lead's take: one more round is fine");
    });

    it("an abandoned round is stopped, not running", async () => {
      await open({ rounds: [makeRound(1, { resolved: false, abandoned: true })] });
      expect(container.querySelector('[data-round-row="1"]')!.getAttribute("data-round-state")).toBe("stopped");
    });

    it("an unreadable round list is shown, not hidden", async () => {
      await open({ rounds: Object.assign(new Error("db locked"), { code: "db" }) });
      expect(section("review").querySelector('[role="alert"]')?.textContent).toContain("db locked");
    });
  });

  describe("the ask card", () => {
    const ask = () => container.querySelector<HTMLElement>("[data-review-loop-ask]")!;

    it("shows the open finding, the numbers, the lead's take and the answers offered", async () => {
      await open({ rounds: [makeRound(1, { round_cost_usd: 2.2 }), waitingRound()] });
      const card = ask();
      expect(text(card)).toContain("Webhook signature check: 3 review rounds done, 1 blocking finding left");
      expect(text(card)).toContain("P1 · src/payments/webhook.ts:144 · the retry added in round 2");
      expect(text(card)).toContain("412 lines");
      expect(text(card)).toContain("188 lines");
      expect(text(card)).toContain("1 of 1");
      expect(text(card)).toContain("$3.40");
      expect(text(card)).toContain("Lead's take: one more round is fine");
      expect(text(card)).toContain("The loop's 3 rounds without asking are used up.");
      expect(buttons(card).map((b) => b.textContent)).toEqual([
        "Run round 4",
        "Accept with the finding open",
        "Stop and take it over",
        "Change the loop",
      ]);
      expect(card.closest('[data-section="right-now"]')).not.toBeNull();
    });

    it.each([
      ["Run round 4", "run_round"],
      ["Accept with the finding open", "accept"],
      ["Stop and take it over", "take_over"],
    ])("%s calls the loop answer %s once, even on a double click, and reads the data again", async (label, answer) => {
      let release: () => void = () => {};
      mocks.answerFactoryReviewLoop.mockReturnValue(new Promise<void>((r) => (release = r)));
      await open({ rounds: [waitingRound()] });
      const b = button(label, ask())!;
      await act(async () => {
        b.click();
        b.click();
      });
      expect(mocks.answerFactoryReviewLoop).toHaveBeenCalledTimes(1);
      expect(mocks.answerFactoryReviewLoop).toHaveBeenCalledWith("f1", "t", answer);
      const reads = mocks.getFactoryTaskReviewRounds.mock.calls.length;
      await act(async () => release());
      await flush();
      expect(mocks.getFactoryTaskReviewRounds.mock.calls.length).toBeGreaterThan(reads);
    });

    it("after an answer went through the buttons stay disabled until the reread replaces the round", async () => {
      mocks.answerFactoryReviewLoop.mockResolvedValue({});
      await open({ rounds: [waitingRound()] });
      await click(button("Accept with the finding open", ask()));
      expect(buttons(ask()).every((b) => b.disabled)).toBe(true);
      await click(button("Run round 4", ask()));
      expect(mocks.answerFactoryReviewLoop).toHaveBeenCalledTimes(1);
    });

    it("does not offer one more round when the loop does not", async () => {
      await open({ rounds: [waitingRound({ options: ["accept", "take_over"], run_round_offered: false })] });
      expect(buttons(ask()).map((b) => b.textContent)).toEqual([
        "Accept with the finding open",
        "Stop and take it over",
        "Change the loop",
      ]);
    });

    it("shows the backend's refusal and keeps the card", async () => {
      mocks.answerFactoryReviewLoop.mockRejectedValue({ code: "review_loop_not_waiting", message: "No round is waiting on you." });
      await open({ rounds: [waitingRound()] });
      await click(button("Accept with the finding open", ask()));
      expect(ask().querySelector('[role="alert"]')?.textContent).toContain("No round is waiting on you.");
    });

    it("the card answers only through the loop's own command, and has no generic Done", async () => {
      mocks.answerFactoryReviewLoop.mockResolvedValue({});
      await open({ rounds: [waitingRound()] });
      expect(buttons(ask()).filter((b) => /done/i.test(b.textContent ?? ""))).toHaveLength(0);
      for (const b of buttons(ask())) if (b.textContent !== "Change the loop") await click(b);
      expect(mocks.completeFactoryOwnerAction).not.toHaveBeenCalled();
      expect(mocks.answerFactoryReviewLoop).toHaveBeenCalled();
    });

    it("the card is gone once no round waits", async () => {
      await open({ rounds: [makeRound(1), makeRound(2)] });
      expect(container.querySelector("[data-review-loop-ask]")).toBeNull();
    });

    it("Change the loop opens the editor for this task", async () => {
      await open({ rounds: [waitingRound()] });
      await click(button("Change the loop", ask()));
      expect(document.body.textContent).toContain("Review loop for this task");
      expect(document.body.querySelector('[data-field^="task.loop"]')).not.toBeNull();
    });
  });

  describe("the loop for this task", () => {
    it("Change the loop for this task opens the editor, and Save sends the edited loop with every other field kept", async () => {
      mocks.setFactoryTaskReviewLoop.mockResolvedValue({});
      // A loop with words and a value a newer app wrote: both must survive an edit.
      const inForce = { ...LOOP, described_as: "three rounds, then ask", then: "future_mode" as ReviewLoop["then"] };
      await open({ rounds: [waitingRound({ options: [], review_loop: inForce })] });
      await click(button("Change the loop for this task", section("review")));
      expect(document.body.textContent).toContain("Review loop for this task");
      await click(document.body.querySelector('[data-field="task.loop.rounds.inc"]'));
      await click(button("Save"));
      expect(mocks.setFactoryTaskReviewLoop).toHaveBeenCalledTimes(1);
      expect(mocks.setFactoryTaskReviewLoop).toHaveBeenCalledWith("f1", "t", { ...inForce, auto_rounds: LOOP.auto_rounds + 1 });
      expect(document.body.textContent).not.toContain("Review loop for this task");
    });

    it("Cancel closes the editor without saving, edits and all", async () => {
      await open({ rounds: [waitingRound({ options: [] })] });
      await click(button("Change the loop for this task", section("review")));
      await click(document.body.querySelector('[data-field="task.loop.rounds.inc"]'));
      await click(button("Cancel"));
      expect(mocks.setFactoryTaskReviewLoop).not.toHaveBeenCalled();
      expect(document.body.textContent).not.toContain("Review loop for this task");
    });

    it("an overridden loop says so, and Use the recipe's loop clears it", async () => {
      mocks.setFactoryTaskReviewLoop.mockResolvedValue({});
      await open({ rounds: [waitingRound({ overridden: true, options: [] })] });
      expect(text(section("review"))).toContain("Overridden for this task");
      await click(button("Change the loop for this task", section("review")));
      await click(button("Use the recipe's loop"));
      expect(mocks.setFactoryTaskReviewLoop).toHaveBeenCalledWith("f1", "t", null);
    });

    it("a loop that is not overridden does not say so", async () => {
      await open({ rounds: [waitingRound({ options: [] })] });
      expect(text(section("review"))).not.toContain("Overridden for this task");
    });

    it("shows the refusal and stays open", async () => {
      mocks.setFactoryTaskReviewLoop.mockRejectedValue({ code: "owner_only", message: "Only the owner can change the loop." });
      await open({ rounds: [waitingRound({ options: [] })] });
      await click(button("Change the loop for this task", section("review")));
      await click(button("Save"));
      expect(document.body.querySelector('[role="alert"]')?.textContent).toContain("Only the owner can change the loop.");
      expect(document.body.textContent).toContain("Review loop for this task");
    });

    it("a task with no rounds yet remembers the loop it was given: the chip, and the editor starts from it", async () => {
      mocks.listFactoryTaskEvents.mockResolvedValue([]);
      await open();
      const saved = { ...LOOP, auto_rounds: 5 };
      // After the save the task's log holds the override note.
      mocks.listFactoryTaskEvents.mockResolvedValue([
        {
          id: 9,
          factory_id: "f1",
          task_id: "t",
          run_id: null,
          kind: "note",
          seq: null,
          body: "Task review loop set",
          data: { event: "review_loop_override", review_loop: saved },
          created_at: "2026-12-08T12:00:00Z",
        },
      ]);
      await act(async () => {
        useAppStore.setState({ statusByFactory: { f1: makeSnapshot() } });
      });
      await flush();
      expect(text(section("review"))).toContain("Overridden for this task");
      await click(button("Change the loop for this task", section("review")));
      expect(button("Use the recipe's loop")).not.toBeNull();
      await click(button("Save"));
      expect(mocks.setFactoryTaskReviewLoop).toHaveBeenCalledWith("f1", "t", expect.objectContaining({ auto_rounds: 5 }));
    });

    it("a cleared override is not shown", async () => {
      await open();
      mocks.listFactoryTaskEvents.mockResolvedValue([
        { id: 9, factory_id: "f1", task_id: "t", run_id: null, kind: "note", seq: null, body: "", data: { event: "review_loop_override", review_loop: saved() }, created_at: "a" },
        { id: 10, factory_id: "f1", task_id: "t", run_id: null, kind: "note", seq: null, body: "", data: { event: "review_loop_override", review_loop: null }, created_at: "b" },
      ]);
      await act(async () => {
        useAppStore.setState({ statusByFactory: { f1: makeSnapshot() } });
      });
      await flush();
      expect(text(section("review"))).not.toContain("Overridden for this task");
    });

    it("a task with no rounds can still be given its own loop", async () => {
      await open();
      expect(button("Change the loop for this task", section("review"))).not.toBeNull();
    });
  });

  describe("the header", () => {
    it("shows the round, risk, PR, cost and the buttons", async () => {
      await open({
        task: { risk: "risky", pr_url: "https://example.test/pr/123", pr_number: 123 },
        story: makeStory({ cost_usd: 4.18 }),
        active: [makeRunSummary("m1", "t", { role_kind: "review", role: "review" })],
      });
      const meta = section("header");
      expect(text(meta)).toContain("In review · round 2");
      expect(text(meta)).toContain("Risky");
      expect(text(meta)).toContain("$4.18");
      expect(buttons(meta).map((b) => b.textContent)).toEqual(["Open PR", "Open review session", "Stop"]);
    });

    it("Stop asks first, then stops the task's active runs", async () => {
      mocks.stopFactoryRun.mockResolvedValue({});
      await open({ active: [makeRunSummary("r1", "t"), makeRunSummary("r2", "t"), makeRunSummary("other", "x")] });
      await click(button("Stop", section("header")));
      expect(mocks.stopFactoryRun).not.toHaveBeenCalled();
      await click(button("Stop", container.querySelector('[role="group"]')!));
      expect(mocks.stopFactoryRun.mock.calls.map((c) => c[0])).toEqual(["r1", "r2"]);
    });

    it("Edit task is there for a backlog task only", async () => {
      await open({ task: { stage: "backlog" } });
      expect(button("Edit task", section("header"))).not.toBeNull();
      await open({ task: { stage: "done" } });
      expect(button("Edit task", section("header"))).toBeNull();
    });

    it("keeps the spec, out of scope, dependencies and hot files under a collapsed Spec", async () => {
      await open({ task: { spec: "Do it", out_of_scope: "Not that", hot_files: ["a.rs"] } });
      const spec = container.querySelector<HTMLDetailsElement>('[data-section="spec"]')!;
      expect(spec.open).toBe(false);
      expect(text(spec)).toContain("Do it");
      expect(text(spec)).toContain("Not that");
      expect(text(spec)).toContain("a.rs");
    });
  });
});

describe("NeedItemExtra", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    useAppStore.setState({
      tasksByFactory: { f1: [makeTask("t", "f1", { title: "Webhook signature check" })] },
      handleFactoryUpdated: vi.fn().mockResolvedValue(undefined),
    });
  });
  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  async function show(rounds: ReturnType<typeof makeRound>[], eventId: number | null = 41) {
    mocks.getFactoryTaskReviewRounds.mockResolvedValue(rounds);
    await act(async () => {
      root.render(<NeedItemExtra factoryId="f1" item={makeNeed({ task_id: "t", event_id: eventId })} />);
    });
    await flush();
  }

  it("draws the ask card for the need that is the loop's ask, and answers from it", async () => {
    mocks.answerFactoryReviewLoop.mockResolvedValue({});
    await show([waitingRound()]);
    expect(text()).toContain("Webhook signature check: 3 review rounds done, 1 blocking finding left");
    await click(button("Run round 4", container));
    expect(mocks.answerFactoryReviewLoop).toHaveBeenCalledWith("f1", "t", "run_round");
  });

  it("draws nothing for another action on the same task", async () => {
    await show([waitingRound()], 99);
    expect(container.innerHTML).toBe("");
  });

  it("draws nothing when no round waits, or the rounds cannot be read", async () => {
    await show([makeRound(1)]);
    expect(container.innerHTML).toBe("");
    mocks.getFactoryTaskReviewRounds.mockRejectedValue(new Error("no"));
    await act(async () => {
      root.render(<NeedItemExtra factoryId="f1" item={makeNeed({ task_id: "t", event_id: 41, summary: "x" })} />);
    });
    await flush();
    expect(container.innerHTML).toBe("");
  });
});
