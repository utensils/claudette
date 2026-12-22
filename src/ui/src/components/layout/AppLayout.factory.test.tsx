// @vitest-environment happy-dom

import { act, useEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  chatMounts: 0,
  chatUnmounts: 0,
  getFactoryStatus: vi.fn(),
  getFactoryUsage: vi.fn(),
  getFactoryInsights: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: "en" } }),
  initReactI18next: { type: "3rdParty", init: () => {} },
}));
vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return {
    ...actual,
    getFactoryStatus: mocks.getFactoryStatus,
    getFactoryUsage: mocks.getFactoryUsage,
    getFactoryInsights: mocks.getFactoryInsights,
  };
});
vi.mock("../sidebar/Sidebar", () => ({ Sidebar: () => <div /> }));
vi.mock("../chat/ChatPanel", () => ({
  ChatPanel: () => {
    useEffect(() => {
      mocks.chatMounts += 1;
      return () => {
        mocks.chatUnmounts += 1;
      };
    }, []);
    return <div data-testid="chat-panel" />;
  },
}));
vi.mock("../diff/DiffViewer", () => ({ DiffViewer: () => <div /> }));
vi.mock("../file-viewer/FileViewer", () => ({ FileViewer: () => <div /> }));
vi.mock("../terminal/TerminalPanel", () => ({ TerminalPanel: () => <div /> }));
vi.mock("../right-sidebar/RightSidebar", () => ({ RightSidebar: () => <div /> }));
vi.mock("../fuzzy-finder/FuzzyFinder", () => ({ FuzzyFinder: () => <div /> }));
vi.mock("../command-palette/CommandPalette", () => ({ CommandPalette: () => <div /> }));
vi.mock("./Dashboard", () => ({ Dashboard: () => <div data-testid="dashboard" /> }));
vi.mock("../factory/portfolio/PortfolioPage", () => ({
  PortfolioPage: ({ repositoryId }: { repositoryId: string }) => (
    <div data-testid="portfolio-page" data-repo={repositoryId} />
  ),
}));
vi.mock("../modals/ModalRouter", () => ({ ModalRouter: () => <div /> }));
vi.mock("./AllowCodeRequestDialog", () => ({ AllowCodeRequestDialog: () => <div /> }));
vi.mock("../settings/SettingsPage", () => ({ SettingsPage: () => <div /> }));
vi.mock("../scheduler/SchedulerPage", () => ({ SchedulerPage: () => <div /> }));
vi.mock("./ResizeHandle", () => ({ ResizeHandle: () => <div /> }));
vi.mock("./Toast", () => ({ ToastContainer: () => <div /> }));
vi.mock("../shared/AppTooltip", () => ({ AppTooltip: () => <div /> }));
vi.mock("../../hooks/useSubagentRunSync", () => ({ useSubagentRunSync: () => {} }));
vi.mock("../../hooks/useFactorySync", () => ({ useFactorySync: () => {} }));
vi.mock("../../hooks/useAgentStream", () => ({ useAgentStream: vi.fn() }));
vi.mock("../../hooks/useWorkflowActivityStatus", () => ({ useWorkflowActivityStatus: vi.fn() }));
vi.mock("../../hooks/useKeyboardShortcuts", () => ({ useKeyboardShortcuts: vi.fn() }));
vi.mock("../../hooks/useBranchRefresh", () => ({ useBranchRefresh: vi.fn() }));
vi.mock("../../hooks/useAutoUpdater", () => ({ useAutoUpdater: vi.fn() }));
vi.mock("../../hooks/useWorkspaceFileWatcher", () => ({ useWorkspaceFileWatcher: vi.fn() }));
vi.mock("../../hooks/useWorkspaceEnvironmentPreparation", () => ({
  useWorkspaceEnvironmentPreparation: vi.fn(),
}));
vi.mock("../../hooks/useQueuedMessageAutoDispatch", () => ({
  useQueuedMessageAutoDispatch: vi.fn(),
}));

import { useAppStore } from "../../stores/useAppStore";
import { makeFactory, makeSnapshot, makeSummary, makeTask, makeWorkspace } from "../factory/testFixtures";
import { AppLayout } from "./AppLayout";

const roots: Root[] = [];
const containers: HTMLElement[] = [];

async function render() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  roots.push(root);
  containers.push(container);
  await act(async () => {
    root.render(<AppLayout />);
  });
  return container;
}

/** Let the factory views, loaded lazily (T16), arrive and render. */
async function settleLazy() {
  await act(async () => {
    await Promise.all([
      import("../factory/overview/FactoryOverview"),
      import("../factory/FactoryBoard"),
      import("../factory/tracks/FactoryTracks"),
      import("../factory/dashboard/FactoryDashboard"),
    ]);
    await new Promise((r) => setTimeout(r, 0));
  });
}

async function select(id: string | null) {
  await act(async () => {
    useAppStore.getState().selectWorkspace(id);
  });
  await settleLazy();
}

const slot = (c: HTMLElement) => c.querySelector("[data-factory-chat-slot]");
const layer = (c: HTMLElement) => c.querySelector("[data-factory-board-layer]");

describe("AppLayout factory view", () => {
  beforeEach(() => {
    mocks.chatMounts = 0;
    mocks.chatUnmounts = 0;
    mocks.getFactoryStatus.mockReset();
    mocks.getFactoryUsage.mockReset();
    mocks.getFactoryInsights.mockReset();
    mocks.getFactoryInsights.mockResolvedValue({
      factory_id: "f1",
      by_run: [],
      lead_without_run: { turns: 0, cost: 0, estimated_cost: 0, unpriced_turns: 0, tokens: 0 },
      spend_by_hour: [],
      timeline: [],
    });
    mocks.getFactoryStatus.mockResolvedValue(
      makeSnapshot({ backlog: [makeSummary("t1", { title: "Write the board" })] }),
    );
    mocks.getFactoryUsage.mockResolvedValue({
      spent_usd: 0,
      estimated_usd: 0,
      input_tokens: 0,
      output_tokens: 0,
      cache_read_tokens: 0,
      by_role: [],
      by_task: [],
    });
    useAppStore.setState({
      selectedWorkspaceId: null,
      workspaces: [
        makeWorkspace("plain"),
        makeWorkspace("lead-f1"),
        makeWorkspace("worker-1"),
      ],
      factories: [makeFactory("f1")],
      tasksByFactory: {
        f1: [makeTask("t1", "f1", { stage: "in_flight", workspace_id: "worker-1", title: "Sidebar grouping" })],
      },
      runsByFactory: {},
      statusByFactory: {},
      usageByFactory: {},
      statusErrors: {},
      factoryErrors: {},
      factoryViewTab: {},
      insightsByFactory: {},
      insightsErrors: {},
    });
  });

  afterEach(() => {
    for (const root of roots.splice(0)) act(() => root.unmount());
    for (const c of containers.splice(0)) c.remove();
  });

  it("renders an ordinary workspace as before: the chat, no factory header, no breadcrumb", async () => {
    const c = await render();
    await select("plain");

    expect(c.querySelector('[data-testid="chat-panel"]')).not.toBeNull();
    expect(slot(c)?.getAttribute("data-factory-chat-slot")).toBe("visible");
    expect(c.querySelector("header")).toBeNull();
    expect(c.querySelector("nav")).toBeNull();
    expect(c.querySelector('[role="tabpanel"]')).toBeNull();
    expect(getFactoryStatusCalls()).toBe(0);
  });

  it("opens a lead workspace on the Overview tab, with the board mounted behind it", async () => {
    const c = await render();
    await select("lead-f1");

    expect(c.querySelector('[role="tab"][data-tab="overview"]')?.getAttribute("aria-selected")).toBe("true");
    expect(c.querySelector('[data-factory-view-layer="overview"]')?.getAttribute("data-visible")).toBe("true");
    expect(layer(c)?.getAttribute("data-factory-board-layer")).toBe("hidden");
  });

  it("shows a lead workspace's board when it is the selected tab and switches to chat without unmounting it", async () => {
    useAppStore.setState({ factoryViewTab: { f1: "board" } });
    const c = await render();
    await select("lead-f1");

    expect(c.querySelector("header h2")?.textContent).toBe("Build factories");
    const boardTab = c.querySelector<HTMLButtonElement>('[role="tab"][data-tab="board"]')!;
    expect(boardTab.getAttribute("aria-selected")).toBe("true");
    expect(c.querySelector('[role="tabpanel"]')).not.toBeNull();
    expect(c.textContent).toContain("Write the board");
    // The chat is mounted but hidden behind the board.
    expect(c.querySelector('[data-testid="chat-panel"]')).not.toBeNull();
    expect(slot(c)?.getAttribute("data-factory-chat-slot")).toBe("hidden");
    // Hidden as the other panels are (laid out, invisible, inert), never display:none.
    expect(slot(c)?.getAttribute("aria-hidden")).toBe("true");
    expect(slot(c)?.className).toContain("chatSlotHidden");
    expect(mocks.chatMounts).toBe(1);

    await act(async () => {
      c.querySelector<HTMLButtonElement>('[role="tab"][data-tab="chat"]')!.click();
    });

    expect(layer(c)?.getAttribute("data-factory-board-layer")).toBe("hidden");
    expect(layer(c)?.getAttribute("aria-hidden")).toBe("true");
    expect(slot(c)?.getAttribute("data-factory-chat-slot")).toBe("visible");
    expect(slot(c)?.hasAttribute("aria-hidden")).toBe(false);
    expect(useAppStore.getState().factoryViewTab).toEqual({ f1: "chat" });
    // One mount and no unmount across the switch: the same chat instance.
    expect(mocks.chatMounts).toBe(1);
    expect(mocks.chatUnmounts).toBe(0);
  });

  it("lays an ordinary workspace's chat out as the pane's own child: every wrapper makes no box", async () => {
    const c = await render();
    await select("plain");
    const css = readFileSync(join(__dirname, "../factory/FactoryView.module.css"), "utf8");
    const rule = (name: string) =>
      css
        .match(new RegExp(`\\.${name}\\s*\\{([^}]*)\\}`))![1]
        .replace(/\/\*[^]*?\*\//g, "")
        .trim();
    const chat = c.querySelector('[data-testid="chat-panel"]')!;
    const wrappers: string[] = [];
    let el = chat.parentElement!;
    while (!el.className.includes("contentPanel")) {
      wrappers.push(el.className);
      el = el.parentElement!;
    }
    // The frame's body and the chat slot, both layout-transparent.
    expect(wrappers).toHaveLength(2);
    expect(wrappers[0]).toContain("chatSlot");
    expect(wrappers[1]).toContain("bodyPlain");
    for (const name of ["chatSlot", "bodyPlain"]) {
      expect(rule(name)).toBe("display: contents;");
    }
    // A factory workspace gets the real body, with the same chat instance.
    await select("worker-1");
    expect(c.querySelector('[data-factory-frame="worker"]')?.className).not.toContain("bodyPlain");
    await select("plain");
    expect(c.querySelector('[data-factory-frame="none"]')?.className).toContain("bodyPlain");
    expect(mocks.chatMounts).toBe(1);
    expect(mocks.chatUnmounts).toBe(0);
  });

  it("keeps the hidden chat laid out: its hidden style hides with visibility, not display", () => {
    const css = readFileSync(join(__dirname, "../factory/FactoryView.module.css"), "utf8");
    const rule = (name: string) => css.match(new RegExp(`\\.${name}\\s*\\{([^}]*)\\}`))![1];
    expect(rule("chatSlotHidden")).toMatch(/visibility:\s*hidden/);
    expect(rule("chatSlotHidden")).not.toMatch(/display:\s*none/);
    expect(rule("boardLayerHidden")).toMatch(/visibility:\s*hidden/);
  });

  it("keeps the board mounted on the chat tab so an open drawer survives a tab switch", async () => {
    // Start on the board: the Overview, the default tab, loads the status too.
    useAppStore.setState({ factoryViewTab: { f1: "board" } });
    const c = await render();
    await select("lead-f1");
    await act(async () => {
      c.querySelector<HTMLButtonElement>('li[data-task-id="t1"] button')!.click();
    });
    expect(c.querySelector('[role="dialog"]')).not.toBeNull();

    await act(async () => {
      c.querySelector<HTMLButtonElement>('[role="tab"][data-tab="chat"]')!.click();
    });
    await act(async () => {
      c.querySelector<HTMLButtonElement>('[role="tab"][data-tab="board"]')!.click();
    });

    expect(c.querySelector('[role="dialog"]')).not.toBeNull();
    expect(mocks.getFactoryStatus).toHaveBeenCalledTimes(1);
  });

  it("shows Tracks and Dashboard over the hidden chat, mounting each once and keeping it mounted", async () => {
    const c = await render();
    await select("lead-f1");
    const view = (name: string) => c.querySelector<HTMLElement>(`[data-factory-view-layer="${name}"]`);
    const tab = (name: string) => c.querySelector<HTMLButtonElement>(`[role="tab"][data-tab="${name}"]`)!;
    // Not opened yet: not mounted.
    expect(view("tracks")).toBeNull();
    expect(view("dashboard")).toBeNull();

    await act(async () => tab("tracks").click());
    await settleLazy();
    expect(view("tracks")?.getAttribute("data-visible")).toBe("true");
    expect(view("tracks")?.hasAttribute("aria-hidden")).toBe(false);
    expect(slot(c)?.getAttribute("data-factory-chat-slot")).toBe("hidden");
    expect(layer(c)?.getAttribute("data-factory-board-layer")).toBe("hidden");
    expect(mocks.getFactoryInsights).toHaveBeenCalledWith("f1");

    await act(async () => tab("dashboard").click());
    await settleLazy();
    expect(view("dashboard")?.getAttribute("data-visible")).toBe("true");
    // Tracks stays mounted, hidden the same way as the board.
    expect(view("tracks")?.getAttribute("data-visible")).toBe("false");
    expect(view("tracks")?.getAttribute("aria-hidden")).toBe("true");
    expect(view("tracks")?.className).toContain("boardLayerHidden");

    await act(async () => tab("chat").click());
    expect(slot(c)?.getAttribute("data-factory-chat-slot")).toBe("visible");
    expect(view("tracks")).not.toBeNull();
    expect(view("dashboard")).not.toBeNull();
    expect(useAppStore.getState().factoryViewTab).toEqual({ f1: "chat" });
    expect(mocks.chatMounts).toBe(1);
    expect(mocks.chatUnmounts).toBe(0);
  });

  it("keeps one chat instance when moving between ordinary, lead and worker workspaces", async () => {
    const c = await render();
    await select("plain");
    await select("lead-f1");
    await select("worker-1");
    await select("plain");

    expect(c.querySelector('[data-testid="chat-panel"]')).not.toBeNull();
    expect(mocks.chatMounts).toBe(1);
    expect(mocks.chatUnmounts).toBe(0);
  });

  it("shows a one-line breadcrumb above a worker's chat, and the factory name opens the board", async () => {
    const c = await render();
    await select("worker-1");

    const nav = c.querySelector("nav")!;
    expect(nav.textContent).toContain("Build factories");
    expect(nav.textContent).toContain("Sidebar grouping");
    expect(c.querySelector("header")).toBeNull();
    expect(slot(c)?.getAttribute("data-factory-chat-slot")).toBe("visible");

    useAppStore.getState().setFactoryViewTab("f1", "chat");
    await act(async () => {
      nav.querySelector<HTMLButtonElement>("button")!.click();
    });

    expect(useAppStore.getState().selectedWorkspaceId).toBe("lead-f1");
    expect(useAppStore.getState().factoryViewTab.f1).toBe("board");
    expect(c.querySelector('[role="tabpanel"]')).not.toBeNull();
  });

  it("shows the all-factories page for a repository instead of the Dashboard, until a workspace is selected", async () => {
    const c = await render();
    await select(null);
    expect(c.querySelector('[data-testid="dashboard"]')).not.toBeNull();
    await act(async () => {
      useAppStore.getState().openFactoryPortfolio("repo-1");
    });
    expect(c.querySelector('[data-testid="portfolio-page"]')?.getAttribute("data-repo")).toBe("repo-1");
    expect(c.querySelector('[data-testid="dashboard"]')).toBeNull();
    await select("plain");
    expect(c.querySelector('[data-testid="portfolio-page"]')).toBeNull();
    expect(useAppStore.getState().factoryPortfolioRepoId).toBeNull();
    // Back to the Dashboard does not bring the page back.
    await act(async () => {
      useAppStore.getState().goToDashboard();
    });
    expect(c.querySelector('[data-testid="portfolio-page"]')).toBeNull();
    expect(c.querySelector('[data-testid="dashboard"]')).not.toBeNull();
  });

  it("collapses and expands the right sidebar from the factory header", async () => {
    useAppStore.setState({ rightSidebarVisible: true });
    const c = await render();
    await select("lead-f1");

    const toggle = c.querySelector<HTMLButtonElement>('header button[aria-label="panel_toggle_changes"]');
    expect(toggle).not.toBeNull();
    expect(toggle?.getAttribute("aria-pressed")).toBe("true");

    await act(async () => {
      toggle!.click();
    });
    expect(useAppStore.getState().rightSidebarVisible).toBe(false);
    expect(toggle?.getAttribute("aria-pressed")).toBe("false");

    await act(async () => {
      toggle!.click();
    });
    expect(useAppStore.getState().rightSidebarVisible).toBe(true);
    expect(toggle?.getAttribute("aria-pressed")).toBe("true");
  });
});

function getFactoryStatusCalls() {
  return mocks.getFactoryStatus.mock.calls.length;
}
