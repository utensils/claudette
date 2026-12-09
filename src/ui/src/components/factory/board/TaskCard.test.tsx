// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  nudgeFactoryRun: vi.fn(),
  stopFactoryRun: vi.fn(),
  resumeFactoryRun: vi.fn(),
  completeFactoryOwnerAction: vi.fn(),
  requestFactoryTaskChanges: vi.fn(),
  openUrl: vi.fn(),
}));

vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import i18n from "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { DeliveryMode, FactoryStatus, RunSummary, TaskStage, TaskSummary } from "../../../types/factory";
import { TaskCard } from "../TaskCard";
import { makeRunSummary, makeStall, makeSummary } from "../testFixtures";
import { NO_CARD_DATA, type CardData } from "./cardModel";

const BACKENDS = [
  { id: "claude", label: "Claude Code" },
  { id: "codex", label: "Codex" },
];

let root: Root;
let container: HTMLElement;
const onOpen = vi.fn();
const onSelectRun = vi.fn();
const handleFactoryUpdated = vi.fn();

async function draw(
  task: TaskSummary,
  stage: TaskStage,
  runs: RunSummary[] = [],
  data: Partial<CardData> = {},
  titleOf: (id: string) => string | null = () => null,
  factoryStatus?: FactoryStatus,
  deliveryMode?: DeliveryMode,
) {
  await act(async () => {
    root.render(
      <ul>
        <TaskCard
          task={task}
          stage={stage}
          runs={runs}
          data={{ ...NO_CARD_DATA, ...data }}
          updatedAt={null}
          backends={BACKENDS}
          now={Date.now()}
          titleOf={titleOf}
          onOpen={onOpen}
          onSelectRun={onSelectRun}
          factoryId="f1"
          factoryStatus={factoryStatus}
          deliveryMode={deliveryMode}
        />
      </ul>,
    );
  });
}

const card = () => container.querySelector<HTMLElement>("li")!;
const text = () => card().textContent ?? "";
const glyph = () => card().querySelector<HTMLElement>("[data-state]")!;
const exception = () => container.querySelector<HTMLElement>('[data-testid="card-exception"]');
const btn = (name: string) =>
  [...card().querySelectorAll("button")].find((b) => b.textContent?.trim() === name || b.getAttribute("aria-label") === name);
async function click(el: Element | undefined) {
  await act(async () => {
    (el as HTMLElement).click();
  });
}

beforeAll(async () => {
  await i18n.changeLanguage("en");
});

beforeEach(() => {
  for (const fn of Object.values(mocks)) fn.mockReset();
  onOpen.mockReset();
  onSelectRun.mockReset();
  handleFactoryUpdated.mockReset().mockResolvedValue(undefined);
  mocks.openUrl.mockResolvedValue(undefined);
  useAppStore.setState({ handleFactoryUpdated, selectedWorkspaceId: null, selectedSessionIdByWorkspaceId: {} });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("TaskCard states", () => {
  it("queued: an idle glyph and the one thing it waits on", async () => {
    await draw(makeSummary("a", { title: "Rate-limit the checkout API" }), "backlog", [], { waitsOn: { kind: "ready", position: 1 } });
    expect(glyph().getAttribute("data-state")).toBe("idle");
    expect(text()).toContain("Rate-limit the checkout API");
    expect(text()).toContain("Ready · next");

    await draw(makeSummary("a"), "backlog", [], { waitsOn: { kind: "ready", position: 3 } });
    expect(text()).toContain("Ready · number 3 in line");
    await draw(makeSummary("a"), "backlog", [], {
      waitsOn: { kind: "lease", lease_kind: "hot_file", resource: "src/session/store.ts", holder_run_id: null, holder_task_id: "x", holder_task_title: "Sessions" },
    });
    expect(text()).toContain("Waits for src/session/store.ts, held by Sessions");
    await draw(makeSummary("a"), "backlog", [], {
      waitsOn: { kind: "dependency", tasks: [{ id: "x", title: "Gift card balance check" }] },
    });
    expect(text()).toContain("Waits on Gift card balance check");
    await draw(makeSummary("a", { blocked: true, blocked_reason: "tax-table access from finance" }), "backlog");
    expect(glyph().getAttribute("data-state")).toBe("stopped");
    expect(text()).toContain("Blocked: tax-table access from finance");
  });

  it("working: running glyph, role, agent and elapsed time, acceptance meter, cost", async () => {
    const run = makeRunSummary("r1", "a", { backend_id: "claude", model: "sonnet", age_seconds: 18 * 60 });
    await draw(makeSummary("a"), "in_flight", [run], {
      acceptance: { met: 3, total: 5, indices: [] },
      costUsd: 1.84,
    });
    expect(glyph().getAttribute("data-state")).toBe("running");
    expect(text()).toContain("Implement · Claude Code sonnet · 18 min");
    expect(text()).toContain("3/5");
    expect(card().querySelector('[role="meter"]')?.getAttribute("aria-valuenow")).toBe("3");
    expect(card().querySelector('[role="meter"]')?.getAttribute("aria-valuemax")).toBe("5");
    expect(text()).toContain("$1.84");
  });

  it("shows no cost when the task has none, and no meter without criteria", async () => {
    await draw(makeSummary("a"), "in_flight", [makeRunSummary("r1", "a")], { costUsd: null, acceptance: { met: 0, total: 0, indices: [] } });
    expect(text()).not.toContain("$");
    expect(card().querySelector('[role="meter"]')).toBeNull();
  });

  it("in review: round, reviewers and elapsed time, PR and fix rounds in the footer", async () => {
    const reviewers = [
      makeRunSummary("r1", "a", { role_kind: "review", age_seconds: 9 * 60 }),
      makeRunSummary("r2", "a", { role_kind: "review", age_seconds: 5 * 60 }),
    ];
    await draw(makeSummary("a", { pr_number: 123, pr_url: "https://x/pr/123", fix_rounds: 1, risk: "risky" }), "in_review", reviewers, {
      round: { round: 2, reviewers: 2 },
    });
    expect(glyph().getAttribute("data-state")).toBe("running");
    expect(text()).toContain("Review round 2 · 2 reviewers · 9 min");
    expect(text()).toContain("PR #123");
    expect(text()).toContain("1 fix round");
    expect(card().querySelector('[title="Risky"]')).not.toBeNull();
    await click(btn("PR #123"));
    expect(mocks.openUrl).toHaveBeenCalledWith("https://x/pr/123");

    await draw(makeSummary("a"), "in_review", [makeRunSummary("r3", "a", { role_kind: "review", status: "queued" })]);
    expect(text()).toContain("Review queued · waiting for a slot");
  });

  it("waiting on you: needs-you glyph, reviewers approved, merge after approval, the two links", async () => {
    const task = makeSummary("a", { title: "Saved payment methods", pending_approval_action_id: 42, latest_review_verdict: "approve", pr_number: 125, pr_url: "u" });
    await draw(task, "awaiting_approval", [], { mergeAfterApproval: true });
    expect(glyph().getAttribute("data-state")).toBe("needs-you");
    expect(text()).toContain("Reviewers approved · merge after you approve");
    expect(text()).toContain("Approve and merge");
    expect(text()).toContain("Request changes");
    expect(text()).not.toContain("Approved");
    expect(text()).not.toContain("Changes requested");
    await click(btn("Approve Saved payment methods"));
    expect(mocks.completeFactoryOwnerAction).toHaveBeenCalledWith("f1", 42, null);
  });

  it("in integration_branch mode uses Approve without promising per-task PR merge", async () => {
    const task = makeSummary("a", {
      title: "Saved payment methods",
      pending_approval_action_id: 42,
      latest_review_verdict: "approve",
    });
    await draw(task, "awaiting_approval", [], { mergeAfterApproval: true }, () => null, "active", "integration_branch");
    expect(text()).toContain("Reviewers approved · waiting for your approval");
    expect(text()).not.toContain("merge after you approve");
    expect(text()).toContain("Approve");
    expect(text()).not.toContain("Approve and merge");
  });

  it("changes requested while a fix runs: fixing, running glyph, no approved or reviewer chips", async () => {
    const task = makeSummary("a", { pending_approval_action_id: null, changes_requested: "add tests", latest_review_verdict: "approve", fix_rounds: 2, pr_number: 126, pr_url: "u" });
    const fix = makeRunSummary("f1", "a", { role_kind: "fix", backend_id: "codex", model: null });
    await draw(task, "awaiting_approval", [fix]);
    expect(glyph().getAttribute("data-state")).toBe("running");
    expect(text()).toContain("Fixing your requested changes · Codex");
    expect(text()).toContain("2 fix rounds");
    expect(text()).not.toContain("Reviewers approved");
    expect(text()).not.toContain("Approved");
    expect(text()).not.toContain("Awaiting your approval");

    await draw(task, "awaiting_approval", []);
    expect(text()).toContain("Changes requested by you");
    expect(text()).not.toContain("Reviewers approved");
  });

  it("done: a done glyph and the title, no line", async () => {
    await draw(makeSummary("a", { title: "Empty-cart state", pr_number: 9, pr_url: "u" }), "done");
    expect(glyph().getAttribute("data-state")).toBe("done");
    expect(text()).toContain("Empty-cart state");
    expect(card().querySelector("p")).toBeNull();
  });

  it("keeps the older bare Stalled text when only `stalled` is known", async () => {
    await draw(makeSummary("a", { stalled: true }), "in_flight");
    expect(exception()?.textContent).toBe("Stalled");
  });
});

describe("TaskCard stalls", () => {
  it("no run: why, and Resume runs the resume command; a refusal is shown, not swallowed", async () => {
    const task = makeSummary("a", {
      stalled: true,
      stall: makeStall("no_run", { actions: ["resume", "reassign"], detail: { last_run_end: "failed", resume_run_id: "r9" } }),
    });
    await draw(task, "in_flight");
    expect(glyph().getAttribute("data-state")).toBe("stopped");
    expect(exception()?.textContent).toContain("Not running: the last run failed");

    mocks.resumeFactoryRun.mockRejectedValueOnce({ code: "illegal_run_status", message: "run r9 cannot be resumed" });
    await click(btn("Resume"));
    expect(mocks.resumeFactoryRun).toHaveBeenCalledWith("r9");
    expect(exception()?.querySelector('[role="alert"]')?.textContent).toBe("run r9 cannot be resumed");
    expect(handleFactoryUpdated).not.toHaveBeenCalled();

    mocks.resumeFactoryRun.mockResolvedValueOnce({});
    await click(btn("Resume"));
    expect(exception()?.querySelector('[role="alert"]')).toBeNull();
    expect(handleFactoryUpdated).toHaveBeenCalledWith({ factory_id: "f1" });
  });

  it("names the other no-run reasons", async () => {
    const reason = async (over: Parameters<typeof makeStall>[1]) => {
      await draw(makeSummary("a", { stall: makeStall("no_run", over) }), "in_flight");
      return exception()?.textContent ?? "";
    };
    expect(await reason({ detail: { last_run_end: "timed_out" } })).toContain("the last run timed out");
    expect(await reason({ detail: { last_run_end: "stopped" } })).toContain("the last run was stopped");
    expect(await reason({ detail: { last_run_end: "missing_report" } })).toContain("ended without a report");
    expect(await reason({ detail: { workspace_gone: true, last_run_end: "failed" } })).toContain("the workspace is gone");
  });

  it("run silent: the silence, and Nudge calls the nudge command", async () => {
    const run = makeRunSummary("r1", "a", { backend_id: "codex", model: "gpt-6-sol", age_seconds: 52 * 60 });
    const task = makeSummary("a", {
      stalled: false,
      stall: makeStall("run_silent", { seconds: 900, actions: ["nudge", "open_session", "stop"], detail: { run_id: "r1", silent_seconds: 14 * 60, workspace_id: "ws-r1", session_id: "s1" } }),
    });
    mocks.nudgeFactoryRun.mockResolvedValue({ run_id: "r1", sent: true });
    await draw(task, "in_flight", [run]);
    expect(glyph().getAttribute("data-state")).toBe("running");
    expect(text()).toContain("Implement · Codex gpt-6-sol · 52 min");
    expect(exception()?.textContent).toContain("No output for 14 min");
    await click(btn("Nudge the worker on Task a"));
    expect(mocks.nudgeFactoryRun).toHaveBeenCalledWith("r1");
    expect(mocks.stopFactoryRun).not.toHaveBeenCalled();
    expect(exception()?.textContent).toContain("Nudged");
  });

  it("says when the silence was already nudged, and shows a nudge refusal", async () => {
    const task = makeSummary("a", {
      stall: makeStall("run_silent", { actions: ["nudge"], detail: { run_id: "r1", silent_seconds: 900 } }),
    });
    await draw(task, "in_flight", [makeRunSummary("r1", "a")]);
    mocks.nudgeFactoryRun.mockResolvedValueOnce({ run_id: "r1", sent: false });
    await click(btn("Nudge"));
    expect(exception()?.textContent).toContain("Already nudged for this silence");

    mocks.nudgeFactoryRun.mockRejectedValueOnce({ code: "run_not_steerable", message: "this run cannot take a message" });
    await click(btn("Nudge"));
    expect(exception()?.querySelector('[role="alert"]')?.textContent).toBe("this run cannot take a message");
    expect(exception()?.textContent).not.toContain("Already nudged");
  });

  it("offers no Nudge when the stall does not list it (the run cannot be steered); Open session selects the session", async () => {
    const task = makeSummary("a", {
      stall: makeStall("run_silent", { actions: ["open_session", "stop"], detail: { run_id: "r1", silent_seconds: 900, workspace_id: "ws-1", session_id: "s-1" } }),
    });
    await draw(task, "in_flight", [makeRunSummary("r1", "a")]);
    expect(btn("Nudge")).toBeUndefined();
    await click(btn("Open session"));
    expect(mocks.nudgeFactoryRun).not.toHaveBeenCalled();
    const s = useAppStore.getState();
    expect(s.selectedWorkspaceId).toBe("ws-1");
    expect(s.selectedSessionIdByWorkspaceId["ws-1"]).toBe("s-1");
  });

  it("Stop calls the stop command", async () => {
    const task = makeSummary("a", { stall: makeStall("run_silent", { actions: ["stop"], detail: { run_id: "r7", silent_seconds: 900 } }) });
    mocks.stopFactoryRun.mockResolvedValue({ run: {}, newly_settled: true });
    await draw(task, "in_flight", [makeRunSummary("r7", "a")]);
    await click(btn("Stop"));
    expect(mocks.stopFactoryRun).toHaveBeenCalledWith("r7");
  });

  it("waiting on a lease: the path and who holds it", async () => {
    const task = makeSummary("a", {
      stall: makeStall("waiting_on_lease", { actions: ["wait_for_lease"], detail: { lease_resource: "src/session/store.ts", holder_task_id: "h" } }),
    });
    await draw(task, "backlog", [], {}, (id) => (id === "h" ? "Sessions rewrite" : null));
    expect(exception()?.textContent).toBe("Waits for src/session/store.ts, held by Sessions rewrite");
    expect(exception()?.querySelector("button")).toBeNull();
  });

  it("waiting on the owner: the worker's question, and Answer opens its session", async () => {
    const run = makeRunSummary("r1", "a", { status: "needs_attention", workspace_id: "ws-q", chat_session_id: "s-q" });
    const task = makeSummary("a", {
      stall: makeStall("waiting_on_owner", { actions: ["answer_owner_action"], detail: { workspace_id: "ws-q", session_id: "s-q", run_id: "r1" } }),
    });
    await draw(task, "in_flight", [run], { question: { summary: "cursor or offset?", runId: "r1", sessionId: "s-q" } });
    expect(glyph().getAttribute("data-state")).toBe("needs-you");
    expect(exception()?.textContent).toContain("Worker asks: cursor or offset?");
    expect(exception()?.getAttribute("data-tone")).toBe("ask");
    await click(btn("Answer the worker on Task a"));
    expect(useAppStore.getState().selectedWorkspaceId).toBe("ws-q");

    await draw(task, "in_flight", [run]);
    expect(exception()?.textContent).toContain("Waiting on you");
  });

  it("an approval wait has no stall line: the approval links are its exception", async () => {
    const task = makeSummary("a", {
      pending_approval_action_id: 42,
      stall: makeStall("waiting_on_owner", { actions: ["approve"], detail: { approval: true } }),
    });
    await draw(task, "awaiting_approval");
    expect(exception()).toBeNull();
    expect(text()).toContain("Awaiting your approval");
    expect(text()).toContain("Approve");
  });
});

describe("TaskCard review fixes", () => {
  it("shows the reviewers' request for changes as an exception line when no fix run is active", async () => {
    const task = makeSummary("a", { latest_review_verdict: "changes_requested" });
    await draw(task, "in_review", []);
    expect(exception()?.textContent).toBe("Reviewers asked for changes");
    expect(exception()?.querySelector("button")).toBeNull();

    await draw(task, "in_review", [makeRunSummary("fx", "a", { role_kind: "fix" })]);
    expect(exception()).toBeNull();
    // The re-review after a fix replaces the old verdict: no claim while a review runs.
    await draw(task, "in_review", [makeRunSummary("rv", "a", { role_kind: "review" })]);
    expect(exception()).toBeNull();
    // Done tasks and the owner's own request have their own say.
    await draw(task, "done", []);
    expect(exception()).toBeNull();
    await draw(makeSummary("a", { latest_review_verdict: "changes_requested", changes_requested: "more tests" }), "awaiting_approval", []);
    expect(exception()).toBeNull();
  });

  it("lists a second run with no workspace as plain text, and one with a workspace as a link", async () => {
    const runs = [
      makeRunSummary("r1", "a", { role_kind: "implement" }),
      makeRunSummary("r2", "a", { role_kind: "review", workspace_id: null, chat_session_id: null, backend_id: "codex", model: null }),
      makeRunSummary("r3", "a", { role_kind: "fix", workspace_id: "ws-3", backend_id: "claude", model: null }),
    ];
    await draw(makeSummary("a"), "in_flight", runs);
    const links = card().querySelector(".runLinks, [class*='runLinks']")!;
    expect(links.textContent).toContain("Review · Codex");
    expect(links.textContent).toContain("Claude Code");
    expect([...links.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["Address findings · Claude Code"]);
  });

  it("never shows a running glyph in a paused factory, though the snapshot still lists a running run", async () => {
    const run = makeRunSummary("r1", "a", { status: "running" });
    await draw(makeSummary("a"), "in_flight", [run], {}, () => null, "paused");
    expect(glyph().getAttribute("data-state")).toBe("sleeping");
    await draw(makeSummary("a"), "in_flight", [run], {}, () => null, "active");
    expect(glyph().getAttribute("data-state")).toBe("running");
    await draw(makeSummary("a"), "in_flight", [makeRunSummary("r2", "a", { status: "needs_attention" })], {}, () => null, "paused");
    expect(glyph().getAttribute("data-state")).toBe("needs-you");
  });

  it("says queued in words on the line", async () => {
    await draw(makeSummary("a"), "in_flight", [makeRunSummary("r1", "a", { status: "queued", backend_id: "codex", model: null })]);
    expect(text()).toContain("Implement · Codex · queued");
  });
});

describe("TaskCard stall actions", () => {
  it("a double click on an action sends one call", async () => {
    const task = makeSummary("a", { stall: makeStall("run_silent", { actions: ["nudge"], detail: { run_id: "r1", silent_seconds: 900 } }) });
    let release: (v: { run_id: string; sent: boolean }) => void = () => {};
    mocks.nudgeFactoryRun.mockReturnValue(new Promise((r) => (release = r)));
    await draw(task, "in_flight", [makeRunSummary("r1", "a")]);
    const button = btn("Nudge")!;
    await act(async () => {
      button.click();
      button.click();
    });
    expect(mocks.nudgeFactoryRun).toHaveBeenCalledTimes(1);
    await act(async () => release({ run_id: "r1", sent: true }));
  });

  it("clicking an action does not open the drawer", async () => {
    const task = makeSummary("a", { stall: makeStall("run_silent", { actions: ["nudge"], detail: { run_id: "r1", silent_seconds: 900 } }) });
    mocks.nudgeFactoryRun.mockResolvedValue({ run_id: "r1", sent: true });
    await draw(task, "in_flight", [makeRunSummary("r1", "a")]);
    await click(btn("Nudge"));
    expect(onOpen).not.toHaveBeenCalled();
  });

  it.each([
    ["no_run", ["reassign"], "Not running"],
    ["run_silent", ["wait_for_lease"], "No output for"],
    ["waiting_on_lease", ["wait_for_lease"], "Waits for"],
    ["waiting_on_owner", [], "waiting on you"],
  ] as const)("a %s stall whose actions have no command shows the cause and no button", async (cause, actions, words) => {
    const task = makeSummary("a", {
      stall: makeStall(cause, { actions: [...actions] as never, detail: { lease_resource: "src/x.ts", silent_seconds: 900, last_run_end: "failed" } }),
    });
    await draw(task, "in_flight", []);
    expect(exception()?.textContent?.toLowerCase()).toContain(words.toLowerCase());
    expect(exception()?.querySelector("button")).toBeNull();
  });

  it("forgets a nudge note and a refusal when the stall cause changes", async () => {
    const silent = makeSummary("a", { stall: makeStall("run_silent", { actions: ["nudge"], detail: { run_id: "r1", silent_seconds: 900 } }) });
    mocks.nudgeFactoryRun.mockResolvedValue({ run_id: "r1", sent: true });
    await draw(silent, "in_flight", [makeRunSummary("r1", "a")]);
    await click(btn("Nudge"));
    expect(exception()?.textContent).toContain("Nudged");
    const lease = makeSummary("a", { stall: makeStall("waiting_on_lease", { actions: [], detail: { lease_resource: "src/x.ts" } }) });
    await draw(lease, "in_flight", []);
    expect(exception()?.textContent).not.toContain("Nudged");
    mocks.nudgeFactoryRun.mockRejectedValueOnce({ code: "run_not_steerable", message: "refused" });
    await draw(silent, "in_flight", [makeRunSummary("r1", "a")]);
    await click(btn("Nudge"));
    expect(exception()?.querySelector('[role="alert"]')?.textContent).toBe("refused");
    await draw(lease, "in_flight", []);
    expect(exception()?.querySelector('[role="alert"]')).toBeNull();
  });
});
