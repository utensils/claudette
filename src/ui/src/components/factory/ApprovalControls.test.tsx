// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getFactoryStatus: vi.fn(),
  getFactoryUsage: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  listFactoryEvents: vi.fn(),
  completeFactoryOwnerAction: vi.fn(),
  requestFactoryTaskChanges: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) =>
      opts && "title" in opts
        ? `${key}:${String(opts.title)}`
        : opts && "note" in opts
          ? `${key}:${String(opts.note)}`
          : key,
    i18n: { language: "en" },
  }),
}));
vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../stores/useAppStore";
import { FactoryBoard } from "./FactoryBoard";
import { makeFactory, makeSnapshot, makeSummary, makeTask } from "./testFixtures";

let root: Root;
let container: HTMLElement;

async function flush() {
  for (let i = 0; i < 3; i++) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

const awaiting = makeSnapshot({
  awaiting_approval: [
    makeSummary("a", { title: "Ship it", pending_approval_action_id: 42 }),
    // Awaiting approval but the lead has not asked yet: no buttons.
    makeSummary("b", { title: "Not asked", pending_approval_action_id: null }),
  ],
});

async function render() {
  await act(async () => {
    root.render(<FactoryBoard factoryId="f1" />);
  });
  await flush();
}

const card = (id: string) => container.querySelector<HTMLElement>(`li[data-task-id="${id}"]`)!;
const byLabel = (scope: ParentNode, label: string) =>
  scope.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;

describe("Approve and Request changes", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.getFactoryStatus.mockResolvedValue(awaiting);
    mocks.getFactoryUsage.mockResolvedValue({
      spent_usd: 0,
      estimated_usd: 0,
      input_tokens: 0,
      output_tokens: 0,
      cache_read_tokens: 0,
      by_role: [],
      by_task: [],
    });
    mocks.getFactory.mockResolvedValue(makeFactory("f1"));
    mocks.listFactoryTasks.mockResolvedValue([
      makeTask("a", "f1", { title: "Ship it", stage: "awaiting_approval" }),
      makeTask("b", "f1", { title: "Not asked", stage: "awaiting_approval" }),
    ]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.listFactoryEvents.mockResolvedValue([]);
    mocks.completeFactoryOwnerAction.mockResolvedValue({});
    mocks.requestFactoryTaskChanges.mockResolvedValue({});
    useAppStore.setState({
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

  it("shows Awaiting your approval with Approve only on a task whose approval is open", async () => {
    await render();
    expect(card("a").textContent).toContain("approval.awaiting");
    expect(byLabel(card("a"), "approval.approve_aria:Ship it")).not.toBeNull();
    expect(card("b").textContent).not.toContain("approval.awaiting");
    expect(card("b").querySelector('button[aria-label^="approval.approve_aria"]')).toBeNull();
  });

  it("Approve completes the task's approval action and refreshes the board", async () => {
    await render();
    const before = mocks.getFactoryStatus.mock.calls.length;
    mocks.getFactoryStatus.mockResolvedValue(
      makeSnapshot({ awaiting_approval: [makeSummary("a", { title: "Ship it", pending_approval_action_id: null })] }),
    );
    await act(async () => byLabel(card("a"), "approval.approve_aria:Ship it").click());
    await flush();
    expect(mocks.completeFactoryOwnerAction).toHaveBeenCalledWith("f1", 42, null);
    expect(mocks.requestFactoryTaskChanges).not.toHaveBeenCalled();
    expect(mocks.getFactoryStatus.mock.calls.length).toBeGreaterThan(before);
    expect(card("a").textContent).not.toContain("approval.awaiting");
  });

  it("Request changes needs a note, sends it, and completes nothing", async () => {
    await render();
    await act(async () => byLabel(card("a"), "approval.request_changes_aria:Ship it").click());
    const form = card("a").querySelector("form")!;
    const send = form.querySelector<HTMLButtonElement>('button[type="submit"]')!;
    expect(send.disabled).toBe(true);

    const area = form.querySelector("textarea")!;
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
      setter.call(area, "  add tests  ");
      area.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(send.disabled).toBe(false);
    await act(async () => send.click());
    await flush();
    expect(mocks.requestFactoryTaskChanges).toHaveBeenCalledWith("f1", "a", "add tests");
    expect(mocks.completeFactoryOwnerAction).not.toHaveBeenCalled();
    expect(card("a").querySelector("form")).toBeNull();
  });

  it("shows a failed approval as the command's message and keeps the buttons", async () => {
    mocks.completeFactoryOwnerAction.mockRejectedValue({ code: "owner_action_already_done", message: "already approved" });
    await render();
    await act(async () => byLabel(card("a"), "approval.approve_aria:Ship it").click());
    await flush();
    expect(card("a").querySelector('[role="alert"]')?.textContent).toBe("already approved");
    expect(byLabel(card("a"), "approval.approve_aria:Ship it").disabled).toBe(false);
  });

  it("after a change request shows it as yours, offers no Approve until the lead asks again, and caps the note", async () => {
    mocks.getFactoryStatus.mockResolvedValue(
      makeSnapshot({
        awaiting_approval: [
          makeSummary("a", { title: "Ship it", pending_approval_action_id: null, changes_requested: "add tests" }),
        ],
      }),
    );
    await render();
    expect(card("a").querySelector('button[aria-label^="approval.approve_aria"]')).toBeNull();
    await act(async () => byLabel(card("a"), "approval.request_changes_aria:Ship it").click());
    expect(card("a").querySelector("textarea")!.maxLength).toBe(2000);
    expect(card("a").textContent).toContain("approval.changes_requested:add tests");
    // The owner's marker is its own string, not a reviewer's verdict chip.
    expect(card("a").textContent).toContain("approval.you_asked_for_changes");
    expect(card("a").textContent).not.toContain("verdict.changes_requested");
    expect(card("a").textContent).not.toContain("approval.awaiting");
  });

  it("does not tell you that you asked for someone else's changes", async () => {
    mocks.getFactoryStatus.mockResolvedValue(
      makeSnapshot({
        awaiting_approval: [
          makeSummary("a", {
            title: "Ship it",
            pending_approval_action_id: null,
            changes_requested: "add tests",
            changes_requested_by_someone_else: true,
          }),
        ],
      }),
    );
    await render();
    expect(card("a").textContent).toContain("approval.changes_requested_theirs:add tests");
    expect(card("a").textContent).toContain("approval.other_asked_for_changes");
    expect(card("a").textContent).not.toContain("you_asked_for_changes");
    await act(async () => card("a").querySelector<HTMLButtonElement>("button")!.click());
    await flush();
    const drawer = container.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(drawer.textContent).toContain("approval.changes_requested_theirs:add tests");
    expect(drawer.textContent).toContain("approval.other_asked_for_changes");
    expect(drawer.textContent).not.toContain("you_asked_for_changes");
  });

  it("points the board at the Overview for open owner actions", async () => {
    mocks.getFactoryStatus.mockResolvedValue(
      makeSnapshot(
        { awaiting_approval: [makeSummary("a", { title: "Ship it", pending_approval_action_id: 42 })] },
        {
          open_owner_actions: [
            { event_id: 42, seq: null, task_id: "a", summary: "Approve PR", created_at: "2026-11-27T00:00:00Z" },
            { event_id: 43, seq: null, task_id: "b", summary: "Pick a name", created_at: "2026-11-27T00:00:00Z" },
          ],
          open_owner_actions_total: 2,
        },
      ),
    );
    await render();
    // The owner-actions strip moved to the Overview's Needs you panel; the board keeps a link
    // that counts both open actions.
    expect(container.querySelector('section[aria-label="owner.aria"]')).toBeNull();
    // Two open owner actions (the approval and the question).
    expect(container.querySelector('[data-testid="needs-you-link"]')?.getAttribute("data-count")).toBe("2");
  });

  it("offers the same controls in the task drawer", async () => {
    await render();
    await act(async () => card("a").querySelector<HTMLButtonElement>("button")!.click());
    await flush();
    const drawer = container.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(drawer.textContent).toContain("approval.awaiting");
    await act(async () => byLabel(drawer, "approval.approve_aria:Ship it").click());
    await flush();
    expect(mocks.completeFactoryOwnerAction).toHaveBeenCalledWith("f1", 42, null);
  });

  it("uses Approve instead of Approve and merge on a card when in integration_branch mode", async () => {
    mocks.getFactory.mockResolvedValue(makeFactory("f1", { delivery_mode: "integration_branch" }));
    mocks.getFactoryStatus.mockResolvedValue(
      makeSnapshot(
        { awaiting_approval: [makeSummary("a", { title: "Ship it", pending_approval_action_id: 42 })] },
        { delivery_mode: "integration_branch" },
      ),
    );
    useAppStore.setState({
      factories: [makeFactory("f1", { delivery_mode: "integration_branch" })],
    });
    await render();
    expect(byLabel(card("a"), "approval.approve_aria:Ship it").textContent).toBe("approval.approve");
  });
});
