// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getFactoryOverview: vi.fn(),
  getFactoryTaskReviewRounds: vi.fn(),
  getFactoryStatus: vi.fn(),
  getFactoryUsage: vi.fn(),
  getFactoryInsights: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  completeFactoryOwnerAction: vi.fn(),
  requestFactoryTaskChanges: vi.fn(),
  nudgeFactoryRun: vi.fn(),
  stopFactoryRun: vi.fn(),
  resumeFactoryRun: vi.fn(),
  openUrl: vi.fn(),
  dispatchChatMessage: vi.fn(),
}));

vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});
vi.mock("../../chat/chatMessageDispatch", () => ({ dispatchChatMessage: mocks.dispatchChatMessage }));

// The real English strings: the tests assert what the owner reads.
import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { FactoryOverview as OverviewData, FactoryStatusSnapshot, StallAction } from "../../../types/factory";
import { waitingRound } from "../drawer/drawerFixtures";
import { makeFactory, makeRunSummary, makeSnapshot, makeSummary, makeTask } from "../testFixtures";
import { FactoryOverview } from "./FactoryOverview";
import { resetOverviewCache } from "./useFactoryOverview";
import {
  makeDecision,
  makeFinished,
  makeHealth,
  makeLaneRun,
  makeLanes,
  makeNeed,
  makeNext,
  makeOverview,
  makeStall,
} from "./overviewFixtures";

let root: Root;
let container: HTMLElement;

async function flush() {
  for (let i = 0; i < 4; i++) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

async function render(overview: OverviewData, snapshot: FactoryStatusSnapshot = makeSnapshot()) {
  mocks.getFactoryOverview.mockResolvedValue(overview);
  mocks.getFactoryStatus.mockResolvedValue(snapshot);
  useAppStore.setState({ statusByFactory: { f1: snapshot } });
  await act(async () => {
    root.render(<FactoryOverview factoryId="f1" />);
  });
  await flush();
}

const text = () => container.textContent ?? "";
// The action buttons: a task title that opens the drawer is a link, not an action.
const buttons = (scope: ParentNode = container) => [...scope.querySelectorAll<HTMLButtonElement>("button:not([data-open-task])")];
const button = (label: string, scope: ParentNode = container) =>
  buttons(scope).find((b) => b.textContent?.trim() === label || b.getAttribute("aria-label") === label) ?? null;
const panel = (title: string) =>
  [...container.querySelectorAll("section")].find((s) => s.querySelector("h3")?.textContent === title) as HTMLElement;
const lane = (slot: number) => container.querySelector<HTMLElement>(`li[data-slot="${slot}"]`)!;

async function click(el: Element | null) {
  expect(el, "button not found").not.toBeNull();
  await act(async () => {
    (el as HTMLElement).click();
  });
  await flush();
}

async function type(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  await act(async () => {
    Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function submit(form: Element) {
  await act(async () => {
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  });
  await flush();
}

describe("FactoryOverview", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    resetOverviewCache();
    mocks.getFactoryUsage.mockResolvedValue({
      spent_usd: 0,
      estimated_usd: 0,
      input_tokens: 0,
      output_tokens: 0,
      cache_read_tokens: 0,
      by_role: [],
      by_task: [],
    });
    mocks.getFactoryInsights.mockResolvedValue({
      factory_id: "f1",
      by_run: [],
      lead_without_run: { turns: 0, cost: 0, estimated_cost: 0, unpriced_turns: 0, tokens: 0 },
      spend_by_hour: [],
      timeline: [],
    });
    mocks.getFactory.mockResolvedValue(makeFactory("f1"));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.openUrl.mockResolvedValue(undefined);
    useAppStore.setState({
      selectedWorkspaceId: null,
      selectedSessionIdByWorkspaceId: {},
      sessionsByWorkspace: {},
      factories: [makeFactory("f1")],
      tasksByFactory: { f1: [makeTask("t1", "f1", { title: "Saved payment methods", workspace_id: "ws-t1" })] },
      statusByFactory: {},
      insightsByFactory: {},
      usageByFactory: {},
      statusErrors: {},
      factoryErrors: {},
      factoryViewTab: {},
      toolActivities: {},
      agentBackends: [],
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  describe("states", () => {
    it("an empty factory: free slots, quiet empty lines, no invented numbers", async () => {
      await render(makeOverview());
      expect(text()).toContain("On track.");
      expect(panel("Working now").textContent).toContain("0 of 3");
      expect(container.querySelectorAll("li[data-slot]")).toHaveLength(3);
      expect(lane(1).textContent).toContain("Free");
      expect(panel("Needs you").textContent).toContain("Nothing is waiting on you.");
      expect(panel("Up next").textContent).toContain("Nothing is queued.");
      expect(panel("Finished").textContent).toContain("Nothing has finished yet.");
      const tiles = text();
      expect(tiles).toContain("0 / 3");
      expect(tiles).toContain("3 slots free");
      expect(tiles).toContain("Nothing waits on you");
      // No pace, projection or series is made up.
      expect(tiles).not.toContain("On pace");
      expect(container.querySelector("svg[role=img]")).toBeNull();
    });

    it("a draft that never started is not working and not stalled", async () => {
      await render(makeOverview({ never_started: true, status: "paused", health: makeHealth("never_started") }));
      expect(text()).toContain("Not started yet.");
      expect(text()).toContain("Not started yet");
      expect(text()).not.toContain("Looks stalled");
    });

    it("shows a multi-line command as one clamped line with the full text in its title", async () => {
      const command = "cat > /tmp/x <<'EOF'\n  line one\n\n  line two\nEOF";
      useAppStore.setState({
        toolActivities: {
          "session-r1": [
            { toolUseId: "t", toolName: "Bash", inputJson: "", resultText: "", collapsed: false, summary: command },
          ],
        },
      });
      await render(
        makeOverview({
          workers_busy: 1,
          lanes_busy: 1,
          lanes: makeLanes(3, [makeLaneRun("r1", { task_title: "Heredoc" })]),
          health: makeHealth("on_track"),
        }),
      );
      const el = lane(1).querySelector<HTMLElement>("[title^='Bash']")!;
      expect(el.textContent).toBe("Bash cat > /tmp/x <<'EOF' line one line two EOF");
      expect(el.title).toBe(el.textContent);
      expect(el.className).toMatch(/laneActionLine/);
    });

    it("a task title in each panel opens that task's drawer on the Board", async () => {
      await render(
        makeOverview({
          workers_busy: 1,
          lanes_busy: 1,
          lanes: makeLanes(3, [makeLaneRun("r1", { task_title: "Lane task", task_id: "t-lane" })]),
          up_next: [makeNext("t-next", { kind: "slot" })],
          finished: [makeFinished("t-fin")],
          needs_you: [makeNeed({ task_id: "t-need", summary: "Add the secret to CI" })],
          health: makeHealth("on_track"),
        }),
      );
      for (const id of ["t-lane", "t-next", "t-fin", "t-need"]) {
        useAppStore.setState({ requestedTaskByFactory: {}, factoryViewTab: {} });
        await click(container.querySelector(`button[data-open-task="${id}"]`));
        expect(useAppStore.getState().requestedTaskByFactory.f1).toBe(id);
        expect(useAppStore.getState().factoryViewTab.f1).toBe("board");
      }
    });

    it("working: a lane per run with role, agent, last action, meter, cost and elapsed time", async () => {
      useAppStore.setState({
        agentBackends: [{ id: "claude", label: "Claude Code" } as never],
        toolActivities: {
          "session-r1": [
            { toolUseId: "t", toolName: "Edit", inputJson: "", resultText: "", collapsed: false, summary: "src/checkout/AddressField.tsx" },
          ],
        },
      });
      const run = makeLaneRun("r1", {
        task_title: "Address autocomplete",
        backend_id: "claude",
        model: "sonnet",
        age_seconds: 18 * 60,
        acceptance: { met: 3, total: 5, indices: [] },
        cost_usd: 1.84,
      });
      await render(
        makeOverview({
          workers_busy: 1,
          lanes_busy: 1,
          capacity_left: 2,
          lanes: makeLanes(3, [run]),
          health: makeHealth("on_track"),
        }),
      );
      const l = lane(1).textContent!;
      expect(l).toContain("Address autocomplete");
      expect(l).toContain("Implement");
      expect(l).toContain("Claude Code · sonnet");
      expect(l).toContain("Edit src/checkout/AddressField.tsx");
      expect(l).toContain("18 min");
      expect(l).toContain("3/5");
      expect(l).toContain("$1.84");
      expect(lane(1).querySelector("[role=meter]")?.getAttribute("aria-valuenow")).toBe("3");
      expect(lane(2).textContent).toContain("Free");
      expect(panel("Working now").textContent).toContain("1 of 3");
    });

    it("a lane with no acceptance bullets and no priced turn shows no meter and no cost", async () => {
      await render(makeOverview({ workers_busy: 1, lanes: makeLanes(3, [makeLaneRun("r1")]) }));
      expect(lane(1).querySelector("[role=meter]")).toBeNull();
      expect(lane(1).textContent).not.toContain("$");
    });

    it("full: counts workers against max_workers, not lanes, and says since when with the queue", async () => {
      const runs = [makeLaneRun("a"), makeLaneRun("b"), makeLaneRun("c"), makeLaneRun("rev", { role_label: "Review", review_round: 2, role_kind: "review" })];
      await render(
        makeOverview({
          workers_busy: 3,
          lanes_busy: 4,
          max_workers: 3,
          capacity_left: 0,
          full_since: "2026-12-07T14:40:00Z",
          lanes: makeLanes(3, runs),
          up_next: [makeNext("n1", { kind: "slot" }, { title: "Cart badge count" })],
          health: makeHealth("capacity", { queued: 1 }),
        }),
      );
      expect(panel("Working now").textContent).toContain("3 of 3");
      expect(panel("Working now").textContent).not.toContain("4 of 3");
      expect(text()).toContain("3 / 3");
      expect(text()).toContain("Workers are full.");
      expect(text()).toContain("All workers busy, 1 task queued");
      expect(text()).toMatch(/Full since .+ · 1 task queued for a slot/);
      expect(lane(4).textContent).toContain("Review · round 2");
      expect(panel("Working now").textContent).toContain("Cart badge count is queued for the next free slot.");
    });

    it("stalled, run silent: the amber line with silence and timeout, and its actions in order", async () => {
      const stall = makeStall("run_silent", { actions: ["nudge", "open_session", "stop"] }, { run_id: "r2", silent_seconds: 14 * 60, deadline_in_seconds: 18 * 60 });
      await render(
        makeOverview({
          workers_busy: 1,
          lanes: makeLanes(3, [makeLaneRun("r2", { stall })]),
          health: makeHealth("stalled", { count: 1, cause: "run_silent", longest_seconds: 14 * 60 }),
        }),
      );
      expect(lane(1).textContent).toContain("Looks stalled: no output for 14 min, timeout in 18 min.");
      expect(buttons(lane(1)).map((b) => b.textContent)).toEqual(["Nudge", "Open session", "Stop"]);
      expect(text()).toContain("Something looks stuck.");
      expect(text()).toContain("Stalled: no worker progress for 14 min");
    });

    it("stalled, no run: a Not running group with why and Resume", async () => {
      const stall = makeStall("no_run", { actions: ["resume", "reassign", "restart"], seconds: 600 }, { last_run_end: "failed", resume_run_id: "old-run" });
      const snapshot = makeSnapshot({ in_flight: [makeSummary("t1", { title: "Saved payment methods", stall })] });
      await render(
        makeOverview({ health: makeHealth("stalled", { count: 1, cause: "no_run", longest_seconds: 600 }) }),
        snapshot,
      );
      const group = [...container.querySelectorAll("li[data-task-id=t1]")][0] as HTMLElement;
      expect(panel("Working now").textContent).toContain("Not running");
      expect(group.textContent).toContain("Saved payment methods");
      expect(group.textContent).toContain("Not running for 10 min: the last run failed.");
      expect(buttons(group).map((b) => b.textContent)).toEqual(["Resume"]);
      // Reassign and restart have no command yet: said, not offered as buttons.
      expect(group.textContent).toContain("Suggested: reassign the task");
      expect(group.textContent).toContain("Suggested: restart the task");
      expect(text()).toContain("Stalled: nothing running for 10 min");
    });

    it("stalled, waiting on a lease and on you: the pulse says which", async () => {
      await render(makeOverview({ health: makeHealth("stalled", { count: 1, cause: "waiting_on_lease", longest_seconds: 900 }) }));
      expect(text()).toContain("Stalled: waiting on a lock for 15 min");
      await act(async () => root.unmount());
      root = createRoot(container);
      resetOverviewCache();
      await render(makeOverview({ health: makeHealth("stalled", { count: 2, lead: true, cause: "waiting_on_owner", longest_seconds: 900 }) }));
      // The lead being silent is named before the cause.
      expect(text()).toContain("Stalled: the lead has been silent for 15 min");
    });

    it("up next says the one reason each task waits on, and finished lists cycle, fixes and cost", async () => {
      await render(
        makeOverview({
          capacity_left: 0,
          up_next: [
            makeNext("a", { kind: "ready", position: 1 }, { title: "Cart badge count" }),
            makeNext("b", { kind: "lease", lease_kind: null, resource: "src/session/store.ts", holder_run_id: null, holder_task_id: null, holder_task_title: "Address autocomplete" }, { title: "Move sessions", risk: "risky" }),
            makeNext("c", { kind: "dependency", tasks: [{ id: "x", title: "Gift card balance check" }] }, { title: "Retry captures" }),
            makeNext("d", { kind: "blocked", reason: "tax-table access" }, { title: "Tax lines" }),
          ],
          finished: [
            makeFinished("w", { title: "Refund reason codes", stage: "awaiting_approval", pending_approval_action_id: 41, pr_number: 126, cycle_seconds: 3 * 3600 + 300, fix_rounds: 2, cost_usd: 5.41 }),
            makeFinished("d1", { title: "Checkout copy pass", pr_number: 121, cycle_seconds: 48 * 60, fix_rounds: 0, cost_usd: 0.88 }),
          ],
        }),
      );
      const next = panel("Up next");
      expect(next.querySelector("[data-task-id=a]")?.textContent).toContain("Ready · starts when a slot frees");
      expect(next.querySelector("[data-task-id=b]")?.textContent).toContain("Waits for src/session/store.ts, held by Address autocomplete");
      expect(next.querySelector("[data-task-id=b] [aria-label=Risky]")).not.toBeNull();
      expect(next.querySelector("[data-task-id=c]")?.textContent).toContain("Waits on Gift card balance check");
      expect(next.querySelector("[data-task-id=d]")?.textContent).toContain("Blocked outside the factory: tax-table access");
      expect(next.querySelector("[data-task-id=d] [data-state=stopped]")).not.toBeNull();
      const fin = panel("Finished");
      expect(fin.querySelector("li")?.getAttribute("data-task-id")).toBe("w");
      expect(fin.querySelector("[data-task-id=w]")?.textContent).toContain("Waiting for you");
      expect(fin.querySelector("[data-task-id=w]")?.textContent).toContain("3 h 5 min");
      expect(fin.querySelector("[data-task-id=w]")?.textContent).toContain("2 fixes");
      expect(fin.querySelector("[data-task-id=w]")?.textContent).toContain("$5.41");
      expect(fin.querySelector("[data-task-id=d1]")?.textContent).toContain("0 fixes");
      expect(fin.textContent).toContain("1 merged · 1 waiting");
    });

    it("finished: once you approve, the task waits on the lead, not on you", async () => {
      await render(
        makeOverview({
          delivery_mode: "integration_branch",
          integration_branch: "feat/release",
          finished: [
            // Approved: no open ask, no change request, stage not yet moved.
            makeFinished("ok", { title: "Approved", stage: "awaiting_approval" }),
            makeFinished("ch", { title: "Changes", stage: "awaiting_approval", changes_requested: true }),
            makeFinished("ot", {
              title: "Other",
              stage: "awaiting_approval",
              changes_requested: true,
              changes_requested_by_someone_else: true,
            }),
            makeFinished("d1", { title: "Done 1" }),
          ],
        }),
      );
      const fin = panel("Finished");
      const ok = fin.querySelector("[data-task-id=ok]")!;
      expect(ok.textContent).toContain("With the lead");
      expect(ok.textContent).not.toContain("Waiting for you");
      expect(ok.getAttribute("data-awaiting")).toBeNull();
      expect(ok.querySelector("[data-state=needs-you]")).toBeNull();
      expect(fin.querySelector("[data-task-id=ch]")?.textContent).toContain("Your changes in progress");
      expect(fin.querySelector("[data-task-id=ot]")?.textContent).toContain("Someone else's changes in progress");
      expect(fin.textContent).toContain("1 landed");
      expect(fin.textContent).not.toContain("waiting");
    });

    it("uses landed count in integration_branch mode for finished items", async () => {
      await render(
        makeOverview({
          delivery_mode: "integration_branch",
          integration_branch: "feat/release",
          finished: [
            makeFinished("w", { title: "Wait", stage: "awaiting_approval", pending_approval_action_id: 42 }),
            makeFinished("d1", { title: "Done 1" }),
            makeFinished("d2", { title: "Done 2" }),
          ],
        }),
      );
      const fin = panel("Finished");
      expect(fin.textContent).toContain("2 landed · 1 waiting");
      expect(fin.textContent).not.toContain("merged");
    });

    it("budget reached: says so, keeps the hold note, and does not count the budget action as waiting on you", async () => {
      const snapshot = makeSnapshot({}, { budget_wakes_held: true });
      snapshot.spend = { ...snapshot.spend, spent_usd: 61, budget_usd: 60 };
      await render(
        makeOverview({
          health: makeHealth("budget", { spent_usd: 61, budget_usd: 60, held: true }),
          needs_you: [makeNeed({ event_id: 9, summary: "Budget reached", budget_reached: true })],
          spend: { spent_usd: 61, budget_usd: 60, projected_usd: null, over_budget: true },
        }),
        snapshot,
      );
      expect(text()).toContain("Budget reached.");
      expect(text()).toContain("Budget reached: $61.00 of $60.00, the lead is on hold");
      expect(container.querySelector('[data-testid="budget-held-owner"]')).not.toBeNull();
      const waiting = [...container.querySelectorAll("div")].find((d) => d.textContent === "Waiting on you")!.parentElement!;
      expect(waiting.textContent).toContain("Nothing waits on you");
      expect(panel("Needs you").textContent).toContain("Budget reached");
    });

    it("waiting on you: the sentence, the numbers and the tile", async () => {
      await render(
        makeOverview({
          workers_busy: 4,
          max_workers: 4,
          capacity_left: 0,
          pace: { done_today: 2, done_per_day: [0, 0, 1, 0, 0, 1, 2], median_to_ready_seconds: 7800, eta_seconds: 6 * 3600 },
          done: 3,
          total: 14,
          health: makeHealth("waiting_on_you", { count: 3, blocks_tasks: 2, oldest_seconds: 7800 }),
          needs_you: [
            makeNeed({ event_id: 1, kind: "approval", task_id: "t1", task_title: "Saved payment methods", waiting_seconds: 7800, unblocks: 1 }),
            makeNeed({ event_id: null, kind: "question", task_id: "t2", task_title: "Order history", summary: "cursor or offset?", waiting_seconds: 2280 }),
            makeNeed({ event_id: 3, waiting_seconds: 3900, unblocks: 1 }),
          ],
        }),
      );
      expect(text()).toContain("Moving, but you are the bottleneck.");
      expect(text()).toContain("Waiting on you: 3 things. 2 tasks are held up. The backlog clears in about 6 h 0 min at this pace.");
      expect(text()).toContain("3 / 14");
      expect(text()).toContain("+2 today · median 2 h 10 min to ready");
      expect(text()).toContain("Oldest 2 h 10 min · blocks 2 tasks");
      expect(container.querySelector("svg[aria-label='Tasks finished per day, last seven days']")).not.toBeNull();
      const needs = panel("Needs you");
      expect(needs.querySelector("h3 + span")?.textContent).toBe("3");
      expect(needs.textContent).toContain("Approve Saved payment methods");
      expect(needs.textContent).toContain("Order history is waiting for your answer");
      expect(needs.textContent).toContain("cursor or offset?");
      expect(needs.textContent).toContain("2 h 10 min");
      expect(needs.textContent).toContain("unblocks 1");
    });

    it("a full factory's sub-line is composed as sentences", async () => {
      await render(
        makeOverview({
          capacity_left: 0,
          health: makeHealth("capacity", { queued: 2 }),
          pace: { done_today: 0, done_per_day: [], median_to_ready_seconds: null, eta_seconds: 3 * 3600 },
        }),
      );
      expect(container.querySelector("[data-health=capacity]")?.textContent).toContain(
        "All workers busy, 2 tasks queued. The backlog clears in about 3 h 0 min at this pace.",
      );
    });

    it("lists what waits outside the factory, with the first reason", async () => {
      await render(
        makeOverview({
          up_next: [
            makeNext("a", { kind: "blocked", reason: "tax-table access" }),
            makeNext("b", { kind: "blocked", reason: "legal sign-off" }),
            makeNext("c", { kind: "slot" }),
          ],
        }),
      );
      expect(container.querySelector("[data-testid=outside-factory]")?.textContent).toBe(
        "2 tasks wait outside the factory. First: tax-table access",
      );
    });

    it("says nothing about the outside when no task is blocked there", async () => {
      await render(makeOverview({ up_next: [makeNext("c", { kind: "slot" })] }));
      expect(container.querySelector("[data-testid=outside-factory]")).toBeNull();
    });

    it("paused and ended", async () => {
      await render(makeOverview({ status: "paused", health: makeHealth("paused", { seconds: 130 * 60 }) }));
      expect(text()).toContain("Paused · 2 h 10 min");
      await act(async () => root.unmount());
      root = createRoot(container);
      resetOverviewCache();
      await render(makeOverview({ status: "completed", health: makeHealth("done") }));
      expect(text()).toContain("This factory has ended.");
    });

    it("spend over the budget is in the warning tone only then", async () => {
      await render(
        makeOverview({ spend: { spent_usd: 28.52, budget_usd: 60, projected_usd: 71, over_budget: true } }),
      );
      expect(text()).toContain("$28.52");
      const line = [...container.querySelectorAll("span")].find((s) => s.textContent === "On pace for about $71.00, over the $60.00 budget")!;
      expect(line).toBeTruthy();
      expect(line.className).toContain("warnText");
    });

    it("shows the error and a retry when the first read fails, and keeps the last read when a later one fails", async () => {
      mocks.getFactoryOverview.mockRejectedValue({ code: "boom", message: "database is locked" });
      mocks.getFactoryStatus.mockResolvedValue(makeSnapshot());
      useAppStore.setState({ statusByFactory: { f1: makeSnapshot() } });
      await act(async () => {
        root.render(<FactoryOverview factoryId="f1" />);
      });
      await flush();
      expect(container.querySelector("[role=alert]")?.textContent).toContain("database is locked");
      mocks.getFactoryOverview.mockResolvedValue(makeOverview({ health: makeHealth("on_track") }));
      await click(button("Retry"));
      expect(text()).toContain("On track.");
      expect(container.querySelector("[role=alert]")).toBeNull();
      mocks.getFactoryOverview.mockRejectedValue({ code: "boom", message: "later failure" });
      await act(async () => {
        useAppStore.setState({ statusByFactory: { f1: makeSnapshot() } });
      });
      await flush();
      expect(text()).toContain("On track.");
      expect(container.querySelector("[role=alert]")?.textContent).toContain("later failure");
    });

    it("re-reads when the status snapshot changes", async () => {
      await render(makeOverview());
      const calls = mocks.getFactoryOverview.mock.calls.length;
      await act(async () => {
        useAppStore.setState({ statusByFactory: { f1: makeSnapshot({}, { status: "active" }) } });
      });
      await flush();
      expect(mocks.getFactoryOverview.mock.calls.length).toBeGreaterThan(calls);
    });
  });

  describe("needs you actions", () => {
    const approval = (over = {}) =>
      makeNeed({
        kind: "approval",
        event_id: 42,
        task_id: "t1",
        task_title: "Saved payment methods",
        pr_number: 125,
        pr_url: "https://example.test/pr/125",
        summary: "",
        ...over,
      });

    it("Approve completes the pending owner action; the label says merge only when it merges", async () => {
      mocks.completeFactoryOwnerAction.mockResolvedValue({});
      await render(makeOverview({ needs_you: [approval({ merge_after_approval: false })] }));
      expect(button("Approve and merge")).toBeNull();
      await click(button("Approve"));
      expect(mocks.completeFactoryOwnerAction).toHaveBeenCalledWith("f1", 42, null);
    });

    it("says Approve and merge when approving merges", async () => {
      mocks.completeFactoryOwnerAction.mockResolvedValue({});
      await render(makeOverview({ needs_you: [approval({ merge_after_approval: true })] }));
      await click(button("Approve and merge"));
      expect(mocks.completeFactoryOwnerAction).toHaveBeenCalledWith("f1", 42, null);
    });

    it("says the merge runs right after approval only when it does", async () => {
      await render(makeOverview({ needs_you: [approval({ merge_after_approval: true })] }));
      expect(panel("Needs you").textContent).toContain("Merge runs right after you approve.");
    });

    it("does not say it when approving does not merge", async () => {
      await render(makeOverview({ needs_you: [approval({ merge_after_approval: false })] }));
      expect(panel("Needs you").textContent).not.toContain("Merge runs");
    });

    it("uses Approve without merge promises on task approvals in integration_branch mode", async () => {
      mocks.completeFactoryOwnerAction.mockResolvedValue({});
      await render(
        makeOverview({
          delivery_mode: "integration_branch",
          integration_branch: "feat/release",
          needs_you: [approval({ merge_after_approval: true })],
        }),
      );
      expect(button("Approve and merge")).toBeNull();
      expect(panel("Needs you").textContent).not.toContain("Merge runs");
      await click(button("Approve"));
      expect(mocks.completeFactoryOwnerAction).toHaveBeenCalledWith("f1", 42, null);
    });

    it("a double click on Approve sends one command", async () => {
      let release: () => void = () => {};
      mocks.completeFactoryOwnerAction.mockReturnValue(new Promise<void>((r) => (release = r)));
      await render(makeOverview({ needs_you: [approval()] }));
      const approve = button("Approve")!;
      await act(async () => {
        approve.click();
        approve.click();
      });
      expect(mocks.completeFactoryOwnerAction).toHaveBeenCalledTimes(1);
      await act(async () => release());
    });

    it("shows the reviewers when the round has them", async () => {
      await render(
        makeOverview({
          needs_you: [
            approval({
              review: { reviewers: 2, reported: 2, approve: 2, changes_requested: 0, reading: 0, failed: 0, blocking: 0, verdict: "approve" },
            }),
          ],
        }),
      );
      expect(text()).toContain("Reviewed by 2 agents, no blocking findings.");
    });

    it("counts the blockers the review loop counts, not every finding", async () => {
      await render(
        makeOverview({
          needs_you: [
            approval({
              review: {
                reviewers: 3,
                reported: 3,
                approve: 2,
                changes_requested: 1,
                reading: 0,
                failed: 0,
                blocking: 1,
                open_blocking: 0,
                verdict: "changes_requested",
              },
            }),
          ],
        }),
      );
      expect(text()).toContain("Reviewed by 3 agents, no blocking findings.");
    });

    it("an old payload without open_blocking reads the raw blocking count", async () => {
      await render(
        makeOverview({
          needs_you: [
            approval({
              review: { reviewers: 3, reported: 3, approve: 2, changes_requested: 1, reading: 0, failed: 0, blocking: 1, verdict: "changes_requested" },
            }),
          ],
        }),
      );
      expect(text()).toContain("Reviewed by 3 agents, 1 blocking.");
    });

    it("shows the refusal message when a command is refused", async () => {
      mocks.completeFactoryOwnerAction.mockRejectedValue({ code: "not_found", message: "That action is already closed." });
      await render(makeOverview({ needs_you: [approval()] }));
      await click(button("Approve"));
      expect(container.querySelector("[role=alert]")?.textContent).toBe("That action is already closed.");
    });

    it("Request changes asks for a note and sends it for the task", async () => {
      mocks.requestFactoryTaskChanges.mockResolvedValue({});
      await render(makeOverview({ needs_you: [approval()] }));
      await click(button("Request changes"));
      const note = container.querySelector("textarea")!;
      expect(button("Send request")!.disabled).toBe(true);
      await type(note, "Use the shared client");
      await click(button("Send request"));
      expect(mocks.requestFactoryTaskChanges).toHaveBeenCalledWith("f1", "t1", "Use the shared client");
      expect(mocks.completeFactoryOwnerAction).not.toHaveBeenCalled();
    });

    it("Open PR opens the pull request", async () => {
      await render(makeOverview({ needs_you: [approval()] }));
      await click(button("Open PR"));
      expect(mocks.openUrl).toHaveBeenCalledWith("https://example.test/pr/125");
    });

    it("a question opens the worker's session", async () => {
      useAppStore.setState({
        sessionsByWorkspace: { "ws-q": [{ id: "sess-q" } as never] },
      });
      await render(
        makeOverview({
          needs_you: [makeNeed({ kind: "question", event_id: null, run_id: "rq", chat_session_id: "sess-q", task_id: "t1", task_title: "Order history", summary: "cursor?" })],
        }),
        makeSnapshot({}, { active_runs: [makeRunSummary("rq", "t1", { workspace_id: "ws-q", chat_session_id: "sess-q", status: "needs_attention" })] }),
      );
      await click(button("Open session", panel("Needs you")));
      expect(useAppStore.getState().selectedWorkspaceId).toBe("ws-q");
      expect(useAppStore.getState().selectedSessionIdByWorkspaceId["ws-q"]).toBe("sess-q");
    });

    it("Mark done completes the owner action, with or without a note", async () => {
      mocks.completeFactoryOwnerAction.mockResolvedValue({});
      await render(makeOverview({ needs_you: [makeNeed({ event_id: 11, summary: "Add the STRIPE_TEST_KEY secret to CI" })] }));
      expect(panel("Needs you").textContent).toContain("Add the STRIPE_TEST_KEY secret to CI");
      await click(button("Mark done"));
      expect(mocks.completeFactoryOwnerAction).toHaveBeenCalledWith("f1", 11, null);

      mocks.completeFactoryOwnerAction.mockClear();
      await click(button("Add a note"));
      await type(container.querySelector("textarea")!, "added today");
      await click(button("Mark done with note"));
      expect(mocks.completeFactoryOwnerAction).toHaveBeenCalledWith("f1", 11, "added today");
    });

    it("a loop ask shows its card and neither Mark done nor Add a note; another action on the task keeps both", async () => {
      mocks.getFactoryTaskReviewRounds.mockResolvedValue([waitingRound()]);
      await render(
        makeOverview({
          needs_you: [
            makeNeed({ task_id: "t1", event_id: 41, summary: "Review loop question" }),
            makeNeed({ task_id: "t1", event_id: 42, summary: "Add the secret" }),
          ],
        }),
      );
      const rows = [...container.querySelectorAll<HTMLElement>("li[data-need-kind]")];
      const ask = rows.find((r) => r.textContent?.includes("Review loop question"))!;
      const other = rows.find((r) => r.textContent?.includes("Add the secret"))!;
      expect(ask.querySelector("[data-review-loop-ask]")).not.toBeNull();
      expect(button("Mark done", ask)).toBeNull();
      expect(button("Add a note", ask)).toBeNull();
      expect(button("Mark done", other)).not.toBeNull();
      expect(button("Add a note", other)).not.toBeNull();
    });

    it("an unknown kind shows its summary and Open task, which goes to the board", async () => {
      await render(makeOverview({ needs_you: [{ ...makeNeed({ task_id: "t1", summary: "Review loop: pick a reviewer" }), kind: "review_loop_ask" as never }] }));
      expect(panel("Needs you").textContent).toContain("Review loop: pick a reviewer");
      await click(button("Open task"));
      expect(useAppStore.getState().factoryViewTab["f1"]).toBe("board");
    });

    it("clicking a truncated owner action or Read full opens the full body modal and resolves it in place", async () => {
      mocks.completeFactoryOwnerAction.mockResolvedValue({});
      const fullBody =
        "Add the new variables to apps/ssk-web/.env.example. Agents are blocked from reading that file.\n" +
        "Names: NATS_URL, NATS_NKEY_SEED, NATS_SUBJECT, NATS_TIMEOUT_MS";
      await render(
        makeOverview({
          needs_you: [
            makeNeed({
              event_id: 21,
              summary: "Add the new variables to apps/ssk-web/.env.example. Agents are blocked from…",
              body: fullBody,
              waiting_seconds: 37,
              unblocks: 2,
            }),
          ],
        }),
      );

      const needs = panel("Needs you");
      expect(button("Read full", needs)).not.toBeNull();
      expect(document.body.querySelector('[role="dialog"]')).toBeNull();

      // Clicking the action heading itself opens the detail modal.
      await click(needs.querySelector<HTMLButtonElement>("[data-open-need-detail]"));
      const dialog = document.body.querySelector<HTMLElement>('[role="dialog"]')!;
      expect(dialog).not.toBeNull();
      expect(dialog.querySelector('[data-testid="need-detail-body"]')?.textContent).toBe(fullBody);
      expect(dialog.textContent).toContain("Waiting 37 s");
      expect(dialog.textContent).toContain("unblocks 2");

      // Closing via Close button works; Read full re-opens it.
      await click(button("Close", dialog));
      expect(document.body.querySelector('[role="dialog"]')).toBeNull();

      await click(button("Read full", needs));
      const reopened = document.body.querySelector<HTMLElement>('[role="dialog"]')!;
      expect(reopened).not.toBeNull();
      await click(button("Add a note", reopened));
      await type(reopened.querySelector("textarea")!, "Added all four vars");
      await click(button("Mark done with note", reopened));
      expect(mocks.completeFactoryOwnerAction).toHaveBeenCalledWith("f1", 21, "Added all four vars");
      expect(document.body.querySelector('[role="dialog"]')).toBeNull();
    });

    it("short actions omit Read full but still open the modal on click and navigate to linked tasks", async () => {
      await render(
        makeOverview({
          needs_you: [
            makeNeed({
              event_id: 22,
              task_id: "t-env",
              task_title: "Configure NATS",
              summary: "Rotate the staging seed",
              body: "Rotate the staging seed",
            }),
          ],
        }),
      );

      const needs = panel("Needs you");
      expect(button("Read full", needs)).toBeNull();
      await click(needs.querySelector<HTMLButtonElement>("[data-open-need-detail]"));
      const dialog = document.body.querySelector<HTMLElement>('[role="dialog"]')!;
      expect(dialog.querySelector('[data-testid="need-detail-body"]')?.textContent).toBe("Rotate the staging seed");

      await click(button("For Configure NATS", dialog));
      expect(document.body.querySelector('[role="dialog"]')).toBeNull();
      expect(useAppStore.getState().requestedTaskByFactory.f1).toBe("t-env");
      expect(useAppStore.getState().factoryViewTab.f1).toBe("board");
    });

    it("clicking a truncated question opens the full text modal and Open session opens the worker session", async () => {
      useAppStore.setState({
        sessionsByWorkspace: { "ws-q2": [{ id: "sess-q2" } as never] },
      });
      const fullQuestion = "Which pagination cursor should this endpoint return?\nOption A: opaque base64\nOption B: timestamp+id";
      await render(
        makeOverview({
          needs_you: [
            makeNeed({
              kind: "question",
              event_id: null,
              run_id: "rq2",
              chat_session_id: "sess-q2",
              task_id: "t2",
              task_title: "Order history",
              summary: "Which pagination cursor should this endpoint return?",
              body: fullQuestion,
            }),
          ],
        }),
        makeSnapshot({}, { active_runs: [makeRunSummary("rq2", "t2", { workspace_id: "ws-q2", chat_session_id: "sess-q2", status: "needs_attention" })] }),
      );

      const needs = panel("Needs you");
      expect(button("Read full", needs)).not.toBeNull();
      await click(needs.querySelector<HTMLButtonElement>("[data-open-need-detail]"));
      const dialog = document.body.querySelector<HTMLElement>('[role="dialog"]')!;
      expect(dialog.querySelector('[data-testid="need-detail-body"]')?.textContent).toBe(fullQuestion);

      await click(button("Open session", dialog));
      expect(document.body.querySelector('[role="dialog"]')).toBeNull();
      expect(useAppStore.getState().selectedWorkspaceId).toBe("ws-q2");
      expect(useAppStore.getState().selectedSessionIdByWorkspaceId["ws-q2"]).toBe("sess-q2");
    });
  });

  describe("stall actions", () => {
    const silent = (actions: StallAction[]) =>
      makeStall("run_silent", { actions }, { run_id: "run-77", silent_seconds: 840, deadline_in_seconds: 1080, workspace_id: "ws-77", session_id: "sess-77" });
    const withStall = (actions: StallAction[]) =>
      makeOverview({ workers_busy: 1, lanes: makeLanes(3, [makeLaneRun("run-77", { stall: silent(actions) })]) });

    it("Nudge nudges that run", async () => {
      mocks.nudgeFactoryRun.mockResolvedValue({ run_id: "run-77", sent: true });
      await render(withStall(["nudge", "open_session", "stop"]));
      await click(button("Nudge", lane(1)));
      expect(mocks.nudgeFactoryRun).toHaveBeenCalledWith("run-77");
      expect(lane(1).textContent).not.toContain("already nudged");
    });

    it("says when the silence was already nudged", async () => {
      mocks.nudgeFactoryRun.mockResolvedValue({ run_id: "run-77", sent: false });
      await render(withStall(["nudge", "stop"]));
      await click(button("Nudge", lane(1)));
      expect(lane(1).textContent).toContain("This silence was already nudged.");
    });

    it("shows the typed refusal when a nudge is refused", async () => {
      mocks.nudgeFactoryRun.mockRejectedValue({ code: "run_not_steerable", message: "This run's session cannot take a steered message." });
      await render(withStall(["nudge", "stop"]));
      await click(button("Nudge", lane(1)));
      expect(lane(1).querySelector("[role=alert]")?.textContent).toBe("This run's session cannot take a steered message.");
    });

    it("a double click on Nudge sends one command", async () => {
      let release: (v: { run_id: string; sent: boolean }) => void = () => {};
      mocks.nudgeFactoryRun.mockReturnValue(new Promise((r) => (release = r)));
      await render(withStall(["nudge", "stop"]));
      const nudge = button("Nudge", lane(1))!;
      await act(async () => {
        nudge.click();
        nudge.click();
      });
      expect(mocks.nudgeFactoryRun).toHaveBeenCalledTimes(1);
      await act(async () => release({ run_id: "run-77", sent: true }));
    });

    it("keeps the buttons out of the status line", async () => {
      await render(withStall(["nudge", "open_session", "stop"]));
      const status = lane(1).querySelector("[role=status]")!;
      expect(status.textContent).toContain("Looks stalled");
      expect(status.querySelector("button")).toBeNull();
      expect(buttons(lane(1))).toHaveLength(3);
    });

    it("offers no Nudge when the stall does not list it", async () => {
      await render(withStall(["open_session", "stop"]));
      expect(button("Nudge", lane(1))).toBeNull();
      expect(buttons(lane(1)).map((b) => b.textContent)).toEqual(["Open session", "Stop"]);
    });

    it("Stop asks first, then stops that run", async () => {
      mocks.stopFactoryRun.mockResolvedValue({ run: {}, newly_settled: true });
      await render(withStall(["nudge", "open_session", "stop"]));
      await click(button("Stop", lane(1)));
      expect(mocks.stopFactoryRun).not.toHaveBeenCalled();
      expect(lane(1).textContent).toContain("Stop this run?");
      await click(button("Cancel", lane(1)));
      expect(mocks.stopFactoryRun).not.toHaveBeenCalled();
      await click(button("Stop", lane(1)));
      await click(button("Stop run", lane(1)));
      expect(mocks.stopFactoryRun).toHaveBeenCalledWith("run-77");
    });

    it("shows the refusal when a stop is refused", async () => {
      mocks.stopFactoryRun.mockRejectedValue({ code: "illegal_run_status", message: "The run has already ended." });
      await render(withStall(["stop"]));
      await click(button("Stop", lane(1)));
      await click(button("Stop run", lane(1)));
      expect(lane(1).querySelector("[role=alert]")?.textContent).toBe("The run has already ended.");
    });

    it("Open session selects the run's workspace and session", async () => {
      await render(withStall(["open_session"]));
      await click(button("Open session", lane(1)));
      expect(useAppStore.getState().selectedWorkspaceId).toBe("ws-77");
      expect(useAppStore.getState().selectedSessionIdByWorkspaceId["ws-77"]).toBe("sess-77");
    });

    it("Resume resumes the run the stall names", async () => {
      mocks.resumeFactoryRun.mockResolvedValue({});
      const stall = makeStall("no_run", { actions: ["resume"] }, { last_run_end: "failed", resume_run_id: "old-run" });
      await render(makeOverview(), makeSnapshot({ in_flight: [makeSummary("t1", { stall })] }));
      await click(button("Resume", container.querySelector("li[data-task-id=t1]")!));
      expect(mocks.resumeFactoryRun).toHaveBeenCalledWith("old-run");
    });
  });

  describe("lead", () => {
    const leadOverview = () =>
      makeOverview({
        lead: { state: "waiting_for_run", run_id: "lead-run", backend_id: "claude", model: "opus", chat_session_id: "lead-sess", stall: null },
      });
    const snapshot = () =>
      makeSnapshot(
        {},
        {
          recent_decisions: [
            { event_id: 1, seq: 14, task_id: null, summary: "Sent Gift card to Codex", created_at: "2026-12-07T10:00:00Z" },
            { event_id: 2, seq: 13, task_id: null, summary: "Held Move sessions", created_at: "2026-12-07T09:00:00Z" },
          ],
        },
      );

    it("says Idle when no lane is busy and nothing is queued", async () => {
      await render(leadOverview(), snapshot());
      expect(panel("Lead").textContent).toContain("Idle");
      expect(panel("Lead").textContent).not.toContain("Waiting for a run to settle");
    });

    it("shows the state, the model and the last decisions", async () => {
      useAppStore.setState({ agentBackends: [{ id: "claude", label: "Claude Code" } as never] });
      const busy = makeLaneRun("r9", { task_title: "Busy one" });
      await render({ ...leadOverview(), workers_busy: 1, lanes_busy: 1, lanes: makeLanes(3, [busy]) }, snapshot());
      const lead = panel("Lead").textContent!;
      expect(lead).toContain("Waiting for a run to settle");
      expect(lead).toContain("Claude Code · opus");
      expect(lead).toContain("D-14");
      expect(lead).toContain("Sent Gift card to Codex");
      expect(lead).toContain("D-13");
    });

    it("renders all full overview decisions newest first with untruncated text and reason in a scrollable list", async () => {
      const longText = `Owner confirmed both: ${"details ".repeat(35).trim()}\nSecond line stays intact.`;
      const decisions = [6, 5, 4, 3, 2, 1].map((seq) =>
        makeDecision(seq, {
          text: seq === 6 ? longText : `Decision body ${seq}`,
          reason: seq === 6 ? "Avoids single-model blind spots." : null,
          created_at: `2026-12-07T0${seq}:00:00Z`,
        }),
      );
      await render({ ...leadOverview(), decisions }, snapshot());
      const lead = panel("Lead");
      const list = lead.querySelector<HTMLUListElement>("ul[aria-label='Lead decisions']");
      expect(list).not.toBeNull();
      expect(list!.tabIndex).toBe(0);
      const rows = [...list!.querySelectorAll("li")];
      // Not capped at 4: every decision is rendered so the user can scroll through all of them.
      expect(rows.map((r) => r.getAttribute("data-decision-seq"))).toEqual(["6", "5", "4", "3", "2", "1"]);
      expect(rows[0].textContent).toContain(longText);
      expect(rows[0].textContent).toContain("Reason: Avoids single-model blind spots.");
      expect(rows[5].textContent).toContain("D-1");
      expect(rows[5].textContent).toContain("Decision body 1");
    });

    it("sends what you type to the lead's session and clears the box", async () => {
      mocks.dispatchChatMessage.mockResolvedValue({ workspaceId: "w", messageId: "m" });
      await render(leadOverview(), snapshot());
      const input = panel("Lead").querySelector("input")!;
      await type(input, "Prefer cursor pagination");
      await submit(input.closest("form")!);
      expect(mocks.dispatchChatMessage).toHaveBeenCalledWith({ sessionId: "lead-sess", content: "Prefer cursor pagination" });
      expect(input.value).toBe("");
    });

    it("does not send an empty message", async () => {
      await render(leadOverview(), snapshot());
      const input = panel("Lead").querySelector("input")!;
      await type(input, "   ");
      await submit(input.closest("form")!);
      expect(mocks.dispatchChatMessage).not.toHaveBeenCalled();
    });

    it("shows why a send failed and keeps the text", async () => {
      mocks.dispatchChatMessage.mockRejectedValue(new Error("Chat session lead-sess is not attached to a workspace"));
      await render(leadOverview(), snapshot());
      const input = panel("Lead").querySelector("input")!;
      await type(input, "hello");
      await submit(input.closest("form")!);
      expect(panel("Lead").querySelector("[role=alert]")?.textContent).toContain("not attached to a workspace");
      expect(input.value).toBe("hello");
    });

    it("says a held lead wakes on a message", async () => {
      await render(
        makeOverview({ lead: { state: "held", run_id: null, backend_id: null, model: null, chat_session_id: "lead-sess", stall: null } }),
        makeSnapshot({}, { lead_wakes_held: true }),
      );
      expect(panel("Lead").textContent).toContain("Stopped by you, wakes held");
      expect(panel("Lead").textContent).toContain("Sending a message wakes it.");
    });

    it("a silent lead shows its stall and Nudge for the lead's run", async () => {
      mocks.nudgeFactoryRun.mockResolvedValue({ run_id: "lead-run", sent: true });
      const stall = makeStall("run_silent", { actions: ["nudge", "open_session"] }, { silent_seconds: 900 });
      await render(
        makeOverview({ lead: { state: "silent", run_id: "lead-run", backend_id: null, model: null, chat_session_id: "lead-sess", stall } }),
        makeSnapshot({}, { lead_stall: stall }),
      );
      expect(panel("Lead").textContent).toContain("The lead looks stalled.");
      await click(button("Nudge", panel("Lead")));
      expect(mocks.nudgeFactoryRun).toHaveBeenCalledWith("lead-run");
    });
  });
});
