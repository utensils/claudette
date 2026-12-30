// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getFactoryStatus: vi.fn(),
  getFactoryUsage: vi.fn(),
  getFactoryOverview: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  listFactoryTaskEvents: vi.fn(),
  reorderFactoryBacklog: vi.fn(),
  createFactoryTask: vi.fn(),
  updateFactoryTask: vi.fn(),
  completeFactoryOwnerAction: vi.fn(),
  openUrl: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => {} },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) =>
      opts && "count" in opts ? `${key}:${String(opts.count)}` : key,
    i18n: { language: "en" },
  }),
}));
vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../stores/useAppStore";
import type { FactoryStatusSnapshot } from "../../types/factory";
import { hasUnsavedWork } from "../../utils/unsavedWork";
import { FactoryBoard } from "./FactoryBoard";
import { resetOverviewCache } from "./overview/useFactoryOverview";
import {
  makeOverview,
  makeFactory,
  makeRun,
  makeRunSummary,
  makeSnapshot,
  makeSummary,
  makeTask,
} from "./testFixtures";

let root: Root;
let container: HTMLElement;

async function flush() {
  await act(async () => {
    await Promise.resolve();
  });
}

async function render(snapshot: FactoryStatusSnapshot | Error = makeSnapshot()) {
  if (snapshot instanceof Error) mocks.getFactoryStatus.mockRejectedValue(snapshot);
  else mocks.getFactoryStatus.mockResolvedValue(snapshot);
  await act(async () => {
    root.render(<FactoryBoard factoryId="f1" />);
  });
  await flush();
}

const card = (id: string) => container.querySelector<HTMLElement>(`li[data-task-id="${id}"]`)!;
const column = (stage: string) => container.querySelector<HTMLElement>(`section[data-stage="${stage}"]`)!;
const cardIds = (stage: string) =>
  [...column(stage).querySelectorAll("li[data-task-id]")].map((li) => li.getAttribute("data-task-id"));
const button = (scope: ParentNode, text: string) =>
  [...scope.querySelectorAll("button")].find((b) => b.textContent?.includes(text) || b.getAttribute("aria-label")?.includes(text))!;

async function click(el: Element) {
  await act(async () => {
    (el as HTMLElement).click();
  });
}

async function type(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const unsaved = () => hasUnsavedWork(useAppStore.getState());

async function fire(el: Element, type: string) {
  await act(async () => {
    el.dispatchEvent(new Event(type, { bubbles: true, cancelable: true }));
  });
}

describe("FactoryBoard", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.getFactoryUsage.mockResolvedValue({
      spent_usd: 0,
      estimated_usd: 0,
      input_tokens: 0,
      output_tokens: 0,
      cache_read_tokens: 0,
      by_role: [],
      by_task: [],
    });
    resetOverviewCache();
    mocks.getFactoryOverview.mockRejectedValue(new Error("no overview in this test"));
    mocks.getFactory.mockResolvedValue(makeFactory("f1"));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.listFactoryTaskEvents.mockResolvedValue([]);
    mocks.reorderFactoryBacklog.mockResolvedValue(undefined);
    mocks.openUrl.mockResolvedValue(undefined);
    useAppStore.setState({
      selectedWorkspaceId: null,
      selectedSessionIdByWorkspaceId: {},
      factories: [makeFactory("f1")],
      tasksByFactory: {},
      runsByFactory: {},
      statusByFactory: {},
      usageByFactory: {},
      statusErrors: {},
      factoryErrors: {},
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

  it("shows the five columns in stage order with counts from the snapshot", async () => {
    await render(
      makeSnapshot({
        backlog: [makeSummary("a"), makeSummary("b")],
        in_flight: [makeSummary("c")],
        done: [makeSummary("d")],
      }),
    );

    const stages = [...container.querySelectorAll("section[data-stage]")].map((s) =>
      s.getAttribute("data-stage"),
    );
    expect(stages).toEqual(["backlog", "in_flight", "in_review", "awaiting_approval", "done"]);
    const counts = [...container.querySelectorAll("section[data-stage]")].map(
      (s) => s.querySelector("[aria-label]")?.textContent,
    );
    expect(counts).toEqual(["2", "1", "0", "0", "1"]);
  });

  it("says how many of the done column are listed when the snapshot trims it", async () => {
    const snapshot = makeSnapshot({ done: [makeSummary("d1")] });
    snapshot.stages.find((c) => c.stage === "done")!.total = 120;
    await render(snapshot);

    expect(column("done").textContent).toContain("board.showing");
    expect(column("done").querySelector("[aria-label]")?.textContent).toBe("120");
  });

  it("marks blocked, risky and stalled cards, with the blocked reason (U2: the badge row is now one line, a mark and an exception line)", async () => {
    await render(
      makeSnapshot({
        in_flight: [
          makeSummary("a", {
            blocked: true,
            blocked_reason: "waiting on the schema",
            risk: "risky",
            stalled: true,
            fix_rounds: 2,
            latest_review_verdict: "changes_requested",
          }),
          makeSummary("b"),
        ],
      }),
    );

    const a = card("a").textContent ?? "";
    // Blocked and its reason are the card's one line ("Blocked: <reason>"; the
    // test's t() returns the key).
    expect(a).toContain("card.line.blocked");
    // Risky is a warning mark with a tooltip, no chip.
    expect(card("a").querySelector('[title="risk.risky"]')).not.toBeNull();
    expect(a).not.toContain("risk.risky");
    // `stalled` with no `stall` record (older data) keeps the bare word.
    expect(a).toContain("card.stalled");
    expect(a).toContain("card.fix_rounds:2");
    // The reviewer-verdict chip is gone: it maps to the glyph and the line.
    expect(a).not.toContain("verdict.changes_requested");
    const b = card("b").textContent ?? "";
    expect(b).not.toContain("card.line.blocked");
    expect(card("b").querySelector('[title="risk.risky"]')).toBeNull();
    expect(b).not.toContain("card.stalled");
  });

  it("titles the approval column Awaiting you and shows the workers in the busy columns, keeping the stage keys", async () => {
    await render(
      makeSnapshot(
        {
          in_flight: [makeSummary("a"), makeSummary("b")],
          in_review: [makeSummary("c")],
          awaiting_approval: [makeSummary("d", { pending_approval_action_id: 5 })],
        },
        {
          active_runs: [
            makeRunSummary("r1", "a"),
            makeRunSummary("r2", "b", { status: "needs_attention" }),
            makeRunSummary("r3", "c", { role_kind: "review" }),
          ],
        },
      ),
    );

    expect(column("awaiting_approval").querySelector("h3")?.textContent).toBe("column.awaiting_approval");
    expect(column("backlog").querySelector("h3")?.textContent).toBe("stage.backlog");
    expect(column("in_flight").textContent).toContain("column.workers:2");
    expect(column("in_review").textContent).toContain("column.workers:1");
    // No runs in a column: no capacity text.
    expect(column("awaiting_approval").textContent).not.toContain("column.workers");
    expect(column("backlog").textContent).not.toContain("column.workers");
  });

  it("collapses Done to a narrow list that Show all expands to full cards", async () => {
    useAppStore.setState({ tasksByFactory: { f1: [makeTask("d1", "f1", { title: "Copy pass", stage: "done" })] } });
    await render(makeSnapshot({ done: [makeSummary("d1", { title: "Copy pass", pr_number: 4, pr_url: "u" }), makeSummary("d2")] }));

    const done = column("done");
    expect(done.querySelectorAll("li[data-task-id]")).toHaveLength(2);
    expect(done.textContent).toContain("Copy pass");
    expect(done.textContent).not.toContain("card.pr");
    // The list rows still open the drawer.
    await click(done.querySelector("li[data-task-id='d1'] button")!);
    await flush();
    expect(container.querySelector('[role="dialog"]')).not.toBeNull();
    await act(async () => {
      container.querySelector('[role="dialog"]')!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });

    await click(button(done, "column.done_show_all"));
    expect(column("done").textContent).toContain("card.pr");
    await click(button(column("done"), "column.done_show_fewer"));
    expect(column("done").textContent).not.toContain("card.pr");
  });

  it("feeds cards from the overview: what a backlog task waits on, and cost", async () => {
    mocks.getFactoryOverview.mockResolvedValue(
      makeOverview({
        up_next: [{ task_id: "a", title: "A", stage: "backlog", risk: "routine", waits_on: { kind: "ready", position: 1 } }],
        task_cost_usd: { b: 3.1 },
        acceptance: { b: { met: 1, total: 4, indices: [0] } },
      }),
    );
    await render(makeSnapshot({ backlog: [makeSummary("a")], in_flight: [makeSummary("b")] }));
    await flush();

    expect(card("a").textContent).toContain("card.line.ready_next");
    expect(card("b").textContent).toContain("$3.10");
    expect(card("b").textContent).toContain("1/4");
  });

  it("the card's run line selects that run's workspace and session", async () => {
    await render(
      makeSnapshot(
        { in_flight: [makeSummary("a")] },
        { active_runs: [makeRunSummary("r1", "a", { workspace_id: "ws-9", chat_session_id: "sess-9" })] },
      ),
    );

    const chip = card("a").querySelector<HTMLButtonElement>("button[title]")!;
    // The run's role, agent and elapsed time are the line (the test's t()
    // returns the key); its status is the glyph's name.
    expect(chip.textContent).toContain("card.line.run");
    expect(chip.getAttribute("title")).toBe("card.open_run");
    expect(card("a").querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("run_chip.running");
    await click(chip);

    const s = useAppStore.getState();
    expect(s.selectedWorkspaceId).toBe("ws-9");
    expect(s.selectedSessionIdByWorkspaceId["ws-9"]).toBe("sess-9");
  });

  it("only backlog cards are draggable, and dropping on another column does nothing", async () => {
    await render(
      makeSnapshot({ backlog: [makeSummary("a"), makeSummary("b")], in_flight: [makeSummary("c")] }),
    );

    expect(card("a").getAttribute("draggable")).toBe("true");
    expect(card("c").hasAttribute("draggable")).toBe(false);

    await fire(card("a"), "dragstart");
    await fire(card("c"), "dragover");
    await fire(card("c"), "drop");
    await fire(column("in_review"), "drop");

    expect(mocks.reorderFactoryBacklog).not.toHaveBeenCalled();
    expect(cardIds("backlog")).toEqual(["a", "b"]);
    expect(cardIds("in_flight")).toEqual(["c"]);
  });

  it("dragging a backlog card onto another reorders the backlog through the command", async () => {
    await render(
      makeSnapshot({ backlog: [makeSummary("a"), makeSummary("b"), makeSummary("c")] }),
    );
    mocks.getFactoryStatus.mockResolvedValue(
      makeSnapshot({ backlog: [makeSummary("c"), makeSummary("a"), makeSummary("b")] }),
    );

    await fire(card("c"), "dragstart");
    await fire(card("a"), "dragover");
    await fire(card("a"), "drop");
    await flush();

    expect(mocks.reorderFactoryBacklog).toHaveBeenCalledTimes(1);
    expect(mocks.reorderFactoryBacklog).toHaveBeenCalledWith("f1", ["c", "a", "b"]);
    expect(cardIds("backlog")).toEqual(["c", "a", "b"]);
  });

  it("does not call the command when a card is dropped where it already is", async () => {
    await render(makeSnapshot({ backlog: [makeSummary("a"), makeSummary("b")] }));

    await fire(card("a"), "dragstart");
    await fire(card("a"), "dragover");
    await fire(card("a"), "drop");

    expect(mocks.reorderFactoryBacklog).not.toHaveBeenCalled();
  });

  it("dropping on the empty space under the cards moves the card to the end", async () => {
    await render(makeSnapshot({ backlog: [makeSummary("a"), makeSummary("b"), makeSummary("c")] }));

    await fire(card("a"), "dragstart");
    const list = column("backlog").querySelector("ul")!;
    await fire(list, "dragover");
    await fire(list, "drop");

    expect(mocks.reorderFactoryBacklog).toHaveBeenCalledTimes(1);
    expect(mocks.reorderFactoryBacklog).toHaveBeenCalledWith("f1", ["b", "c", "a"]);
  });

  it("ignores a second backlog move while a reorder call is in flight", async () => {
    await render(makeSnapshot({ backlog: [makeSummary("a"), makeSummary("b"), makeSummary("c")] }));
    let release: () => void = () => {};
    mocks.reorderFactoryBacklog.mockImplementationOnce(() => new Promise<void>((r) => (release = r)));

    await click(button(card("a"), "card.move_down"));
    await click(button(card("c"), "card.move_up"));
    expect(mocks.reorderFactoryBacklog).toHaveBeenCalledTimes(1);

    await act(async () => {
      release();
    });
    await flush();
    await click(button(card("c"), "card.move_up"));
    expect(mocks.reorderFactoryBacklog).toHaveBeenCalledTimes(2);
  });

  it("reorders from the keyboard with Alt+Arrow and with the move buttons", async () => {
    await render(makeSnapshot({ backlog: [makeSummary("a"), makeSummary("b"), makeSummary("c")] }));

    const title = card("a").querySelector<HTMLButtonElement>("button")!;
    await act(async () => {
      title.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowDown", altKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(mocks.reorderFactoryBacklog).toHaveBeenLastCalledWith("f1", ["b", "a", "c"]);

    await click(button(card("c"), "card.move_up"));
    expect(mocks.reorderFactoryBacklog).toHaveBeenLastCalledWith("f1", ["a", "c", "b"]);
    // The first card cannot move up and the last cannot move down.
    expect(button(card("a"), "card.move_up").hasAttribute("disabled")).toBe(true);
    expect(button(card("c"), "card.move_down").hasAttribute("disabled")).toBe(true);
  });

  it("shows a failed reorder and restores the server order", async () => {
    await render(makeSnapshot({ backlog: [makeSummary("a"), makeSummary("b")] }));
    mocks.reorderFactoryBacklog.mockRejectedValue({ code: "invalid", message: "not in backlog" });

    await click(button(card("a"), "card.move_down"));
    await flush();

    expect(container.querySelector('[role="alert"]')?.textContent).toBe("not in backlog");
    expect(cardIds("backlog")).toEqual(["a", "b"]);
  });

  it("adds a backlog task through the new-task form", async () => {
    await render(makeSnapshot());
    mocks.createFactoryTask.mockResolvedValue(makeTask("new"));

    await click(button(column("backlog"), "board.new_task"));
    const form = container.querySelector("form")!;
    const [title, spec, acceptance] = form.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>(
      "input, textarea",
    );
    const set = async (el: HTMLInputElement | HTMLTextAreaElement, value: string) => {
      await act(async () => {
        const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
        Object.getOwnPropertyDescriptor(proto.prototype, "value")!.set!.call(el, value);
        el.dispatchEvent(new Event("input", { bubbles: true }));
      });
    };
    await set(title, "  Add column  ");
    await set(spec, "Make columns");
    await set(acceptance, "renders\n\n  has counts  ");
    await act(async () => {
      form.querySelector<HTMLSelectElement>("select")!.value = "risky";
      form.querySelector("select")!.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => {
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    await flush();

    expect(mocks.createFactoryTask).toHaveBeenCalledWith({
      factory_id: "f1",
      title: "Add column",
      spec: "Make columns",
      acceptance: ["renders", "has counts"],
      out_of_scope: "",
      risk: "risky",
      depends_on: [],
      hot_files: [],
    });
    expect(container.querySelector("form")).toBeNull();
  });

  it("opens a drawer with the task, its run history with report summaries, and its decisions", async () => {
    useAppStore.setState({
      tasksByFactory: {
        f1: [
          makeTask("a", "f1", {
            stage: "in_flight",
            spec: "Build the thing",
            acceptance: ["first", "second"],
            out_of_scope: "no styling",
            hot_files: ["src/a.rs"],
            depends_on: ["z"],
          }),
          makeTask("z", "f1", { title: "Schema first", stage: "done" }),
        ],
      },
      runsByFactory: {
        f1: [
          makeRun("r2", "a", {
            role_kind: "review",
            created_at: "2026-11-25T02:00:00Z",
            report: { verdict: "changes_requested", summary: "Two blocking findings" },
          }),
          makeRun("r1", "a", { report: { status: "completed", summary: "Implemented the board" } }),
          makeRun("other", "z"),
        ],
      },
    });
    mocks.listFactoryTaskEvents.mockResolvedValue([
      { id: 1, factory_id: "f1", task_id: "a", run_id: null, kind: "decision", seq: 3, body: "Use a drawer", data: null, created_at: "2026-11-25T00:00:00Z" },
      { id: 2, factory_id: "f1", task_id: "z", run_id: null, kind: "decision", seq: 4, body: "Unrelated", data: null, created_at: "2026-11-25T00:00:00Z" },
      { id: 3, factory_id: "f1", task_id: "a", run_id: null, kind: "note", seq: null, body: "not a decision", data: null, created_at: "2026-11-25T00:00:00Z" },
    ]);
    await render(makeSnapshot({ in_flight: [makeSummary("a")] }));

    await click(card("a").querySelector("button")!);
    await flush();

    const drawer = container.querySelector<HTMLElement>('[role="dialog"]')!;
    const text = drawer.textContent ?? "";
    expect(text).toContain("Build the thing");
    expect(text).toContain("first");
    expect(text).toContain("no styling");
    expect(text).toContain("Schema first");
    expect(text).toContain("src/a.rs");
    expect(text).toContain("Implemented the board");
    expect(text).toContain("Two blocking findings");
    expect(text).toContain("verdict.changes_requested");
    expect(text.indexOf("Implemented the board")).toBeLessThan(text.indexOf("Two blocking findings"));
    expect(text).toContain("D3 Use a drawer");
    expect(text).not.toContain("Unrelated");
    expect(text).not.toContain("not a decision");
    // Only a backlog task is editable.
    expect(button(drawer, "drawer.edit")).toBeUndefined();

    await act(async () => {
      drawer.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(container.querySelector('[role="dialog"]')).toBeNull();
  });

  it("opens the drawer of a done card whose workspace is archived", async () => {
    useAppStore.setState({
      tasksByFactory: { f1: [makeTask("d", "f1", { stage: "done", workspace_id: "gone-ws", pr_number: 7, pr_url: "https://x/pr/7" })] },
      runsByFactory: { f1: [makeRun("r1", "d", { report: { summary: "Merged cleanly" } })] },
    });
    await render(makeSnapshot({ done: [makeSummary("d", { pr_number: 7, pr_url: "https://x/pr/7" })] }));

    await click(card("d").querySelector("button")!);
    await flush();

    expect(container.querySelector('[role="dialog"]')?.textContent).toContain("Merged cleanly");
  });

  it("edits a backlog task in the drawer, sending only the changed fields", async () => {
    useAppStore.setState({ tasksByFactory: { f1: [makeTask("a", "f1", { spec: "old" })] } });
    mocks.updateFactoryTask.mockResolvedValue(makeTask("a"));
    await render(makeSnapshot({ backlog: [makeSummary("a")] }));

    await click(card("a").querySelector("button")!);
    await click(button(container.querySelector('[role="dialog"]')!, "drawer.edit"));
    const form = container.querySelector<HTMLFormElement>('form[aria-label="drawer.edit_aria"]')!;
    const specBox = form.querySelectorAll("textarea")[0];
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(specBox, "new spec");
      specBox.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    await flush();

    expect(mocks.updateFactoryTask).toHaveBeenCalledWith("a", { spec: "new spec" });
  });

  it("counts a changed task as unsaved until it is put back or the form is left", async () => {
    useAppStore.setState({ tasksByFactory: { f1: [makeTask("a", "f1", { spec: "old" })] } });
    await render(makeSnapshot({ backlog: [makeSummary("a")] }));
    await click(card("a").querySelector("button")!);
    await click(button(container.querySelector('[role="dialog"]')!, "drawer.edit"));
    const form = container.querySelector<HTMLFormElement>('form[aria-label="drawer.edit_aria"]')!;
    const specBox = form.querySelectorAll("textarea")[0];
    expect(unsaved()).toBe(false);

    await type(specBox, "new spec");
    expect(unsaved()).toBe(true);
    await type(specBox, "old");
    expect(unsaved()).toBe(false);

    await type(specBox, "new spec");
    await click(button(form, "common.cancel"));
    expect(unsaved()).toBe(false);
  });

  it("counts a new task as unsaved once something is typed", async () => {
    await render();
    await click(button(column("backlog"), "board.new_task"));
    const form = container.querySelector<HTMLFormElement>('form[aria-label="new_task.aria"]')!;
    expect(unsaved()).toBe(false);
    await type(form.querySelector("textarea")!, "What to do");
    expect(unsaved()).toBe(true);
    await click(button(form, "common.cancel"));
    expect(unsaved()).toBe(false);
  });

  it("shows the load error with a retry instead of a blank board", async () => {
    await render(new Error("database is locked"));

    const alert = container.querySelector('[role="alert"]')!;
    expect(alert.textContent).toContain("board.load_error");
    expect(container.querySelector("section[data-stage]")).toBeNull();

    mocks.getFactoryStatus.mockResolvedValue(makeSnapshot({ backlog: [makeSummary("a")] }));
    await click(button(alert as HTMLElement, "board.retry"));
    await flush();

    expect(card("a")).not.toBeNull();
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("offers no New task on a completed or archived factory, which refuse new tasks", async () => {
    for (const status of ["completed", "archived"] as const) {
      await render(makeSnapshot({}, { status }));
      expect(container.textContent, status).not.toContain("board.new_task");
    }
  });

  it("explains an empty factory", async () => {
    await render(makeSnapshot());
    expect(container.textContent).toContain("board.empty");
    expect(column("backlog")).not.toBeNull();
  });

  it("replaces the owner strip with a one-line link to the Overview", async () => {
    await render(
      makeSnapshot(
        {},
        {
          open_owner_actions: [
            { event_id: 11, seq: null, task_id: null, summary: "Approve the PR", created_at: "2026-11-25T00:00:00Z" },
          ],
          open_owner_actions_total: 1,
        },
      ),
    );
    expect(container.querySelector('section[aria-label="owner.aria"]')).toBeNull();
    const link = container.querySelector<HTMLElement>('[data-testid="needs-you-link"]')!;
    expect(link.textContent).toBe("link.needs_you:1");
    await click(link.querySelector("button")!);
    expect(useAppStore.getState().factoryViewTab["f1"]).toBe("overview");
  });

  it("counts runs waiting on a person in the link", async () => {
    await render(makeSnapshot({}, { active_runs: [makeRunSummary("r9", "a", { status: "needs_attention" })] }));
    expect(container.querySelector('[data-testid="needs-you-link"]')?.textContent).toBe("link.needs_you:1");
  });

  it("shows no link when nothing needs the owner", async () => {
    await render(makeSnapshot());
    expect(container.querySelector('[data-testid="needs-you-link"]')).toBeNull();
  });

  describe("a task another tab asked to open", () => {
    const dialog = () => container.querySelector('[role="dialog"]');

    it("opens its drawer, then clears the request so a later visit does not reopen it", async () => {
      useAppStore.setState({
        tasksByFactory: { f1: [makeTask("t1", "f1", { title: "Requested task" })] },
        requestedTaskByFactory: { f1: "t1" },
      });
      await render(makeSnapshot({ backlog: [makeSummary("t1", { title: "Requested task" })] }));
      expect(dialog()).not.toBeNull();
      expect(dialog()?.textContent).toContain("Requested task");
      expect(useAppStore.getState().requestedTaskByFactory.f1).toBeUndefined();
    });

    it("an unknown task opens no drawer, does not crash, and is still cleared", async () => {
      useAppStore.setState({ requestedTaskByFactory: { f1: "no-such-task" } });
      await render(makeSnapshot({ backlog: [makeSummary("a")] }));
      expect(dialog()).toBeNull();
      expect(card("a")).not.toBeNull();
      expect(useAppStore.getState().requestedTaskByFactory.f1).toBeUndefined();
    });

    it("another factory's request neither opens a drawer here nor is consumed", async () => {
      useAppStore.setState({
        tasksByFactory: { f1: [makeTask("t1", "f1")] },
        requestedTaskByFactory: { f2: "t1" },
      });
      await render(makeSnapshot({ backlog: [makeSummary("t1")] }));
      expect(dialog()).toBeNull();
      expect(useAppStore.getState().requestedTaskByFactory.f2).toBe("t1");
    });
  });
});
