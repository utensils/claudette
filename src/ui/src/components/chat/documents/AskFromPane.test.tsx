// @vitest-environment happy-dom

// "Ask about this" end to end inside the app: the real pane and frame, a
// selection posted as the frame, the bar from the pane's slot, the pill.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import "../../../i18n";
import type { DocumentRecord, DocumentVersion } from "../../../types/documents";
import type { Workspace } from "../../../types/workspace";
import { DRAFT_LIFECYCLE } from "../../documents/lifecycleFixture";

const docs = vi.hoisted(() => ({
  getDocument: vi.fn(),
  getDocumentVersion: vi.fn(),
  listDocumentVersions: vi.fn(),
}));
vi.mock("../../../services/tauri/documents", () => ({
  DOCUMENT_CHANGED_EVENT: "document-changed",
  ...docs,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn(async () => {}) }));

const { useAppStore } = await import("../../../stores/useAppStore");
const { DocumentPane } = await import("../../documents/pane/DocumentPane");
const { renderDocumentSelectionBar } = await import("./DocumentSelectionBar");

// happy-dom would otherwise try to load the frame's URL; give each frame a
// stand-in window so the test can post as the frame.
const happyDom = (window as unknown as { happyDOM?: { settings: { disableIframePageLoading: boolean } } })
  .happyDOM;
if (happyDom) happyDom.settings.disableIframePageLoading = true;
const frameWindows = new WeakMap<HTMLIFrameElement, object>();
Object.defineProperty(HTMLIFrameElement.prototype, "contentWindow", {
  configurable: true,
  get(this: HTMLIFrameElement) {
    let w = frameWindows.get(this);
    if (!w) {
      w = { frame: true };
      frameWindows.set(this, w);
    }
    return w;
  },
});

const ID = "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f";
const WS = "ws-a";
const SESSION = "s-1";

function record(): DocumentRecord {
  return {
    id: ID,
    title: "Checkout got slower",
    description: "",
    tags: [],
    current_version: 2,
    pinned: false,
    archived: false,
    provenance: {
      harness: null,
      repository_id: null,
      repository_name: null,
      workspace_id: WS,
      workspace_name: null,
      chat_session_id: SESSION,
      chat_message_id: null,
    },
    created_at: "2026-12-09T00:00:00Z",
    updated_at: "2026-12-09T00:00:00Z",
    ...DRAFT_LIFECYCLE,
  };
}

function version(n: number): DocumentVersion {
  return {
    id: `v-${n}`,
    document_id: ID,
    number: n,
    source: "mcp",
    restored_from: null,
    change_summary: null,
    author: record().provenance,
    byte_size: 10,
    word_count: 2,
    hosts: [],
    warnings: [],
    created_at: "2026-12-09T00:00:00Z",
  };
}

function workspace(): Workspace {
  return {
    id: WS,
    repository_id: "r1",
    name: "ws",
    branch_name: "branch",
    worktree_path: null,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
  };
}

function Slot() {
  const pane = useAppStore((s) => s.documentPane);
  return pane ? <DocumentPane pane={pane} renderSelectionActions={renderDocumentSelectionBar} /> : null;
}

async function flush() {
  await actUi(() => {});
  await actUi(() => {});
}

async function postSelection(source: unknown, quote: string, v = 2) {
  await actUi(() => {
    window.dispatchEvent(
      new MessageEvent("message", {
        data: { claudetteDoc: 1, kind: "selection", documentId: ID, version: v, quote },
        source: source as MessageEventSource,
        origin: "null",
      }),
    );
  });
}

function frameWindow() {
  return document.querySelector("iframe")!.contentWindow;
}

function bar() {
  return document.querySelector('[data-testid="document-pane-selection-slot"] [role="toolbar"]');
}

describe("Ask about this from the pane", () => {
  beforeEach(async () => {
    docs.getDocument.mockResolvedValue(record());
    docs.listDocumentVersions.mockResolvedValue([version(2), version(1)]);
    docs.getDocumentVersion.mockImplementation((_id: string, n: number) =>
      Promise.resolve({ version: version(n), html: "", text: "" }),
    );
    useAppStore.setState({
      composerDocRefs: {},
      workspaces: [workspace()],
      selectedWorkspaceId: WS,
      selectedSessionIdByWorkspaceId: { [WS]: SESSION },
      documentPane: null,
      documentPaneWorkspaceId: null,
    });
    await renderUi(<Slot />);
    await actUi(() => useAppStore.getState().openDocumentPane(ID, 2));
    await flush();
  });

  afterEach(cleanupUi);

  it("shows the bar for the frame's selection and adds a quoted pill", async () => {
    expect(bar()).toBeNull();
    await postSelection(frameWindow(), "840 ms after the autocomplete");
    expect(bar()).not.toBeNull();
    const ask = [...bar()!.querySelectorAll("button")].find((b) => b.textContent === "Ask about this")!;
    await actUi(() => ask.click());
    expect(useAppStore.getState().composerDocRefs[SESSION]).toMatchObject([
      { documentId: ID, version: 2, title: "Checkout got slower", quote: "840 ms after the autocomplete" },
    ]);
    expect(bar()).toBeNull();
  });

  it("ignores a selection that did not come from the frame, or names another version", async () => {
    await postSelection(window, "forged");
    expect(bar()).toBeNull();
    await postSelection(frameWindow(), "old version", 1);
    expect(bar()).toBeNull();
  });

  it("removes the bar when the selection clears or the version changes", async () => {
    await postSelection(frameWindow(), "q");
    expect(bar()).not.toBeNull();
    await postSelection(frameWindow(), "");
    expect(bar()).toBeNull();
    await postSelection(frameWindow(), "q");
    expect(bar()).not.toBeNull();
    await actUi(() => useAppStore.getState().openDocumentPane(ID, 1));
    await flush();
    expect(bar()).toBeNull();
  });
});
