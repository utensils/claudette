// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const metricsCalls = vi.hoisted(() => ({ resolveDashboard: [] as Array<(v: unknown) => void> }));

vi.mock("../../services/tauri/metrics", () => ({
  getDashboardMetrics: vi.fn(
    () => new Promise((resolve) => metricsCalls.resolveDashboard.push(resolve)),
  ),
  getAnalyticsMetrics: vi.fn(() => new Promise(() => {})),
  getWorkspaceUsageTotals: vi.fn(() => Promise.reject(new Error("unavailable"))),
}));

import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import type { Workspace } from "../../types/workspace";
import type { Repository } from "../../types/repository";
import type { ChatSession } from "../../types/chat";
import type { DashboardMetrics } from "../../types/metrics";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import {
  attentionFlagsByWorkspace,
  cardStatus,
  liveCounts,
  statusFilterCounts,
  type DashboardEntry,
} from "../dashboard/dashboardModel";
import { Dashboard } from "./Dashboard";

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

// The artboard's data: one workspace asking (and still busy), one plan
// waiting for review, three running.
const workspaces = [
  makeWorkspace("ask", { agent_status: "Running" }),
  makeWorkspace("plan"),
  makeWorkspace("r1", { agent_status: "Running" }),
  makeWorkspace("r2", { agent_status: "Running" }),
  makeWorkspace("r3", { agent_status: "Running" }),
];
const sessionsByWorkspace = Object.fromEntries(
  workspaces.map((ws) => [
    ws.id,
    // The attention fields the store writes alongside the pending maps below.
    [
      makeSession(
        `s-${ws.id}`,
        ws.id,
        ws.id === "ask"
          ? { needs_attention: true, attention_kind: "Ask" }
          : ws.id === "plan"
            ? { needs_attention: true, attention_kind: "Plan" }
            : {},
      ),
    ],
  ]),
);
const agentQuestions = {
  "s-ask": {
    sessionId: "s-ask",
    toolUseId: "t1",
    // Two questions in one session still make one workspace that needs you.
    questions: [
      { question: "Which database?", options: [] },
      { question: "Which region?", options: [] },
    ],
  },
};
const agentApprovals = {
  "s-ask": { sessionId: "s-ask", toolUseId: "t3", toolName: "Bash", input: {} },
};
const planApprovals = {
  "s-plan": {
    sessionId: "s-plan",
    toolUseId: "t2",
    planFilePath: null,
    allowedPrompts: [],
    planContent: "# Migrate the settings table",
  },
};

function scenarioEntries(): DashboardEntry[] {
  const flags = attentionFlagsByWorkspace({
    workspaces,
    sessionsByWorkspace,
    agentQuestions,
    agentApprovals,
    planApprovals,
  });
  return workspaces.map((ws) => ({
    id: ws.id,
    name: ws.name,
    branch: ws.branch_name,
    repoId: ws.repository_id,
    repoName: "alpha",
    status: cardStatus(ws.agent_status, flags.get(ws.id) ?? { question: false, plan: false }, false),
    lastUsed: ws.created_at,
  }));
}

beforeEach(() => {
  metricsCalls.resolveDashboard.length = 0;
  useAppStore.setState({
    repositories: [
      { id: "r1", name: "alpha", path: "/tmp/alpha", icon: null, remote_connection_id: null } as unknown as Repository,
    ],
    workspaces,
    sessionsByWorkspace,
    agentQuestions,
    agentApprovals: agentApprovals as unknown as ReturnType<typeof useAppStore.getState>["agentApprovals"],
    planApprovals,
    unreadCompletions: new Set<string>(),
    selectedRepositoryId: null,
    dashboardMetrics: null,
    fetchWorkspaceMetricsBatch: vi.fn(async () => {}),
  });
  useAppStore.getState().clearDashboardFilters();
  useAppStore.getState().setDashboardRange("30d");
});

afterEach(async () => {
  await cleanupUi();
});

describe("live counts", () => {
  it("match the Running and Needs you chips, counting a busy asker as needing you", () => {
    const entries = scenarioEntries();
    const chips = statusFilterCounts(entries, "");
    expect(liveCounts(entries)).toEqual({ running: 3, needYou: 1 });
    expect(chips.running).toBe(3);
    expect(chips["needs-you"]).toBe(1);
    expect(chips.review).toBe(1);
  });
});

describe("Dashboard global view", () => {
  it("has exactly one heading named Dashboard", async () => {
    const { container } = await renderUi(<Dashboard />);
    const headings = [...container.querySelectorAll("h1, h2, h3, h4, h5, h6, [role=heading]")].filter(
      (h) => h.textContent?.trim() === "Dashboard",
    );
    expect(headings).toHaveLength(1);
    // And the text itself is shown once, not again in the panel header.
    const occurrences = [...container.querySelectorAll("*")].filter(
      (el) => el.children.length === 0 && el.textContent?.trim() === "Dashboard",
    );
    expect(occurrences).toHaveLength(1);
  });

  it("reads 3 agents running, 1 needs you for the artboard's data", async () => {
    const { container } = await renderUi(<Dashboard />);
    expect(container.textContent).toContain("3 agents running, 1 needs you.");
  });

  it("shows placeholders, not the previous range's numbers, while a range loads", async () => {
    useAppStore.setState({
      dashboardMetrics: { sessionsToday: 4242 } as unknown as DashboardMetrics,
    });
    const { container } = await renderUi(<Dashboard />);
    const strip = container.querySelector("section[aria-busy]");
    expect(strip?.getAttribute("aria-busy")).toBe("true");
    expect(container.textContent).not.toContain("4,242");
    expect(container.textContent).not.toContain("4242");

    await actUi(() => {
      metricsCalls.resolveDashboard.at(-1)?.({ sessionsToday: 7 } as unknown as DashboardMetrics);
    });
    expect(container.querySelector("section[aria-busy=true]")).toBeNull();
  });
});
