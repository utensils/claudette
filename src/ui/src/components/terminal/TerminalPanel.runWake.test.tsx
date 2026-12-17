// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const closePty = vi.fn((..._args: unknown[]) => Promise.resolve());
const spawnPty = vi.fn((..._args: unknown[]) => Promise.resolve(7));

vi.mock("../../services/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/tauri")>()),
  spawnPty: (...args: unknown[]) => spawnPty(...args),
  listTerminalTabs: vi.fn((ws: string) =>
    Promise.resolve([
      {
        id: ws === "ws-a" ? 1 : 2,
        workspace_id: ws,
        title: "Terminal",
        is_script_output: false,
        sort_order: 0,
        created_at: "",
      },
    ]),
  ),
  writePty: vi.fn(),
  resizePty: vi.fn(() => Promise.resolve()),
  closePty: (...args: unknown[]) => closePty(...args),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("./terminalTabActions", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./terminalTabActions")>()),
  waitForWorkspaceEnvironment: vi.fn(() => Promise.resolve()),
}));
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    unicode = { activeVersion: "" };
    options: Record<string, unknown> = {};
    cols = 80;
    rows = 24;
    buffer = { active: { baseY: 0, cursorY: 0 } };
    loadAddon() {}
    open() {}
    write() {}
    scrollToBottom() {}
    scrollLines() {}
    clear() {}
    refresh() {}
    resize() {}
    scrollToLine() {}
    selectAll() {}
    clearSelection() {}
    paste() {}
    blur() {}
    onScroll() {
      return { dispose() {} };
    }
    onCursorMove() {
      return { dispose() {} };
    }
    onRender() {
      return { dispose() {} };
    }
    onTitleChange() {
      return { dispose() {} };
    }
    focus() {}
    dispose() {}
    onData() {}
    onResize() {}
    onSelectionChange() {}
    attachCustomKeyEventHandler() {}
    getSelection() {
      return "";
    }
    hasSelection() {
      return false;
    }
  },
}));
vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    fit() {}
    proposeDimensions() {
      return { cols: 80, rows: 24 };
    }
  },
}));
vi.mock("@xterm/addon-search", () => ({ SearchAddon: class {} }));
vi.mock("@xterm/addon-unicode11", () => ({ Unicode11Addon: class {} }));
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));

import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import type { Workspace } from "../../types/workspace";
import type { TerminalTab } from "../../types/terminal";
import { TerminalPanel } from "./TerminalPanel";

const WS_A = "ws-a";
const WS_B = "ws-b";

function makeWorkspace(id: string, overrides: Partial<Workspace> = {}): Workspace {
  return {
    id,
    repository_id: "repo",
    name: id,
    branch_name: `br-${id}`,
    worktree_path: `/tmp/${id}`,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "",
    sort_order: 0,
    input_values: null,
    sleeping: false,
    remote_connection_id: null,
    ...overrides,
  } as Workspace;
}

function makeTab(id: number, workspaceId: string): TerminalTab {
  return {
    id,
    workspace_id: workspaceId,
    title: `Terminal ${id}`,
    is_script_output: false,
    sort_order: id,
    created_at: "",
  };
}

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLElement;

async function settle() {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
}

beforeEach(() => {
  spawnPty.mockClear();
  closePty.mockClear();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  useAppStore.setState({
    selectedWorkspaceId: WS_B,
    workspaces: [makeWorkspace(WS_A), makeWorkspace(WS_B)],
    terminalTabs: { [WS_A]: [makeTab(1, WS_A)], [WS_B]: [makeTab(2, WS_B)] },
    activeTerminalTabId: { [WS_A]: 1, [WS_B]: 2 },
    terminalViewByWorkspace: { [WS_A]: true, [WS_B]: true },
    revealedTerminalTabIds: { [WS_A]: [1], [WS_B]: [2] },
  });
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("TerminalPanel run wake", () => {
  it("spawns no shell in a run-woken workspace until it is selected", async () => {
    act(() => root.render(<TerminalPanel />));
    await settle();
    expect(spawnPty).toHaveBeenCalledTimes(1);
    expect(spawnPty.mock.calls[0][2]).toBe(WS_B);

    // B goes to sleep with A selected: its shell closes, its tab is kept.
    await act(async () => {
      useAppStore.setState((s) => ({
        selectedWorkspaceId: WS_A,
        workspaces: s.workspaces.map((w) => (w.id === WS_B ? { ...w, sleeping: true } : w)),
      }));
    });
    await settle();
    spawnPty.mockClear();

    // A scheduled run wakes B: sleeping clears, the marker is set.
    await act(async () => {
      useAppStore.setState((s) => ({
        workspaces: s.workspaces.map((w) =>
          w.id === WS_B
            ? { ...w, sleeping: false, woken_for_run_at: "2026-12-17T10:00:00Z" }
            : w,
        ),
      }));
    });
    await settle();
    expect(spawnPty.mock.calls.filter((c) => c[2] === WS_B)).toHaveLength(0);

    // The user opens it: terminals come back.
    await act(async () => {
      useAppStore.setState({ selectedWorkspaceId: WS_B });
    });
    await settle();
    expect(spawnPty.mock.calls.filter((c) => c[2] === WS_B)).toHaveLength(1);
  });

  const WOKEN = "2026-12-17T10:00:00Z";

  function wakeForRun(id: string) {
    useAppStore.setState((s) => ({
      workspaces: s.workspaces.map((w) => (w.id === id ? { ...w, woken_for_run_at: WOKEN } : w)),
    }));
  }

  it("keeps the shells of an opened run-woken workspace when the user switches away", async () => {
    await act(async () => wakeForRun(WS_B));
    act(() => root.render(<TerminalPanel />));
    await settle();
    expect(spawnPty.mock.calls.filter((c) => c[2] === WS_B)).toHaveLength(1);

    await act(async () => {
      useAppStore.setState({ selectedWorkspaceId: WS_A });
    });
    await settle();
    expect(closePty).not.toHaveBeenCalled();
    expect(useAppStore.getState().terminalTabs[WS_B]?.map((t) => t.id)).toEqual([2]);
  });

  it("still runs a composer command queued for a run-woken workspace the user left", async () => {
    // B is run-woken and selected with no terminal view yet; the composer
    // queues a shell command, then the user switches away mid-dispatch.
    await act(async () => {
      wakeForRun(WS_B);
      useAppStore.setState({ terminalViewByWorkspace: {}, activeTerminalTabId: {} });
    });
    act(() => root.render(<TerminalPanel />));
    await settle();
    expect(spawnPty).not.toHaveBeenCalled();

    await act(async () => {
      useAppStore.getState().enqueueTerminalCommand(WS_B, "npm run dev");
      useAppStore.setState({ selectedWorkspaceId: WS_A });
    });
    await settle();
    expect(spawnPty.mock.calls.filter((c) => c[2] === WS_B)).toHaveLength(1);
  });
});
