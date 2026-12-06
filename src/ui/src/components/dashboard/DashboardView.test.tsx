// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import type { Workspace } from "../../types/workspace";
import type { Repository } from "../../types/repository";
import type { ChatSession } from "../../types/chat";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { ActiveWorkspaces } from "./ActiveWorkspaces";
import { NeedsYouQueue } from "./NeedsYouQueue";
import { DashboardHeader } from "./DashboardHeader";
import {
  attentionFlagsByWorkspace,
  cardStatus,
  deriveNeedsYou,
  type DashboardEntry,
} from "./dashboardModel";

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

const workspaces = [
  makeWorkspace("a"),
  makeWorkspace("b"),
  makeWorkspace("c", { agent_status: "Running" }),
];
const sessionsByWorkspace = {
  // The attention fields the store writes alongside the pending maps below.
  a: [makeSession("sa", "a", { needs_attention: true, attention_kind: "Ask" })],
  b: [makeSession("sb", "b", { needs_attention: true, attention_kind: "Plan" })],
  c: [makeSession("sc", "c")],
};
const agentQuestions = {
  sa: {
    sessionId: "sa",
    toolUseId: "t1",
    questions: [{ question: "Which database should I use?", options: [] }],
  },
};
const planApprovals = {
  sb: {
    sessionId: "sb",
    toolUseId: "t2",
    planFilePath: null,
    allowedPrompts: [],
    planContent: "# Migrate the settings table.\n\n1. Add the column.",
  },
};

const input = {
  workspaces,
  sessionsByWorkspace,
  agentQuestions,
  agentApprovals: {},
  planApprovals,
};

function entries(): DashboardEntry[] {
  const flags = attentionFlagsByWorkspace(input);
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

const selectWorkspace = vi.fn();
const selectSession = vi.fn();

beforeEach(() => {
  selectWorkspace.mockReset();
  selectSession.mockReset();
  useAppStore.setState({
    repositories: [{ id: "r1", name: "alpha", path: "/tmp/alpha", icon: null } as unknown as Repository],
    workspaces,
    sessionsByWorkspace,
    agentQuestions,
    planApprovals,
    selectWorkspace,
    selectSession,
  });
  useAppStore.getState().clearDashboardFilters();
});

afterEach(async () => {
  await cleanupUi();
});

describe("NeedsYouQueue", () => {
  it("lists each pending question and plan with its one action", async () => {
    const items = deriveNeedsYou(input);
    const { container } = await renderUi(
      <NeedsYouQueue items={items} workspaceName={(id) => `ws-${id}`} repoName={() => "alpha"} />,
    );
    const text = container.textContent ?? "";
    expect(text).toContain("Needs you");
    expect(text).toContain("Which database should I use?");
    expect(text).toContain("Migrate the settings table.");
    const buttons = [...container.querySelectorAll("button")].map((b) => b.textContent);
    expect(buttons).toEqual(["Answer", "Review plan"]);
    // The panel carries the waving needs-you mascot (Mascot board).
    expect(container.querySelector("img[data-pose]")?.getAttribute("data-pose")).toBe("needs-you");
  });

  it("opens the waiting session when Answer is clicked", async () => {
    const { container } = await renderUi(
      <NeedsYouQueue items={deriveNeedsYou(input)} workspaceName={(id) => id} repoName={() => ""} />,
    );
    const answer = [...container.querySelectorAll("button")].find((b) => b.textContent === "Answer");
    await actUi(() => answer?.click());
    expect(selectWorkspace).toHaveBeenCalledWith("a");
    expect(selectSession).toHaveBeenCalledWith("a", "sa");
  });

  it("renders nothing when no one is waiting", async () => {
    const { container } = await renderUi(
      <NeedsYouQueue items={[]} workspaceName={(id) => id} repoName={() => ""} />,
    );
    expect(container.textContent).toBe("");
  });
});

describe("ActiveWorkspaces", () => {
  it("renders cards with localized state words and chip counts", async () => {
    const { container } = await renderUi(
      <ActiveWorkspaces entries={entries()} repoOrder={["r1"]} costs={null} registry={[]} onOpen={vi.fn()} />,
    );
    const text = container.textContent ?? "";
    expect(text).toContain("ws-a");
    expect(text).toContain("Needs you");
    expect(text).toContain("Plan ready");
    expect(text).toContain("Running");
    // No raw i18n keys leak through.
    expect(text).not.toMatch(/\b(filter|agent_status|summary|group)_[a-z_]+/);
  });

  it("filters by search and offers Clear filters when nothing matches", async () => {
    const { container } = await renderUi(
      <ActiveWorkspaces entries={entries()} repoOrder={["r1"]} costs={null} registry={[]} onOpen={vi.fn()} />,
    );
    await actUi(() => useAppStore.getState().setDashboardQuery("no-such-workspace"));
    expect(container.textContent).toContain("No workspaces match these filters");
    const clear = [...container.querySelectorAll("button")].find((b) => b.textContent === "Clear filters");
    expect(clear).toBeDefined();
    await actUi(() => clear?.click());
    expect(useAppStore.getState().dashboardQuery).toBe("");
    expect(container.textContent).toContain("ws-b");
  });

  it("opens a workspace when its card is clicked", async () => {
    const onOpen = vi.fn();
    const { container } = await renderUi(
      <ActiveWorkspaces entries={entries()} repoOrder={["r1"]} costs={null} registry={[]} onOpen={onOpen} />,
    );
    const card = [...container.querySelectorAll("button")].find((b) => b.textContent?.includes("ws-c"));
    await actUi(() => card?.click());
    expect(onOpen).toHaveBeenCalledWith("c");
  });
});

describe("DashboardHeader mascot", () => {
  it.each(["idle", "working", "done"] as const)("shows the %s pose it is given", async (pose) => {
    const { container } = await renderUi(
      <DashboardHeader runningCount={pose === "working" ? 1 : 0} needYouCount={0} mascot={pose} />,
    );
    const img = container.querySelector("img[data-pose]");
    expect(img?.getAttribute("data-pose")).toBe(pose);
    expect(img?.getAttribute("width")).toBe("48");
  });

  it("defaults to idle", async () => {
    const { container } = await renderUi(<DashboardHeader runningCount={0} needYouCount={0} />);
    expect(container.querySelector("img[data-pose]")?.getAttribute("data-pose")).toBe("idle");
  });
});
