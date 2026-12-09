// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatSession } from "../../types";
import type { Workspace } from "../../types/workspace";

const services = vi.hoisted(() => ({
  getFactory: vi.fn(),
  listFactories: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  getFactoryOverview: vi.fn(),
}));
vi.mock("../../services/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/tauri")>()),
  ...services,
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: { count?: number; attention?: number; needs?: number }) =>
      opts?.count !== undefined
        ? `${key}:${opts.count}`
        : opts?.needs !== undefined
          ? `${key}:${opts.attention}/${opts.needs}`
          : key,
  }),
  initReactI18next: { type: "3rdParty", init: () => {} },
}));

import { useAppStore } from "../../stores/useAppStore";
import { FactoryGroup, type SidebarRowRenderer } from "./FactoryGroup";
import { WorkspaceRow, type WorkspaceRowActions } from "./WorkspaceRow";
import { buildSidebarTree, type SidebarNode } from "./sidebarTree";
import { makeFactory, makeRun, makeTask, makeWorkspace } from "./sidebarTreeFixtures";
import { makeSnapshot } from "../factory/testFixtures";

const actions: WorkspaceRowActions = {
  onClick: (wsId) => useAppStore.getState().selectWorkspace(wsId),
  onContextMenu: () => {},
  onPointer: () => {},
  onStartRename: () => {},
  onRenameSubmit: () => {},
  onRenameCancel: () => {},
  onToggleCommands: () => {},
  onArchive: () => {},
  onRestore: () => {},
  onDelete: () => {},
};

// The sidebar's row renderer, minus drag and rename state.
const renderRow: SidebarRowRenderer = (ws, { dragEnabled, jumpNumber, lead, child }) => (
  <WorkspaceRow
    key={ws.id}
    workspaceId={ws.id}
    selected={useAppStore.getState().selectedWorkspaceId === ws.id}
    dragEnabled={dragEnabled}
    jumpNumber={jumpNumber}
    isDragging={false}
    dropPlacement={null}
    renaming={false}
    commandsExpanded={false}
    actions={actions}
    lead={lead}
    child={child}
  />
);

function session(workspaceId: string, needsAttention: boolean): ChatSession {
  return {
    id: `s-${workspaceId}`,
    workspace_id: workspaceId,
    session_id: null,
    name: "main",
    name_edited: false,
    turn_count: 0,
    sort_order: 0,
    status: "Active",
    created_at: "2026-01-01T00:00:00Z",
    archived_at: null,
    cli_invocation: null,
    agent_status: "Idle",
    needs_attention: needsAttention,
    attention_kind: needsAttention ? "Ask" : null,
  };
}

const factory = makeFactory("f1", "lead", { name: "Build factories" });
const lead = makeWorkspace("lead", { name: "lead-ws" });
const w1 = makeWorkspace("w1", { name: "worker-one", agent_status: "Running" });
const w2 = makeWorkspace("w2", { name: "worker-two" });

function seed(extra: Workspace[] = []) {
  useAppStore.setState({
    workspaces: [lead, w1, w2, ...extra],
    selectedWorkspaceId: null,
    factories: [factory],
    tasksByFactory: {
      f1: [
        makeTask("t1", "f1", "w1", { title: "Sidebar grouping", stage: "in_flight" }),
        makeTask("t2", "f1", "w2", { title: "", stage: "in_review", sort_order: 1 }),
        ...extra.map((ws, i) => makeTask(`tx${i}`, "f1", ws.id, { sort_order: 5 + i })),
      ],
    },
    runsByFactory: {
      f1: [makeRun("r1", "f1", "t1", { backend_id: "codex", role_kind: "implement" })],
    },
    factoryExpanded: {},
    factoryPortfolioRepoId: null,
    sessionsByWorkspace: {},
    unreadCompletions: new Set(),
    agentBackends: [],
  });
}

function factoryNode(): Extract<SidebarNode, { kind: "factory" }> {
  const s = useAppStore.getState();
  const node = buildSidebarTree(s.workspaces, s.factories, s.tasksByFactory)[0];
  if (node.kind !== "factory") throw new Error("expected a factory node");
  return node;
}

let root: Root;
let container: HTMLElement;

async function render() {
  await act(async () => {
    root.render(<FactoryGroup node={factoryNode()} renderRow={renderRow} dragEnabled />);
  });
}

function text(): string {
  return container.textContent ?? "";
}

function byLabel(label: string): HTMLElement {
  const el = container.querySelector<HTMLElement>(`[aria-label="${label}"]`);
  if (!el) throw new Error(`no element labelled ${label}`);
  return el;
}

async function click(el: Element) {
  await act(async () => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
}

describe("FactoryGroup", () => {
  beforeEach(() => {
    document.body.innerHTML = "";
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    seed();
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("is collapsed by default: the factory name shows, the workers do not", async () => {
    await render();
    expect(text()).toContain("Build factories");
    expect(text()).not.toContain("Sidebar grouping");
    expect(text()).not.toContain("worker-two");
    expect(byLabel("factory_expand_aria").getAttribute("aria-expanded")).toBe("false");
  });

  it("shows the running count over lead and workers, and the total while collapsed", async () => {
    await render();
    expect(text()).toContain("factory_running_pill:1");
    expect(text()).toContain("factory_workspace_count:3");
    expect(text()).not.toContain("factory_attention_pill");
  });

  it("expands to task titles with a role chip, falling back to the workspace name", async () => {
    await render();
    await click(byLabel("factory_expand_aria"));
    expect(useAppStore.getState().factoryExpanded).toEqual({ f1: true });
    expect(text()).toContain("Sidebar grouping");
    // Task with an empty title falls back to its workspace name.
    expect(text()).toContain("worker-two");
    // Active run: role and backend. No active run: the stage.
    expect(text()).toContain("role_kind.implement · codex");
    expect(text()).toContain("stage.in_review");
    // The count pill only shows while collapsed.
    expect(text()).not.toContain("factory_workspace_count");
  });

  it("opens the project's all-factories page when the header row is clicked, without selecting the lead", async () => {
    await render();
    await click(container.querySelector('[data-sidebar-workspace-id="lead"]')!);
    expect(useAppStore.getState().factoryPortfolioRepoId).toBe(factoryNode().factory.repository_id);
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
  });

  it("clicking a pill or the chevron does not open the all-factories page", async () => {
    await render();
    await click(byLabel("factory_expand_aria"));
    expect(useAppStore.getState().factoryPortfolioRepoId).toBeNull();
    expect(useAppStore.getState().factoryExpanded).toEqual({ f1: true });
  });

  it("selects a worker when its row is clicked", async () => {
    useAppStore.setState({ factoryExpanded: { f1: true } });
    await render();
    const row = [...container.querySelectorAll("div")].find(
      (d) => d.textContent?.includes("Sidebar grouping") && d.className.includes("wsItem"),
    )!;
    await click(row);
    expect(useAppStore.getState().selectedWorkspaceId).toBe("w1");
  });

  it("does not expand when a worker workspace is created through the store", async () => {
    // Render from the store, so the group reacts to what the real create
    // path writes: `addWorkspace`, then the factory refresh that links the
    // new task to its workspace.
    function Host() {
      const workspaces = useAppStore((s) => s.workspaces);
      const factories = useAppStore((s) => s.factories);
      const tasksByFactory = useAppStore((s) => s.tasksByFactory);
      const node = buildSidebarTree(workspaces, factories, tasksByFactory)[0];
      if (node.kind !== "factory") return null;
      return <FactoryGroup node={node} renderRow={renderRow} dragEnabled />;
    }
    await act(async () => root.render(<Host />));
    expect(text()).toContain("factory_workspace_count:3");

    const fresh = makeWorkspace("w3", { name: "worker-three" });
    const linked = [
      ...useAppStore.getState().tasksByFactory.f1,
      makeTask("t3", "f1", "w3", { title: "Third task", sort_order: 9 }),
    ];
    services.getFactory.mockResolvedValue(factory);
    services.listFactoryTasks.mockResolvedValue(linked);
    services.listFactoryRuns.mockResolvedValue([]);
    await act(async () => {
      useAppStore.getState().addWorkspace(fresh);
      useAppStore.getState().expandRepo("repo-1");
      await useAppStore.getState().handleFactoryUpdated({ factory_id: "f1" });
    });

    expect(useAppStore.getState().tasksByFactory.f1).toHaveLength(3);
    expect(useAppStore.getState().factoryExpanded).toEqual({});
    expect(text()).not.toContain("Third task");
    expect(text()).toContain("factory_workspace_count:4");
  });

  it("jumps to the first worker needing attention and opens the group", async () => {
    useAppStore.setState({
      sessionsByWorkspace: { w2: [session("w2", true)], lead: [session("lead", true)] },
    });
    await render();
    expect(text()).toContain("factory_attention_pill:2");
    await click(byLabel("factory_attention_pill_aria"));
    const state = useAppStore.getState();
    expect(state.selectedWorkspaceId).toBe("w2");
    expect(state.factoryExpanded).toEqual({ f1: true });
  });

  it("explains both counts in the attention pill's tooltip and label once the factory's needs-you count is known", async () => {
    useAppStore.setState({
      sessionsByWorkspace: { w2: [session("w2", true)], lead: [session("lead", true)] },
      statusByFactory: {
        f1: { ...makeSnapshot(), open_owner_actions_total: 3, active_runs: [] },
      },
    });
    await render();
    const pill = byLabel("factory_attention_pill_aria. factory_attention_pill_needs_you:2/3");
    expect(pill.getAttribute("title")).toBe("factory_attention_pill_needs_you:2/3");
    // What the pill counts is unchanged: sessions needing attention.
    expect(pill.textContent).toBe("factory_attention_pill:2");
  });

  it("trusts a cached overview count only while a reader keeps it fresh or it is under a minute old", async () => {
    vi.useFakeTimers();
    try {
      const { resetOverviewCache, refreshOverview } = await import("../factory/overview/useFactoryOverview");
      const { makeOverview } = await import("../factory/testFixtures");
      resetOverviewCache();
      services.getFactoryOverview.mockResolvedValue(makeOverview({ needs_you: [] }));
      useAppStore.setState({
        sessionsByWorkspace: { w2: [session("w2", true)] },
        statusByFactory: { f1: { ...makeSnapshot(), open_owner_actions_total: 3, active_runs: [] } },
      });
      await act(async () => {
        await refreshOverview("f1");
      });
      await render();
      // Fresh cache says 0 waiting.
      expect(byLabel("factory_attention_pill_aria. factory_attention_pill_needs_you:1/0")).toBeTruthy();
      // No reader is mounted and a minute passes: the snapshot's 3 wins.
      await act(async () => {
        vi.advanceTimersByTime(61_000);
      });
      expect(byLabel("factory_attention_pill_aria. factory_attention_pill_needs_you:1/3")).toBeTruthy();
    } finally {
      vi.useRealTimers();
      (await import("../factory/overview/useFactoryOverview")).resetOverviewCache();
    }
  });

  it("keeps the plain label and no tooltip while no status was read", async () => {
    useAppStore.setState({ sessionsByWorkspace: { lead: [session("lead", true)] }, statusByFactory: {} });
    await render();
    expect(byLabel("factory_attention_pill_aria").getAttribute("title")).toBeNull();
  });

  it("jumps to the lead when only the lead needs attention, without expanding", async () => {
    useAppStore.setState({ sessionsByWorkspace: { lead: [session("lead", true)] } });
    await render();
    await click(byLabel("factory_attention_pill_aria"));
    const state = useAppStore.getState();
    expect(state.selectedWorkspaceId).toBe("lead");
    expect(state.factoryExpanded).toEqual({});
  });

  it("toggling the chevron does not select the lead", async () => {
    await render();
    await click(byLabel("factory_expand_aria"));
    await click(byLabel("factory_collapse_aria"));
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
    expect(useAppStore.getState().factoryExpanded).toEqual({});
  });
});
