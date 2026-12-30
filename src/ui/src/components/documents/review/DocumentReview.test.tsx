// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import type {
  DiffRow,
  DocumentDiff,
  DocumentProvenance,
  DocumentRecord,
  DocumentVersion,
} from "../../../types/documents";
import type { Workspace } from "../../../types/workspace";
import "../../../i18n";
import { DRAFT_LIFECYCLE } from "../lifecycleFixture";

const mocks = vi.hoisted(() => ({
  getDocument: vi.fn(),
  listDocumentVersions: vi.fn(),
  diffDocumentVersions: vi.fn(),
  restoreDocumentVersion: vi.fn(),
  updateDocumentMeta: vi.fn(),
  setDocumentArchived: vi.fn(),
  openDocumentInBrowser: vi.fn(),
  exportDocumentHtml: vi.fn(),
  getDocumentExportFileName: vi.fn(),
  getChatSession: vi.fn(),
  acceptDocument: vi.fn(),
  save: vi.fn(),
  listeners: [] as Array<(event: { payload: unknown }) => void>,
}));

vi.mock("../../../services/tauri/documents", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../services/tauri/documents")>()),
  getDocument: mocks.getDocument,
  listDocumentVersions: mocks.listDocumentVersions,
  diffDocumentVersions: mocks.diffDocumentVersions,
  restoreDocumentVersion: mocks.restoreDocumentVersion,
  updateDocumentMeta: mocks.updateDocumentMeta,
  setDocumentArchived: mocks.setDocumentArchived,
  openDocumentInBrowser: mocks.openDocumentInBrowser,
  exportDocumentHtml: mocks.exportDocumentHtml,
  getDocumentExportFileName: mocks.getDocumentExportFileName,
  acceptDocument: mocks.acceptDocument,
}));
vi.mock("../../../services/tauri/chatSessions", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../services/tauri/chatSessions")>()),
  getChatSession: mocks.getChatSession,
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: mocks.save }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (_name: string, cb: (event: { payload: unknown }) => void) => {
    mocks.listeners.push(cb);
    return Promise.resolve(() => {
      mocks.listeners.splice(mocks.listeners.indexOf(cb), 1);
    });
  },
}));
// The frame is covered by DocumentFrame.test.tsx. Here it records what is
// mounted, and lets a test report a selection.
const frameMock = vi.hoisted(() => ({
  select: null as null | ((quote: string) => void),
}));
vi.mock("../DocumentFrame", () => ({
  DocumentFrame: ({
    documentId,
    version,
    onSelection,
  }: {
    documentId: string;
    version: number;
    onSelection?: (s: { documentId: string; version: number; quote: string }) => void;
  }) => {
    frameMock.select = (quote) => onSelection?.({ documentId, version, quote });
    return <iframe title="" data-testid="doc-frame" data-doc={documentId} data-version={version} />;
  },
}));

const { useAppStore } = await import("../../../stores/useAppStore");
const { DocumentReview } = await import("./DocumentReview");
const { DocumentsNavRow } = await import("../../sidebar/SidebarNav");
const { DocumentsLibrary } = await import("../library/DocumentsLibrary");
const { openDocumentHistory } = await import("../../chat/documents/docCardActions");
const { MAX_LINE_CHARS, MAX_RENDER_ROWS } = await import("./reviewModel");
const { rememberLibraryScroll, takeLibraryReturn } = await import("../library/libraryReturn");

const DOC = "0b9f6a52-3c1d-4f0e-9a7e-5d2f8e1c4b10";

const NO_AUTHOR: DocumentProvenance = {
  harness: null,
  repository_id: null,
  repository_name: null,
  workspace_id: null,
  workspace_name: null,
  chat_session_id: null,
  chat_message_id: null,
};

function author(patch: Partial<DocumentProvenance> = {}): DocumentProvenance {
  return {
    harness: "codex",
    repository_id: "r1",
    repository_name: "seed-shop",
    workspace_id: "w1",
    workspace_name: "checkout-latency",
    chat_session_id: "s1",
    chat_message_id: null,
    ...patch,
  };
}

function version(n: number, patch: Partial<DocumentVersion> = {}): DocumentVersion {
  return {
    id: `v-${n}`,
    document_id: DOC,
    number: n,
    source: "mcp",
    restored_from: null,
    change_summary: `Change ${n}`,
    author: author(),
    byte_size: 38 * 1024,
    word_count: 412,
    hosts: ["cdn.jsdelivr.net"],
    warnings: [],
    created_at: new Date(Date.now() - (4 - n) * 3600 * 1000).toISOString(),
    ...patch,
  };
}

function record(patch: Partial<DocumentRecord> = {}): DocumentRecord {
  return {
    id: DOC,
    title: "Checkout got slower",
    description: "",
    tags: ["perf"],
    current_version: 3,
    pinned: false,
    archived: false,
    provenance: author(),
    created_at: "2026-12-09T10:00:00.000000Z",
    updated_at: "2026-12-09T12:00:00.000000Z",
    ...DRAFT_LIFECYCLE,
    ...patch,
  };
}

// v3 is the current one; v2 was written in chat s1; v1 in chat s1.
const VERSIONS = [
  version(3, { author: author({ harness: "claude_code", chat_session_id: "s2" }) }),
  version(2),
  version(1),
];

function row(op: DiffRow["op"], text: string, n: number): DiffRow {
  return {
    op,
    old_line: op === "ins" ? null : n,
    new_line: op === "del" ? null : n,
    text,
  };
}

function diff(patch: Partial<DocumentDiff> = {}): DocumentDiff {
  return {
    kind: "text",
    from: 1,
    to: 3,
    stats: { added: 1, removed: 1 },
    summary: "+1 −1",
    too_large: false,
    hunks: [[row("eq", "same", 1), row("del", "old line", 2), row("ins", "new line", 2)]],
    old_lines: 2,
    new_lines: 2,
    ...patch,
  };
}

function workspace(patch: Partial<Workspace> = {}): Workspace {
  return {
    id: "w1",
    repository_id: "r1",
    name: "checkout-latency",
    branch_name: "b",
    worktree_path: "/tmp/w1",
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "1700000000",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
    ...patch,
  };
}

function Harness() {
  const open = useAppStore((s) => s.openDocument);
  return open ? <DocumentReview open={open} /> : <div data-testid="closed" />;
}

function show(version: number | null = null, compareTo: number | null = null) {
  useAppStore.setState({
    openDocument: { documentId: DOC, version, compareTo },
    documentsOpen: true,
  });
}

async function mount() {
  await renderUi(<Harness />);
  await settle();
}

async function settle() {
  await actUi(async () => {
    for (let i = 0; i < 5; i++) await Promise.resolve();
  });
}

const frames = () => [...document.querySelectorAll<HTMLElement>('[data-testid="doc-frame"]')];
const byText = (selector: string, text: string) =>
  [...document.querySelectorAll<HTMLElement>(selector)].find(
    (el) => (el.textContent?.trim() || el.getAttribute("aria-label")) === text,
  );
const button = (name: string) => {
  const b = byText("button", name);
  if (!b) throw new Error(`no button "${name}"`);
  return b as HTMLButtonElement;
};
/** Show a tab of the side panel. */
const openPanel = async (tab: "history" | "details") => {
  await actUi(() => useAppStore.getState().openDocumentReviewPanel(tab));
  await settle();
};
const panel = () => document.querySelector<HTMLElement>('[data-testid="review-panel"]');
const panelButton = () => button("History and details");
/** Choose an item of the header's More actions menu. */
const chooseMore = async (item: string) => {
  await actUi(() => button("More actions").click());
  await actUi(() => button(item).click());
  await settle();
};
const press = (el: Element, key: string) =>
  actUi(() => el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })));
const rail = () => [...document.querySelectorAll<HTMLElement>('[data-testid="review-rail"] [role="option"]')];
const emitChanged = async (kind: string, version: number) => {
  await actUi(() => {
    for (const cb of [...mocks.listeners]) cb({ payload: { document_id: DOC, version, kind } });
  });
  await settle();
};

beforeEach(() => {
  mocks.listeners.length = 0;
  for (const m of Object.values(mocks)) if (typeof m === "function" && "mockReset" in m) m.mockReset();
  mocks.getDocument.mockResolvedValue(record());
  mocks.listDocumentVersions.mockResolvedValue(VERSIONS);
  mocks.diffDocumentVersions.mockImplementation(async (_id: string, from: number, to: number, kind: string) =>
    diff({ kind: kind as "text" | "html", from, to }),
  );
  mocks.getChatSession.mockResolvedValue({ id: "s2", workspace_id: "w1", status: "Active" });
  mocks.getDocumentExportFileName.mockResolvedValue("checkout-v3.html");
  useAppStore.setState({
    openDocument: null,
    documentsOpen: true,
    workspaces: [workspace()],
    selectedWorkspaceId: null,
    selectedSessionIdByWorkspaceId: {},
    documentPane: null,
    documentReviewPanel: { open: false, tab: "history" },
    composerDocRefs: {},
    toasts: [],
    relayStatus: null,
  });
});

afterEach(async () => {
  await cleanupUi();
});

describe("DocumentReview: history and selection", () => {
  it("lists every version newest first with author and a restore labelled as the user's", async () => {
    mocks.listDocumentVersions.mockResolvedValue([
      version(4, { source: "restore", restored_from: 1, change_summary: "Restored version 1", author: NO_AUTHOR }),
      ...VERSIONS,
    ]);
    mocks.getDocument.mockResolvedValue(record({ current_version: 4 }));
    show();
    await mount();
    await openPanel("history");
    const items = rail();
    expect(items.map((el) => el.dataset.version)).toEqual(["4", "3", "2", "1"]);
    expect(items[0].textContent).toContain("You");
    expect(items[0].textContent).toContain("Restored v1");
    expect(items[0].textContent).toContain("Current");
    expect(items[1].textContent).toContain("Claude Code");
    expect(items[1].textContent).toContain("checkout-latency");
    expect(items[3].textContent).toContain("Codex");
  });

  it("opens the current version, in one frame and no diff, when no version is named", async () => {
    show();
    await mount();
    expect(frames().map((f) => f.dataset.version)).toEqual(["3"]);
    expect(mocks.diffDocumentVersions).not.toHaveBeenCalled();
  });

  it("deep link: a stated version opens on that version", async () => {
    show(2);
    await mount();
    await openPanel("history");
    expect(frames().map((f) => f.dataset.version)).toEqual(["2"]);
    expect(rail().find((el) => el.getAttribute("aria-selected") === "true")?.dataset.version).toBe("2");
  });

  it("deep link: a card's Compare opens that comparison, older to newer, whichever order it names them", async () => {
    for (const [v, c] of [
      [3, 1],
      [1, 3],
    ] as const) {
      mocks.diffDocumentVersions.mockClear();
      show(v, c);
      await mount();
      expect(mocks.diffDocumentVersions).toHaveBeenCalledWith(DOC, 1, 3, "text");
      expect(document.body.textContent).toContain("Comparing v1 → v3");
      expect(frames()).toHaveLength(0);
      await cleanupUi();
    }
  });

  it("deep link: a card's Versions and Compare buttons land on the stated version or comparison", async () => {
    openDocumentHistory(DOC, 2);
    expect(useAppStore.getState().openDocument).toEqual({ documentId: DOC, version: 2, compareTo: null });
    expect(useAppStore.getState().documentsOpen).toBe(true);
    await mount();
    expect(frames().map((f) => f.dataset.version)).toEqual(["2"]);
    await cleanupUi();

    openDocumentHistory(DOC, 3, 2);
    await mount();
    expect(mocks.diffDocumentVersions).toHaveBeenCalledWith(DOC, 2, 3, "text");
  });

  it("deep link: the pane's History button (open, then show the library) lands on the shown version", async () => {
    const s = useAppStore.getState();
    s.openDocumentInLibrary(DOC, 2);
    s.openDocuments();
    expect(useAppStore.getState().openDocument).toEqual({ documentId: DOC, version: 2, compareTo: null });
    await mount();
    expect(frames().map((f) => f.dataset.version)).toEqual(["2"]);
  });

  it("falls back to the current version for a version that does not exist", async () => {
    show(9, 8);
    await mount();
    expect(frames().map((f) => f.dataset.version)).toEqual(["3"]);
  });

  it("moves with the arrow keys; Enter shows a version; Space picks a second to compare", async () => {
    show();
    await mount();
    await openPanel("history");
    const items = rail();
    await actUi(() => items[0].focus());
    await actUi(() => items[0].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })));
    expect(document.activeElement).toBe(rail()[1]);
    await actUi(() => rail()[1].dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    expect(useAppStore.getState().openDocument).toEqual({ documentId: DOC, version: 2, compareTo: null });

    await actUi(() => rail()[2].dispatchEvent(new KeyboardEvent("keydown", { key: " ", bubbles: true })));
    expect(useAppStore.getState().openDocument).toEqual({ documentId: DOC, version: 2, compareTo: 1 });
    await settle();
    expect(mocks.diffDocumentVersions).toHaveBeenCalledWith(DOC, 1, 2, "text");

    // Space on a version already in the comparison drops it.
    await actUi(() => rail()[2].dispatchEvent(new KeyboardEvent("keydown", { key: " ", bubbles: true })));
    expect(useAppStore.getState().openDocument).toEqual({ documentId: DOC, version: 2, compareTo: null });
  });

  it("on entering, focuses the selected version and makes it the rail's tab stop", async () => {
    openDocumentHistory(DOC, 2);
    await mount();
    const items = rail();
    expect(document.activeElement).toBe(items[1]);
    expect(items.map((el) => el.tabIndex)).toEqual([-1, 0, -1]);
  });

  it("Back asks the library to restore the card, remembering the document", async () => {
    show(2);
    await mount();
    rememberLibraryScroll(DOC, 240);
    await actUi(() => button("Back to documents").click());
    expect(takeLibraryReturn()).toEqual({ documentId: DOC, top: 240 });
    expect(takeLibraryReturn()).toBeNull();
  });

  it("Shift-click picks a second version", async () => {
    show(3);
    await mount();
    await openPanel("history");
    await actUi(() => rail()[2].dispatchEvent(new MouseEvent("click", { bubbles: true, shiftKey: true })));
    expect(useAppStore.getState().openDocument).toEqual({ documentId: DOC, version: 3, compareTo: 1 });
  });

  it("the sidebar row always lands on the library, not on the last review", async () => {
    show(2);
    useAppStore.setState({
      documentsOpen: false,
      documentsAvailability: { available: true, reason: null },
    });
    await renderUi(<DocumentsNavRow />);
    await actUi(() => document.querySelector<HTMLButtonElement>("button")!.click());
    expect(useAppStore.getState().openDocument).toBeNull();
    expect(useAppStore.getState().documentsOpen).toBe(true);
  });
});

describe("DocumentReview: comparison modes", () => {
  it("shows +N −M with a real minus for the active mode and asks the core for it", async () => {
    mocks.diffDocumentVersions.mockImplementation(async (_i: string, from: number, to: number, kind: string) =>
      kind === "text"
        ? diff({ kind: "text", from, to, stats: { added: 6, removed: 1 } })
        : diff({ kind: "html", from, to, stats: { added: 9, removed: 2 } }),
    );
    show(3, 1);
    await mount();
    const stats = () => document.querySelector('[data-testid="review-stats"]')!.textContent;
    expect(stats()).toBe("+6 −1");
    await actUi(() => byText('[role="radio"]', "HTML")!.click());
    await settle();
    expect(mocks.diffDocumentVersions).toHaveBeenCalledWith(DOC, 1, 3, "html");
    expect(stats()).toBe("+9 −2");
  });

  it("mounts a frame only for what is on screen: none per diff mode, two lazy ones side by side", async () => {
    const watchers: Array<(entries: { isIntersecting: boolean }[]) => void> = [];
    class FakeObserver {
      constructor(cb: (entries: { isIntersecting: boolean }[]) => void) {
        watchers.push(cb);
      }
      observe() {}
      disconnect() {}
      unobserve() {}
    }
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    try {
      show(3, 1);
      await mount();
      expect(frames()).toHaveLength(0);
      await actUi(() => byText('[role="radio"]', "HTML")!.click());
      await settle();
      expect(frames()).toHaveLength(0);
      await actUi(() => byText('[role="radio"]', "Side by side")!.click());
      await settle();
      // Scrolled out of reach: nothing runs yet.
      expect(frames()).toHaveLength(0);
      expect(watchers).toHaveLength(2);
      await actUi(() => watchers[0]([{ isIntersecting: true }]));
      expect(frames().map((f) => f.dataset.version)).toEqual(["1"]);
      await actUi(() => watchers[1]([{ isIntersecting: true }]));
      expect(frames().map((f) => f.dataset.version)).toEqual(["1", "3"]);
      expect(document.querySelector('[data-testid="review-diff"]')).toBeNull();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("draws markup and script text in a diff as text, in visible-text and HTML modes", async () => {
    const hostile = [
      row("del", '<img src=x onerror="alert(1)">', 1),
      row("ins", "<script>window.pwned = 1</script>", 1),
      row("ins", "</div><style>body{display:none}</style>", 2),
    ];
    mocks.diffDocumentVersions.mockImplementation(async (_i: string, from: number, to: number, kind: string) =>
      diff({ kind: kind as "text" | "html", from, to, hunks: [hostile], stats: { added: 2, removed: 1 } }),
    );
    show(3, 1);
    await mount();
    for (const label of ["Visible text", "HTML"]) {
      await actUi(() => byText('[role="radio"]', label)!.click());
      await settle();
      const view = document.querySelector('[data-testid="review-diff"]')!;
      expect(view.textContent).toContain('<img src=x onerror="alert(1)">');
      expect(view.textContent).toContain("<script>window.pwned = 1</script>");
      expect(view.querySelector("img, script, style, iframe, [onerror]")).toBeNull();
      expect(document.querySelector("body > script, #root script")).toBeNull();
    }
    expect((window as unknown as { pwned?: number }).pwned).toBeUndefined();
  });

  it("cuts a very long line on screen and says how much was left out", async () => {
    const long = "x".repeat(MAX_LINE_CHARS + 500);
    mocks.diffDocumentVersions.mockResolvedValue(
      diff({ hunks: [[row("ins", long, 1)]], stats: { added: 1, removed: 0 } }),
    );
    show(3, 1);
    await mount();
    const view = document.querySelector('[data-testid="review-diff"]')!;
    expect(view.textContent).not.toContain(long);
    expect(view.textContent).toContain("x".repeat(MAX_LINE_CHARS));
    expect(view.textContent).toContain("… 500 more characters");
  });

  it("collapses unchanged regions between hunks and says how many lines", async () => {
    mocks.diffDocumentVersions.mockResolvedValue(
      diff({
        hunks: [
          [row("eq", "a", 1), row("ins", "b", 2)],
          [row("ins", "c", 12), row("eq", "d", 13)],
        ],
        stats: { added: 2, removed: 0 },
      }),
    );
    show(3, 1);
    await mount();
    expect(document.querySelector('[data-testid="review-diff"]')!.textContent).toContain("9 unchanged lines");
  });

  it("labels the collapsed lines before the first hunk and after the last", async () => {
    mocks.diffDocumentVersions.mockResolvedValue(
      diff({
        hunks: [[row("eq", "a", 5), row("ins", "b", 6), row("eq", "c", 7)]],
        stats: { added: 1, removed: 0 },
        old_lines: 20,
        new_lines: 21,
      }),
    );
    show(3, 1);
    await mount();
    const gaps = [...document.querySelectorAll('[data-testid="review-diff"] [role="row"]')]
      .filter((r) => r.textContent?.includes("unchanged line"))
      .map((r) => r.textContent);
    expect(gaps).toEqual(["4 unchanged lines", "14 unchanged lines"]);
    const rows = [...document.querySelectorAll('[data-testid="review-diff"] [role="row"]')];
    expect(rows[0].textContent).toContain("4 unchanged lines");
    expect(rows[rows.length - 1].textContent).toContain("14 unchanged lines");
  });

  describe("a very large diff", () => {
    it("shows counts and a message when the core says it is too large", async () => {
      mocks.diffDocumentVersions.mockResolvedValue(
        diff({ too_large: true, hunks: [], stats: { added: 15000, removed: 12000 } }),
      );
      show(3, 1);
      await mount();
      const notice = document.querySelector('[data-testid="review-too-large"]')!;
      expect(notice.textContent).toContain("too large");
      expect(notice.textContent).toContain("15000 lines added and 12000 removed");
      expect(document.querySelector('[data-testid="review-diff"]')).toBeNull();
      expect(document.querySelector('[data-testid="review-stats"]')!.textContent).toBe("+15000 −12000");
    });

    it(`draws exactly ${MAX_RENDER_ROWS} rows and degrades to counts at one more`, async () => {
      const rows = (n: number) => Array.from({ length: n }, (_, i) => row("ins", `line ${i}`, i + 1));
      mocks.diffDocumentVersions.mockResolvedValue(
        diff({ hunks: [rows(MAX_RENDER_ROWS)], stats: { added: MAX_RENDER_ROWS, removed: 0 } }),
      );
      show(3, 1);
      await mount();
      expect(document.querySelectorAll('[data-testid="review-diff"] [role="row"]')).toHaveLength(MAX_RENDER_ROWS);
      await cleanupUi();

      mocks.diffDocumentVersions.mockResolvedValue(
        diff({ hunks: [rows(MAX_RENDER_ROWS + 1)], stats: { added: MAX_RENDER_ROWS + 1, removed: 0 } }),
      );
      await mount();
      expect(document.querySelector('[data-testid="review-too-large"]')).not.toBeNull();
      expect(document.querySelector('[data-testid="review-diff"]')).toBeNull();
    });
  });

  it("when only markup changed, says no visible text changed and links to the HTML mode", async () => {
    mocks.diffDocumentVersions.mockImplementation(async (_i: string, from: number, to: number, kind: string) =>
      kind === "text"
        ? diff({ kind: "text", from, to, stats: { added: 0, removed: 0 }, hunks: [] })
        : diff({ kind: "html", from, to, stats: { added: 1, removed: 1 } }),
    );
    show(3, 1);
    await mount();
    expect(document.querySelector('[data-testid="review-text-unchanged"]')!.textContent).toContain(
      "No visible text changed",
    );
    await actUi(() => button("View in HTML").click());
    await settle();
    expect(document.querySelector('[data-testid="review-diff"]')).not.toBeNull();
  });

  it("does not call a failed HTML lookup a change: it shows a neutral error and no link", async () => {
    mocks.diffDocumentVersions.mockImplementation(async (_i: string, from: number, to: number, kind: string) => {
      if (kind === "html") throw new Error("boom");
      return diff({ kind: "text", from, to, stats: { added: 0, removed: 0 }, hunks: [] });
    });
    show(3, 1);
    await mount();
    expect(document.querySelector('[data-testid="review-html-check-failed"]')!.textContent).toContain(
      "Could not check whether the HTML differs",
    );
    expect(document.body.textContent).not.toContain("The HTML did");
    expect(byText("button", "View in HTML")).toBeUndefined();
    expect(document.querySelector('[data-testid="review-identical"]')).toBeNull();
  });

  it("says the versions are identical when neither text nor HTML differs", async () => {
    mocks.diffDocumentVersions.mockImplementation(async (_i: string, from: number, to: number, kind: string) =>
      diff({ kind: kind as "text" | "html", from, to, stats: { added: 0, removed: 0 }, hunks: [] }),
    );
    show(3, 1);
    await mount();
    expect(document.querySelector('[data-testid="review-identical"]')).not.toBeNull();
  });

  it("shows a compare failure and keeps the rest of the view", async () => {
    mocks.diffDocumentVersions.mockRejectedValue(new Error("boom"));
    show(3, 1);
    await mount();
    await openPanel("history");
    expect(document.body.textContent).toContain("Could not compare these versions: boom");
    expect(rail()).toHaveLength(3);
  });
});

describe("DocumentReview: restore", () => {
  const restoreButton = () => button("Restore v1 as v4");
  const confirmButton = () =>
    [...document.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent?.includes("Restore v1 as v4")).pop()!;

  it("confirms 'Restore vN as vM', restores onto the current version, and updates the rail from the event only", async () => {
    mocks.restoreDocumentVersion.mockResolvedValue({ version: { number: 4 } });
    show(1);
    await mount();
    await openPanel("history");
    await actUi(() => restoreButton().click());
    expect(document.body.textContent).toContain("Restore v1 as v4?");
    expect(mocks.restoreDocumentVersion).not.toHaveBeenCalled();

    await actUi(() => confirmButton().click());
    await settle();
    expect(mocks.restoreDocumentVersion).toHaveBeenCalledExactlyOnceWith(DOC, 1, 3);
    // Nothing was added locally: the rail still has three versions.
    expect(rail()).toHaveLength(3);
    expect(document.body.textContent).not.toContain("Restore v1 as v4?");

    const restored = version(4, { source: "restore", restored_from: 1, author: NO_AUTHOR });
    mocks.getDocument.mockResolvedValue(record({ current_version: 4 }));
    mocks.listDocumentVersions.mockResolvedValue([restored, ...VERSIONS]);
    await emitChanged("restored", 4);
    expect(rail().map((el) => el.dataset.version)).toEqual(["4", "3", "2", "1"]);
    // The view follows the current version, which is now the restored copy.
    expect(frames().map((f) => f.dataset.version)).toEqual(["4"]);
  });

  it("cannot restore twice from a double click", async () => {
    let resolve!: (v: unknown) => void;
    mocks.restoreDocumentVersion.mockReturnValue(new Promise((r) => (resolve = r)));
    show(1);
    await mount();
    await openPanel("history");
    await actUi(() => restoreButton().click());
    const confirm = confirmButton();
    await actUi(() => {
      confirm.click();
      confirm.click();
    });
    await actUi(() => confirm.click());
    expect(mocks.restoreDocumentVersion).toHaveBeenCalledTimes(1);
    expect(confirm.disabled).toBe(true);
    await actUi(() => resolve({}));
    await settle();
    expect(mocks.restoreDocumentVersion).toHaveBeenCalledTimes(1);
  });

  it("does not offer to restore the current version", async () => {
    show(3);
    await mount();
    await openPanel("history");
    const b = [...document.querySelectorAll<HTMLButtonElement>("button")].find((x) =>
      x.textContent?.startsWith("Restore v"),
    )!;
    expect(b.disabled).toBe(true);
    expect(document.body.textContent).toContain("v3 is the current version, so there is nothing to restore.");
    await actUi(() => b.click());
    expect(document.body.textContent).not.toContain("Restore v3 as v4?");
    expect(mocks.restoreDocumentVersion).not.toHaveBeenCalled();
  });

  it("restores the newer side of a comparison", async () => {
    mocks.getDocument.mockResolvedValue(record({ current_version: 4 }));
    mocks.listDocumentVersions.mockResolvedValue([version(4), ...VERSIONS]);
    show(3, 2);
    await mount();
    await openPanel("history");
    expect(button("Restore v3 as v5")).toBeTruthy();
  });

  it("uses the version that was current when the dialog opened as the base, so a newer publish conflicts", async () => {
    mocks.restoreDocumentVersion.mockRejectedValue(
      new Error("The document moved on from version 3 to 4; nothing was saved."),
    );
    show(1);
    await mount();
    await openPanel("history");
    await actUi(() => restoreButton().click());
    // Someone publishes v4 while the dialog is open.
    mocks.getDocument.mockResolvedValue(record({ current_version: 4 }));
    mocks.listDocumentVersions.mockResolvedValue([version(4), ...VERSIONS]);
    await emitChanged("edited", 4);
    await actUi(() => confirmButton().click());
    await settle();
    expect(mocks.restoreDocumentVersion).toHaveBeenCalledExactlyOnceWith(DOC, 1, 3);
  });

  it("on a stale base, shows the conflict message, refreshes the rail, and does not retry", async () => {
    mocks.restoreDocumentVersion.mockRejectedValue(
      new Error("The document moved on from version 3 to 4; nothing was saved."),
    );
    show(1);
    await mount();
    await openPanel("history");
    const loadsBefore = mocks.getDocument.mock.calls.length;
    mocks.getDocument.mockResolvedValue(record({ current_version: 4 }));
    mocks.listDocumentVersions.mockResolvedValue([version(4), ...VERSIONS]);
    await actUi(() => restoreButton().click());
    await actUi(() => confirmButton().click());
    await settle();
    const alert = document.querySelector('[data-testid="review-restore-error"]')!;
    expect(alert.textContent).toContain("The document moved on from version 3 to 4");
    expect(alert.textContent).toContain("The history was refreshed");
    expect(mocks.getDocument.mock.calls.length).toBeGreaterThan(loadsBefore);
    expect(rail().map((el) => el.dataset.version)).toEqual(["4", "3", "2", "1"]);
    expect(mocks.restoreDocumentVersion).toHaveBeenCalledTimes(1);
    expect(document.body.textContent).not.toContain("Restore v1 as v4?");
  });
});

describe("DocumentReview: open chat", () => {
  const openChat = () => button("Open chat");

  it("goes to the workspace and session in the version's own provenance for a live session", async () => {
    show(2); // v2 was written in session s1
    mocks.getChatSession.mockResolvedValue({ id: "s1", workspace_id: "w1", status: "Active" });
    await mount();
    await openPanel("details");
    expect(mocks.getChatSession).toHaveBeenCalledWith("s1");
    expect(openChat().disabled).toBe(false);
    await actUi(() => openChat().click());
    const s = useAppStore.getState();
    expect(s.selectedWorkspaceId).toBe("w1");
    expect(s.selectedSessionIdByWorkspaceId.w1).toBe("s1");
    expect(s.documentsOpen).toBe(false);
    // Sessions the store had not loaded are added, as the scheduler's open does.
    expect(s.sessionsByWorkspace.w1?.map((x) => x.id)).toEqual(["s1"]);
  });

  it("deactivates the workspace's file tab so the chat is what shows, like a chat tab click", async () => {
    const clearActiveFileTab = vi.fn();
    useAppStore.setState({ clearActiveFileTab });
    mocks.getChatSession.mockResolvedValue({ id: "s1", workspace_id: "w1", status: "Active" });
    show(2);
    await mount();
    await openPanel("details");
    await actUi(() => openChat().click());
    expect(clearActiveFileTab).toHaveBeenCalledExactlyOnceWith("w1");
  });

  it("uses the shown version's session, not the document's first", async () => {
    show(3); // v3 was written in session s2
    await mount();
    await openPanel("details");
    expect(mocks.getChatSession).toHaveBeenCalledWith("s2");
    expect(mocks.getChatSession).not.toHaveBeenCalledWith("s1");
  });

  it("is disabled with a reason when the session was deleted", async () => {
    mocks.getChatSession.mockRejectedValue("Session not found");
    show(2);
    await mount();
    await openPanel("details");
    expect(openChat().disabled).toBe(true);
    expect(document.querySelector('[data-testid="review-chat-reason"]')!.textContent).toContain(
      "chat session this was made in no longer exists",
    );
    await actUi(() => openChat().click());
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
  });

  it("is disabled with a reason when the workspace was deleted, and keeps its recorded name", async () => {
    useAppStore.setState({ workspaces: [] });
    show(2);
    await mount();
    await openPanel("details");
    expect(openChat().disabled).toBe(true);
    expect(document.querySelector('[data-testid="review-chat-reason"]')!.textContent).toContain(
      "workspace this was made in no longer exists",
    );
    // Names are the snapshots stored with the version.
    expect(document.body.textContent).toContain("seed-shop");
    expect(document.body.textContent).toContain("checkout-latency");
  });

  it("is disabled for an archived workspace, an archived session, and a lookup that failed", async () => {
    show(2);
    useAppStore.setState({ workspaces: [workspace({ status: "Archived" })] });
    await mount();
    await openPanel("details");
    expect(document.querySelector('[data-testid="review-chat-reason"]')!.textContent).toContain("is archived");
    await cleanupUi();

    useAppStore.setState({ workspaces: [workspace()] });
    mocks.getChatSession.mockResolvedValue({ id: "s1", workspace_id: "w1", status: "Archived" });
    await mount();
    await openPanel("details");
    expect(document.querySelector('[data-testid="review-chat-reason"]')!.textContent).toContain("was archived");
    await cleanupUi();

    mocks.getChatSession.mockRejectedValue(new Error("network down"));
    await mount();
    await openPanel("details");
    expect(document.querySelector('[data-testid="review-chat-reason"]')!.textContent).toContain("Could not check");
  });

  it("is disabled when the session id now belongs to a different workspace", async () => {
    mocks.getChatSession.mockResolvedValue({ id: "s1", workspace_id: "w-other", status: "Active" });
    show(2);
    await mount();
    await openPanel("details");
    expect(openChat().disabled).toBe(true);
    expect(document.querySelector('[data-testid="review-chat-reason"]')!.textContent).toContain(
      "belongs to a different workspace",
    );
    await actUi(() => openChat().click());
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
  });

  it("is disabled for a restore: it was made by the user, not in a chat", async () => {
    mocks.getDocument.mockResolvedValue(record({ current_version: 4 }));
    mocks.listDocumentVersions.mockResolvedValue([
      version(4, { source: "restore", restored_from: 1, author: NO_AUTHOR }),
      ...VERSIONS,
    ]);
    show(4);
    await mount();
    await openPanel("details");
    expect(openChat().disabled).toBe(true);
    expect(document.body.textContent).toContain("Restored by you from v1");
    expect(mocks.getChatSession).not.toHaveBeenCalled();
  });
});

describe("DocumentReview: tags, actions and events", () => {
  const tagInput = () => document.querySelector<HTMLInputElement>('input[placeholder="Add a tag"]')!;
  const type = async (value: string) => {
    const input = tagInput();
    await actUi(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };

  it("adds a tag through update tags with the latest list, then reloads from the core", async () => {
    mocks.updateDocumentMeta.mockResolvedValue({ document: record({ tags: ["perf", "ci"] }), warnings: [] });
    show();
    await mount();
    await openPanel("details");
    await type("ci");
    await actUi(() => button("Add").click());
    await settle();
    expect(mocks.updateDocumentMeta).toHaveBeenCalledExactlyOnceWith(DOC, { tags: ["perf", "ci"] });
  });

  it("stays disabled until the reload lands, so a second edit cannot be built from the old list", async () => {
    mocks.getDocument.mockResolvedValue(record({ tags: ["perf", "ci"] }));
    mocks.updateDocumentMeta.mockResolvedValue({ document: record(), warnings: [] });
    show();
    await mount();
    await openPanel("details");
    const remove = (tag: string) =>
      document.querySelector<HTMLButtonElement>(`button[aria-label="Remove tag ${tag}"]`)!;
    let release!: (r: DocumentRecord) => void;
    mocks.getDocument.mockReturnValueOnce(new Promise<DocumentRecord>((r) => (release = r)));
    await actUi(() => remove("perf").click());
    await settle();
    expect(mocks.updateDocumentMeta).toHaveBeenCalledExactlyOnceWith(DOC, { tags: ["ci"] });
    // The update is done but the reload has not landed: the list on screen is still old.
    expect(remove("ci").disabled).toBe(true);
    await actUi(() => remove("ci").click());
    expect(mocks.updateDocumentMeta).toHaveBeenCalledTimes(1);

    await actUi(() => release(record({ tags: ["ci"] })));
    await settle();
    expect(remove("ci").disabled).toBe(false);
    await actUi(() => remove("ci").click());
    expect(mocks.updateDocumentMeta).toHaveBeenLastCalledWith(DOC, { tags: [] });
  });

  it("removes a tag", async () => {
    mocks.updateDocumentMeta.mockResolvedValue({ document: record({ tags: [] }), warnings: [] });
    show();
    await mount();
    await openPanel("details");
    await actUi(() => document.querySelector<HTMLButtonElement>('button[aria-label="Remove tag perf"]')!.click());
    expect(mocks.updateDocumentMeta).toHaveBeenCalledExactlyOnceWith(DOC, { tags: [] });
  });

  it("refuses a duplicate (case-insensitively) and an over-long tag inline, without asking the core", async () => {
    show();
    await mount();
    await openPanel("details");
    await type("PERF");
    await actUi(() => button("Add").click());
    expect(document.body.textContent).toContain("already has the tag");
    await type("x".repeat(41));
    await actUi(() => button("Add").click());
    expect(document.body.textContent).toContain("A tag is at most 40 characters.");
    expect(mocks.updateDocumentMeta).not.toHaveBeenCalled();
  });

  it("shows the core's refusal inline and keeps the typed tag", async () => {
    mocks.updateDocumentMeta.mockRejectedValue(new Error("tags: too many"));
    show();
    await mount();
    await openPanel("details");
    await type("new");
    await actUi(() => button("Add").click());
    await settle();
    expect(document.body.textContent).toContain("Could not update the tags: tags: too many");
    expect(tagInput().value).toBe("new");
  });

  it("exports the version on screen to the chosen path, and does nothing when the dialog is cancelled", async () => {
    mocks.save.mockResolvedValueOnce("/tmp/out.html").mockResolvedValueOnce(null);
    show(2);
    await mount();
    await chooseMore("Export HTML");
    expect(mocks.getDocumentExportFileName).toHaveBeenCalledWith(DOC, 2);
    expect(mocks.exportDocumentHtml).toHaveBeenCalledExactlyOnceWith(DOC, 2, "/tmp/out.html");
    await chooseMore("Export HTML");
    expect(mocks.exportDocumentHtml).toHaveBeenCalledTimes(1);
  });

  it("opens the version on screen in the browser and toggles archive", async () => {
    mocks.openDocumentInBrowser.mockResolvedValue(undefined);
    mocks.setDocumentArchived.mockResolvedValue({});
    show(2);
    await mount();
    await chooseMore("Open in browser");
    expect(mocks.openDocumentInBrowser).toHaveBeenCalledWith(DOC, 2);
    await chooseMore("Archive");
    expect(mocks.setDocumentArchived).toHaveBeenCalledWith(DOC, true);
  });

  it("reloads on a document-changed event for this document, not for another", async () => {
    show();
    await mount();
    const loads = mocks.getDocument.mock.calls.length;
    await actUi(() => {
      for (const cb of [...mocks.listeners]) cb({ payload: { document_id: "someone-else", version: 2, kind: "edited" } });
    });
    await settle();
    expect(mocks.getDocument.mock.calls.length).toBe(loads);
    await emitChanged("edited", 3);
    expect(mocks.getDocument.mock.calls.length).toBe(loads + 1);
  });

  it("removes its event listener when it closes", async () => {
    show();
    await mount();
    expect(mocks.listeners).toHaveLength(1);
    await cleanupUi();
    await settle();
    expect(mocks.listeners).toHaveLength(0);
  });

  it("says so when the document no longer exists", async () => {
    mocks.getDocument.mockRejectedValue(new Error(`No document with id ${DOC}.`));
    show();
    await mount();
    expect(document.body.textContent).toContain("This document no longer exists.");
  });

  it("Back returns to the library", async () => {
    show(2);
    await mount();
    await actUi(() => button("Back to documents").click());
    expect(useAppStore.getState().openDocument).toBeNull();
  });
});

describe("DocumentReview: side panel", () => {
  it("is closed when a document is opened from the library, even if it was open before", async () => {
    useAppStore.setState({
      documentReviewPanel: { open: true, tab: "details" },
      documentsLibraryTab: "documents",
      documentsLibrarySource: "mine",
      documentsAvailability: { available: false, reason: null },
      documentsList: [{ document: record(), snippet: null, current: author() }],
      documentsCount: 1,
    });
    await renderUi(<DocumentsLibrary />);
    await settle();
    await actUi(() => document.querySelector<HTMLElement>("[data-doc-id]")!.click());
    await settle();
    expect(useAppStore.getState().openDocument?.documentId).toBe(DOC);
    expect(frames()).toHaveLength(1);
    expect(panel()).toBeNull();
    expect(panelButton().getAttribute("aria-expanded")).toBe("false");
  });

  it("opens on History from a card's Versions and Compare", async () => {
    useAppStore.setState({ documentReviewPanel: { open: false, tab: "details" } });
    openDocumentHistory(DOC, 2);
    await mount();
    expect(rail()).toHaveLength(3);
    await cleanupUi();
    useAppStore.setState({ documentReviewPanel: { open: false, tab: "details" } });
    openDocumentHistory(DOC, 3, 2);
    await mount();
    expect(rail()).toHaveLength(3);
  });

  it("the header button opens and closes it and reopens the tab last shown", async () => {
    show();
    await mount();
    expect(panel()).toBeNull();
    await actUi(() => panelButton().click());
    expect(rail()).toHaveLength(3);
    expect(document.activeElement).toBe(rail()[0]);
    await actUi(() => byText('[role="tab"]', "Details")!.click());
    expect(rail()).toHaveLength(0);
    expect(document.body.textContent).toContain("Made in");
    await actUi(() => panelButton().click());
    expect(panel()).toBeNull();
    await actUi(() => panelButton().click());
    expect(byText('[role="tab"]', "Details")!.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(byText('[role="tab"]', "Details"));
  });

  it("switches tabs with the arrow keys and keeps focus on the tab", async () => {
    show();
    await mount();
    await openPanel("details");
    const tab = (name: string) => byText('[role="tab"]', name)!;
    await actUi(() => tab("Details").focus());
    await press(tab("Details"), "ArrowLeft");
    expect(tab("History").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(tab("History"));
    expect(rail()).toHaveLength(3);
    expect([tab("History").tabIndex, tab("Details").tabIndex]).toEqual([0, -1]);
  });

  it("Escape inside it closes it, returns focus to the button and goes no further", async () => {
    const outside = vi.fn();
    window.addEventListener("keydown", outside);
    try {
      show();
      await mount();
      await openPanel("history");
      await press(rail()[1], "Escape");
      expect(panel()).toBeNull();
      expect(document.activeElement).toBe(panelButton());
      expect(outside).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", outside);
    }
  });

  it("keeps focus inside after a click on plain content or a tab, so Escape still reaches it", async () => {
    show();
    await mount();
    await openPanel("history");
    // A click on plain content focuses the nearest focusable ancestor.
    const line = document.querySelector('[role="tabpanel"] span')!;
    expect(line.closest("[tabindex]")).toBe(panel());
    // WebKit leaves focus alone when a button is clicked, so the tab takes it.
    await actUi(() => (document.activeElement as HTMLElement).blur());
    await actUi(() => byText('[role="tab"]', "Details")!.click());
    expect(document.activeElement).toBe(byText('[role="tab"]', "Details"));
    await press(document.activeElement!, "Escape");
    expect(panel()).toBeNull();
  });

  it("keeps focus inside after a tag is saved or removed", async () => {
    mocks.updateDocumentMeta.mockResolvedValue({ document: record(), warnings: [] });
    show();
    await mount();
    await openPanel("details");
    const input = document.querySelector<HTMLInputElement>('input[placeholder="Add a tag"]')!;
    const remove = document.querySelector<HTMLButtonElement>('button[aria-label="Remove tag perf"]')!;
    remove.focus();
    mocks.getDocument.mockResolvedValue(record({ tags: [] }));
    await actUi(() => remove.click());
    await settle();
    expect(remove.isConnected).toBe(false);
    expect(document.activeElement).toBe(input);
  });

  it("keeps the tag field focusable while a tag is being saved", async () => {
    let finish: (value: unknown) => void = () => {};
    mocks.updateDocumentMeta.mockReturnValue(new Promise((resolve) => (finish = resolve)));
    show();
    await mount();
    await openPanel("details");
    await actUi(() => document.querySelector<HTMLButtonElement>('button[aria-label="Remove tag perf"]')!.click());
    const input = document.querySelector<HTMLInputElement>('input[placeholder="Add a tag"]')!;
    // jsdom keeps focus on a disabled field, so the attribute is what counts.
    expect(input.disabled).toBe(false);
    expect(input.readOnly).toBe(true);
    await actUi(() => finish({ document: record({ tags: [] }), warnings: [] }));
    await settle();
    expect(input.readOnly).toBe(false);
  });

  it("puts focus back in the panel when the restore or link dialog closes", async () => {
    mocks.getDocument.mockResolvedValue(
      record({ links: [{ kind: "url", target: "https://example.com/spec", label: "Spec" }] }),
    );
    show(1);
    await mount();
    await openPanel("history");
    await actUi(() => button("Restore v1 as v4").click());
    expect(panel()!.contains(document.activeElement)).toBe(false);
    await actUi(() => button("Cancel").click());
    expect(document.activeElement).toBe(panel());
    await openPanel("details");
    await actUi(() => button("Spec").click());
    await actUi(() => button("Cancel").click());
    expect(document.activeElement).toBe(button("Spec"));
  });

  it("moves the history's tab stop to a version chosen from the header", async () => {
    show(3);
    await mount();
    await openPanel("history");
    await actUi(() => button("v3").click());
    await actUi(() => document.querySelectorAll<HTMLElement>('[role="menuitem"]')[2].click());
    await settle();
    expect(rail().map((el) => el.tabIndex)).toEqual([-1, -1, 0]);
  });

  it("lies over the page only while open in a narrow view", async () => {
    const width = vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(700);
    vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} unobserve() {} });
    try {
      show();
      await mount();
      expect(document.querySelector('[data-panel="closed"]')).not.toBeNull();
      await openPanel("history");
      expect(document.querySelector('[data-panel="overlay"]')).not.toBeNull();
    } finally {
      width.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("its Close button closes it and returns focus to the header button", async () => {
    show();
    await mount();
    await openPanel("details");
    await actUi(() => button("Close panel").click());
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(panelButton());
  });

  it("stays open across version switches, and never remounts the document", async () => {
    show();
    await mount();
    const frame = frames()[0];
    await openPanel("history");
    expect(frames()[0]).toBe(frame);
    await actUi(() => rail()[1].click());
    await settle();
    expect(rail()).toHaveLength(3);
    expect(frames()[0]).toBe(frame);
    await actUi(() => panelButton().click());
    expect(frames()[0]).toBe(frame);
  });

  it("gives screen readers the full keys and shows a short line", async () => {
    show();
    await mount();
    await openPanel("history");
    const list = document.querySelector('[data-testid="review-rail"]')!;
    const help = document.getElementById(list.getAttribute("aria-describedby")!)!;
    expect(help.textContent).toContain("Space, or Shift-click, picks a second version to compare");
    expect(help.className).toContain("srOnly");
  });

  it("Details shows the document's metadata, and a document link opens in the review view", async () => {
    const OTHER = "11111111-2222-4333-8444-555555555555";
    const reviewers = ["Ana", "Ben", "Cy", "Di", "Eve"];
    mocks.getDocument.mockImplementation(async (id: string) =>
      id === OTHER
        ? record({ id: OTHER, title: "The older plan" })
        : record({
            author: "Sam",
            for: "Platform team",
            reviewers,
            supersedes: OTHER,
            proposed_status: "accepted",
            links: [{ kind: "workspace", target: "docs/plan.md", label: "Plan file" }],
          }),
    );
    show();
    await mount();
    await openPanel("details");
    const value = (key: string) =>
      document.querySelector(`[data-meta="${key}"]`)?.lastElementChild?.textContent;
    expect(value("author")).toBe("Sam");
    expect(value("for")).toBe("Platform team");
    expect(value("reviewers")).toBe("Ana, Ben, Cy, Di, Eve");
    expect(value("proposed")).toBe("Acceptance requested");
    expect(value("supersedes")).toBe("The older plan");
    expect(value("links")).toBe("Plan file");
    expect(document.body.textContent).toContain("cdn.jsdelivr.net");
    expect(document.body.textContent).toContain("38 KB · 412 words");
    await actUi(() => button("The older plan").click());
    expect(useAppStore.getState().openDocument?.documentId).toBe(OTHER);
    expect(useAppStore.getState().documentPane).toBeNull();
  });
});

describe("DocumentReview: header", () => {
  const bar = () => document.querySelector('[data-testid="review-bar"]');
  const acceptButton = () => document.querySelector<HTMLButtonElement>('[data-testid="document-accept"]');
  const toasts = () => useAppStore.getState().toasts.map((x) => x.message);

  it("shows the slim bar only for an older version or a comparison", async () => {
    show();
    await mount();
    expect(bar()).toBeNull();
    expect(document.body.textContent).not.toContain("Showing v");
    await actUi(() => show(2));
    await settle();
    expect(bar()!.textContent).toContain("Showing v2. The current version is v3.");
    await actUi(() => button("Show v3").click());
    expect(useAppStore.getState().openDocument).toEqual({ documentId: DOC, version: null, compareTo: null });
    expect(bar()).toBeNull();
    await actUi(() => show(3, 1));
    await settle();
    expect(bar()!.textContent).toContain("Comparing v1 → v3");
    await actUi(() => button("Stop comparing").click());
    expect(useAppStore.getState().openDocument).toEqual({ documentId: DOC, version: 3, compareTo: null });
    // The button is gone; focus stays in the view.
    expect(document.activeElement).toBe(document.querySelector('[data-testid="document-review"]'));
  });

  it("chooses a version from the header menu", async () => {
    show();
    await mount();
    await actUi(() => button("v3").click());
    const items = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')];
    expect(items.map((i) => i.textContent)).toEqual(["v3 (latest)Change 3", "v2Change 2", "v1Change 1"]);
    await actUi(() => items[1].click());
    expect(frames().map((f) => f.dataset.version)).toEqual(["2"]);
  });

  it("accepts the version on screen, and offers it only for the current one of a draft or in-review document", async () => {
    mocks.acceptDocument.mockResolvedValue(record({ status: "accepted" }));
    show();
    await mount();
    await actUi(() => show(2));
    await settle();
    expect(acceptButton()).toBeNull();
    await actUi(() => show());
    await settle();
    mocks.getDocument.mockResolvedValue(record({ status: "accepted", accepted_version: 3 }));
    await actUi(() => acceptButton()!.click());
    await settle();
    expect(mocks.acceptDocument).toHaveBeenCalledExactlyOnceWith(DOC, 3);
    expect(acceptButton()).toBeNull();
    expect(document.querySelector('[data-testid="document-status"]')!.getAttribute("data-status")).toBe("accepted");
  });

  it("a newer version saved meanwhile refuses the accept, says so and shows it", async () => {
    show(3);
    await mount();
    mocks.acceptDocument.mockImplementation(async () => {
      mocks.getDocument.mockResolvedValue(record({ current_version: 4 }));
      mocks.listDocumentVersions.mockResolvedValue([version(4), ...VERSIONS]);
      throw new Error("moved on");
    });
    await actUi(() => acceptButton()!.click());
    await settle();
    expect(mocks.acceptDocument).toHaveBeenCalledExactlyOnceWith(DOC, 3);
    expect(toasts()).toEqual(["A newer version exists. Showing it now; review it before accepting."]);
    expect(frames().map((f) => f.dataset.version)).toEqual(["4"]);
    // Nothing was accepted: the newer version is there to accept.
    expect(acceptButton()).not.toBeNull();
  });

  it("does not reopen a document the user left while its accept was refused", async () => {
    show(3);
    await mount();
    let fail!: (e: Error) => void;
    mocks.acceptDocument.mockReturnValue(new Promise((_, reject) => (fail = reject)));
    await actUi(() => acceptButton()!.click());
    await actUi(() => useAppStore.getState().closeDocumentInLibrary());
    mocks.getDocument.mockResolvedValue(record({ current_version: 4 }));
    await actUi(() => fail(new Error("moved on")));
    await settle();
    expect(useAppStore.getState().openDocument).toBeNull();
  });

  it("reports a failed action while the panel is closed", async () => {
    mocks.setDocumentArchived.mockRejectedValue(new Error("disk full"));
    show();
    await mount();
    await chooseMore("Archive");
    expect(toasts()).toEqual(["Could not complete that action: disk full"]);
  });
});

describe("DocumentReview: selected text", () => {
  const select = async (quote: string) => {
    await actUi(() => frameMock.select!(quote));
  };

  it("asks the chat that wrote the version, and opens it with the document beside it", async () => {
    mocks.getChatSession.mockResolvedValue({ id: "s1", workspace_id: "w1", status: "Active" });
    // Another chat is selected in that workspace; the writer's is asked.
    useAppStore.setState({ selectedSessionIdByWorkspaceId: { w1: "s9" } });
    show(2);
    await mount();
    await select("840 ms");
    await actUi(() => button("Ask about this").click());
    const s = useAppStore.getState();
    expect(s.composerDocRefs.s1).toMatchObject([
      { documentId: DOC, version: 2, title: "Checkout got slower", quote: "840 ms" },
    ]);
    expect(s.composerDocRefs.s9).toBeUndefined();
    expect(s.selectedWorkspaceId).toBe("w1");
    expect(s.selectedSessionIdByWorkspaceId.w1).toBe("s1");
    expect(s.documentsOpen).toBe(false);
    expect(s.documentPane).toEqual({ documentId: DOC, version: 2, compareTo: null });
    expect(s.documentPaneWorkspaceId).toBe("w1");
  });

  it("offers only Copy when the chat is gone or its workspace is remote", async () => {
    mocks.getChatSession.mockRejectedValue("Session not found");
    show(2);
    await mount();
    await select("840 ms");
    expect(button("Copy")).toBeTruthy();
    expect(byText("button", "Ask about this")).toBeUndefined();
    await cleanupUi();

    mocks.getChatSession.mockResolvedValue({ id: "s1", workspace_id: "w1", status: "Active" });
    useAppStore.setState({ workspaces: [workspace({ remote_connection_id: "conn-1" })] });
    await mount();
    await select("840 ms");
    expect(button("Copy")).toBeTruthy();
    expect(byText("button", "Ask about this")).toBeUndefined();
  });

  it("hides the bar when the selection clears or the version changes", async () => {
    show(3);
    await mount();
    await select("840 ms");
    expect(document.querySelector('[data-testid="review-selection-slot"]')).not.toBeNull();
    await select("");
    expect(document.querySelector('[data-testid="review-selection-slot"]')).toBeNull();
    await select("840 ms");
    await actUi(() => show(2));
    await settle();
    expect(document.querySelector('[data-testid="review-selection-slot"]')).toBeNull();
  });
});
