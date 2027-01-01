import { describe, expect, it } from "vitest";
import type { FactoryOverview, StallAction } from "../../../types/factory";
import { makeOverview, makeRunSummary, makeStall, makeSummary } from "../testFixtures";
import {
  NO_CARD_DATA,
  agentModel,
  cardDataByTask,
  cardGlyph,
  cardLine,
  columnWorkers,
  exceptionLine,
  pickAction,
  showsApproval,
  type CardData,
} from "./cardModel";

const data = (over: Partial<CardData> = {}): CardData => ({ ...NO_CARD_DATA, ...over });
const noTitle = () => null;

describe("cardDataByTask", () => {
  it("is empty without an overview", () => {
    expect(cardDataByTask(null).size).toBe(0);
  });

  it("collects waits-on, cost, acceptance, review round, question and merge per task", () => {
    const overview: FactoryOverview = makeOverview({
      task_cost_usd: { a: 1.84, b: 0 },
      acceptance: { a: { met: 3, total: 5, indices: [0, 1, 2] } },
      up_next: [{ task_id: "q", title: "Q", stage: "backlog", risk: "routine", waits_on: { kind: "ready", position: 1 } }],
      lanes: [
        {
          slot: 1,
          run: {
            run_id: "r",
            run_ids: ["r"],
            task_id: "w",
            task_title: "W",
            role: "review",
            role_label: "Review",
            role_kind: "review",
            review_round: 2,
            backend_id: null,
            model: null,
            status: "running",
            age_seconds: 5,
            cost_usd: 0,
            acceptance: { met: 0, total: 0, indices: [] },
            stall: null,
            chat_session_id: null,
            workspace_id: null,
            review: { reviewers: 2, reported: 0, approve: 0, changes_requested: 0, reading: 2, failed: 0, blocking: 0, verdict: null },
          },
        },
      ],
      needs_you: [
        {
          kind: "question", task_id: "o", task_title: "O", event_id: 1, run_id: "ro", chat_session_id: "so",
          summary: "cursor or offset?", since: "x", waiting_seconds: 1, unblocks: 0, pr_number: null, pr_url: null,
          review: null, merge_after_approval: false, budget_reached: false,
        },
        {
          kind: "approval", task_id: "s", task_title: "S", event_id: 2, run_id: null, chat_session_id: null,
          summary: "approve", since: "x", waiting_seconds: 1, unblocks: 0, pr_number: 1, pr_url: null,
          review: null, merge_after_approval: true, budget_reached: false,
        },
      ],
    });
    const map = cardDataByTask(overview);
    expect(map.get("a")?.costUsd).toBe(1.84);
    expect(map.get("a")?.acceptance).toEqual({ met: 3, total: 5, indices: [0, 1, 2] });
    // A priced zero is kept as a number; absent tasks have no entry (show nothing).
    expect(map.get("b")?.costUsd).toBe(0);
    expect(map.has("zzz")).toBe(false);
    expect(map.get("q")?.waitsOn).toEqual({ kind: "ready", position: 1 });
    expect(map.get("w")?.round).toEqual({ round: 2, reviewers: 2 });
    expect(map.get("o")?.question).toEqual({ summary: "cursor or offset?", runId: "ro", sessionId: "so" });
    expect(map.get("s")?.mergeAfterApproval).toBe(true);
  });

  it("does not mark per-task mergeAfterApproval in integration_branch mode", () => {
    const overview: FactoryOverview = makeOverview({
      delivery_mode: "integration_branch",
      task_cost_usd: { s: 1.2 },
      needs_you: [
        {
          kind: "approval",
          task_id: "s",
          task_title: "S",
          event_id: 2,
          run_id: null,
          chat_session_id: null,
          summary: "approve",
          since: "x",
          waiting_seconds: 1,
          unblocks: 0,
          pr_number: null,
          pr_url: null,
          review: null,
          merge_after_approval: true,
          budget_reached: false,
        },
      ],
    });
    expect(cardDataByTask(overview).get("s")?.mergeAfterApproval).toBe(false);
    expect(
      (cardDataByTask({ ...overview, task_cost_usd: {} }).get("s") ?? NO_CARD_DATA).mergeAfterApproval,
    ).toBe(false);
  });
});

describe("cardGlyph", () => {
  it("uses the shared task state for each stage", () => {
    const running = [makeRunSummary("r", "a")];
    expect(cardGlyph(makeSummary("a"), "backlog", [])).toBe("idle");
    expect(cardGlyph(makeSummary("a"), "in_flight", running)).toBe("running");
    expect(cardGlyph(makeSummary("a"), "in_review", running)).toBe("running");
    expect(cardGlyph(makeSummary("a", { pending_approval_action_id: 4 }), "awaiting_approval", [])).toBe("needs-you");
    expect(cardGlyph(makeSummary("a"), "done", [])).toBe("done");
  });

  it("a worker's question is needs-you, a silent run keeps the running glyph, a blocked task is stopped", () => {
    expect(cardGlyph(makeSummary("a"), "in_flight", [makeRunSummary("r", "a", { status: "needs_attention" })])).toBe("needs-you");
    const silent = makeSummary("a", { stalled: true, stall: makeStall("run_silent") });
    expect(cardGlyph(silent, "in_flight", [makeRunSummary("r", "a")])).toBe("running");
    expect(cardGlyph(makeSummary("a", { blocked: true }), "backlog", [])).toBe("stopped");
  });

  it("a task nothing is working is stopped, also from older data with only `stalled`", () => {
    expect(cardGlyph(makeSummary("a", { stall: makeStall("no_run") }), "in_flight", [])).toBe("stopped");
    expect(cardGlyph(makeSummary("a", { stalled: true }), "in_flight", [])).toBe("stopped");
  });

  it("a fix running for your change request shows the running glyph", () => {
    const task = makeSummary("a", { changes_requested: "add tests", pending_approval_action_id: null });
    expect(cardGlyph(task, "awaiting_approval", [makeRunSummary("r", "a", { role_kind: "fix" })])).toBe("running");
  });
});

describe("cardLine", () => {
  const run = makeRunSummary("r1", "a", { age_seconds: 1080 });

  it("queued: waits on the one thing, in precedence order from the overview", () => {
    const line = (waitsOn: CardData["waitsOn"]) => cardLine(makeSummary("a"), "backlog", [], data({ waitsOn }));
    expect(line({ kind: "ready", position: 1 })).toEqual({ kind: "ready", position: 1 });
    expect(line({ kind: "slot" })).toEqual({ kind: "waits_slot" });
    expect(line({ kind: "dependency", tasks: [{ id: "x", title: "Gift cards" }, { id: "y", title: "Tax" }] })).toEqual({
      kind: "waits_dependency",
      titles: ["Gift cards", "Tax"],
    });
    expect(
      line({ kind: "lease", lease_kind: "hot_file", resource: "src/session/store.ts", holder_run_id: null, holder_task_id: "x", holder_task_title: "Sessions" }),
    ).toEqual({ kind: "waits_lease", path: "src/session/store.ts", holder: "Sessions" });
    expect(line({ kind: "owner", event_id: 3 })).toEqual({ kind: "waits_owner" });
    expect(line({ kind: "blocked", reason: "needs finance" })).toEqual({ kind: "blocked", reason: "needs finance" });
    expect(line(null)).toBeNull();
  });

  it("a blocked task says so in every stage but done, with its reason", () => {
    const task = makeSummary("a", { blocked: true, blocked_reason: "waiting on the schema" });
    expect(cardLine(task, "in_flight", [run], data())).toEqual({ kind: "blocked", reason: "waiting on the schema" });
    expect(cardLine(task, "done", [], data())).toBeNull();
  });

  it("in flight: the run, with role, agent and elapsed time", () => {
    expect(cardLine(makeSummary("a"), "in_flight", [run], data())).toEqual({ kind: "run", run });
    expect(cardLine(makeSummary("a"), "in_flight", [], data())).toBeNull();
  });

  it("in review: round, reviewers and elapsed; queued when no reviewer has started", () => {
    const r1 = makeRunSummary("r1", "a", { role_kind: "review", age_seconds: 540 });
    const r2 = makeRunSummary("r2", "a", { role_kind: "review", age_seconds: 300 });
    expect(cardLine(makeSummary("a"), "in_review", [r1, r2], data({ round: { round: 2, reviewers: 2 } }))).toEqual({
      kind: "review", round: 2, reviewers: 2, seconds: 540,
    });
    // Without the overview the reviewer count comes from the runs.
    expect(cardLine(makeSummary("a"), "in_review", [r1, r2], data())).toEqual({
      kind: "review", round: null, reviewers: 2, seconds: 540,
    });
    const queued = makeRunSummary("r3", "a", { role_kind: "review", status: "queued" });
    expect(cardLine(makeSummary("a"), "in_review", [queued], data())).toEqual({ kind: "review_queued" });
  });

  it("awaiting you: reviewers approved (merging or not) or plain awaiting", () => {
    const base = { pending_approval_action_id: 7 };
    expect(cardLine(makeSummary("a", { ...base, latest_review_verdict: "approve" }), "awaiting_approval", [], data({ mergeAfterApproval: true }))).toEqual({
      kind: "approved", merge: true,
    });
    expect(cardLine(makeSummary("a", { ...base, latest_review_verdict: "approve" }), "awaiting_approval", [], data())).toEqual({
      kind: "approved", merge: false,
    });
    expect(
      cardLine(
        makeSummary("a", { ...base, latest_review_verdict: "approve" }),
        "awaiting_approval",
        [],
        data({ mergeAfterApproval: true }),
        "integration_branch",
      ),
    ).toEqual({ kind: "approved", merge: false });
    expect(cardLine(makeSummary("a", { ...base, latest_review_verdict: "changes_requested" }), "awaiting_approval", [], data())).toEqual({ kind: "awaiting" });
    expect(cardLine(makeSummary("a", { ...base }), "awaiting_approval", [], data())).toEqual({ kind: "awaiting" });
    // Not asked yet: nothing to say.
    expect(cardLine(makeSummary("a"), "awaiting_approval", [], data())).toBeNull();
  });

  it("changes requested while a fix runs is fixing, never approved; with no run it waits for the lead", () => {
    const task = makeSummary("a", {
      changes_requested: "add tests",
      pending_approval_action_id: null,
      latest_review_verdict: "approve",
    });
    const fix = makeRunSummary("f", "a", { role_kind: "fix" });
    expect(cardLine(task, "awaiting_approval", [fix], data())).toEqual({ kind: "fixing", run: fix });
    expect(cardLine(task, "awaiting_approval", [], data())).toEqual({ kind: "changes_asked" });
    const other = { ...task, changes_requested_by_someone_else: true };
    expect(cardLine(other, "awaiting_approval", [fix], data())).toEqual({ kind: "fixing", run: fix, theirs: true });
    expect(cardLine(other, "awaiting_approval", [], data())).toEqual({ kind: "changes_asked", theirs: true });
    // Even with the approval ask open again, a request of yours is not "approved".
    const both = { ...task, pending_approval_action_id: 9 };
    expect(cardLine(both, "awaiting_approval", [], data())?.kind).toBe("changes_asked");
  });
});

describe("exceptionLine", () => {
  const rs = (id: string, workspace: string | null = `ws-${id}`) =>
    makeRunSummary(id, "a", { workspace_id: workspace, chat_session_id: workspace ? `sess-${id}` : null });

  it("no_run: names why the last run ended, or that the workspace is gone", () => {
    const reasons = ["failed", "missing_report", "timed_out", "stopped", "completed"] as const;
    for (const last_run_end of reasons) {
      const task = makeSummary("a", { stalled: true, stall: makeStall("no_run", { actions: ["resume", "reassign"], detail: { last_run_end, resume_run_id: "r9" } }) });
      expect(exceptionLine(task, "in_flight", data(), noTitle)).toEqual({
        kind: "stall",
        sentence: { cause: "no_run", reason: last_run_end },
        action: { kind: "resume", label: "resume", runId: "r9" },
      });
    }
    const gone = makeSummary("a", { stall: makeStall("no_run", { actions: ["restart"], detail: { workspace_gone: true, last_run_end: "failed" } }) });
    // Restart has no command behind it: the cause shows, no action link.
    expect(exceptionLine(gone, "in_flight", data(), noTitle)).toEqual({
      kind: "stall", sentence: { cause: "no_run", reason: "gone" }, action: null,
    });
    const unknown = makeSummary("a", { stall: makeStall("no_run") });
    expect(exceptionLine(unknown, "in_flight", data(), noTitle)).toMatchObject({ sentence: { reason: "unknown" } });
  });

  it("run_silent: the silence, with nudge first only when the stall offers it", () => {
    const steerable = makeSummary("a", {
      stall: makeStall("run_silent", { seconds: 900, actions: ["nudge", "open_session", "stop"], detail: { run_id: "r1", silent_seconds: 840, workspace_id: "ws", session_id: "s" } }),
    });
    expect(exceptionLine(steerable, "in_flight", data(), noTitle)).toEqual({
      kind: "stall", sentence: { cause: "run_silent", seconds: 840 }, action: { kind: "nudge", label: "nudge", runId: "r1" },
    });
    const notSteerable = makeSummary("a", {
      stall: makeStall("run_silent", { actions: ["open_session", "stop"], detail: { run_id: "r1", workspace_id: "ws", session_id: "s" } }),
    });
    expect(exceptionLine(notSteerable, "in_flight", data(), noTitle)).toMatchObject({
      sentence: { cause: "run_silent", seconds: 840 },
      action: { kind: "open_session", workspaceId: "ws", sessionId: "s" },
    });
  });

  it("waiting_on_lease: the path and the holder's title", () => {
    const task = makeSummary("a", {
      stall: makeStall("waiting_on_lease", { actions: ["wait_for_lease"], detail: { lease_resource: "src/a.ts", holder_task_id: "h" } }),
    });
    expect(exceptionLine(task, "backlog", data(), (id) => (id === "h" ? "Sessions" : null))).toEqual({
      kind: "stall", sentence: { cause: "waiting_on_lease", path: "src/a.ts", holder: "Sessions" }, action: null,
    });
    expect(exceptionLine(task, "backlog", data(), noTitle)).toMatchObject({ sentence: { holder: null } });
  });

  it("waiting_on_owner: the question when known, with Answer opening the session; approvals get no line", () => {
    const question = { summary: "cursor or offset?", runId: "ro", sessionId: "so" };
    const task = makeSummary("a", {
      stall: makeStall("waiting_on_owner", { actions: ["answer_owner_action"], detail: { workspace_id: "ws-o", session_id: "so" } }),
    });
    expect(exceptionLine(task, "in_flight", data({ question }), noTitle)).toEqual({
      kind: "stall",
      sentence: { cause: "waiting_on_owner", question: "cursor or offset?" },
      action: { kind: "open_session", label: "answer", workspaceId: "ws-o", sessionId: "so" },
    });
    // No run to open: Answer opens the task.
    const noSession = makeSummary("a", { stall: makeStall("waiting_on_owner", { actions: ["answer_owner_action"] }) });
    expect(exceptionLine(noSession, "in_flight", data(), noTitle)).toEqual({
      kind: "stall", sentence: { cause: "waiting_on_owner", question: null }, action: { kind: "open_task", label: "answer" },
    });
    const approval = makeSummary("a", { stall: makeStall("waiting_on_owner", { actions: ["approve"], detail: { approval: true } }) });
    expect(exceptionLine(approval, "awaiting_approval", data(), noTitle)).toBeNull();
  });

  it("a question with no stall record (older data) opens the asking run's session, else the task", () => {
    const question = { summary: "cursor or offset?", runId: "r1", sessionId: "sess-r1" };
    expect(exceptionLine(makeSummary("a"), "in_flight", data({ question }), noTitle, [rs("r1")])).toEqual({
      kind: "question", summary: "cursor or offset?",
      action: { kind: "open_session", label: "answer", workspaceId: "ws-r1", sessionId: "sess-r1" },
    });
    expect(exceptionLine(makeSummary("a"), "in_flight", data({ question }), noTitle, [])).toMatchObject({
      action: { kind: "open_task" },
    });
  });

  it("stalled with no `stall` record falls back to the bare word; a done task never has one", () => {
    expect(exceptionLine(makeSummary("a", { stalled: true }), "in_flight", data(), noTitle)).toEqual({ kind: "stalled_legacy" });
    expect(exceptionLine(makeSummary("a"), "in_flight", data(), noTitle)).toBeNull();
    expect(exceptionLine(makeSummary("a", { stalled: true }), "done", data(), noTitle)).toBeNull();
  });
});

describe("pickAction", () => {
  const stall = (actions: StallAction[], detail = {}) => makeStall("run_silent", { actions, detail });

  it("takes the first action that has a command and what it needs", () => {
    expect(pickAction(stall(["nudge", "stop"], { run_id: "r" }))).toMatchObject({ kind: "nudge" });
    expect(pickAction(stall(["nudge", "stop"]))).toBeNull();
    expect(pickAction(stall(["stop"], { run_id: "r" }))).toEqual({ kind: "stop", label: "stop", runId: "r" });
    expect(pickAction(stall(["reassign", "resume"], { resume_run_id: "x" }))).toMatchObject({ kind: "resume", runId: "x" });
    expect(pickAction(stall(["approve", "wait_for_lease", "restart", "reassign"]))).toBeNull();
  });
});

describe("card helpers", () => {
  it("showsApproval is true for a pending ask or your change request", () => {
    expect(showsApproval(makeSummary("a"))).toBe(false);
    expect(showsApproval(makeSummary("a", { pending_approval_action_id: 1 }))).toBe(true);
    expect(showsApproval(makeSummary("a", { changes_requested: "x" }))).toBe(true);
  });

  it("agentModel joins the backend label and model, or falls back", () => {
    const backends = [{ id: "claude", label: "Claude Code" }];
    expect(agentModel({ backend_id: "claude", model: "sonnet" }, backends, "default")).toBe("Claude Code sonnet");
    expect(agentModel({ backend_id: "other", model: null }, backends, "default")).toBe("other");
    expect(agentModel({ backend_id: null, model: null }, backends, "default")).toBe("default");
  });

  it("columnWorkers counts unsettled runs of the column's tasks", () => {
    const runs = [
      makeRunSummary("r1", "a"),
      makeRunSummary("r2", "b", { status: "queued" }),
      makeRunSummary("r3", "z"),
      makeRunSummary("r4", null),
      makeRunSummary("r5", "a", { status: "completed" }),
    ];
    expect(columnWorkers(["a", "b"], runs)).toBe(2);
    expect(columnWorkers([], runs)).toBe(0);
  });
});
