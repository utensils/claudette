// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import "../../../i18n";
import type {
  DocumentChangedPayload,
  DocumentRecord,
  DocumentVersion,
} from "../../../types/documents";
import { DRAFT_LIFECYCLE } from "../lifecycleFixture";

const docs = vi.hoisted(() => ({
  getDocument: vi.fn(),
  getDocumentVersion: vi.fn(),
  listDocumentVersions: vi.fn(),
  getDocumentExportFileName: vi.fn(),
  exportDocumentHtml: vi.fn(),
  openDocumentInBrowser: vi.fn(),
  setDocumentPinned: vi.fn(),
  setDocumentArchived: vi.fn(),
  acceptDocument: vi.fn(),
}));
vi.mock("../../../services/tauri/documents", () => ({
  DOCUMENT_CHANGED_EVENT: "document-changed",
  ...docs,
}));

const events = vi.hoisted(() => ({
  handlers: [] as ((e: { payload: unknown }) => void)[],
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (_name: string, handler: (e: { payload: unknown }) => void) => {
    events.handlers.push(handler);
    return Promise.resolve(() => {
      events.handlers = events.handlers.filter((h) => h !== handler);
    });
  },
}));

const core = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => core);

const dialog = vi.hoisted(() => ({ save: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => dialog);

const { useAppStore } = await import("../../../stores/useAppStore");
const { DocumentPane } = await import("./DocumentPane");
const { MessageMarkdown } = await import("../../chat/MessageMarkdown");
const { makeWorkspace } = await import("../../sidebar/sidebarTreeFixtures");
const { openDocumentBesideChat } = await import("../../chat/documents/docCardActions");

// happy-dom would otherwise try to load the frame's URL.
const happyDom = (window as unknown as { happyDOM?: { settings: { disableIframePageLoading: boolean } } })
  .happyDOM;
if (happyDom) happyDom.settings.disableIframePageLoading = true;

// With loading disabled happy-dom gives frames no window; give each frame
// element a stand-in so a test can post as the frame (identity is all the
// frame checks).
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

function record(current: number, extra: Partial<DocumentRecord> = {}): DocumentRecord {
  return {
    id: ID,
    title: "Checkout got slower",
    description: "",
    tags: [],
    current_version: current,
    pinned: false,
    archived: false,
    provenance: {
      harness: null,
      repository_id: null,
      repository_name: null,
      workspace_id: "ws-a",
      workspace_name: null,
      chat_session_id: "s-1",
      chat_message_id: null,
    },
    created_at: "2026-12-09T00:00:00Z",
    updated_at: "2026-12-09T00:00:00Z",
    ...DRAFT_LIFECYCLE,
    ...extra,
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
    author: record(n).provenance,
    byte_size: 10,
    word_count: 2,
    hosts: [],
    warnings: [],
    created_at: "2026-12-09T00:00:00Z",
  };
}

let current = 2;

async function flush() {
  await actUi(() => {});
  await actUi(() => {});
}

async function emit(payload: Partial<DocumentChangedPayload>) {
  current = payload.version ?? current;
  await actUi(() => {
    for (const h of events.handlers) {
      h({
        payload: {
          document_id: ID,
          version: current,
          kind: "edited",
          chat_session_id: "s-1",
          workspace_id: "ws-a",
          ...payload,
        },
      });
    }
  });
  await flush();
}

/** The layout row: the center view, then the pane, as in `AppLayout`. */
async function renderPane() {
  const { container } = await renderUi(
    <div data-testid="row">
      <div data-testid="center">
        <button type="button" data-testid="trigger">
          Open
        </button>
        <textarea data-chat-input data-testid="composer" />
      </div>
      <Slot />
    </div>,
  );
  await flush();
  return container;
}

function Slot() {
  const pane = useAppStore((s) => s.documentPane);
  return pane ? <DocumentPane pane={pane} /> : null;
}

/** Focus the trigger, then open the pane from it, as a card does. */
async function openFromTrigger(container: HTMLElement, v: number | null = null) {
  const trigger = container.querySelector<HTMLButtonElement>('[data-testid="trigger"]')!;
  trigger.focus();
  await actUi(() => useAppStore.getState().openDocumentPane(ID, v));
  await flush();
  return trigger;
}

function pane(): HTMLElement | null {
  return document.querySelector('[data-testid="document-pane"]');
}

function buttonByLabel(label: string): HTMLButtonElement {
  const found = document.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
  if (!found) throw new Error(`no button labelled ${label}`);
  return found;
}

function frameSrc(): string | null {
  return document.querySelector("iframe")?.getAttribute("src") ?? null;
}

function key(target: Element, k: string) {
  target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));
}

let savedResizeObserver: typeof ResizeObserver | undefined;

beforeEach(() => {
  current = 2;
  events.handlers = [];
  for (const fn of Object.values(docs)) fn.mockReset();
  dialog.save.mockReset();
  core.invoke.mockReset();
  core.invoke.mockResolvedValue(undefined);
  useAppStore.setState({ toasts: [], workspaces: [] });
  docs.getDocument.mockImplementation(() => Promise.resolve(record(current)));
  docs.listDocumentVersions.mockImplementation(() =>
    Promise.resolve(Array.from({ length: current }, (_, i) => version(current - i))),
  );
  docs.getDocumentVersion.mockImplementation((_id: string, n: number) =>
    Promise.resolve({ version: version(n), html: "", text: "" }),
  );
  docs.openDocumentInBrowser.mockResolvedValue(undefined);
  docs.setDocumentPinned.mockResolvedValue({ document: record(current), warnings: [] });
  useAppStore.setState({
    selectedWorkspaceId: "ws-a",
    selectedSessionIdByWorkspaceId: { "ws-a": "s-1" },
    documentPane: null,
    documentPaneWorkspaceId: null,
    documentPaneWidth: 520,
    documentsOpen: false,
    openDocument: null,
  });
  // No layout engine: without a ResizeObserver the pane stays beside the
  // center view. Tests of the narrow layout install their own.
  savedResizeObserver = globalThis.ResizeObserver;
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver = undefined;
});

afterEach(async () => {
  await cleanupUi();
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver = savedResizeObserver;
});

it("displays the older version linked from chat in the document frame", async () => {
  const { container } = await renderUi(
    <>
      <MessageMarkdown content={`[Read the investigation](claudette-doc://${ID}/v1)`} />
      <Slot />
    </>,
  );
  await actUi(() => container.querySelector<HTMLButtonElement>('[role="link"]')?.click());
  await flush();
  expect(frameSrc()).toContain(`${ID}/v1`);
  expect(docs.openDocumentInBrowser).not.toHaveBeenCalled();
});

describe("DocumentPane keyboard and focus", () => {
  it("moves focus into the pane on open and back to the trigger on close", async () => {
    const container = await renderPane();
    const trigger = await openFromTrigger(container);

    expect(pane()).not.toBeNull();
    expect(document.activeElement).toBe(pane());
    expect(pane()?.getAttribute("aria-labelledby")).toBeTruthy();
    expect(document.getElementById(pane()!.getAttribute("aria-labelledby")!)?.textContent).toBe(
      "Checkout got slower",
    );

    await actUi(() => buttonByLabel("Close document").click());
    expect(pane()).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("closes on Escape from inside the pane and returns focus", async () => {
    const container = await renderPane();
    const trigger = await openFromTrigger(container);
    const history = buttonByLabel("History");
    history.focus();

    // The app's global Escape (stop the agent, clear the diff) listens on
    // window; an Escape the pane handled must not reach it.
    const globalEscape = vi.fn();
    window.addEventListener("keydown", globalEscape);
    try {
      await actUi(() => key(history, "Escape"));
    } finally {
      window.removeEventListener("keydown", globalEscape);
    }
    expect(pane()).toBeNull();
    expect(document.activeElement).toBe(trigger);
    expect(globalEscape).not.toHaveBeenCalled();
  });

  it("ignores Escape outside the pane", async () => {
    const container = await renderPane();
    const trigger = await openFromTrigger(container);
    trigger.focus();

    await actUi(() => key(trigger, "Escape"));
    expect(pane()).not.toBeNull();
  });

  it("labels every header control", async () => {
    const container = await renderPane();
    await openFromTrigger(container);
    const buttons = [...pane()!.querySelectorAll("header button")];
    expect(buttons.length).toBeGreaterThanOrEqual(6);
    for (const b of buttons) {
      const name = b.getAttribute("aria-label") ?? b.textContent;
      expect(name?.trim()).toBeTruthy();
    }
  });

  it("switches versions with the keyboard; Escape in the menu closes only the menu", async () => {
    const container = await renderPane();
    await openFromTrigger(container);
    expect(frameSrc()).toMatch(new RegExp(`${ID}/v2$`));

    const chip = buttonByLabel("Version 2. Choose a version");
    await actUi(() => chip.click());
    await flush();
    const items = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')];
    expect(items.map((i) => i.textContent)).toEqual(["v2 (latest)", "v1"]);
    expect(document.activeElement).toBe(items[0]);

    await actUi(() => key(items[0], "Escape"));
    expect(document.querySelector('[role="menu"]')).toBeNull();
    expect(pane()).not.toBeNull();
    expect(document.activeElement).toBe(chip);

    await actUi(() => chip.click());
    await flush();
    const v1 = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')][1];
    await actUi(() => v1.click());
    await flush();
    expect(useAppStore.getState().documentPane?.version).toBe(1);
    expect(frameSrc()).toMatch(new RegExp(`${ID}/v1$`));
  });
});

describe("DocumentPane newer versions", () => {
  it("moves to a new version from this session when showing the latest", async () => {
    const container = await renderPane();
    await openFromTrigger(container, 2);

    await emit({ version: 3, chat_session_id: "s-1" });

    expect(useAppStore.getState().documentPane?.version).toBeNull();
    expect(frameSrc()).toMatch(new RegExp(`${ID}/v3$`));
    expect(document.querySelector('[data-testid="document-pane-newer"]')).toBeNull();
  });

  it("shows the quiet control instead when an older version is on screen", async () => {
    const container = await renderPane();
    await openFromTrigger(container, 1);

    await emit({ version: 3, chat_session_id: "s-1" });

    expect(useAppStore.getState().documentPane?.version).toBe(1);
    expect(frameSrc()).toMatch(new RegExp(`${ID}/v1$`));
    const newer = document.querySelector<HTMLButtonElement>('[data-testid="document-pane-newer"]');
    expect(newer?.textContent).toBe("Newer version available (v3)");

    await actUi(() => newer!.click());
    await flush();
    expect(frameSrc()).toMatch(new RegExp(`${ID}/v3$`));
    expect(document.querySelector('[data-testid="document-pane-newer"]')).toBeNull();
  });

  it("stays put for a new version from another session", async () => {
    const container = await renderPane();
    await openFromTrigger(container);

    await emit({ version: 3, chat_session_id: "s-other" });

    expect(useAppStore.getState().documentPane?.version).toBe(2);
    expect(frameSrc()).toMatch(new RegExp(`${ID}/v2$`));
    expect(document.querySelector('[data-testid="document-pane-newer"]')).not.toBeNull();
  });
});

describe("DocumentPane source view", () => {
  it("shows the HTML as text and never parses it in the app origin", async () => {
    const hostile =
      '<img src="x" onerror="window.__pwned=1"><script>window.__pwned=2</script>' +
      '<iframe src="https://example.com"></iframe><b>bold</b>';
    docs.getDocumentVersion.mockResolvedValue({ version: version(2), html: hostile, text: "" });
    const container = await renderPane();
    await openFromTrigger(container);

    await actUi(() => buttonByLabel("View source").click());
    await flush();

    const source = document.querySelector('[data-testid="document-pane-source"]');
    expect(source?.textContent).toBe(hostile);
    expect(source?.children.length).toBe(0);
    for (const tag of ["img", "script", "iframe", "b"]) {
      expect(pane()!.querySelector(tag)).toBeNull();
    }
    expect((window as { __pwned?: number }).__pwned).toBeUndefined();
    expect(buttonByLabel("View source").getAttribute("aria-pressed")).toBe("true");
  });
});

describe("DocumentPane reloads", () => {
  it("does not advance a following pane when Pin's reload reports a newer version", async () => {
    const container = await renderPane();
    await openFromTrigger(container);
    expect(frameSrc()).toMatch(new RegExp(`${ID}/v2$`));

    current = 3; // another session wrote v3; its event has not arrived
    await actUi(() => buttonByLabel("More actions").click());
    const pin = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find(
      (i) => i.textContent === "Pin",
    )!;
    await actUi(() => pin.click());
    await flush();

    expect(frameSrc()).toMatch(new RegExp(`${ID}/v2$`));
    expect(document.querySelector('[data-testid="document-pane-newer"]')?.textContent).toBe(
      "Newer version available (v3)",
    );
  });

  it("does not advance on a meta event whose reload reports a newer version", async () => {
    const container = await renderPane();
    await openFromTrigger(container);

    await emit({ kind: "meta", version: 3, chat_session_id: null });

    expect(frameSrc()).toMatch(new RegExp(`${ID}/v2$`));
    expect(document.querySelector('[data-testid="document-pane-newer"]')).not.toBeNull();
  });

  it("ends on v4 after a this-session burst v3, v4 even when a reload runs ahead", async () => {
    const container = await renderPane();
    await openFromTrigger(container);
    // Every reload from here on already sees v4.
    docs.getDocument.mockImplementation(() => Promise.resolve(record(4)));

    await emit({ version: 3 });
    await emit({ version: 4 });

    expect(useAppStore.getState().documentPane?.version).toBeNull();
    expect(frameSrc()).toMatch(new RegExp(`${ID}/v4$`));
    expect(document.querySelector('[data-testid="document-pane-newer"]')).toBeNull();
  });
});

describe("DocumentPane frame sizing", () => {
  it("fills the pane body and ignores the document's height messages", async () => {
    const container = await renderPane();
    await openFromTrigger(container);
    const frame = document.querySelector("iframe")!;
    expect(frame.className).not.toMatch(/auto/);

    await actUi(() => {
      window.dispatchEvent(
        new MessageEvent("message", {
          data: { claudetteDoc: 1, kind: "height", documentId: ID, version: 2, height: 5000 },
          source: frame.contentWindow as MessageEventSource,
          origin: "null",
        }),
      );
    });
    expect(frame.style.height).toBe("");
  });
});

describe("DocumentPane opened from a chat card", () => {
  async function renderWithCard() {
    const { container } = await renderUi(
      <div>
        <div data-testid="center">
          <button
            type="button"
            data-testid="card-open"
            onClick={() => openDocumentBesideChat(ID, 2)}
          >
            Open v2
          </button>
          <textarea data-chat-input data-testid="composer" />
        </div>
        <Slot />
      </div>,
    );
    await flush();
    return container;
  }

  it("focuses the pane on open and returns focus to the card's button on close", async () => {
    const container = await renderWithCard();
    const card = container.querySelector<HTMLButtonElement>('[data-testid="card-open"]')!;
    card.focus();
    await actUi(() => card.click());
    await flush();

    expect(useAppStore.getState().documentPane).toEqual({
      documentId: ID,
      version: 2,
      compareTo: null,
    });
    expect(document.activeElement).toBe(pane());

    await actUi(() => buttonByLabel("Close document").click());
    expect(document.activeElement).toBe(card);
  });

  it("returns focus to the composer when the card is gone", async () => {
    const container = await renderWithCard();
    const card = container.querySelector<HTMLButtonElement>('[data-testid="card-open"]')!;
    card.focus();
    await actUi(() => card.click());
    await flush();
    card.remove();

    await actUi(() => buttonByLabel("Close document").click());
    expect(document.activeElement).toBe(container.querySelector('[data-testid="composer"]'));
  });
});

describe("DocumentPane focus fallback", () => {
  it("focuses the chat composer when the trigger is gone", async () => {
    const container = await renderPane();
    const trigger = await openFromTrigger(container);
    trigger.remove();

    await actUi(() => buttonByLabel("Close document").click());
    expect(document.activeElement).toBe(container.querySelector('[data-testid="composer"]'));
  });

  it("focuses the chat composer when the pane had no trigger", async () => {
    const container = await renderPane();
    (document.activeElement as HTMLElement | null)?.blur();
    await actUi(() => useAppStore.getState().openDocumentPane(ID));
    await flush();

    await actUi(() => buttonByLabel("Close document").click());
    expect(document.activeElement).toBe(container.querySelector('[data-testid="composer"]'));
  });
});

describe("DocumentPane workspaces", () => {
  it("offers a version written while hidden instead of jumping to it", async () => {
    const container = await renderPane();
    await openFromTrigger(container);
    expect(frameSrc()).toMatch(new RegExp(`${ID}/v2$`));

    await actUi(() => useAppStore.setState({ selectedWorkspaceId: "ws-b" }));
    expect(pane()).toBeNull();
    current = 3; // written while the pane was hidden; no event reached it

    await actUi(() => useAppStore.setState({ selectedWorkspaceId: "ws-a" }));
    await flush();
    expect(frameSrc()).toMatch(new RegExp(`${ID}/v2$`));
    expect(document.querySelector('[data-testid="document-pane-newer"]')?.textContent).toBe(
      "Newer version available (v3)",
    );
  });

  it("never shows a pane opened in another workspace", async () => {
    const container = await renderPane();
    await openFromTrigger(container);
    expect(pane()).not.toBeNull();

    await actUi(() => useAppStore.setState({ selectedWorkspaceId: "ws-b" }));
    expect(pane()).toBeNull();

    await actUi(() => useAppStore.setState({ selectedWorkspaceId: "ws-a" }));
    await flush();
    expect(pane()).not.toBeNull();
  });
});

describe("DocumentPane header actions", () => {
  it("exports the shown version to the path the save dialog returns", async () => {
    docs.getDocumentExportFileName.mockResolvedValue("checkout-v1.html");
    docs.exportDocumentHtml.mockResolvedValue(undefined);
    dialog.save.mockResolvedValue("/tmp/out.html");
    const container = await renderPane();
    await openFromTrigger(container, 1);

    await actUi(() => buttonByLabel("More actions").click());
    const exportItem = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')][0];
    await actUi(() => exportItem.click());
    await flush();

    expect(dialog.save).toHaveBeenCalledWith(
      expect.objectContaining({ defaultPath: "checkout-v1.html" }),
    );
    expect(docs.exportDocumentHtml).toHaveBeenCalledWith(ID, 1, "/tmp/out.html");
  });

  it("does nothing when the save dialog is cancelled", async () => {
    docs.getDocumentExportFileName.mockResolvedValue("checkout-v2.html");
    dialog.save.mockResolvedValue(null);
    const container = await renderPane();
    await openFromTrigger(container);

    await actUi(() => buttonByLabel("More actions").click());
    await actUi(() => document.querySelector<HTMLButtonElement>('[role="menuitem"]')!.click());
    await flush();
    expect(docs.exportDocumentHtml).not.toHaveBeenCalled();
  });

  it("opens the shown version in the browser, pins it, and opens history", async () => {
    const container = await renderPane();
    await openFromTrigger(container, 1);

    await actUi(() => buttonByLabel("Open in browser").click());
    expect(docs.openDocumentInBrowser).toHaveBeenCalledWith(ID, 1);

    await actUi(() => buttonByLabel("More actions").click());
    const pin = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find(
      (i) => i.textContent === "Pin",
    )!;
    await actUi(() => pin.click());
    expect(docs.setDocumentPinned).toHaveBeenCalledWith(ID, true);

    await actUi(() => buttonByLabel("History").click());
    expect(useAppStore.getState().openDocument).toEqual({
      documentId: ID,
      version: 1,
      compareTo: null,
    });
    expect(useAppStore.getState().documentsOpen).toBe(true);
    expect(useAppStore.getState().documentReviewPanel).toEqual({ open: true, tab: "history" });
  });
});

/** A layout where the center is `centerWidth` and the pane `paneWidth` wide. */
function installLayout(centerWidth: number, paneWidth: number) {
  class FakeResizeObserver {
    observe() {}
    disconnect() {}
    unobserve() {}
  }
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver = FakeResizeObserver;
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(function (
    this: HTMLElement,
  ) {
    if (this.dataset.testid === "center") return centerWidth;
    if (this.dataset.layout === "side") return paneWidth;
    return 0;
  });
}

describe("DocumentPane layout", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("takes the full center area with a back control when the window is narrow", async () => {
    installLayout(700, 0);
    const container = await renderPane();
    const trigger = await openFromTrigger(container);

    const wrapper = pane()!.parentElement!;
    expect(wrapper.dataset.layout).toBe("full");
    const center = container.querySelector('[data-testid="center"]')!;
    expect(center.hasAttribute("inert")).toBe(true);
    expect(document.querySelector('button[aria-label="Close document"]')).toBeNull();

    const back = [...pane()!.querySelectorAll("button")].find(
      (b) => b.textContent === "Back to chat",
    )!;
    await actUi(() => back.click());
    expect(pane()).toBeNull();
    expect(center.hasAttribute("inert")).toBe(false);
    expect(document.activeElement).toBe(trigger);
  });

  it("sits beside the center view when there is room, and resizes within bounds", async () => {
    // 1200px shared: the pane may grow to 1200 − 480 = 720px.
    installLayout(680, 520);
    const container = await renderPane();
    await openFromTrigger(container);

    const wrapper = pane()!.parentElement!;
    expect(wrapper.dataset.layout).toBe("side");
    expect(wrapper.style.getPropertyValue("--document-pane-w")).toBe("520px");
    expect(container.querySelector('[data-testid="center"]')!.hasAttribute("inert")).toBe(false);

    const handle = wrapper.firstElementChild as HTMLElement;
    await actUi(() => {
      handle.dispatchEvent(new MouseEvent("mousedown", { clientX: 500, bubbles: true }));
      document.dispatchEvent(new MouseEvent("mousemove", { clientX: 100, bubbles: true }));
      document.dispatchEvent(new MouseEvent("mouseup", { clientX: 100, bubbles: true }));
    });
    expect(useAppStore.getState().documentPaneWidth).toBe(720);
  });
});

const OTHER = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e5f";

/** The pane's `getDocument` answers by id: ID is `main`, OTHER is another. */
function serveDocuments(main: Partial<DocumentRecord>) {
  docs.getDocument.mockImplementation((id: string) =>
    Promise.resolve(
      id === ID
        ? record(current, main)
        : { ...record(1), id, title: "Scheduler timing" },
    ),
  );
}

const acceptButton = () => document.querySelector<HTMLButtonElement>('[data-testid="document-accept"]');

describe("DocumentPane status and Mark accepted", () => {
  it("shows the status word and offers Mark accepted for the current version of a draft", async () => {
    serveDocuments({ status: "draft" });
    const container = await renderPane();
    await openFromTrigger(container);
    expect(document.querySelector('[data-testid="document-status"]')?.textContent).toBe("Draft");
    expect(acceptButton()?.textContent).toBe("Mark accepted");
  });

  it("sends the version on screen and refreshes after accepting", async () => {
    serveDocuments({ status: "in-review" });
    docs.acceptDocument.mockResolvedValue({ document: record(2), superseded: null, warnings: [] });
    const container = await renderPane();
    await openFromTrigger(container);
    const before = docs.getDocument.mock.calls.length;
    await actUi(() => acceptButton()!.click());
    await flush();
    expect(docs.acceptDocument).toHaveBeenCalledWith(ID, 2);
    expect(docs.getDocument.mock.calls.length).toBeGreaterThan(before);
  });

  it.each(["accepted", "superseded"] as const)("offers no Mark accepted for a %s document", async (status) => {
    serveDocuments({ status });
    const container = await renderPane();
    await openFromTrigger(container);
    expect(document.querySelector('[data-testid="document-status"]')).not.toBeNull();
    expect(acceptButton()).toBeNull();
  });

  it("offers no Mark accepted while an older version is shown", async () => {
    serveDocuments({ status: "in-review" });
    const container = await renderPane();
    await openFromTrigger(container, 1);
    expect(acceptButton()).toBeNull();
  });

  it("on a version conflict tells the user, moves to the newer version, and accepts nothing", async () => {
    serveDocuments({ status: "in-review" });
    const container = await renderPane();
    await openFromTrigger(container, 2);
    current = 3;
    docs.acceptDocument.mockRejectedValue("The document moved on from version 2 to 3; nothing was saved.");
    // The pane still shows v2 as current until it reloads, so the button is there.
    await actUi(() => acceptButton()!.click());
    await flush();
    expect(docs.acceptDocument).toHaveBeenCalledTimes(1);
    expect(useAppStore.getState().toasts.map((t) => t.message)).toEqual([
      "A newer version exists. Showing it now; review it before accepting.",
    ]);
    expect(useAppStore.getState().documentPane?.version).toBe(3);
  });
});

describe("DocumentPane accept guards and refresh", () => {
  it("shows a generic failure toast when the accept is refused for another reason", async () => {
    serveDocuments({ status: "in-review" });
    docs.acceptDocument.mockRejectedValue("status: nope");
    const container = await renderPane();
    await openFromTrigger(container);
    await actUi(() => acceptButton()!.click());
    await flush();
    expect(useAppStore.getState().toasts.map((t) => t.message)).toEqual([
      "Couldn't mark this document accepted.",
    ]);
    expect(useAppStore.getState().documentPane?.version).toBeNull();
  });

  it("keeps the button busy until the reload after a successful accept has landed", async () => {
    serveDocuments({ status: "in-review" });
    let release: (() => void) | undefined;
    docs.acceptDocument.mockResolvedValue({ document: record(2), superseded: null, warnings: [] });
    const container = await renderPane();
    await openFromTrigger(container);
    docs.getDocument.mockImplementation(
      () =>
        new Promise((resolve) => {
          release = () => resolve(record(current, { status: "accepted" }));
        }),
    );
    await actUi(() => acceptButton()!.click());
    await flush();
    expect(docs.acceptDocument).toHaveBeenCalledTimes(1);
    // Accepted, reload still pending: no second accept can start.
    expect(acceptButton()?.disabled).toBe(true);
    await actUi(() => release?.());
    await flush();
    expect(acceptButton()).toBeNull();
    expect(docs.acceptDocument).toHaveBeenCalledTimes(1);
  });

  it("never pairs the previous document's record with the new id", async () => {
    serveDocuments({ status: "in-review" });
    const container = await renderPane();
    await openFromTrigger(container);
    expect(acceptButton()).not.toBeNull();
    docs.getDocument.mockImplementation(() => new Promise(() => {}));
    await actUi(() => useAppStore.getState().openDocumentPane(OTHER));
    await flush();
    expect(acceptButton()).toBeNull();
    expect(document.querySelector('[data-testid="document-status"]')).toBeNull();
  });

  it("updates the chip when a meta event reports a new status", async () => {
    serveDocuments({ status: "in-review" });
    const container = await renderPane();
    await openFromTrigger(container);
    expect(document.querySelector('[data-testid="document-status"]')?.textContent).toBe("In review");
    serveDocuments({ status: "accepted" });
    await emit({ kind: "meta" });
    expect(document.querySelector('[data-testid="document-status"]')?.textContent).toBe("Accepted");
    expect(acceptButton()).toBeNull();
  });
});

describe("DocumentPane proposed acceptance", () => {
  it("says so under the header while an agent's request is open, with Mark accepted still offered", async () => {
    serveDocuments({ status: "in-review", proposed_status: "accepted" });
    const container = await renderPane();
    await openFromTrigger(container);
    expect(document.querySelector('[data-testid="document-proposed"]')?.textContent).toBe(
      "Acceptance requested",
    );
    expect(acceptButton()).not.toBeNull();
  });

  it("shows it for a document that was accepted before, edited back to in review, and proposed again", async () => {
    serveDocuments({
      status: "in-review",
      proposed_status: "accepted",
      accepted_at: "2026-12-08T00:00:00Z",
      accepted_version: 1,
    });
    const container = await renderPane();
    await openFromTrigger(container);
    expect(document.querySelector('[data-testid="document-proposed"]')).not.toBeNull();
    // The earlier accept is not claimed as the current state.
    expect(document.querySelector('[data-testid="document-meta-row"]')?.textContent).toBe(
      "Acceptance requested",
    );
  });

  it("says nothing without a proposal or once accepted", async () => {
    serveDocuments({ status: "accepted", proposed_status: "accepted", accepted_at: "2026-12-08T00:00:00Z", accepted_version: 2 });
    const container = await renderPane();
    await openFromTrigger(container);
    expect(document.querySelector('[data-testid="document-proposed"]')).toBeNull();
    expect(document.querySelector('[data-testid="document-meta-row"]')?.textContent).toBe("Accepted at v2");
  });
});

describe("DocumentPane metadata row", () => {
  it("shows author, audience, reviewers and links as clipped text", async () => {
    const long = "x".repeat(300);
    serveDocuments({
      author: "<b>Claude Code</b>",
      for: long,
      reviewers: ["Codex", "<img src=x onerror=alert(1)>"],
      links: [{ kind: "workspace", target: "docs/a.md", label: "scheduler" }],
    });
    const container = await renderPane();
    await openFromTrigger(container);
    const row = document.querySelector('[data-testid="document-meta-row"]')!;
    expect(row.textContent).toContain("Written by <b>Claude Code</b>");
    expect(row.textContent).toContain("reviewed by Codex, <img src=x onerror=alert(1)>");
    expect(row.textContent).not.toContain(long);
    expect(row.querySelector("b, img")).toBeNull();
  });

  it("opens a document link in the viewer, by title", async () => {
    serveDocuments({ links: [{ kind: "document", target: OTHER }] });
    const container = await renderPane();
    await openFromTrigger(container);
    const link = [...document.querySelectorAll<HTMLButtonElement>('[data-testid="document-meta-row"] button')].find(
      (b) => b.textContent === "Scheduler timing",
    )!;
    await actUi(() => link.click());
    expect(useAppStore.getState().documentPane?.documentId).toBe(OTHER);
  });

  it("shows the supersede links by title and the accepted note", async () => {
    serveDocuments({ status: "superseded", superseded_by: OTHER, supersedes: null });
    const container = await renderPane();
    await openFromTrigger(container);
    const text = document.querySelector('[data-testid="document-superseded-by"]')?.textContent;
    expect(text).toBe("Replaced by Scheduler timing");
  });

  it("opens a workspace link's file in the workspace the document was written in", async () => {
    serveDocuments({ links: [{ kind: "workspace", target: "docs/plan.md", label: "plan" }] });
    useAppStore.setState({ workspaces: [makeWorkspace("ws-a")], selectedWorkspaceId: "ws-b" });
    const container = await renderPane();
    await openFromTrigger(container);
    const link = [...document.querySelectorAll<HTMLButtonElement>('[data-testid="document-meta-row"] button')].find(
      (b) => b.textContent === "plan",
    )!;
    await actUi(() => link.click());
    expect(useAppStore.getState().selectedWorkspaceId).toBe("ws-a");
    expect(useAppStore.getState().fileTabsByWorkspace["ws-a"]).toContain("docs/plan.md");
  });

  it("makes a workspace link inert when its workspace is archived", async () => {
    serveDocuments({ links: [{ kind: "workspace", target: "docs/plan.md", label: "plan" }] });
    useAppStore.setState({ workspaces: [makeWorkspace("ws-a", { status: "Archived" })] });
    const container = await renderPane();
    await openFromTrigger(container);
    const row = document.querySelector('[data-testid="document-meta-row"]')!;
    expect(row.textContent).toContain("plan");
    expect(row.querySelector("button")).toBeNull();
  });

  it("shows what the document replaces, by title", async () => {
    serveDocuments({ supersedes: OTHER });
    const container = await renderPane();
    await openFromTrigger(container);
    expect(document.querySelector('[data-testid="document-supersedes"]')?.textContent).toBe(
      "Replaces Scheduler timing",
    );
  });

  it("makes a workspace link inert when the workspace is gone", async () => {
    serveDocuments({ links: [{ kind: "workspace", target: "docs/a.md", label: "scheduler" }] });
    const container = await renderPane();
    await openFromTrigger(container);
    const row = document.querySelector('[data-testid="document-meta-row"]')!;
    expect(row.textContent).toContain("scheduler");
    expect(row.querySelector("button")).toBeNull();
  });

  it("goes through the open-link confirmation for a url, never straight to the browser", async () => {
    serveDocuments({ links: [{ kind: "url", target: "https://example.com/spec", label: "Spec" }] });
    const container = await renderPane();
    await openFromTrigger(container);
    const link = document.querySelector<HTMLButtonElement>('[data-testid="document-meta-row"] button')!;
    await actUi(() => link.click());
    expect(core.invoke).not.toHaveBeenCalledWith("open_url", expect.anything());
    expect(document.querySelector('[data-testid="document-open-link-url"]')?.textContent).toBe(
      "https://example.com/spec",
    );
  });

  it("does not make a non-https url clickable", async () => {
    serveDocuments({ links: [{ kind: "url", target: "javascript:alert(1)", label: "Go" }] });
    const container = await renderPane();
    await openFromTrigger(container);
    expect(document.querySelector('[data-testid="document-meta-row"] button')).toBeNull();
  });
});
