import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  searchDocuments: vi.fn(),
  countDocuments: vi.fn(),
  getDocumentsAvailability: vi.fn(),
}));

vi.mock("../../services/tauri/documents", () => mocks);

import type { DocumentRecord, DocumentSearchHit } from "../../types/documents";
import { useAppStore } from "../useAppStore";
import {
  DEFAULT_DOCUMENTS_FILTERS,
  DOCUMENTS_AVAILABILITY_RETRIES,
  DOCUMENTS_AVAILABILITY_RETRY_MS,
  DOCUMENTS_REFRESH_DELAY_MS,
  documentsFiltersToSearch,
} from "./documentsSlice";

function hit(id: string): DocumentSearchHit {
  const document: DocumentRecord = {
    id,
    title: id,
    description: "",
    tags: [],
    current_version: 1,
    pinned: false,
    archived: false,
    provenance: {
      harness: null,
      repository_id: null,
      repository_name: null,
      workspace_id: null,
      workspace_name: null,
      chat_session_id: null,
      chat_message_id: null,
    },
    created_at: "2026-12-09T10:00:00.000000Z",
    updated_at: "2026-12-09T10:00:00.000000Z",
  };
  return { document, snippet: null };
}

function reset() {
  useAppStore.setState({
    documentsAvailability: { available: true, reason: null },
    documentsList: [],
    documentsCount: 0,
    documentsTotalCount: 0,
    documentsFilters: DEFAULT_DOCUMENTS_FILTERS,
    documentsError: null,
    documentsLoading: false,
    openDocument: null,
  });
}

describe("documentsSlice", () => {
  beforeEach(() => {
    mocks.searchDocuments.mockReset().mockResolvedValue([]);
    mocks.countDocuments.mockReset().mockResolvedValue(0);
    mocks.getDocumentsAvailability.mockReset();
    reset();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("maps filters to a core search", () => {
    const now = Date.parse("2026-12-09T12:00:00.000Z");
    expect(documentsFiltersToSearch(DEFAULT_DOCUMENTS_FILTERS, now)).toEqual({ limit: 200 });
    expect(
      documentsFiltersToSearch(
        {
          query: "  flaky  ",
          repositoryId: "r1",
          workspaceId: "w1",
          harness: "codex",
          tag: "report",
          updated: "week",
          archived: true,
          pinned: true,
        },
        now,
      ),
    ).toEqual({
      limit: 200,
      query: "flaky",
      repository_id: "r1",
      workspace_id: "w1",
      harness: "codex",
      tags: ["report"],
      updated_after: "2026-12-02T12:00:00.000Z",
      archived: true,
      pinned: true,
    });
  });

  it("refresh loads the list, the filtered count and the unfiltered total", async () => {
    mocks.searchDocuments.mockResolvedValue([hit("a"), hit("b")]);
    mocks.countDocuments.mockImplementation(async (q: { tags?: string[] }) => (q.tags ? 2 : 9));
    useAppStore.setState({ documentsFilters: { ...DEFAULT_DOCUMENTS_FILTERS, tag: "x" } });

    await useAppStore.getState().refreshDocuments();

    const s = useAppStore.getState();
    expect(s.documentsList.map((h) => h.document.id)).toEqual(["a", "b"]);
    expect(s.documentsCount).toBe(2);
    expect(s.documentsTotalCount).toBe(9);
    expect(s.documentsLoading).toBe(false);
    expect(mocks.countDocuments).toHaveBeenCalledWith({});
  });

  it("drops a reply that a newer refresh overtook", async () => {
    let first: (hits: DocumentSearchHit[]) => void = () => {};
    mocks.searchDocuments
      .mockReturnValueOnce(new Promise<DocumentSearchHit[]>((r) => (first = r)))
      .mockResolvedValueOnce([hit("new")]);

    const slow = useAppStore.getState().refreshDocuments();
    await useAppStore.getState().refreshDocuments();
    first([hit("old")]);
    await slow;

    expect(useAppStore.getState().documentsList.map((h) => h.document.id)).toEqual(["new"]);
  });

  it("keeps the list and reports an error when a refresh fails", async () => {
    useAppStore.setState({ documentsList: [hit("a")] });
    mocks.searchDocuments.mockRejectedValue(new Error("db locked"));

    await useAppStore.getState().refreshDocuments();

    const s = useAppStore.getState();
    expect(s.documentsError).toBe("db locked");
    expect(s.documentsList).toHaveLength(1);
    expect(s.documentsLoading).toBe(false);
  });

  it("scheduled refreshes within the delay share one reload", async () => {
    vi.useFakeTimers();
    const { scheduleDocumentsRefresh } = useAppStore.getState();
    scheduleDocumentsRefresh();
    scheduleDocumentsRefresh();
    scheduleDocumentsRefresh();
    expect(mocks.searchDocuments).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(DOCUMENTS_REFRESH_DELAY_MS);
    expect(mocks.searchDocuments).toHaveBeenCalledTimes(1);

    scheduleDocumentsRefresh();
    await vi.advanceTimersByTimeAsync(DOCUMENTS_REFRESH_DELAY_MS);
    expect(mocks.searchDocuments).toHaveBeenCalledTimes(2);
  });

  it("changing a filter updates state and schedules a reload with it", async () => {
    vi.useFakeTimers();
    useAppStore.getState().setDocumentsFilters({ query: "flaky", pinned: true });
    useAppStore.getState().setDocumentsFilters({ tag: "report" });

    expect(useAppStore.getState().documentsFilters).toEqual({
      ...DEFAULT_DOCUMENTS_FILTERS,
      query: "flaky",
      pinned: true,
      tag: "report",
    });
    await vi.advanceTimersByTimeAsync(DOCUMENTS_REFRESH_DELAY_MS);
    expect(mocks.searchDocuments).toHaveBeenCalledTimes(1);
    expect(mocks.searchDocuments.mock.calls[0][0]).toMatchObject({
      query: "flaky",
      pinned: true,
      tags: ["report"],
    });

    useAppStore.getState().resetDocumentsFilters();
    expect(useAppStore.getState().documentsFilters).toEqual(DEFAULT_DOCUMENTS_FILTERS);
  });

  it("does not query when documents are unavailable", async () => {
    useAppStore.setState({ documentsAvailability: { available: false, reason: "unsupported_platform" } });
    await useAppStore.getState().refreshDocuments();
    expect(mocks.searchDocuments).not.toHaveBeenCalled();
  });

  it("availability loads, then fills the list when available", async () => {
    useAppStore.setState({ documentsAvailability: null });
    mocks.getDocumentsAvailability.mockResolvedValue({ available: true, reason: null });
    mocks.countDocuments.mockResolvedValue(3);

    await useAppStore.getState().loadDocumentsAvailability();

    expect(useAppStore.getState().documentsAvailability).toEqual({ available: true, reason: null });
    expect(useAppStore.getState().documentsTotalCount).toBe(3);
  });

  it("availability that cannot be read hides documents", async () => {
    useAppStore.setState({ documentsAvailability: null });
    mocks.getDocumentsAvailability.mockRejectedValue(new Error("no command"));
    await useAppStore.getState().loadDocumentsAvailability();
    expect(useAppStore.getState().documentsAvailability?.available).toBe(false);
    expect(mocks.searchDocuments).not.toHaveBeenCalled();
  });

  it("asks again while documents are still being set up, then loads the list", async () => {
    vi.useFakeTimers();
    useAppStore.setState({ documentsAvailability: null });
    mocks.getDocumentsAvailability
      .mockResolvedValueOnce({ available: false, reason: "not_initialized" })
      .mockResolvedValueOnce({ available: false, reason: "not_initialized" })
      .mockResolvedValueOnce({ available: true, reason: null });

    const loading = useAppStore.getState().loadDocumentsAvailability();
    await vi.advanceTimersByTimeAsync(DOCUMENTS_AVAILABILITY_RETRY_MS * 2);
    await loading;

    expect(mocks.getDocumentsAvailability).toHaveBeenCalledTimes(3);
    expect(useAppStore.getState().documentsAvailability?.available).toBe(true);
    expect(mocks.searchDocuments).toHaveBeenCalledTimes(1);
  });

  it("does not ask again for a refusal that will not change, or forever", async () => {
    vi.useFakeTimers();
    mocks.getDocumentsAvailability.mockResolvedValue({
      available: false,
      reason: "unsupported_platform",
    });
    await useAppStore.getState().loadDocumentsAvailability();
    expect(mocks.getDocumentsAvailability).toHaveBeenCalledTimes(1);

    mocks.getDocumentsAvailability
      .mockReset()
      .mockResolvedValue({ available: false, reason: "not_initialized" });
    const loading = useAppStore.getState().loadDocumentsAvailability();
    await vi.advanceTimersByTimeAsync(
      DOCUMENTS_AVAILABILITY_RETRY_MS * (DOCUMENTS_AVAILABILITY_RETRIES + 1),
    );
    await loading;
    expect(mocks.getDocumentsAvailability).toHaveBeenCalledTimes(DOCUMENTS_AVAILABILITY_RETRIES + 1);
    expect(mocks.searchDocuments).not.toHaveBeenCalled();
  });

  it("opens and closes a document in the library", () => {
    useAppStore.getState().openDocumentInLibrary("d1");
    expect(useAppStore.getState().openDocument).toEqual({ documentId: "d1", version: null, compareTo: null });
    useAppStore.getState().openDocumentInLibrary("d1", 3);
    expect(useAppStore.getState().openDocument).toEqual({ documentId: "d1", version: 3, compareTo: null });
    useAppStore.getState().openDocumentInLibrary("d1", 3, 2);
    expect(useAppStore.getState().openDocument).toEqual({ documentId: "d1", version: 3, compareTo: 2 });
    useAppStore.getState().closeDocumentInLibrary();
    expect(useAppStore.getState().openDocument).toBeNull();
  });
});
