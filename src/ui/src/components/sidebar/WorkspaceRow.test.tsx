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
  });
});

describe("formatElapsedCompact", () => {
  it("stays compact", () => {
    expect(formatElapsedCompact(22)).toBe("22s");
    expect(formatElapsedCompact(4 * 60 + 12)).toBe("4m");
    expect(formatElapsedCompact(65 * 60)).toBe("1h 5m");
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
      workspaceEnvironment: {},
      workspaceTerminalCommands: {},
      completedTurns: {},
    });
  });

  afterEach(cleanupUi);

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
