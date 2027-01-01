// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

const store = vi.hoisted(() => ({
  sidebarVisible: true,
  sidebarWidth: 260,
  setSidebarWidth: vi.fn(),
  rightSidebarVisible: true,
  rightSidebarWidth: 320,
  setRightSidebarWidth: vi.fn(),
  selectedWorkspaceId: null as string | null,
  diffSelectedFile: null as string | null,
  terminalViewByWorkspace: {} as Record<string, boolean>,
  activeTerminalTabId: {} as Record<string, number | null>,
  schedulerOpen: false,
  botHomeOpen: false,
  documentsOpen: false,
  claudetteChatOpen: false,
  claudetteChatDrawerOpen: false,
  documentPane: null as { documentId: string; version: number | null; compareTo: number | null } | null,
  settingsOpen: false,
  fuzzyFinderOpen: false,
  commandPaletteOpen: false,
  factories: [] as unknown[],
  tasksByFactory: {} as Record<string, unknown[]>,
  factoryViewTab: {} as Record<string, string>,
  setFactoryViewTab: vi.fn(),
}));

vi.mock("../../stores/useAppStore", () => ({
  selectActiveFileTabPath: () => null,
  useAppStore: <T,>(selector: (state: typeof store) => T): T => selector(store),
}));

vi.mock("../sidebar/Sidebar", () => ({ Sidebar: () => <div /> }));
vi.mock("../chat/ChatPanel", () => ({ ChatPanel: () => <div /> }));
vi.mock("../diff/DiffViewer", () => ({ DiffViewer: () => <div data-testid="diff-viewer" /> }));
vi.mock("../file-viewer/FileViewer", () => ({ FileViewer: () => <div /> }));
vi.mock("../terminal/TerminalPanel", () => ({
  TerminalPanel: () => <div data-testid="terminal-panel" />,
}));
vi.mock("../shared/WorkspacePanelHeader", () => ({ WorkspacePanelHeader: () => <div /> }));
vi.mock("../chat/SessionTabs", () => ({
  SessionTabs: () => <div data-testid="session-tabs" />,
}));
vi.mock("../scheduler/SchedulerPage", () => ({ SchedulerPage: () => <div /> }));
vi.mock("../right-sidebar/RightSidebar", () => ({
  RightSidebar: () => <div data-testid="right-sidebar" />,
}));
vi.mock("../documents/pane/DocumentPane", () => ({
  DocumentPane: ({ pane }: { pane: { documentId: string } }) => (
    <div data-testid="document-pane" data-document-id={pane.documentId} />
  ),
}));
vi.mock("../fuzzy-finder/FuzzyFinder", () => ({ FuzzyFinder: () => <div /> }));
vi.mock("../command-palette/CommandPalette", () => ({ CommandPalette: () => <div /> }));
vi.mock("./Dashboard", () => ({ Dashboard: () => <div /> }));
vi.mock("../modals/ModalRouter", () => ({ ModalRouter: () => <div /> }));
vi.mock("./AllowCodeRequestDialog", () => ({ AllowCodeRequestDialog: () => <div /> }));
vi.mock("../settings/SettingsPage", () => ({ SettingsPage: () => <div /> }));
vi.mock("./ResizeHandle", () => ({ ResizeHandle: () => <div /> }));
vi.mock("./UntrustedCodeBanner", () => ({
  UntrustedCodeBanner: ({ workspaceId }: { workspaceId: string }) => (
    <div data-testid="untrusted-code-banner">{workspaceId}</div>
  ),
}));
vi.mock("./Toast", () => ({ ToastContainer: () => <div /> }));
vi.mock("../shared/AppTooltip", () => ({ AppTooltip: () => <div /> }));
vi.mock("../../hooks/useSubagentRunSync", () => ({ useSubagentRunSync: () => {} }));
vi.mock("../../hooks/useFactorySync", () => ({ useFactorySync: vi.fn() }));
vi.mock("../../hooks/useAgentStream", () => ({ useAgentStream: vi.fn() }));
vi.mock("../../hooks/useWorkflowActivityStatus", () => ({
  useWorkflowActivityStatus: vi.fn(),
}));
vi.mock("../../hooks/useKeyboardShortcuts", () => ({ useKeyboardShortcuts: vi.fn() }));
vi.mock("../../hooks/useBranchRefresh", () => ({ useBranchRefresh: vi.fn() }));
vi.mock("../../hooks/useAutoUpdater", () => ({ useAutoUpdater: vi.fn() }));
vi.mock("../../hooks/useWorkspaceFileWatcher", () => ({ useWorkspaceFileWatcher: vi.fn() }));
vi.mock("../../hooks/useWorkspaceEnvironmentPreparation", () => ({
  useWorkspaceEnvironmentPreparation: vi.fn(),
}));
vi.mock("../bot-home/BotHomePage", () => ({
  BotHomePage: () => <div data-testid="bot-home" />,
}));
vi.mock("../documents/library/DocumentsLibrary", () => ({
  DocumentsLibrary: () => <div data-testid="documents-library" />,
}));
vi.mock("../app-chat/ClaudetteChatView", () => ({
  ClaudetteChatView: () => <div data-testid="claudette-chat-view" />,
}));
vi.mock("../app-chat/ClaudetteChatDrawer", () => ({
  ClaudetteChatDrawer: () => <div data-testid="claudette-chat-drawer" />,
}));
vi.mock("../../hooks/useDocumentsSync", () => ({ useDocumentsSync: vi.fn() }));
vi.mock("../../hooks/useWindowWork", () => ({ useWindowWork: vi.fn() }));
vi.mock("../../hooks/useAppChatStream", () => ({ useAppChatStream: vi.fn() }));
vi.mock("../chat/bots/workspaceTurn", () => ({ useWorkspaceTurns: vi.fn() }));
vi.mock("../../hooks/useQueuedMessageAutoDispatch", () => ({
  useQueuedMessageAutoDispatch: vi.fn(),
}));

import { AppLayout } from "./AppLayout";

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

async function renderAppLayout() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(<AppLayout />);
  });
  return container;
}

describe("AppLayout terminal owner", () => {
  afterEach(() => {
    for (const root of mountedRoots.splice(0)) {
      act(() => root.unmount());
    }
    for (const container of mountedContainers.splice(0)) {
      container.remove();
    }
    store.selectedWorkspaceId = null;
    store.terminalViewByWorkspace = {};
    store.activeTerminalTabId = {};
    store.documentsOpen = false;
    store.botHomeOpen = false;
    store.claudetteChatOpen = false;
    store.claudetteChatDrawerOpen = false;
    store.documentPane = null;
    store.diffSelectedFile = null;
  });

  it("keeps TerminalPanel mounted when no workspace is selected", async () => {
    const container = await renderAppLayout();

    expect(container.querySelector('[data-testid="terminal-panel"]')).not.toBeNull();
  });

  it("has one untrusted-code banner for every view of a workspace", async () => {
    const banner = '[data-testid="untrusted-code-banner"]';
    expect((await renderAppLayout()).querySelector(banner)).toBeNull();

    store.selectedWorkspaceId = "ws-1";
    for (const diffSelectedFile of [null, "a.ts"]) {
      store.diffSelectedFile = diffSelectedFile;
      const found = (await renderAppLayout()).querySelectorAll(banner);
      expect([...found].map((el) => el.textContent)).toEqual(["ws-1"]);
      expect(found[0].closest('[aria-hidden="true"]')).toBeNull();
    }
  });

  it("has no bottom terminal panel: the chat shows until a terminal tab is selected", async () => {
    store.selectedWorkspaceId = "ws-1";
    const container = await renderAppLayout();

    const view = container.querySelector('[data-testid="terminal-view"]');
    expect(view?.getAttribute("aria-hidden")).toBe("true");
    // Still mounted while hidden, so shells survive.
    expect(view?.querySelector('[data-testid="terminal-panel"]')).not.toBeNull();
  });

  it("shows the terminal view with the tab strip when a terminal tab is selected", async () => {
    store.selectedWorkspaceId = "ws-1";
    store.terminalViewByWorkspace = { "ws-1": true };
    store.activeTerminalTabId = { "ws-1": 4 };
    const container = await renderAppLayout();

    const view = container.querySelector('[data-testid="terminal-view"]');
    expect(view?.getAttribute("aria-hidden")).toBe("false");
    expect(view?.querySelector('[data-testid="session-tabs"]')).not.toBeNull();
    expect(view?.querySelector('[data-testid="terminal-panel"]')).not.toBeNull();
  });

  it("shows Bot Home without workspace panels and keeps the terminal mounted", async () => {
    store.selectedWorkspaceId = "ws-1";
    store.terminalViewByWorkspace = { "ws-1": true };
    store.activeTerminalTabId = { "ws-1": 4 };
    store.documentPane = { documentId: "d1", version: null, compareTo: null };
    store.botHomeOpen = true;
    const container = await renderAppLayout();

    expect(container.querySelector('[data-testid="bot-home"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="right-sidebar"]')).toBeNull();
    expect(container.querySelector('[data-testid="untrusted-code-banner"]')).toBeNull();
    expect(container.querySelector('[data-testid="document-pane"]')).toBeNull();
    const view = container.querySelector('[data-testid="terminal-view"]');
    expect(view?.getAttribute("aria-hidden")).toBe("true");
    expect(view?.querySelector('[data-testid="terminal-panel"]')).not.toBeNull();
  });

  it("shows the documents library in the center, hiding the terminal view", async () => {
    store.selectedWorkspaceId = "ws-1";
    store.documentsOpen = true;
    const container = await renderAppLayout();

    expect(container.querySelector('[data-testid="documents-library"]')).not.toBeNull();
    expect(
      container.querySelector('[data-testid="terminal-view"]')?.getAttribute("aria-hidden"),
    ).toBe("true");
    expect(container.querySelector('[data-testid="document-pane"]')).toBeNull();
  });

  it("shows the document pane beside the chat only with a workspace and a pane", async () => {
    store.selectedWorkspaceId = "ws-1";
    store.documentPane = { documentId: "d1", version: null, compareTo: null };
    let container = await renderAppLayout();
    expect(container.querySelector('[data-testid="document-pane"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="documents-library"]')).toBeNull();

    store.selectedWorkspaceId = null;
    container = await renderAppLayout();
    expect(container.querySelector('[data-testid="document-pane"]')).toBeNull();
  });

  it("keeps the document pane beside the diff view, left of the right sidebar", async () => {
    // The diff (or file) view replaces the chat in the center as before; the
    // pane stays to its right and the right sidebar stays at the far right.
    store.selectedWorkspaceId = "ws-1";
    store.diffSelectedFile = "src/a.ts";
    store.documentPane = { documentId: "d1", version: null, compareTo: null };
    const container = await renderAppLayout();

    const diff = container.querySelector('[data-testid="diff-viewer"]');
    const pane = container.querySelector('[data-testid="document-pane"]');
    const sidebar = container.querySelector('[data-testid="right-sidebar"]');
    expect(diff).not.toBeNull();
    expect(pane).not.toBeNull();
    expect(sidebar).not.toBeNull();
    const follows = (a: Element, b: Element) =>
      (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
    expect(follows(diff!, pane!)).toBe(true);
    expect(follows(pane!, sidebar!)).toBe(true);
  });

  it("shows Claudette Chat view in center and companion drawer over workspace", async () => {
    store.selectedWorkspaceId = "ws-1";
    store.claudetteChatOpen = true;
    let container = await renderAppLayout();
    expect(container.querySelector('[data-testid="claudette-chat-view"]')).not.toBeNull();
    expect(
      container.querySelector('[data-testid="terminal-view"]')?.getAttribute("aria-hidden"),
    ).toBe("true");

    store.claudetteChatOpen = false;
    store.claudetteChatDrawerOpen = true;
    container = await renderAppLayout();
    expect(container.querySelector('[data-testid="claudette-chat-drawer"]')).not.toBeNull();
  });
});
