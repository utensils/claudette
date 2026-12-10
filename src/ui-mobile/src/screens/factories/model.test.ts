import { describe, expect, it } from "vitest";
import type { NeedItem, ReviewRoundDetail } from "../../client";
import { budgetPercent, decisionFor, mayBeLoopAsk } from "./model";

const item = (fields: Partial<NeedItem>): NeedItem => ({
  kind: "action",
  task_id: null,
  task_title: null,
  event_id: 7,
  run_id: null,
  summary: "s",
  since: "2026-12-09T09:00:00Z",
  waiting_seconds: 0,
  pr_number: null,
  pr_url: null,
  merge_after_approval: false,
  budget_reached: false,
  ...fields,
});
const round = (fields: Partial<ReviewRoundDetail>): ReviewRoundDetail => ({ round: 1, open_blocking: 1, ask_open: true, waiting: true, ...fields });

describe("decisionFor", () => {
  it("completes an approval by its event", () => {
    expect(decisionFor(item({ kind: "approval", merge_after_approval: true }), null)).toEqual({ type: "approval", eventId: 7, mergeAfterApproval: true });
  });

  it("treats an action on no task as the lead's ask", () => {
    expect(decisionFor(item({}), null)).toEqual({ type: "leadAsk", eventId: 7 });
  });

  it("answers the ask of a waiting review round with that round's id and options", () => {
    const rounds = [round({ round: 1, waiting: false, ask_action_id: 3 }), round({ round: 2, ask_action_id: 7, options: ["accept", "take_over"] })];
    expect(decisionFor(item({ task_id: "t1" }), rounds)).toEqual({ type: "loopAsk", eventId: 7, taskId: "t1", askActionId: 7, options: ["accept", "take_over"], costUsd: null });
  });

  it("adds up the rounds' cost when the host reports it", () => {
    const rounds = [round({ round: 1, waiting: false, round_cost_usd: 0.5 }), round({ round: 2, ask_action_id: 7, options: ["accept"], round_cost_usd: 0.25 })];
    expect(decisionFor(item({ task_id: "t1" }), rounds)).toMatchObject({ type: "loopAsk", costUsd: 0.75 });
  });

  it("never completes a task's action as plain when its rounds could not be read", () => {
    expect(decisionFor(item({ task_id: "t1" }), "failed")).toEqual({ type: "readOnly", reason: "unchecked" });
  });

  it("completes a task's action that is not a loop's ask", () => {
    expect(decisionFor(item({ task_id: "t1" }), [round({ ask_action_id: 99 })])).toEqual({ type: "leadAsk", eventId: 7 });
  });

  it("offers no buttons for a question, the budget's own action, an unknown kind or a loop with no options", () => {
    expect(decisionFor(item({ kind: "question" }), null)).toEqual({ type: "readOnly", reason: "question" });
    expect(decisionFor(item({ budget_reached: true }), null)).toEqual({ type: "readOnly", reason: "budget" });
    expect(decisionFor(item({ kind: "newer" }), null)).toEqual({ type: "readOnly", reason: "other" });
    expect(decisionFor(item({ kind: "approval", event_id: null }), null)).toEqual({ type: "readOnly", reason: "other" });
    expect(decisionFor(item({ task_id: "t1" }), [round({ ask_action_id: 7, options: [] })])).toEqual({ type: "readOnly", reason: "other" });
  });
});

describe("helpers", () => {
  it("reads rounds only for a task's action with an event", () => {
    expect(mayBeLoopAsk(item({ task_id: "t" }))).toBe(true);
    expect(mayBeLoopAsk(item({ task_id: null }))).toBe(false);
    expect(mayBeLoopAsk(item({ task_id: "t", kind: "approval" }))).toBe(false);
  });

  it("divides by a budget only when there is one", () => {
    expect(budgetPercent(30, 60)).toBe(50);
    expect(budgetPercent(90, 60)).toBe(100);
    expect(budgetPercent(5, null)).toBeNull();
    expect(budgetPercent(5, 0)).toBeNull();
  });
});
