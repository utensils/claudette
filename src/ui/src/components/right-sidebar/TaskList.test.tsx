// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TaskStatus, TrackedTask } from "../../hooks/useTaskTracker";
import type { WorkspaceTaskHistoryResult } from "../../hooks/useWorkspaceTaskHistory";
import "../../i18n";
const confirmStop = vi.hoisted(() => vi.fn(async () => true));
vi.mock("@tauri-apps/plugin-dialog", async (importOriginal) => ({
  ...await importOriginal<typeof import("@tauri-apps/plugin-dialog")>(),
  ask: confirmStop,
}));
const stopAgentBackgroundTask = vi.hoisted(() => vi.fn(() => Promise.resolve()));
vi.mock("../../services/tauri/pty", () => ({
  stopAgentBackgroundTask,
}));

import { useAppStore } from "../../stores/useAppStore";
import { subagentSessionKey } from "../../types/subagent";
import type { BackgroundTask } from "../../types/backgroundTaskStatus";
import enCommon from "../../locales/en/common.json";
import { AgentsPanel } from "./AgentsPanel";
import { TaskList } from "./TaskList";

/** The Agents tab's empty line. */
const EMPTY = enCommon.tasks_none;

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

// `useActiveTaskScroll` reaches for browser APIs happy-dom doesn't fully
// implement. Stub them deterministically: a `scrollIntoView` spy lets the
// auto-scroll tests assert on calls, and the observers are no-ops so DOM
// churn never drives the pill on its own during a test.
let scrollIntoView: ReturnType<typeof vi.fn>;

/** A constructable no-op standing in for ResizeObserver / MutationObserver. */
class NoopObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
  takeRecords() {
    return [];
  }
}

function installDomStubs() {
  scrollIntoView = vi.fn();
  Element.prototype.scrollIntoView =
    scrollIntoView as unknown as Element["scrollIntoView"];
  globalThis.ResizeObserver =
    NoopObserver as unknown as typeof globalThis.ResizeObserver;
  globalThis.MutationObserver =
    NoopObserver as unknown as typeof globalThis.MutationObserver;
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
    cb(0);
    return 0;
  }) as typeof globalThis.requestAnimationFrame;
}

async function render(node: React.ReactNode): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(node);
  });
  return container;
}

/** Mount a `TaskList` and return its container plus a `rerender` that swaps
 *  the `taskHistory` prop on the same root — used to drive task transitions. */
async function renderTaskList(history: WorkspaceTaskHistoryResult) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(<TaskList taskHistory={history} />);
  });
  const rerender = (next: WorkspaceTaskHistoryResult) =>
    act(async () => {
      root.render(<TaskList taskHistory={next} />);
    });
  return { container, rerender };
}

beforeEach(() => {
  installDomStubs();
});

afterEach(async () => {
  for (const root of mountedRoots.splice(0).reverse()) {
    await act(async () => {
      root.unmount();
    });
  }
  for (const container of mountedContainers.splice(0)) {
    container.remove();
  }
  vi.restoreAllMocks();
});

function makeTask(
  id: string,
  status: TaskStatus,
  description = `Task ${id}`,
): TrackedTask {
  return { id, description, status, source: "task" };
}

/** A history result with only a Current section — enough to exercise the
 *  active-task auto-scroll without the History / subagent machinery. */
function historyWith(tasks: TrackedTask[]): WorkspaceTaskHistoryResult {
  return {
    current: {
      tasks,
      completedCount: tasks.filter((t) => t.status === "completed").length,
      totalCount: tasks.length,
    },
    sessions: [],
    siblings: [],
    subagents: [],
    historyRunCount: 0,
    totalBadgeCount: tasks.length,
    loading: false,
  };
}

/** Dispatch a manual scroll gesture inside the list. A `keydown` bubbles to
 *  the scroll container's listener and is never produced by `scrollIntoView`,
 *  so it is the cleanest way to simulate the user taking scroll control. */
function dispatchManualScroll(container: HTMLElement) {
  const surface = container.querySelector("[aria-label='Current tasks']");
  surface?.dispatchEvent(
    new KeyboardEvent("keydown", { bubbles: true, key: "ArrowDown" }),
  );
}

function jumpToCurrentPill(container: HTMLElement): HTMLButtonElement | null {
  return container.querySelector<HTMLButtonElement>(
    "button[aria-label='Jump to current task']",
  );
}

function taskHistory(): WorkspaceTaskHistoryResult {
  return {
    current: {
      tasks: [
        {
          id: "current-1",
          description: "Ship the current fix",
          status: "in_progress",
          source: "todo",
        },
      ],
      completedCount: 0,
      totalCount: 1,
    },
    sessions: [
      {
        session: {
          id: "session-1",
          workspace_id: "ws-1",
          session_id: "claude-session-1",
          name: "Previous run",
          name_edited: false,
          turn_count: 3,
          sort_order: 0,
          status: "Archived",
          created_at: "2026-05-12T00:00:00Z",
          archived_at: "2026-05-12T01:00:00Z",
          cli_invocation: null,
          agent_status: "Idle",
          needs_attention: false,
          attention_kind: null,
        },
        runs: [
          {
            id: "run-1",
            sequence: 1,
            tasks: [
              {
                id: "old-1",
                description: "Preserve old checklist",
                status: "completed",
                source: "todo",
              },
            ],
            completedCount: 1,
            totalCount: 1,
          },
        ],
      },
    ],
    siblings: [],
    subagents: [],
    historyRunCount: 1,
    totalBadgeCount: 2,
    loading: false,
  };
}

describe("TaskList", () => {
  it("opens a linked teammate tab through session selection without dispatching work", async () => {
    const history = taskHistory();
    const session = { ...history.sessions[0].session, status: "Active" as const, archived_at: null };
    useAppStore.setState({
      selectedWorkspaceId: session.workspace_id,
      sessionsByWorkspace: { [session.workspace_id]: [session] },
      activeFileTabByWorkspace: { [session.workspace_id]: "readme.md" },
      selectedSessionIdByWorkspaceId: { [session.workspace_id]: "parent" },
    });
    const container = await render(<TaskList taskHistory={{
      ...history, subagents: [{
        id: "child", label: "Review upgrade", status: "needs_approval", tasks: [], completedCount: 0, totalCount: 0,
        agent: { status: "needs_approval", linkedSessionId: session.id, reportKind: "result", report: "Patch ready" },
      }],
    }} />);
    expect(container.textContent).toContain("Needs approval");
    expect(container.textContent).toContain("Result reported");
    const button = [...container.querySelectorAll("button")].find((b) => b.textContent === "Open teammate tab");
    expect(button).toBeDefined();
    await act(async () => button!.click());
    const store = useAppStore.getState();
    expect(store.selectedSessionIdByWorkspaceId[session.workspace_id]).toBe(session.id);
    expect(store.activeFileTabByWorkspace[session.workspace_id]).toBeFalsy();
    expect(store.sessionsByWorkspace[session.workspace_id]).toEqual([session]);
  });

  it("renders current tasks and collapsed session history", async () => {
    const container = await render(<TaskList taskHistory={taskHistory()} />);

    expect(container.textContent).toContain("Current");
    expect(container.textContent).toContain("Ship the current fix");
    expect(container.textContent).toContain("History");
    expect(container.textContent).toContain("Previous run");
    expect(container.textContent).toContain("Archived");
    expect(container.textContent).toContain("Run 1");
    expect(container.textContent).not.toContain("Preserve old checklist");
  });

  it("is empty only when there are no tasks, processes or child runs", async () => {
    useAppStore.setState({
      selectedWorkspaceId: "ws",
      selectedSessionIdByWorkspaceId: { ws: "chat" },
      workspaces: [],
      childProcesses: {},
      childRuns: {},
    });
    const empty = await render(<TaskList taskHistory={historyWith([])} />);
    expect(empty.textContent).toContain(EMPTY);

    useAppStore.setState({
      childRuns: {
        [subagentSessionKey(null, "chat")]: [{
          id: "r1", session_id: "chat", name: "probe", command: "sleep 20", harness: null, pid: 7,
          status: "completed", exit_code: 0, summary: null, log_path: "/data/child-runs/r1.log",
          started_at: "2026-12-02T10:00:00.000000Z", updated_at: "2026-12-02T10:00:20.000000Z",
          finished_at: "2026-12-02T10:00:20.000000Z", stop_requested: false,
        }],
      },
    });
    const withRun = await render(<TaskList taskHistory={historyWith([])} />);
    expect(withRun.textContent).not.toContain(EMPTY);
    expect(withRun.textContent).toContain("probe");

    useAppStore.setState({
      childRuns: {},
      childProcesses: {
        [subagentSessionKey(null, "chat")]: {
          receivedAt: Date.now(),
          snapshot: { chat_session_id: "chat", sampled_at: 1, processes: [{ pid: 5, ppid: 1, name: "cargo" }] },
        },
      },
    });
    const withProcess = await render(<TaskList taskHistory={historyWith([])} />);
    expect(withProcess.textContent).not.toContain(EMPTY);
    expect(withProcess.textContent).toContain("cargo");
    useAppStore.setState({ childProcesses: {}, childRuns: {}, selectedWorkspaceId: null, selectedSessionIdByWorkspaceId: {} });
  });

  it("shows a native worker's summary once, as its action line", async () => {
    const history = taskHistory();
    history.subagents = [{
      id: "codex-1", label: "Worker", tasks: [], completedCount: 0, totalCount: 0, status: "running",
      agent: { status: "running", summary: "Reading the session store" },
    }];
    const container = await render(<TaskList taskHistory={history} />);
    expect(container.textContent?.split("Reading the session store").length).toBe(2);
  });

  it("renders failed/stopped totals, per-agent stop, and jump-to-chat expansion/tab-switch", async () => {
    stopAgentBackgroundTask.mockClear();
    const a1 = {
      toolUseId: "a1",
      toolName: "Agent",
      inputJson: JSON.stringify({ description: "Live scout" }),
      resultText: "",
      collapsed: true,
      summary: "Live scout",
      agentStatus: "running",
      agentTaskId: "task-live-1",
    };
    const a2 = {
      toolUseId: "a2",
      toolName: "Agent",
      inputJson: JSON.stringify({ description: "Broken scout" }),
      resultText: "",
      collapsed: true,
      summary: "Broken scout",
      agentStatus: "failed",
      agentResultText: "Rate limit exceeded",
    };
    const a3 = {
      toolUseId: "a3",
      toolName: "Agent",
      inputJson: JSON.stringify({ description: "Disconnected scout" }),
      resultText: "",
      collapsed: true,
      summary: "Disconnected scout",
      agentStatus: "running",
    };
    useAppStore.setState({
      selectedSessionIdByWorkspaceId: { "ws-1": "s-1" },
      activeFileTabByWorkspace: { "ws-1": "src/main.rs" },
      toolActivities: { "s-1": [a1, a2, a3] },
      collapsedToolGroupsBySession: { "s-1": { "agents:a1": true, "agent:a2": true } },
    });
    // Mount a fake chat row target so we can assert scroll + highlight.
    const fakeRow = document.createElement("div");
    fakeRow.setAttribute("data-agent-tool-use-id", "a2");
    const scrollIntoView = vi.fn();
    fakeRow.scrollIntoView = scrollIntoView;
    document.body.appendChild(fakeRow);
    mountedContainers.push(fakeRow);

    const history = taskHistory();
    history.sessions = [{
      session: {
        ...history.sessions[0].session,
        id: "s-1",
        name: "Chat",
        status: "Active",
      },
      runs: [{
        id: "h-a3", sequence: 1, label: "Disconnected scout", tasks: [],
        completedCount: 0, totalCount: 0,
        agent: { status: "disconnected", toolUseId: "a3" },
      }],
    }];
    const container = await render(<TaskList taskHistory={history} workspaceId="ws-1" />);
    expect(container.textContent).toContain("1 running");
    expect(container.textContent).toContain("0 done");
    expect(container.textContent).toContain("1 failed");
    expect(container.textContent).toContain("1 stopped");
    // The disconnected sibling must show its stopped glyph (`sleeping` crescent
    // via `taskStateGlyph("stopped")`), not a pulsing running glyph.
    const pane = container.querySelector('section[aria-label="Waiting on 1 agent"]')!;
    const glyphs = [...pane.querySelectorAll("[data-state]")].map((el) =>
      el.getAttribute("data-state"),
    );
    expect(glyphs).toEqual(["running", "stopped", "sleeping"]);
    expect(pane.textContent).toContain("Disconnected");

    // Per-agent compact Stop button stops only the running agent.
    const stopBtn = pane.querySelector('button[aria-label="Stop Live scout"]') as HTMLButtonElement;
    expect(stopBtn).toBeTruthy();
    await act(async () => stopBtn.click());
    expect(stopAgentBackgroundTask).toHaveBeenCalledWith("s-1", "task-live-1");

    // Clicking an agent clears any active file tab, expands both the rollup
    // group and the individual row, scrolls it into view, and highlights it.
    const buttons = [...pane.querySelectorAll("button")];
    const target = buttons.find((b) => b.textContent?.includes("Broken scout")) as HTMLButtonElement;
    await act(async () => target.click());
    expect(useAppStore.getState().activeFileTabByWorkspace["ws-1"]).toBeNull();
    expect(useAppStore.getState().collapsedToolGroupsBySession["s-1"]?.["agents:a1"]).toBe(false);
    expect(useAppStore.getState().collapsedToolGroupsBySession["s-1"]?.["agent:a2"]).toBe(false);
    expect(scrollIntoView).toHaveBeenCalled();
    expect(fakeRow.dataset.highlighted).toBe("true");

    useAppStore.setState({
      selectedSessionIdByWorkspaceId: {},
      activeFileTabByWorkspace: {},
      toolActivities: {},
      collapsedToolGroupsBySession: {},
    });
  });

  it("renders subagent buckets under their agent label", async () => {
    const history = taskHistory();
    history.subagents = [
      {
        id: "toolu-parent-A",
        label: "Agent A: build pagination",
        tasks: [
          {
            id: "9",
            description: "Add pagination to /api/sessions",
            status: "completed",
            source: "task",
          },
          {
            id: "11",
            description: "Fix Opus pricing tier",
            status: "in_progress",
            source: "task",
          },
        ],
        completedCount: 1,
        totalCount: 2,
        status: "running",
      },
    ];
    const container = await render(<TaskList taskHistory={history} />);
    expect(container.textContent).toContain("Agent A: build pagination");
    expect(container.textContent).toContain("Add pagination to /api/sessions");
    expect(container.textContent).toContain("Fix Opus pricing tier");
    expect(container.textContent).toContain("1/2");
  });

  it("renders a live sibling-session lane with its session name and tasks", async () => {
    const history = taskHistory();
    history.siblings = [
      {
        session: {
          id: "sib-1",
          workspace_id: "ws-1",
          session_id: null,
          name: "alpha",
          name_edited: false,
          turn_count: 0,
          sort_order: 1,
          status: "Active",
          created_at: "2026-05-15T00:00:00Z",
          archived_at: null,
          cli_invocation: null,
          agent_status: "Running",
          needs_attention: false,
          attention_kind: null,
        },
        current: {
          tasks: [
            {
              id: "alpha-1",
              description: "Implement endpoint",
              status: "in_progress",
              source: "task",
            },
          ],
          completedCount: 0,
          totalCount: 1,
        },
        subagents: [],
      },
    ];
    const container = await render(<TaskList taskHistory={history} />);
    expect(container.textContent).toContain("alpha");
    expect(container.textContent).toContain("Implement endpoint");
    // Sibling lane must NOT be folded under "History" while live.
    const siblingSection = container.querySelector(
      "[aria-label='Sibling session: alpha']",
    );
    expect(siblingSection).not.toBeNull();
  });

  it("expands a historical run to show its preserved tasks", async () => {
    const container = await render(<TaskList taskHistory={taskHistory()} />);
    const runButton = Array.from(container.querySelectorAll("button")).find(
      (button) => button.textContent?.includes("Run 1"),
    ) as HTMLButtonElement;

    await act(async () => {
      runButton.click();
    });

    expect(container.textContent).toContain("Preserve old checklist");
  });

  it("renders Codex plan explanations for current and historical runs", async () => {
    const history = taskHistory();
    history.current = {
      explanation: "Working through the issue in order.",
      tasks: [
        {
          id: "plan-1",
          description: "Patch the bridge",
          status: "in_progress",
          source: "plan",
        },
      ],
      completedCount: 0,
      totalCount: 1,
    };
    history.sessions[0].runs[0] = {
      ...history.sessions[0].runs[0],
      explanation: "Initial plan snapshot.",
      tasks: [
        {
          id: "plan-old-1",
          description: "Read the issue",
          status: "completed",
          source: "plan",
        },
      ],
    };

    const container = await render(<TaskList taskHistory={history} />);
    expect(container.textContent).toContain(
      "Working through the issue in order.",
    );

    const runButton = Array.from(container.querySelectorAll("button")).find(
      (button) => button.textContent?.includes("Run 1"),
    ) as HTMLButtonElement;
    await act(async () => {
      runButton.click();
    });

    expect(container.textContent).toContain("Initial plan snapshot.");
  });

  it("scrolls the active task into view when the active task changes", async () => {
    const { rerender } = await renderTaskList(
      historyWith([
        makeTask("t1", "in_progress"),
        makeTask("t2", "pending"),
      ]),
    );
    // Isolate the transition from the initial mount auto-scroll.
    scrollIntoView.mockClear();

    // t1 completes, t2 becomes in_progress → the active task changes.
    await rerender(
      historyWith([
        makeTask("t1", "completed"),
        makeTask("t2", "in_progress"),
      ]),
    );

    expect(scrollIntoView).toHaveBeenCalled();
  });

  it("stops auto-scrolling once the user scrolls the list manually", async () => {
    const { container, rerender } = await renderTaskList(
      historyWith([
        makeTask("t1", "in_progress"),
        makeTask("t2", "pending"),
      ]),
    );
    scrollIntoView.mockClear();

    // The user takes scroll control.
    await act(async () => {
      dispatchManualScroll(container);
    });

    // A task transition arrives — auto-follow must stay yielded.
    await rerender(
      historyWith([
        makeTask("t1", "completed"),
        makeTask("t2", "in_progress"),
      ]),
    );

    expect(scrollIntoView).not.toHaveBeenCalled();
  });

  it("shows a 'Jump to current' pill after a manual scroll and hides it on click", async () => {
    const { container } = await renderTaskList(
      historyWith([
        makeTask("t1", "in_progress"),
        makeTask("t2", "pending"),
      ]),
    );
    // While auto-follow is armed the active row is kept in view — no pill.
    expect(jumpToCurrentPill(container)).toBeNull();

    // User scrolls away → active row off-screen → pill appears.
    await act(async () => {
      dispatchManualScroll(container);
    });
    const pill = jumpToCurrentPill(container);
    expect(pill).not.toBeNull();

    // Clicking it re-arms auto-follow, scrolls back, and dismisses the pill.
    scrollIntoView.mockClear();
    await act(async () => {
      pill!.click();
    });
    expect(scrollIntoView).toHaveBeenCalled();
    expect(jumpToCurrentPill(container)).toBeNull();
  });
});

describe("AgentsPanel", () => {
  const chatKey = subagentSessionKey(null, "chat");
  function backgroundTask(): BackgroundTask {
    return {
      workspace_id: "ws",
      command: "bun run dev",
      tool_use_id: null,
      created_at: new Date(Date.now() - 20_000).toISOString(),
      chat_session_id: "chat",
      task_id: "bg-1",
      status: "running",
      summary: null,
    };
  }
  function childRun() {
    return {
      id: "r1", session_id: "chat", name: "probe", command: "sleep 20", harness: "codex", pid: 7,
      status: "running" as const, exit_code: null, summary: null, log_path: "/data/child-runs/r1.log",
      started_at: new Date(Date.now() - 5_000).toISOString(), updated_at: new Date().toISOString(),
      finished_at: null, stop_requested: false,
    };
  }
  const sectionLabels = (container: HTMLElement) =>
    [...container.querySelectorAll("section[aria-label]")].map((s) => s.getAttribute("aria-label"));

  beforeEach(() => {
    useAppStore.setState({
      selectedWorkspaceId: "ws",
      selectedSessionIdByWorkspaceId: { ws: "chat" },
      workspaces: [],
      childProcesses: {},
      childRuns: {},
      agentBackgroundTasksBySessionId: {},
    });
  });
  afterEach(() => {
    useAppStore.setState({
      childProcesses: {}, childRuns: {}, agentBackgroundTasksBySessionId: {},
      selectedWorkspaceId: null, selectedSessionIdByWorkspaceId: {},
    });
  });

  it("shows the empty line for a chat with nothing at all", async () => {
    const container = await render(<AgentsPanel workspaceId="ws" taskHistory={historyWith([])} />);
    expect(container.textContent).toContain(EMPTY);
  });

  it("lists launched agents next to background processes when the checklist is empty", async () => {
    useAppStore.setState({
      agentBackgroundTasksBySessionId: { chat: [backgroundTask()] },
      childRuns: { [chatKey]: [childRun()] },
    });
    const container = await render(<AgentsPanel workspaceId="ws" taskHistory={historyWith([])} />);
    expect(container.textContent).toContain("probe");
    expect(container.textContent).toContain("bun run dev");
    expect(container.textContent).not.toContain(EMPTY);
  });

  it("confirms stopping the bound process without opening a shell", async () => {
    stopAgentBackgroundTask.mockClear();
    const store = useAppStore.getState();
    const initialTabs = store.terminalTabs;
    const start = backgroundTask();
    store.updateBackgroundTask({ ...start, task_id: "tool", status: "starting" });
    const container = await render(<AgentsPanel workspaceId="ws" taskHistory={historyWith([])} />);
    expect(container.querySelector('button[aria-label="Stop background task"]')).toBeNull();
    await act(async () => store.updateBackgroundTask({ ...start, command: null, tool_use_id: "tool" }));
    const buttons = container.querySelectorAll<HTMLButtonElement>('button[aria-label="Stop background task"]');
    expect(buttons).toHaveLength(1);
    expect(container.textContent).toContain("bun run dev");
    confirmStop.mockResolvedValueOnce(false);
    await act(async () => buttons[0].click());
    expect(stopAgentBackgroundTask).not.toHaveBeenCalled();
    await act(async () => buttons[0].click());
    expect(stopAgentBackgroundTask).toHaveBeenCalledWith("chat", "bg-1");
    await act(async () => store.updateBackgroundTask({ ...start, command: null, status: "stopped" }));
    expect(container.querySelector('button[aria-label="Stop background task"]')).toBeNull();
    expect(useAppStore.getState().terminalTabs).toBe(initialTabs);
  });

  it("orders the tab like the design: current, agents, processes, history", async () => {
    const history = taskHistory();
    history.subagents = [{
      id: "toolu-A", label: "Agent A: build pagination", tasks: [], completedCount: 0, totalCount: 0, status: "running",
    }];
    useAppStore.setState({
      agentBackgroundTasksBySessionId: { chat: [backgroundTask()] },
      childRuns: { [chatKey]: [childRun()] },
      childProcesses: {
        [chatKey]: {
          receivedAt: Date.now(),
          snapshot: { chat_session_id: "chat", sampled_at: 1, processes: [{ pid: 5, ppid: 1, name: "cargo" }] },
        },
      },
    });
    const container = await render(<AgentsPanel workspaceId="ws" taskHistory={history} />);
    expect(sectionLabels(container)).toEqual([
      "Current tasks",
      "Agents launched from this chat",
      "Waiting on 1 agent",
      "Processes",
      "Processes running under this chat",
      "Task history",
    ]);
  });
});
