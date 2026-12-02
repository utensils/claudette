// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  listFactoryTaskEvents: vi.fn(),
  openUrl: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}${JSON.stringify(opts)}` : key),
    i18n: { language: "en" },
  }),
}));
vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../stores/useAppStore";
import type { FactoryEvent, FactoryRun, ReviewerReport, WorkerReport } from "../../types/factory";
import { TaskDrawer } from "./TaskDrawer";
import { makeRun, makeSnapshot, makeTask } from "./testFixtures";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLElement;

async function flush() {
  await act(async () => {
    await Promise.resolve();
  });
}

function event(id: number, over: Partial<FactoryEvent>): FactoryEvent {
  return {
    id,
    factory_id: "f1",
    task_id: "t",
    run_id: null,
    kind: "note",
    seq: null,
    body: "",
    data: null,
    created_at: "2026-11-25T02:00:00Z",
    ...over,
  };
}

const decision = (id: number, seq: number, body: string) => event(id, { kind: "decision", seq, body });

async function open(runs: FactoryRun[], events: FactoryEvent[] = []) {
  useAppStore.setState({
    runsByFactory: { f1: runs },
    tasksByFactory: { f1: [makeTask("t", "f1", { stage: "in_review" })] },
    statusByFactory: { f1: makeSnapshot() },
    agentBackends: [],
  });
  mocks.listFactoryTaskEvents.mockResolvedValue(events);
  await act(async () => {
    root.render(<TaskDrawer factoryId="f1" task={makeTask("t", "f1", { stage: "in_review" })} onClose={() => {}} />);
  });
  await flush();
}

const q = <T extends HTMLElement = HTMLElement>(selector: string, scope: ParentNode = container) => {
  const el = scope.querySelector<T>(selector);
  if (!el) throw new Error(`nothing matches ${selector}`);
  return el;
};
const section = (name: string) => q(`section[aria-label="${name}"]`);

const workerReport: WorkerReport = {
  status: "completed",
  prUrl: null,
  branch: "factory/t",
  checks: [
    { command: "make test", passed: true, summary: "312 passed" },
    { command: "make lint", passed: false, summary: "2 warnings" },
  ],
  decisions: ["Kept the old column"],
  unverified: ["Windows"],
  summary: "Implemented it",
};

const memberReport: ReviewerReport = {
  verdict: "changes_requested",
  summary: "One problem",
  blocking: [{ path: "src/a.rs", line: 12, scenario: "An empty list panics", fix: "Return early", priority: "P1", category: "correctness" }],
  nits: ["Rename x"],
  risksChecked: [{ risk: "Migrations", status: "none" }],
};

const mergedReport: ReviewerReport = {
  verdict: "changes_requested",
  summary: "2 of 3 reviewers reported",
  blocking: [
    {
      path: "src/a.rs",
      line: 12,
      scenario: "An empty list panics",
      fix: "Return early",
      priority: "P0",
      category: "regression",
      raisedBy: ["codex/gpt-x", "anthropic/opus"],
      sources: ["codex/gpt-x-1", "anthropic/opus-1"],
    },
  ],
  nits: [],
  risksChecked: [],
  dropped: [{ source: "anthropic/opus-2", reason: "No concrete failure" }],
};

const review = (id: string, over: Partial<FactoryRun> = {}) =>
  makeRun(id, "t", { role: "review", role_kind: "review", created_at: "2026-11-25T02:00:01Z", ...over });

describe("TaskDrawer", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  describe("a run's report", () => {
    it("shows a worker's checks with their results, what it did not verify and its decisions, collapsed until opened", async () => {
      await open([makeRun("w", "t", { report: workerReport })]);
      const details = q<HTMLDetailsElement>('[data-run="w"] details[data-report="worker"]');
      expect(details.open).toBe(false);
      // The summary line stays outside the collapsed part.
      expect(q('[data-run="w"]').textContent).toContain("Implemented it");
      expect(details.textContent).not.toContain("Implemented it");
      expect(q("summary", details).textContent).toBe('report.details_worker{"checks":2}');

      const text = details.textContent ?? "";
      expect(text).toContain("make test");
      expect(text).toContain("312 passed");
      expect(text).toContain("make lint");
      expect([...details.querySelectorAll("li > div > span")].map((s) => s.textContent)).toEqual([
        "report.check_passed",
        "report.check_failed",
      ]);
      expect(text).toContain('report.unverified{"n":1}');
      expect(text).toContain("Windows");
      expect(text).toContain('report.decisions{"n":1}');
      expect(text).toContain("Kept the old column");
    });

    it("shows a reviewer's blocking findings with priority, category, path:line, scenario and fix, then nits and risks", async () => {
      await open([review("r", { report: memberReport })]);
      const details = q<HTMLDetailsElement>('[data-run="r"] details[data-report="review"]');
      expect(details.open).toBe(false);
      expect(q("summary", details).textContent).toBe('report.details_review{"blocking":1,"nits":1}');
      const finding = q('[data-finding="src/a.rs:12"]', details);
      expect(finding.textContent).toContain("P1");
      expect(finding.textContent).toContain('report.priority{"priority":"P1"}');
      expect(finding.textContent).toContain("correctness");
      expect(q("code", finding).textContent).toBe("src/a.rs:12");
      expect(finding.textContent).toContain("report.scenario An empty list panics");
      expect(finding.textContent).toContain("report.fix Return early");
      // One reviewer's own report says nothing about who else raised it.
      expect(finding.querySelector("[data-raised-by]")).toBeNull();
      expect(details.textContent).toContain("Rename x");
      expect(details.textContent).toContain("Migrations");
      expect(details.querySelector('[data-report="dropped"]')).toBeNull();
    });

    it("renders a report stored before the new fields existed", async () => {
      const old = { verdict: "changes_requested", summary: "Old", blocking: [{ path: "src/b.rs", line: null, scenario: "s", fix: "f" }], nits: [], risksChecked: [] };
      await open([review("r", { report: old })]);
      const finding = q('[data-run="r"] [data-finding="src/b.rs"]');
      expect(q("code", finding).textContent).toBe("src/b.rs");
      expect(finding.textContent).not.toContain("report.priority");
      expect(finding.textContent).not.toContain("report.raised_by");
    });

    it("has no details for a report that is only a summary, or for a run with no report", async () => {
      await open([
        review("r", { report: { verdict: "approve", summary: "Fine", blocking: [], nits: [], risksChecked: [] } }),
        makeRun("w", "t", { status: "running", report: null, created_at: "2026-11-25T03:00:00Z" }),
      ]);
      expect(section("drawer.history").querySelector("details")).toBeNull();
      expect(section("drawer.history").textContent).toContain("Fine");
    });
  });

  describe("a review round", () => {
    const runs = () => [
      makeRun("w", "t", { created_at: "2026-11-25T01:00:00Z", report: workerReport }),
      review("m1", { backend_id: "codex", model: "gpt-x", report: memberReport }),
      review("m2", {
        backend_id: "anthropic",
        model: "opus",
        report: {
          ...memberReport,
          blocking: [...memberReport.blocking, { path: "src/z.rs", line: 3, scenario: "Might be slow", fix: "Measure" }],
        },
      }),
      review("m3", { backend_id: "agy", model: "gem", status: "failed", error: "the agent stopped" }),
      makeRun("merge", "t", { role: "review", role_kind: "merge_review", created_at: "2026-11-25T03:00:00Z", report: mergedReport }),
    ];
    const notes = () => [
      event(1, { run_id: "g1", data: { event: "review_group", group_id: "g1", members: ["m1", "m2", "m3"] } }),
      event(2, {
        run_id: "g1",
        data: {
          event: "review_group_merging",
          group_id: "g1",
          members: ["m1", "m2", "m3"],
          merge_run_id: "merge",
          tallies: [
            { label: "codex/gpt-x", run_id: "m1", status: "completed", verdict: "changes_requested", blocking: 1 },
            { label: "anthropic/opus", run_id: "m2", status: "completed", verdict: "changes_requested", blocking: 1 },
            { label: "agy/gem", run_id: "m3", status: "failed" },
          ],
          labels: [["codex/gpt-x", "m1"], ["anthropic/opus", "m2"]],
          sources: [
            { id: "codex/gpt-x-1", label: "codex/gpt-x" },
            { id: "anthropic/opus-1", label: "anthropic/opus" },
            { id: "anthropic/opus-2", label: "anthropic/opus" },
          ],
        },
      }),
    ];

    it("is one group: the consolidated result, with the member runs under it", async () => {
      await open(runs(), notes());
      const history = section("drawer.history");
      // The worker's run, then the round: the five runs are two entries.
      expect([...q("ol", history).children].map((li) => li.getAttribute("data-round") ?? li.getAttribute("data-run"))).toEqual(["w", "g1"]);
      // The entry stays a list item; the group is the wrapper inside it.
      expect(q('[data-round="g1"]').getAttribute("role")).toBeNull();
      const round = q('[data-round="g1"] > [role="group"]');
      expect(round.getAttribute("aria-label")).toBe("round.title");
      expect(round.textContent).toContain('round.reviewers{"count":3}');
      expect(q("[data-round-state]", round).getAttribute("data-round-state")).toBe("merged");

      const result = q(':scope > [data-run="merge"]', round);
      expect(result.textContent).toContain("round.consolidated");
      expect(result.textContent).toContain("2 of 3 reviewers reported");
      const members = q(":scope > ol", round);
      expect([...members.children].map((li) => li.getAttribute("data-run"))).toEqual(["m1", "m2", "m3"]);
      expect(result.compareDocumentPosition(members) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      // Each member keeps its own report, and says which reviewer label it is.
      expect(q('[data-run="m1"]', members).textContent).toContain('round.member_label{"label":"codex/gpt-x"}');
      expect(q('[data-run="m1"] details', members)).toBeTruthy();
      expect(q('[data-run="m3"]', members).textContent).toContain("the agent stopped");
    });

    it("says who raised a consolidated finding, of the whole panel, failed members included", async () => {
      await open(runs(), notes());
      const finding = q('[data-run="merge"] [data-finding="src/a.rs:12"]');
      // Three reviewers were on the panel; the one that failed still counts in the denominator.
      expect(q("[data-raised-by]", finding).textContent).toBe(
        'report.raised_by_of{"n":2,"total":3,"labels":"codex/gpt-x, anthropic/opus"}',
      );
      expect(finding.textContent).toContain("codex/gpt-x-1, anthropic/opus-1");
      expect(finding.textContent).toContain("P0");
    });

    it("lists dropped findings with their reasons, collapsed inside the report", async () => {
      await open(runs(), notes());
      const dropped = q<HTMLDetailsElement>('[data-run="merge"] details[data-report="dropped"]');
      expect(dropped.open).toBe(false);
      expect(q("summary", dropped).textContent).toBe('report.dropped{"n":1}');
      expect(dropped.textContent).toContain("anthropic/opus-2");
      expect(dropped.textContent).toContain("No concrete failure");
      // The id is resolved to the member's own finding (its second), so the list says what was dropped.
      const item = q('[data-dropped="anthropic/opus-2"]', dropped);
      expect(item.textContent).toContain("src/z.rs:3");
      expect(item.textContent).toContain("Might be slow");
    });

    it("lists a member that never started, with the reason", async () => {
      const events = [
        event(1, { run_id: "g1", data: { event: "review_group", group_id: "g1", members: ["m1", "never"] } }),
        event(2, { run_id: "never", data: { event: "review_member_unplanned", group_id: "g1", label: "agy/gem", reason: "no such backend" } }),
      ];
      await open([review("m1", { status: "running", report: null })], events);
      const never = q('[data-round="g1"] [data-run="never"]');
      expect(never.textContent).toContain("agy/gem");
      expect(never.textContent).toContain('round.member_not_started{"reason":"no such backend"}');
      expect(q("[data-round-state]").getAttribute("data-round-state")).toBe("pending");
    });

    it("without the round's notes, lists the runs one by one rather than guessing a group", async () => {
      await open(runs(), []);
      expect(container.querySelector("[data-round]")).toBeNull();
      expect([...q("ol", section("drawer.history")).children].map((li) => li.getAttribute("data-run"))).toEqual([
        "w",
        "m1",
        "m2",
        "m3",
        "merge",
      ]);
      // Not knowing the round, a finding still names who raised it, without "of N".
      expect(q('[data-run="merge"] [data-raised-by]').textContent).toBe(
        'report.raised_by{"n":2,"labels":"codex/gpt-x, anthropic/opus"}',
      );
    });
  });

  describe("decisions", () => {
    const refresh = async () => {
      await act(async () => {
        useAppStore.setState({ statusByFactory: { f1: makeSnapshot() } });
      });
      await flush();
    };

    it("follows the log when the factory's snapshot changes, so a new decision appears without reopening", async () => {
      await open([], [decision(7, 1, "Use a drawer")]);
      expect(section("drawer.decisions").textContent).toContain("D1 Use a drawer");
      // The first read asks for this task's events from the start.
      expect(mocks.listFactoryTaskEvents.mock.calls).toEqual([["f1", "t", 0]]);

      mocks.listFactoryTaskEvents.mockResolvedValue([decision(9, 2, "Ship behind a flag")]);
      await refresh();
      // Only what the task's log gained since the last event held.
      expect(mocks.listFactoryTaskEvents.mock.calls[1]).toEqual(["f1", "t", 7]);
      const text = section("drawer.decisions").textContent ?? "";
      expect(text).toContain("D1 Use a drawer");
      expect(text).toContain("D2 Ship behind a flag");

      // The next read follows from the newest event it now has.
      mocks.listFactoryTaskEvents.mockResolvedValue([]);
      await refresh();
      expect(mocks.listFactoryTaskEvents.mock.calls[2]).toEqual(["f1", "t", 9]);
      expect(section("drawer.decisions").textContent).toContain("D2 Ship behind a flag");
    });

    it("a task with no events yet reads from the start again", async () => {
      await open([], []);
      mocks.listFactoryTaskEvents.mockResolvedValue([decision(4, 1, "First")]);
      await refresh();
      expect(mocks.listFactoryTaskEvents.mock.calls[1]).toEqual(["f1", "t", 0]);
      expect(section("drawer.decisions").textContent).toContain("D1 First");
    });

    it("keeps its own narrowing by task, whatever the read returns", async () => {
      await open([], [decision(1, 1, "Mine"), { ...decision(2, 2, "Another task's"), task_id: "other" }]);
      const text = section("drawer.decisions").textContent ?? "";
      expect(text).toContain("D1 Mine");
      expect(text).not.toContain("Another task's");
    });

    it("a review round sealed while the drawer is open becomes a group", async () => {
      await open([review("m1"), review("m2")], [decision(1, 1, "Review it twice")]);
      expect(container.querySelector("[data-round]")).toBeNull();
      mocks.listFactoryTaskEvents.mockResolvedValue([
        event(2, { run_id: "g1", data: { event: "review_group", group_id: "g1", members: ["m1", "m2"] } }),
      ]);
      await refresh();
      expect(q('[data-round="g1"]').querySelectorAll("ol > li[data-run]")).toHaveLength(2);
    });

    it("keeps the list on screen while a read is under way, and when one fails", async () => {
      await open([], [decision(1, 1, "Use a drawer")]);
      let fail: (reason: unknown) => void = () => {};
      mocks.listFactoryTaskEvents.mockReturnValue(
        new Promise((_, reject) => {
          fail = reject;
        }),
      );
      await refresh();
      expect(section("drawer.decisions").textContent).toContain("D1 Use a drawer");
      expect(section("drawer.decisions").textContent).not.toContain("loading");

      await act(async () => {
        fail({ code: "db", message: "the log is locked" });
      });
      await flush();
      const text = section("drawer.decisions").textContent ?? "";
      expect(text).toContain("D1 Use a drawer");
      expect(q('[role="alert"]', section("drawer.decisions")).textContent).toContain("the log is locked");

      // The next read that works clears the error and still follows from the same place.
      mocks.listFactoryTaskEvents.mockResolvedValue([decision(2, 2, "Later")]);
      await refresh();
      expect(section("drawer.decisions").querySelector('[role="alert"]')).toBeNull();
      expect(mocks.listFactoryTaskEvents.mock.lastCall).toEqual(["f1", "t", 1]);
      expect(section("drawer.decisions").textContent).toContain("D2 Later");
    });

    it("says so when the first read fails, instead of an empty list", async () => {
      useAppStore.setState({ runsByFactory: { f1: [] }, statusByFactory: { f1: makeSnapshot() } });
      mocks.listFactoryTaskEvents.mockRejectedValue({ code: "db", message: "no such factory" });
      await act(async () => {
        root.render(<TaskDrawer factoryId="f1" task={makeTask("t")} onClose={() => {}} />);
      });
      await flush();
      const decisions = section("drawer.decisions");
      expect(q('[role="alert"]', decisions).textContent).toContain("no such factory");
      expect(decisions.textContent).not.toContain("drawer.no_decisions");
    });

    it("a store update that leaves the snapshot alone does not re-read", async () => {
      await open([], []);
      await act(async () => {
        useAppStore.setState({ factoryErrors: {} });
      });
      await flush();
      expect(mocks.listFactoryTaskEvents).toHaveBeenCalledTimes(1);
    });
  });
});
