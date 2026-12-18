// @vitest-environment happy-dom

import { Profiler, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { useAppStore } from "../../stores/useAppStore";
import type { Workspace } from "../../types/workspace";
import type { ChatSession } from "../../types/chat";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import type { ScheduledTask } from "../../services/tauri";
import { WorkspaceRow, type WorkspaceRowActions } from "./WorkspaceRow";
import { formatElapsedCompact } from "../../utils/format";
import { repoAttention, workspaceRowBadge } from "./workspaceRowState";

function makeWorkspace(id: string, overrides: Partial<Workspace> = {}): Workspace {
  return {
    id,
    repository_id: "r1",
    name: `ws-${id}`,
    branch_name: `branch-${id}`,
    worktree_path: null,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
    ...overrides,
  };
}

function makeSession(id: string, wsId: string, overrides: Partial<ChatSession> = {}): ChatSession {
  return {
    id,
    workspace_id: wsId,
    session_id: null,
    name: `session-${id}`,
    name_edited: false,
    turn_count: 0,
    sort_order: 0,
    status: "Active",
    created_at: "2026-01-01T00:00:00Z",
    archived_at: null,
    cli_invocation: null,
    agent_status: "Idle",
    needs_attention: false,
    attention_kind: null,
    ...overrides,
  };
}

const actions: WorkspaceRowActions = {
  onClick: vi.fn(),
  onContextMenu: vi.fn(),
  onPointer: vi.fn(),
  onStartRename: vi.fn(),
  onRenameSubmit: vi.fn(),
  onRenameCancel: vi.fn(),
  onToggleCommands: vi.fn(),
  onArchive: vi.fn(),
  onRestore: vi.fn(),
  onDelete: vi.fn(),
};

function row(id: string, renders: Record<string, number>): ReactNode {
  return (
    <Profiler
      key={id}
      id={id}
      onRender={() => {
        renders[id] = (renders[id] ?? 0) + 1;
      }}
    >
      <WorkspaceRow
        workspaceId={id}
        selected={false}
        dragEnabled={false}
        isDragging={false}
        dropPlacement={null}
        renaming={false}
        commandsExpanded={false}
        actions={actions}
      />
    </Profiler>
  );
}

describe("workspaceRowBadge", () => {
  it("ranks a question above a plan above an unread completion", () => {
    const plan = { needs_attention: true, attention_kind: "Plan" as const };
    const ask = { needs_attention: true, attention_kind: "Ask" as const };
    expect(workspaceRowBadge([plan, ask], true, "Idle")).toBe("ask");
    expect(workspaceRowBadge([plan], true, "Idle")).toBe("plan");
    expect(workspaceRowBadge([], true, "Idle")).toBe("done");
    expect(workspaceRowBadge(undefined, false, "Idle")).toBeNull();
  });

  it("holds an unread completion back while the agent is still busy", () => {
    expect(workspaceRowBadge([], true, "Running")).toBeNull();
    expect(workspaceRowBadge([], true, "Compacting")).toBeNull();
  });
});

describe("repoAttention", () => {
  it("counts active workspaces that need you and flags a pending question", () => {
    const workspaces = [
      makeWorkspace("a"),
      makeWorkspace("b"),
      makeWorkspace("c", { status: "Archived" }),
      makeWorkspace("d", { repository_id: "r2" }),
    ];
    const sessions = {
      a: [makeSession("sa", "a", { needs_attention: true, attention_kind: "Plan" })],
      c: [makeSession("sc", "c", { needs_attention: true, attention_kind: "Ask" })],
      d: [makeSession("sd", "d", { needs_attention: true, attention_kind: "Ask" })],
    };
    expect(repoAttention("r1", workspaces, sessions, new Set(["b"]))).toEqual({ count: 2, ask: false });
    expect(repoAttention("r2", workspaces, sessions, new Set())).toEqual({ count: 1, ask: true });
    // Holding the unread badge while background agents work also holds the repo count.
    const sessionsWithB = { ...sessions, b: [makeSession("sb", "b")] };
    expect(
      repoAttention("r1", workspaces, sessionsWithB, new Set(["b"]), { sb: ["toolu_1"] }),
    ).toEqual({ count: 1, ask: false });
  });
});

describe("formatElapsedCompact", () => {
  it("stays compact", () => {
    expect(formatElapsedCompact(22)).toBe("22s");
    expect(formatElapsedCompact(4 * 60 + 12)).toBe("4m");
    expect(formatElapsedCompact(65 * 60)).toBe("1h 5m");
  });
});

describe("WorkspaceRow waiting glyph", () => {
  const task = {
    id: "t-w",
    name: null,
    prompt: "run the nightly check",
    workspace_id: "a",
    enabled: true,
    create_new_workspace: false,
    next_fire_at: "2099-01-01T00:00:00Z",
  } as unknown as ScheduledTask;

  afterEach(async () => {
    await cleanupUi();
  });

  it("shows waiting for an idle workspace with an active task, idle otherwise", async () => {
    useAppStore.setState({
      workspaces: [makeWorkspace("a"), makeWorkspace("b")],
      sessionsByWorkspace: { a: [makeSession("sa", "a")], b: [makeSession("sb", "b")] },
      unreadCompletions: new Set<string>(),
      scheduledTasks: [task],
    });
    const { container } = await renderUi(<>{row("a", {})}{row("b", {})}</>);
    const states = [...container.querySelectorAll("[data-state]")].map((e) => e.getAttribute("data-state"));
    expect(states).toEqual(["waiting", "idle"]);
    expect(container.querySelector('[data-state="waiting"]')?.getAttribute("aria-label")).toBe(
      "agent_status_waiting",
    );
    await actUi(() => useAppStore.setState({ scheduledTasks: [] }));
    expect(container.querySelector('[data-state="waiting"]')).toBeNull();
  });

  describe("next run on the right edge", () => {
    afterEach(() => {
      useAppStore.setState({ scheduledTasks: [] });
    });

    const soon = {
      ...task,
      name: "Triage new issues",
      prompt: "triage",
      human_schedule: "Weekdays at 09:00",
      next_fire_at: new Date(Date.now() + (2 * 60 + 14) * 60_000).toISOString(),
    } as unknown as ScheduledTask;

    function seed(wsOverrides: Partial<Workspace> = {}, tasks: ScheduledTask[] = [soon]) {
      useAppStore.setState({
        workspaces: [makeWorkspace("a", wsOverrides)],
        sessionsByWorkspace: { a: [makeSession("sa", "a")] },
        unreadCompletions: new Set<string>(),
        scheduledTasks: tasks,
        scmSummary: { a: { hasPr: true, prState: "open", ciState: null, lastUpdated: 0 } },
        scmDetails: {},
        sidebarShowPrTag: true,
      });
    }

    it("shows when a Waiting row runs and moves the PR tag into the hover card", async () => {
      seed();
      const { container } = await renderUi(row("a", {}));
      const label = container.querySelector('[data-testid="workspace-next-run"]');
      expect(label?.textContent).toBe("next_run_in");
      // Spoken in full, not the compact text; the row tooltip carries the
      // rest, so the label has no title of its own.
      expect(label?.getAttribute("aria-label")).toBe("next_run_aria");
      expect(label?.getAttribute("title")).toBeNull();
      expect(container.querySelector("[data-pr-state]")).toBeNull();
      const card = container
        .querySelector("[data-sidebar-workspace-id], [data-tooltip]")
        ?.getAttribute("data-tooltip");
      expect(card?.split("\n")).toEqual([
        "next_run_card_waiting",
        "Triage new issues",
        "Weekdays at 09:00",
        expect.stringContaining("open"),
      ]);
    });

    it("leaves the PR out of the hover card when the PR tag setting is off", async () => {
      seed();
      useAppStore.setState({ sidebarShowPrTag: false });
      const { container } = await renderUi(row("a", {}));
      expect(container.querySelector("[data-pr-state]")).toBeNull();
      const lines = container.querySelector("[data-tooltip]")?.getAttribute("data-tooltip")?.split("\n");
      expect(lines).toHaveLength(3);
    });

    it("keeps the failing CI signal in the hover card's PR line", async () => {
      seed();
      useAppStore.setState({
        scmSummary: { a: { hasPr: true, prState: "open", ciState: "failure", lastUpdated: 0 } },
      });
      const { container } = await renderUi(row("a", {}));
      const prLine = container.querySelector("[data-tooltip]")?.getAttribute("data-tooltip")?.split("\n")[3];
      expect(prLine).toMatch(/failure|pr_status_title_ci/);
    });

    it("says how many more tasks fire in the workspace", async () => {
      seed({}, [soon, { ...soon, id: "t2", name: "Other" } as ScheduledTask]);
      const { container } = await renderUi(row("a", {}));
      const card = container.querySelector("[data-tooltip]")?.getAttribute("data-tooltip");
      expect(card?.split("\n")[2]).toBe("Weekdays at 09:00 · next_run_more_tasks");
    });

    it("keeps the PR tag and shows no label on an idle row without a schedule", async () => {
      seed({}, []);
      const { container } = await renderUi(row("a", {}));
      expect(container.querySelector('[data-testid="workspace-next-run"]')).toBeNull();
      expect(container.querySelector("[data-pr-state]")).not.toBeNull();
    });

    it("reads wakes on a sleeping row with a schedule, dimmed, and nothing without one", async () => {
      seed({ sleeping: true });
      const { container } = await renderUi(row("a", {}));
      const wakes = container.querySelector('[data-testid="workspace-next-run"]');
      expect(wakes?.textContent).toBe("next_run_wakes");
      expect(wakes?.getAttribute("aria-label")).toBe("next_run_wakes_aria");
      expect(wakes?.querySelector("svg")).toBeNull();
      expect(container.querySelector('[data-state="sleeping"]')).not.toBeNull();
      expect(container.querySelector("[data-tooltip]")?.getAttribute("data-tooltip")).toContain(
        "next_run_card_sleeping",
      );
      await actUi(() => useAppStore.setState({ scheduledTasks: [] }));
      expect(container.querySelector('[data-testid="workspace-next-run"]')).toBeNull();
    });

    it("shows no next run while the agent is running", async () => {
      seed({ agent_status: "Running" });
      const { container } = await renderUi(row("a", {}));
      expect(container.querySelector('[data-testid="workspace-next-run"]')).toBeNull();
    });
  });
});

describe("WorkspaceRow", () => {
  beforeEach(() => {
    useAppStore.setState({
      workspaces: [makeWorkspace("a"), makeWorkspace("b")],
      sessionsByWorkspace: {
        a: [makeSession("sa", "a")],
        b: [makeSession("sb", "b")],
      },
      unreadCompletions: new Set<string>(),
      scmSummary: {},
      scmDetails: {},
      workspaceEnvironment: {},
      workspaceTerminalCommands: {},
      completedTurns: {},
      sidebarShowPrTag: true,
      sidebarShowBranch: true,
      liveAgentTasks: {},
    });
  });

  afterEach(cleanupUi);

  it("hides the PR tag and the branch line when row display turns them off", async () => {
    useAppStore.setState({
      scmSummary: { a: { hasPr: true, prState: "open", ciState: null, lastUpdated: 0 } },
    });
    const renders: Record<string, number> = {};
    const { container } = await renderUi(<>{row("a", renders)}</>);
    expect(container.querySelector("[data-pr-state]")).not.toBeNull();
    expect(container.textContent).toContain("branch-a");

    await actUi(() => useAppStore.setState({ sidebarShowPrTag: false, sidebarShowBranch: false }));
    expect(container.querySelector("[data-pr-state]")).toBeNull();
    expect(container.textContent).not.toContain("branch-a");
    expect(container.textContent).toContain("ws-a");
  });

  it("re-renders only the row whose workspace status changed", async () => {
    const renders: Record<string, number> = {};
    const { container } = await renderUi(<>{[row("a", renders), row("b", renders)]}</>);
    expect(container.textContent).toContain("ws-a");
    expect(container.textContent).toContain("ws-b");
    const before = { ...renders };

    // Workspace a starts running: a new workspaces array where only a's
    // object changes, as the workspaces slice produces.
    await actUi(() =>
      useAppStore.setState((s) => ({
        workspaces: s.workspaces.map((w) =>
          w.id === "a" ? { ...w, agent_status: "Running" } : w,
        ),
      })),
    );
    expect(renders.a).toBeGreaterThan(before.a);
    expect(renders.b).toBe(before.b);

    // Then a asks a question: only a's sessions change.
    const afterRun = { ...renders };
    await actUi(() =>
      useAppStore.setState((s) => ({
        sessionsByWorkspace: {
          ...s.sessionsByWorkspace,
          a: [makeSession("sa", "a", { needs_attention: true, attention_kind: "Ask" })],
        },
      })),
    );
    expect(renders.a).toBeGreaterThan(afterRun.a);
    expect(renders.b).toBe(afterRun.b);
  });

  it("draws the AgentStatus glyph for the row's state", async () => {
    useAppStore.setState((s) => ({
      workspaces: s.workspaces.map((w) =>
        w.id === "b" ? { ...w, agent_status: "Running" } : w,
      ),
      sessionsByWorkspace: {
        ...s.sessionsByWorkspace,
        a: [makeSession("sa", "a", { needs_attention: true, attention_kind: "Ask" })],
      },
    }));
    const renders: Record<string, number> = {};
    const { container } = await renderUi(<>{[row("a", renders), row("b", renders)]}</>);
    const states = Array.from(container.querySelectorAll("[data-state]")).map((el) =>
      el.getAttribute("data-state"),
    );
    expect(states).toEqual(["needs-you", "running"]);
  });

  it("keeps the agent glyph on the left and moves the PR to a neutral tag", async () => {
    useAppStore.setState((s) => ({
      workspaces: s.workspaces.map((w) =>
        w.id === "a" ? { ...w, agent_status: "Stopped" } : w,
      ),
      scmSummary: {
        a: { hasPr: true, prState: "open", ciState: "failure", lastUpdated: 0 },
        b: { hasPr: true, prState: "merged", ciState: null, lastUpdated: 0 },
      },
      scmDetails: {
        a: {
          workspace_id: "a",
          pull_request: {
            number: 1062,
            title: "t",
            state: "open",
            url: "",
            author: "",
            branch: "",
            base: "",
            draft: false,
            ci_status: "failure",
          },
          ci_checks: [],
          provider: null,
          error: null,
        },
      },
    }));
    const renders: Record<string, number> = {};
    const { container } = await renderUi(<>{[row("a", renders), row("b", renders)]}</>);
    const states = Array.from(container.querySelectorAll("[data-state]")).map((el) =>
      el.getAttribute("data-state"),
    );
    expect(states).toEqual(["stopped", "idle"]);
    const tags = Array.from(container.querySelectorAll("[data-pr-state]"));
    expect(tags.map((el) => el.querySelector("[data-icon]")?.getAttribute("data-icon"))).toEqual([
      "pull-request",
      "merge",
    ]);
    expect(tags[0].textContent).toBe(`#${1062}`);
    expect(tags[0].hasAttribute("data-failing")).toBe(true);
    expect(tags[0].getAttribute("title")).toBe("PR: open, CI: failure");
    // No detail yet for b: the glyph shows alone.
    expect(tags[1].textContent).toBe("");
    expect(tags[1].hasAttribute("data-failing")).toBe(false);
  });

  it("shows the sleeping agent glyph, not the idle one, for a sleeping workspace", async () => {
    useAppStore.setState((s) => ({
      workspaces: s.workspaces.map((w) => (w.id === "a" ? { ...w, sleeping: true } : w)),
    }));
    const renders: Record<string, number> = {};
    const { container } = await renderUi(<>{row("a", renders)}</>);
    expect(container.querySelector('[data-state="sleeping"]')).not.toBeNull();
    expect(container.querySelector('[data-state="idle"]')).toBeNull();
  });

  it("reads busy while background agents work after the parent's turn ended", async () => {
    useAppStore.setState({ liveAgentTasks: { sa: ["toolu_1"] }, unreadCompletions: new Set(["a"]) });
    const renders: Record<string, number> = {};
    const { container } = await renderUi(<>{row("a", renders)}</>);
    expect(container.querySelector('[data-state="running"]')).not.toBeNull();
    expect(container.querySelector('[data-state="done"]')).toBeNull();

    await actUi(() => useAppStore.setState({ liveAgentTasks: {} }));
    expect(container.querySelector('[data-state="done"]')).not.toBeNull();
  });

  it("shows no PR tag on an archived workspace", async () => {
    useAppStore.setState((s) => ({
      workspaces: s.workspaces.map((w) => (w.id === "a" ? { ...w, status: "Archived" } : w)),
      scmSummary: { a: { hasPr: true, prState: "open", ciState: null, lastUpdated: 0 } },
    }));
    const renders: Record<string, number> = {};
    const { container } = await renderUi(<>{row("a", renders)}</>);
    expect(container.querySelector("[data-pr-state]")).toBeNull();
    expect(container.querySelector('[data-icon="archive"]')).not.toBeNull();
  });

  it("does not re-render for streamed changes to other workspaces' turns", async () => {
    const renders: Record<string, number> = {};
    await renderUi(<>{[row("a", renders), row("b", renders)]}</>);
    const before = { ...renders };
    await actUi(() =>
      useAppStore.setState({
        completedTurns: { other: [] },
        workspaceTerminalCommands: { other: { 1: "make dev" } },
      }),
    );
    expect(renders).toEqual(before);
  });
});
