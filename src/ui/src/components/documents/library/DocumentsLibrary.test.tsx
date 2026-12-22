// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import type { DocumentFacets, DocumentRecord, DocumentSearchHit } from "../../../types/documents";
import "../../../i18n";
import { DRAFT_LIFECYCLE } from "../lifecycleFixture";

const mocks = vi.hoisted(() => ({
  searchDocuments: vi.fn(),
  countDocuments: vi.fn(),
  getDocumentFacets: vi.fn(),
  getDocumentsAvailability: vi.fn(),
  setDocumentPinned: vi.fn(),
  setDocumentArchived: vi.fn(),
  openDocumentInBrowser: vi.fn(),
}));
vi.mock("../../../services/tauri/documents", () => mocks);

// The frame itself is covered in DocumentFrame.test.tsx; a stub keeps happy-dom
// from loading each frame's URL and lets the test count what is mounted.
vi.mock("../DocumentFrame", () => ({ DocumentFrame: () => <iframe title="" /> }));
// The review view has its own tests; here it only has to be what a card opens.
vi.mock("../review/DocumentReview", () => ({
  DocumentReview: ({ open }: { open: { documentId: string } }) => (
    <div data-testid="review-stub">{open.documentId}</div>
  ),
}));

const { useAppStore } = await import("../../../stores/useAppStore");
const { DEFAULT_DOCUMENTS_FILTERS, DOCUMENTS_REFRESH_DELAY_MS, EMPTY_DOCUMENT_FACETS } = await import(
  "../../../stores/slices/documentsSlice"
);
const { DocumentsLibrary } = await import("./DocumentsLibrary");
const { SEARCH_DEBOUNCE_MS } = await import("./LibraryFilters");
const { MAX_LIVE_THUMBNAILS } = await import("../thumbnailSlots");
const { rememberLibraryScroll, requestLibraryReturn } = await import("./libraryReturn");

function doc(id: string, patch: Partial<DocumentRecord> = {}): DocumentRecord {
  return {
    id,
    title: `Title ${id}`,
    description: `About ${id}`,
    tags: [],
    current_version: 2,
    pinned: false,
    archived: false,
    provenance: {
      harness: "codex",
      repository_id: "r1",
      repository_name: "seed-shop",
      workspace_id: "w1",
      workspace_name: "checkout",
      chat_session_id: null,
      chat_message_id: null,
    },
    created_at: "2026-12-09T10:00:00.000000Z",
    updated_at: new Date(Date.now() - 2 * 3600 * 1000).toISOString(),
    ...DRAFT_LIFECYCLE,
    ...patch,
  };
}

function hit(
  id: string,
  patch: Partial<DocumentRecord> = {},
  snippet: DocumentSearchHit["snippet"] = null,
  current?: Partial<DocumentSearchHit["current"]>,
): DocumentSearchHit {
  const document = doc(id, patch);
  // Unless a test says otherwise the newest version was written where version 1 was.
  return { document, snippet, current: { ...document.provenance, ...current } };
}

const FACETS: DocumentFacets = {
  repositories: [{ id: "r1", name: "seed-shop", repository_id: null }],
  workspaces: [
    { id: "w1", name: "checkout", repository_id: "r1" },
    { id: "w2", name: "elsewhere", repository_id: "r2" },
  ],
  harnesses: ["claude_code", "CLI"],
  tags: ["ci", "perf"],
  pinned_count: 3,
};

function setStore(hits: DocumentSearchHit[], extra: Record<string, unknown> = {}) {
  useAppStore.setState({
    documentsAvailability: { available: true, reason: null },
    documentsList: hits,
    documentsCount: hits.length,
    documentsTotalCount: hits.length,
    documentsFacets: FACETS,
    documentsFilters: DEFAULT_DOCUMENTS_FILTERS,
    documentsViewMode: "grid",
    documentsLoading: false,
    documentsError: null,
    documentPane: null,
    openDocument: null,
    documentsOpen: true,
    ...extra,
  });
  // The library refreshes on mount; answer with the same list.
  mocks.searchDocuments.mockResolvedValue(hits);
  mocks.countDocuments.mockResolvedValue(hits.length);
}

function select(label: string): HTMLSelectElement {
  const el = document.querySelector<HTMLSelectElement>(`select[aria-label="${label}"]`);
  if (!el) throw new Error(`no select ${label}`);
  return el;
}

function optionLabels(el: HTMLSelectElement): string[] {
  return [...el.options].map((o) => o.textContent ?? "");
}

async function change(el: HTMLSelectElement, value: string) {
  await actUi(() => {
    el.value = value;
    el.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

function openButtons(): HTMLButtonElement[] {
  return [...document.querySelectorAll<HTMLButtonElement>("button[data-doc-id]")];
}

beforeEach(() => {
  for (const m of Object.values(mocks)) m.mockReset();
  mocks.getDocumentFacets.mockResolvedValue(FACETS);
  mocks.setDocumentPinned.mockResolvedValue({});
  mocks.setDocumentArchived.mockResolvedValue({});
  mocks.openDocumentInBrowser.mockResolvedValue(undefined);
  vi.stubGlobal("IntersectionObserver", undefined);
});

afterEach(async () => {
  await cleanupUi();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  useAppStore.setState({ documentsFacets: EMPTY_DOCUMENT_FACETS });
});

describe("DocumentsLibrary", () => {
  it("shows total and pinned counts in the header", async () => {
    setStore([hit("a"), hit("b")]);
    mocks.countDocuments.mockImplementation(async (q: { limit?: number | null }) =>
      q.limit === undefined ? 24 : 2,
    );
    const { container } = await renderUi(<DocumentsLibrary />);
    expect(container.querySelector("h2")?.textContent).toBe("Documents");
    expect(container.textContent).toContain("24 documents");
    expect(container.textContent).toContain("3 pinned");
  });

  it("lists only filter values that exist, scoped to the chosen repository", async () => {
    setStore([hit("a")]);
    await renderUi(<DocumentsLibrary />);
    expect(optionLabels(select("Repository"))).toEqual(["All repositories", "seed-shop"]);
    expect(optionLabels(select("Workspace"))).toEqual(["All workspaces", "checkout", "elsewhere"]);
    expect(optionLabels(select("Made by"))).toEqual(["Anyone", "Claude Code", "CLI"]);
    expect(optionLabels(select("Tag"))).toEqual(["Any tag", "ci", "perf"]);

    await change(select("Repository"), "r1");
    expect(optionLabels(select("Workspace"))).toEqual(["All workspaces", "checkout"]);
  });

  it("each control sets its filter, and a repository change drops the workspace", async () => {
    setStore([hit("a")]);
    await renderUi(<DocumentsLibrary />);
    const filters = () => useAppStore.getState().documentsFilters;

    await change(select("Workspace"), "w1");
    expect(filters().workspaceId).toBe("w1");
    await change(select("Repository"), "r1");
    expect(filters()).toMatchObject({ repositoryId: "r1", workspaceId: null });
    await change(select("Made by"), "CLI");
    await change(select("Tag"), "ci");
    await change(select("Updated"), "week");
    expect(filters()).toMatchObject({ harness: "CLI", tag: "ci", updated: "week" });

    const chip = (name: string) =>
      [...document.querySelectorAll("button[aria-pressed]")].find((b) => b.textContent === name)!;
    await actUi(() => (chip("Pinned") as HTMLButtonElement).click());
    await actUi(() => (chip("Archived") as HTMLButtonElement).click());
    expect(filters()).toMatchObject({ pinned: true, archived: true });
  });

  it("filters by status, lists the four statuses, and shows each document's status word", async () => {
    setStore([hit("a", { status: "accepted" }), hit("b", { status: "superseded" })]);
    await renderUi(<DocumentsLibrary />);
    expect(optionLabels(select("Status"))).toEqual([
      "Any status",
      "Draft",
      "In review",
      "Accepted",
      "Superseded",
    ]);
    const words = [...document.querySelectorAll('[data-testid="document-status"]')].map((n) => n.textContent);
    expect(words).toEqual(["Accepted", "Superseded"]);

    await change(select("Status"), "in-review");
    expect(useAppStore.getState().documentsFilters.status).toBe("in-review");
    await change(select("Status"), "");
    expect(useAppStore.getState().documentsFilters.status).toBeNull();
  });

  it("debounces the search box into the filters", async () => {
    setStore([hit("a")]);
    await renderUi(<DocumentsLibrary />);
    // Earlier tests may have left the slice's coalescing timer pending; let it
    // fire so this test's own change schedules a fresh one.
    await new Promise((resolve) => setTimeout(resolve, DOCUMENTS_REFRESH_DELAY_MS + 20));
    vi.useFakeTimers();
    const input = document.querySelector<HTMLInputElement>('input[type="search"]')!;
    const type = async (value: string) =>
      actUi(() => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(input, value);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });

    await type("lat");
    await type("latency");
    await actUi(() => vi.advanceTimersByTime(SEARCH_DEBOUNCE_MS - 1));
    expect(useAppStore.getState().documentsFilters.query).toBe("");
    await actUi(() => vi.advanceTimersByTime(1));
    expect(useAppStore.getState().documentsFilters.query).toBe("latency");
    await actUi(() => vi.advanceTimersByTime(DOCUMENTS_REFRESH_DELAY_MS));
    expect(mocks.searchDocuments).toHaveBeenLastCalledWith(
      expect.objectContaining({ query: "latency" }),
    );
  });

  it("clears the box when the filters are reset", async () => {
    setStore([hit("a")], { documentsFilters: { ...DEFAULT_DOCUMENTS_FILTERS, query: "flaky" } });
    await renderUi(<DocumentsLibrary />);
    const input = document.querySelector<HTMLInputElement>('input[type="search"]')!;
    expect(input.value).toBe("flaky");
    await actUi(() => useAppStore.getState().resetDocumentsFilters());
    expect(input.value).toBe("");
  });

  it("marks match ranges as text and never injects the document's markup", async () => {
    const text = '<img src=x onerror="alert(1)"> flake <b>bold</b>';
    const start = text.indexOf("flake");
    setStore([hit("a", {}, { text, ranges: [{ start, end: start + 5 }] })]);
    const { container } = await renderUi(<DocumentsLibrary />);

    const snippet = container.querySelector('[data-testid="document-snippet"]')!;
    expect(snippet.textContent).toBe(text);
    expect(snippet.querySelectorAll("mark")).toHaveLength(1);
    expect(snippet.querySelector("mark")?.textContent).toBe("flake");
    expect(snippet.querySelector("img, b")).toBeNull();
  });

  it("renders titles, descriptions and names from the document as text", async () => {
    setStore([
      hit("a", {
        title: "<script>alert(1)</script>",
        description: "<i>desc</i>",
        provenance: { ...doc("x").provenance, repository_name: "<u>repo</u>", workspace_name: "<s>ws</s>" },
      }),
    ]);
    const { container } = await renderUi(<DocumentsLibrary />);
    const item = container.querySelector('[data-testid="document-item"]')!;
    expect(item.querySelector("script, i, u, s")).toBeNull();
    expect(item.textContent).toContain("<script>alert(1)</script>");
    expect(item.textContent).toContain("<u>repo</u> / <s>ws</s>");
  });

  it("shows the newest version's names, which are the ones the filters offer", async () => {
    setStore([hit("a", {}, null, { workspace_name: "renamed", harness: "claude_code" })]);
    const { container } = await renderUi(<DocumentsLibrary />);
    const text = container.querySelector('[data-testid="document-item"]')!.textContent;
    expect(text).toContain("seed-shop / renamed");
    expect(text).toContain("Claude Code");
    expect(text).not.toContain("checkout");
  });

  it("shows provenance names for a document whose workspace is gone", async () => {
    // The ids no longer match any workspace; the stored names are all there is.
    setStore([
      hit("a", {
        provenance: {
          ...doc("x").provenance,
          workspace_id: "deleted-workspace",
          workspace_name: "old-workspace",
        },
      }),
    ]);
    const { container } = await renderUi(<DocumentsLibrary />);
    expect(container.textContent).toContain("seed-shop / old-workspace");
  });

  it("labels archived documents and offers Unarchive", async () => {
    setStore([hit("a", { archived: true })], {
      documentsFilters: { ...DEFAULT_DOCUMENTS_FILTERS, archived: true },
    });
    const { container } = await renderUi(<DocumentsLibrary />);
    expect(container.textContent).toContain("Archived");
    await actUi(() =>
      container.querySelector<HTMLButtonElement>('button[aria-haspopup="menu"]')!.click(),
    );
    const items = [...document.querySelectorAll('[role="menuitem"]')].map((i) => i.textContent);
    expect(items).toEqual(["Pin", "Unarchive", "Open in browser"]);
  });

  it("pins, archives and opens in the browser from the menu", async () => {
    setStore([hit("a"), hit("b", { pinned: true })]);
    await renderUi(<DocumentsLibrary />);
    const menuButtons = () => [...document.querySelectorAll<HTMLButtonElement>('button[aria-haspopup="menu"]')];
    const item = (name: string) =>
      [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((i) => i.textContent === name)!;

    await actUi(() => menuButtons()[0].click());
    await actUi(() => item("Pin").click());
    expect(mocks.setDocumentPinned).toHaveBeenCalledWith("a", true);

    await actUi(() => menuButtons()[0].click());
    await actUi(() => item("Archive").click());
    expect(mocks.setDocumentArchived).toHaveBeenCalledWith("a", true);

    await actUi(() => menuButtons()[0].click());
    await actUi(() => item("Open in browser").click());
    expect(mocks.openDocumentInBrowser).toHaveBeenCalledWith("a");

    await actUi(() => menuButtons()[1].click());
    expect(item("Unpin")).toBeTruthy();
  });

  it("pins from the card's pin control", async () => {
    setStore([hit("a")]);
    await renderUi(<DocumentsLibrary />);
    const pin = document.querySelector<HTMLButtonElement>("button[aria-pressed][aria-label^='Pin']")!;
    await actUi(() => pin.click());
    expect(mocks.setDocumentPinned).toHaveBeenCalledWith("a", true);
  });

  // Intentional change from the interim behaviour (pane when a workspace is
  // selected, browser plus a toast otherwise): the review view is the one
  // place a card opens, with or without a workspace.
  it.each([
    ["a workspace is selected", "ws-1"],
    ["no workspace is selected", null],
  ])("opens a card in the review view when %s", async (_name, workspaceId) => {
    setStore([hit("a", { current_version: 3 }), hit("b")], {
      selectedWorkspaceId: workspaceId,
      toasts: [],
    });
    await renderUi(<DocumentsLibrary />);
    await actUi(() => openButtons()[1].click());
    const s = useAppStore.getState();
    expect(s.openDocument).toEqual({ documentId: "b", version: null, compareTo: null });
    expect(s.documentPane).toBeNull();
    expect(s.documentsOpen).toBe(true);
    expect(s.toasts).toEqual([]);
    expect(mocks.openDocumentInBrowser).not.toHaveBeenCalled();
    expect(document.querySelector('[data-testid="review-stub"]')?.textContent).toBe("b");
    expect(document.querySelector('[data-testid="documents-library"]')).toBeNull();
  });

  it("after Back from a review, focuses that document's card and restores the scroll position", async () => {
    setStore([hit("a"), hit("b"), hit("c")]);
    rememberLibraryScroll("b", 321);
    requestLibraryReturn("b");
    await renderUi(<DocumentsLibrary />);
    expect(document.activeElement).toBe(openButtons()[1]);
    expect(document.querySelector<HTMLElement>("[data-testid=documents-library] > div:last-child")!.scrollTop).toBe(321);
  });

  it("after Back, focuses the search box when that document is not on the list", async () => {
    setStore([hit("a")]);
    requestLibraryReturn("gone");
    await renderUi(<DocumentsLibrary />);
    expect(document.activeElement).toBe(document.querySelector('input[type="search"]'));
  });

  it("does not move focus when the library opens any other way", async () => {
    setStore([hit("a")]);
    await renderUi(<DocumentsLibrary />);
    expect(document.activeElement).toBe(document.body);
  });

  it("loads the filter choices on open, and not on each keystroke", async () => {
    setStore([hit("a")]);
    await renderUi(<DocumentsLibrary />);
    expect(mocks.getDocumentFacets).toHaveBeenCalledTimes(1);
    useAppStore.getState().setDocumentsFilters({ query: "l" });
    useAppStore.getState().setDocumentsFilters({ query: "la" });
    await new Promise((r) => setTimeout(r, DOCUMENTS_REFRESH_DELAY_MS + 20));
    expect(mocks.getDocumentFacets).toHaveBeenCalledTimes(1);
    // Flipping the archived filter changes which documents the choices come from.
    await actUi(() => useAppStore.getState().setDocumentsFilters({ archived: true }));
    expect(mocks.getDocumentFacets).toHaveBeenLastCalledWith(true);
  });

  it("shows the no-documents state, with how agents make them", async () => {
    setStore([]);
    const { container } = await renderUi(<DocumentsLibrary />);
    expect(container.querySelector('[data-testid="documents-empty"]')).not.toBeNull();
    expect(container.textContent).toContain("claudette doc publish");
  });

  it("shows the no-results state and clears the filters from it", async () => {
    setStore([], { documentsFilters: { ...DEFAULT_DOCUMENTS_FILTERS, tag: "ci" } });
    const { container } = await renderUi(<DocumentsLibrary />);
    expect(container.querySelector('[data-testid="documents-no-results"]')).not.toBeNull();
    const clear = [...container.querySelectorAll("button")].filter(
      (b) => b.textContent === "Clear filters",
    );
    expect(clear.length).toBeGreaterThan(0);
    await actUi(() => clear[clear.length - 1].click());
    expect(useAppStore.getState().documentsFilters).toEqual(DEFAULT_DOCUMENTS_FILTERS);
  });

  it("moves between cards with the arrow keys in the grid and the list", async () => {
    setStore([hit("a"), hit("b"), hit("c")]);
    await renderUi(<DocumentsLibrary />);
    const key = (el: HTMLElement, k: string) =>
      actUi(() => {
        el.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));
      });

    // Without layout the grid is one column wide, so down moves one item.
    expect(openButtons().map((b) => b.tabIndex)).toEqual([0, -1, -1]);
    openButtons()[0].focus();
    await key(openButtons()[0], "ArrowDown");
    expect(document.activeElement).toBe(openButtons()[1]);
    expect(openButtons().map((b) => b.tabIndex)).toEqual([-1, 0, -1]);
    await key(openButtons()[1], "End");
    expect(document.activeElement).toBe(openButtons()[2]);
    await key(openButtons()[2], "Home");
    expect(document.activeElement).toBe(openButtons()[0]);

    await actUi(() => useAppStore.getState().setDocumentsViewMode("list"));
    openButtons()[0].focus();
    await key(openButtons()[0], "ArrowDown");
    expect(document.activeElement).toBe(openButtons()[1]);
    await key(openButtons()[1], "ArrowUp");
    expect(document.activeElement).toBe(openButtons()[0]);
  });

  it("switches between grid and list as UI-only state", async () => {
    setStore([hit("a")]);
    const { container } = await renderUi(<DocumentsLibrary />);
    expect(container.querySelector('[data-view="grid"]')).not.toBeNull();
    const list = container.querySelector<HTMLElement>('[aria-label="List view"]')!;
    await actUi(() => list.click());
    expect(useAppStore.getState().documentsViewMode).toBe("list");
    expect(container.querySelector('[data-view="list"]')).not.toBeNull();
  });

  it("mounts at most the cap's worth of frames for 200 documents", async () => {
    // Every thumbnail reports itself on screen, the worst case.
    class AllVisible {
      private cb: (e: { isIntersecting: boolean }[]) => void;
      constructor(cb: (e: { isIntersecting: boolean }[]) => void) {
        this.cb = cb;
      }
      observe() {
        queueMicrotask(() => this.cb([{ isIntersecting: true }]));
      }
      disconnect() {}
      unobserve() {}
    }
    vi.stubGlobal("IntersectionObserver", AllVisible);
    const hits = Array.from({ length: 200 }, (_, i) => hit(`doc-${i}`));
    setStore(hits);
    const { container } = await renderUi(<DocumentsLibrary />);
    await actUi(async () => {
      await Promise.resolve();
    });

    expect(container.querySelectorAll('[data-testid="document-item"]')).toHaveLength(200);
    expect(container.querySelectorAll("iframe").length).toBeLessThanOrEqual(MAX_LIVE_THUMBNAILS);
    expect(container.querySelectorAll("iframe").length).toBeGreaterThan(0);
  });
});
