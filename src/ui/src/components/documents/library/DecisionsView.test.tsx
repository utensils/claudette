// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import type { DocumentDecision } from "../../../types/documents";
import "../../../i18n";

const mocks = vi.hoisted(() => ({
  listDocumentDecisions: vi.fn(),
  searchDocuments: vi.fn(),
  countDocuments: vi.fn(),
  getDocumentFacets: vi.fn(),
  getDocumentsAvailability: vi.fn(),
  listeners: [] as Array<(event: { payload: unknown }) => void>,
}));
vi.mock("../../../services/tauri/documents", () => ({
  ...mocks,
  DOCUMENT_CHANGED_EVENT: "document-changed",
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (_name: string, cb: (event: { payload: unknown }) => void) => {
    mocks.listeners.push(cb);
    return Promise.resolve(() => {
      mocks.listeners.splice(mocks.listeners.indexOf(cb), 1);
    });
  },
}));
vi.mock("../review/DocumentReview", () => ({ DocumentReview: () => <div /> }));

const { useAppStore } = await import("../../../stores/useAppStore");
const { DEFAULT_DOCUMENTS_FILTERS, EMPTY_DOCUMENT_FACETS } = await import(
  "../../../stores/slices/documentsSlice"
);
const { DocumentsLibrary } = await import("./DocumentsLibrary");

function decision(id: string, patch: Partial<DocumentDecision> = {}): DocumentDecision {
  return {
    document: { id, title: `Doc ${id}` },
    status: "accepted",
    version: 1,
    position: 0,
    decided: `Decided ${id}`,
    because: "Because",
    rejected: [],
    revisit_if: null,
    supersedes: null,
    written_by: "claude_code",
    written_at: "2026-12-09T10:00:00Z",
    superseded_by: null,
    ...patch,
  };
}

function setStore(extra: Record<string, unknown> = {}) {
  useAppStore.setState({
    documentsAvailability: { available: true, reason: null },
    documentsList: [],
    documentsCount: 0,
    documentsTotalCount: 0,
    documentsFacets: EMPTY_DOCUMENT_FACETS,
    documentsFilters: DEFAULT_DOCUMENTS_FILTERS,
    documentsLibraryTab: "decisions",
    documentsDecisionFilters: { status: null, repositoryId: null },
    documentsLoading: false,
    documentsError: null,
    openDocument: null,
    selectedWorkspaceId: null,
    selectedRepositoryId: "r1",
    ...extra,
  });
}

async function mount() {
  await renderUi(<DocumentsLibrary />);
  await actUi(async () => {});
}

function rowFor(text: string): HTMLElement {
  const th = [...document.querySelectorAll("tbody th")].find((el) => el.textContent?.includes(text));
  if (!th) throw new Error(`no row ${text}`);
  return th.closest("tr") as HTMLElement;
}

beforeEach(() => {
  for (const m of [mocks.listDocumentDecisions, mocks.searchDocuments, mocks.countDocuments]) m.mockReset();
  mocks.getDocumentFacets.mockResolvedValue(EMPTY_DOCUMENT_FACETS);
  mocks.searchDocuments.mockResolvedValue([]);
  mocks.countDocuments.mockResolvedValue(0);
  mocks.listeners.length = 0;
  setStore();
});

afterEach(async () => {
  await cleanupUi();
});

describe("Decisions view", () => {
  it("renders a row per decision in the order the backend gave", async () => {
    mocks.listDocumentDecisions.mockResolvedValue([decision("a"), decision("b"), decision("c")]);
    await mount();
    const heads = [...document.querySelectorAll("thead th")].map((th) => th.textContent);
    expect(heads).toEqual(["Decision", "Status", "Document", "Written by", "Date", "Superseded by"]);
    const rows = [...document.querySelectorAll("tbody tr")];
    expect(rows.map((r) => r.querySelector("th button")?.textContent)).toEqual([
      "Decided a",
      "Decided b",
      "Decided c",
    ]);
    // The reason is in the row, under the decision, and not in the link's name.
    expect(rows[0].querySelector("th")?.textContent).toContain("Because");
    expect(rows[0].querySelector("th button")?.textContent).not.toContain("Because");
    expect(rows[0].textContent).toContain("Doc a");
    expect(rows[0].textContent).toContain("Claude Code");
    expect(rows[0].textContent).toContain("Accepted");
  });

  it("asks for everything by default", async () => {
    mocks.listDocumentDecisions.mockResolvedValue([]);
    await mount();
    expect(mocks.listDocumentDecisions).toHaveBeenLastCalledWith({ limit: 200 });
  });

  it("passes the status filter to the backend", async () => {
    mocks.listDocumentDecisions.mockResolvedValue([decision("a")]);
    await mount();
    const select = document.querySelector<HTMLSelectElement>('select[aria-label="Status"]')!;
    await actUi(() => {
      select.value = "superseded";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(mocks.listDocumentDecisions).toHaveBeenLastCalledWith({ limit: 200, status: "superseded" });
  });

  it("passes the repository to the backend for This repo, and clears it", async () => {
    mocks.listDocumentDecisions.mockResolvedValue([decision("a")]);
    await mount();
    const chip = [...document.querySelectorAll("button")].find((b) => b.textContent === "This repo")!;
    await actUi(() => chip.click());
    expect(mocks.listDocumentDecisions).toHaveBeenLastCalledWith({ limit: 200, repository_id: "r1" });
    expect(chip.getAttribute("aria-pressed")).toBe("true");
    await actUi(() => chip.click());
    expect(mocks.listDocumentDecisions).toHaveBeenLastCalledWith({ limit: 200 });
  });

  it("disables This repo when there is no current repository", async () => {
    setStore({ selectedRepositoryId: null });
    mocks.listDocumentDecisions.mockResolvedValue([]);
    await mount();
    const chip = [...document.querySelectorAll("button")].find((b) => b.textContent === "This repo")!;
    expect((chip as HTMLButtonElement).disabled).toBe(true);
  });

  it("keeps the status word on a superseded row, which is dimmed", async () => {
    mocks.listDocumentDecisions.mockResolvedValue([
      decision("old", { status: "superseded", superseded_by: { id: "new", title: "Newer doc" } }),
      decision("cur"),
    ]);
    await mount();
    const old = rowFor("Decided old");
    expect(old.dataset.superseded).toBe("true");
    expect(old.textContent).toContain("Superseded");
    expect(rowFor("Decided cur").dataset.superseded).toBeUndefined();
  });

  it("opens the row's document, and the superseding document from its cell", async () => {
    mocks.listDocumentDecisions.mockResolvedValue([
      decision("old", { status: "superseded", superseded_by: { id: "new", title: "Newer doc" } }),
    ]);
    await mount();
    const row = rowFor("Decided old");
    await actUi(() => row.querySelector<HTMLButtonElement>("th button")!.click());
    expect(useAppStore.getState().openDocument?.documentId).toBe("old");
    useAppStore.setState({ openDocument: null });
    await mount();
    const link = [...rowFor("Decided old").querySelectorAll("td button")].find((b) =>
      b.textContent?.includes("Newer doc"),
    ) as HTMLButtonElement;
    await actUi(() => link.click());
    expect(useAppStore.getState().openDocument?.documentId).toBe("new");
  });

  it("shows a dash with a spoken meaning when nothing superseded it", async () => {
    mocks.listDocumentDecisions.mockResolvedValue([decision("a")]);
    await mount();
    expect(rowFor("Decided a").textContent).toContain("Not superseded");
  });

  it("shows the empty state, and a different one when filters hide everything", async () => {
    mocks.listDocumentDecisions.mockResolvedValue([]);
    await mount();
    expect(document.body.textContent).toContain("No decisions yet");
    await cleanupUi();
    setStore({ documentsDecisionFilters: { status: "draft", repositoryId: null } });
    await mount();
    expect(document.body.textContent).toContain("No matching decisions");
  });

  it("shows a loading state, then an error", async () => {
    let reject: (e: Error) => void = () => {};
    mocks.listDocumentDecisions.mockReturnValue(new Promise((_, r) => (reject = r)));
    await renderUi(<DocumentsLibrary />);
    expect(document.querySelector("table")).toBeNull();
    expect(document.querySelector('[role="alert"]')).toBeNull();
    await actUi(async () => reject(new Error("boom")));
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("boom");
  });

  it("reloads when a document changes", async () => {
    mocks.listDocumentDecisions.mockResolvedValueOnce([decision("a")]);
    await mount();
    expect(rowFor("Decided a")).toBeTruthy();
    mocks.listDocumentDecisions.mockResolvedValueOnce([decision("a"), decision("b")]);
    await actUi(async () => {
      for (const cb of [...mocks.listeners])
        cb({ payload: { document_id: "b", version: 1, kind: "created" } });
    });
    expect(rowFor("Decided b")).toBeTruthy();
  });

  it("keeps the newest answer when an older load finishes last", async () => {
    const pending: Array<(rows: DocumentDecision[]) => void> = [];
    mocks.listDocumentDecisions.mockImplementation(
      () => new Promise<DocumentDecision[]>((resolve) => pending.push(resolve)),
    );
    await mount();
    // A document change starts a second load while the first is in flight.
    await actUi(async () => {
      for (const cb of [...mocks.listeners])
        cb({ payload: { document_id: "b", version: 1, kind: "created" } });
    });
    expect(pending).toHaveLength(2);
    await actUi(async () => pending[1]([decision("new")]));
    await actUi(async () => pending[0]([decision("old")]));
    expect(rowFor("Decided new")).toBeTruthy();
    expect(document.body.textContent).not.toContain("Decided old");
  });

  it("says the list may be out of date when a reload fails, and clears it on success", async () => {
    mocks.listDocumentDecisions.mockResolvedValueOnce([decision("a")]);
    await mount();
    expect(document.querySelector('[role="status"]')).toBeNull();
    mocks.listDocumentDecisions.mockRejectedValueOnce(new Error("boom"));
    const change = async () => {
      await actUi(async () => {
        for (const cb of [...mocks.listeners])
          cb({ payload: { document_id: "a", version: 2, kind: "edited" } });
      });
    };
    await change();
    expect(rowFor("Decided a")).toBeTruthy();
    expect(document.querySelector('[role="status"]')?.textContent).toContain("out of date");
    mocks.listDocumentDecisions.mockResolvedValueOnce([decision("a")]);
    await change();
    expect(document.querySelector('[role="status"]')).toBeNull();
  });

  it("keeps table roles on every part, for the stacked layout", async () => {
    mocks.listDocumentDecisions.mockResolvedValue([decision("a")]);
    await mount();
    const roles = (sel: string) => [...document.querySelectorAll(sel)].map((e) => e.getAttribute("role"));
    expect(roles("table")).toEqual(["table"]);
    expect(roles("thead, tbody")).toEqual(["rowgroup", "rowgroup"]);
    expect(new Set(roles("tr"))).toEqual(new Set(["row"]));
    expect(new Set(roles("thead th"))).toEqual(new Set(["columnheader"]));
    expect(roles("tbody th")).toEqual(["rowheader"]);
    expect(new Set(roles("tbody td"))).toEqual(new Set(["cell"]));
  });

  it("switches between the documents grid and the decisions table", async () => {
    mocks.listDocumentDecisions.mockResolvedValue([decision("a")]);
    await mount();
    const radios = [...document.querySelectorAll<HTMLElement>('[role="radio"]')];
    const docs = radios.find((r) => r.textContent === "Documents")!;
    expect(radios.find((r) => r.textContent === "Decisions")!.getAttribute("aria-checked")).toBe("true");
    await actUi(() => docs.click());
    expect(useAppStore.getState().documentsLibraryTab).toBe("documents");
    expect(document.querySelector("table")).toBeNull();
    expect(document.querySelector('input[type="search"]')).not.toBeNull();
  });
});
