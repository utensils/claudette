import type { StateCreator } from "zustand";
import {
  countDocuments,
  getDocumentFacets,
  getDocumentsAvailability,
  searchDocuments,
} from "../../services/tauri/documents";
import type {
  DocumentFacets,
  DocumentSearch,
  DocumentSearchHit,
  DocumentStatus,
  DocumentsAvailability,
} from "../../types/documents";
import type { AppState } from "../useAppStore";

/** How far back "updated" reaches. */
export type DocumentsUpdatedFilter = "any" | "day" | "week" | "month";
export type DocumentsViewMode = "grid" | "list";

/** What the Decisions view filters on; `null` is "all". */
export interface DocumentsDecisionFilters {
  status: DocumentStatus | null;
  repositoryId: string | null;
}

/** Which library view is showing: the document grid or the decisions table. */
export type DocumentsLibraryTab = "documents" | "decisions";

export interface DocumentsFilters {
  query: string;
  repositoryId: string | null;
  workspaceId: string | null;
  harness: string | null;
  tag: string | null;
  /** Only documents in this lifecycle status. */
  status: DocumentStatus | null;
  updated: DocumentsUpdatedFilter;
  /** Show only archived documents. */
  archived: boolean;
  /** Show only pinned documents. */
  pinned: boolean;
}

export const EMPTY_DOCUMENT_FACETS: DocumentFacets = {
  repositories: [],
  workspaces: [],
  harnesses: [],
  tags: [],
  pinned_count: 0,
};

export const DEFAULT_DOCUMENTS_FILTERS: DocumentsFilters = {
  query: "",
  repositoryId: null,
  workspaceId: null,
  harness: null,
  tag: null,
  status: null,
  updated: "any",
  archived: false,
  pinned: false,
};

/** A document open in the library's review view. `version: null` is the
 *  current version. Not the pane beside the chat (`documentPane`, uiSlice). */
export interface OpenDocument {
  documentId: string;
  version: number | null;
  /** A version to compare `version` against (a chat card's Compare), or
   *  `null` for none. Same shape as `documentPane.compareTo`. */
  compareTo: number | null;
}

/** The tabs of the review view's side panel. */
export type DocumentReviewTab = "history" | "details";

/** The review view's side panel. `tab` outlives a close, so the header
 *  button reopens the tab that was last shown. */
export interface DocumentReviewPanel {
  open: boolean;
  tab: DocumentReviewTab;
}

/** Rows loaded for the library: the most the core returns in one call. */
export const DOCUMENTS_PAGE_SIZE = 200;
/** `document-changed` events arriving closer together than this share one
 *  refresh. */
export const DOCUMENTS_REFRESH_DELAY_MS = 150;

/** Documents are decided once, asynchronously, during app setup (the Linux
 *  content filter compiles in a callback), so the first answer can be
 *  `not_initialized`. Ask again for up to `RETRIES * DELAY` ms. */
export const DOCUMENTS_AVAILABILITY_RETRY_MS = 500;
export const DOCUMENTS_AVAILABILITY_RETRIES = 20;

const DAY_MS = 24 * 60 * 60 * 1000;
const UPDATED_WINDOW_MS: Record<Exclude<DocumentsUpdatedFilter, "any">, number> = {
  day: DAY_MS,
  week: 7 * DAY_MS,
  month: 30 * DAY_MS,
};

/** The core request for a set of library filters. */
export function documentsFiltersToSearch(
  filters: DocumentsFilters,
  now: number = Date.now(),
): DocumentSearch {
  const search: DocumentSearch = { limit: DOCUMENTS_PAGE_SIZE };
  const query = filters.query.trim();
  if (query) search.query = query;
  if (filters.repositoryId) search.repository_id = filters.repositoryId;
  if (filters.workspaceId) search.workspace_id = filters.workspaceId;
  if (filters.harness) search.harness = filters.harness;
  if (filters.tag) search.tags = [filters.tag];
  if (filters.status) search.status = filters.status;
  if (filters.updated !== "any") {
    search.updated_after = new Date(now - UPDATED_WINDOW_MS[filters.updated]).toISOString();
  }
  if (filters.archived) search.archived = true;
  if (filters.pinned) search.pinned = true;
  return search;
}

export interface DocumentsSlice {
  /** `null` until the first answer; the library entry stays hidden unless
   *  `available`. */
  documentsAvailability: DocumentsAvailability | null;
  /** The library list for `documentsFilters`, newest first (best match first
   *  with a query). A cache of the Rust store; never persisted. */
  documentsList: DocumentSearchHit[];
  /** Documents matching `documentsFilters`, past the page size included. */
  documentsCount: number;
  /** Every non-archived document: the sidebar badge. */
  documentsTotalCount: number;
  /** What the filters can be set to, and the pinned count. Reloaded with the
   *  list; kept as it was if that one call fails. */
  documentsFacets: DocumentFacets;
  documentsFilters: DocumentsFilters;
  documentsViewMode: DocumentsViewMode;
  /** Never persisted; kept here so Back from a document returns to it. */
  documentsLibraryTab: DocumentsLibraryTab;
  /** The Decisions view's status and repository filters (UI-only). */
  documentsDecisionFilters: DocumentsDecisionFilters;
  documentsLoading: boolean;
  documentsError: string | null;
  /** The document open in the library's review view. */
  openDocument: OpenDocument | null;
  /** The side panel of the review view. Kept while the app runs, never
   *  persisted; opening a document from the library closes it. */
  documentReviewPanel: DocumentReviewPanel;

  loadDocumentsAvailability: () => Promise<void>;
  /** Reload the list and counts now. A reply that a newer call overtook is
   *  dropped. */
  refreshDocuments: () => Promise<void>;
  /** Reload the filter choices and the pinned count. Not part of
   *  `refreshDocuments`: typing in the search box must not reload them. Run
   *  when the library opens, on `document-changed`, and when the archived
   *  filter flips. A failure keeps the previous choices. */
  refreshDocumentsFacets: () => Promise<void>;
  /** Reload soon: calls within `DOCUMENTS_REFRESH_DELAY_MS` share one
   *  refresh. What `document-changed` and filter edits use. */
  scheduleDocumentsRefresh: () => void;
  setDocumentsFilters: (patch: Partial<DocumentsFilters>) => void;
  resetDocumentsFilters: () => void;
  setDocumentsViewMode: (mode: DocumentsViewMode) => void;
  setDocumentsLibraryTab: (tab: DocumentsLibraryTab) => void;
  setDocumentsDecisionFilters: (patch: Partial<DocumentsDecisionFilters>) => void;
  openDocumentInLibrary: (
    documentId: string,
    version?: number | null,
    compareTo?: number | null,
  ) => void;
  closeDocumentInLibrary: () => void;
  /** Open the side panel, on `tab` or on the one last shown. */
  openDocumentReviewPanel: (tab?: DocumentReviewTab) => void;
  closeDocumentReviewPanel: () => void;
}

export const createDocumentsSlice: StateCreator<AppState, [], [], DocumentsSlice> = (
  set,
  get,
) => {
  let refreshSeq = 0;
  let facetsSeq = 0;
  let refreshTimer: ReturnType<typeof setTimeout> | null = null;

  return {
    documentsAvailability: null,
    documentsList: [],
    documentsCount: 0,
    documentsTotalCount: 0,
    documentsFacets: EMPTY_DOCUMENT_FACETS,
    documentsFilters: DEFAULT_DOCUMENTS_FILTERS,
    documentsViewMode: "grid",
    documentsLibraryTab: "documents",
    documentsDecisionFilters: { status: null, repositoryId: null },
    documentsLoading: false,
    documentsError: null,
    openDocument: null,
    documentReviewPanel: { open: false, tab: "history" },

    loadDocumentsAvailability: async () => {
      for (let attempt = 0; ; attempt++) {
        let availability: DocumentsAvailability | null | undefined;
        try {
          availability = await getDocumentsAvailability();
        } catch (err) {
          console.debug("Documents availability unavailable", err);
          set({ documentsAvailability: { available: false, reason: "not_initialized" } });
          return;
        }
        // A null, undefined or malformed reply fails closed: documents stay hidden.
        if (!availability || typeof availability.available !== "boolean") {
          console.debug("Documents availability malformed", availability);
          set({ documentsAvailability: { available: false, reason: "not_initialized" } });
          return;
        }
        set({ documentsAvailability: availability });
        if (availability.available) {
          await Promise.all([get().refreshDocuments(), get().refreshDocumentsFacets()]);
          return;
        }
        if (
          availability.reason !== "not_initialized" ||
          attempt >= DOCUMENTS_AVAILABILITY_RETRIES
        ) {
          return;
        }
        await new Promise((resolve) => setTimeout(resolve, DOCUMENTS_AVAILABILITY_RETRY_MS));
      }
    },

    refreshDocuments: async () => {
      if (get().documentsAvailability?.available === false) return;
      const seq = ++refreshSeq;
      const search = documentsFiltersToSearch(get().documentsFilters);
      set({ documentsLoading: true });
      try {
        const [hits, count, total] = await Promise.all([
          searchDocuments(search),
          countDocuments({ ...search, limit: null, offset: null }),
          countDocuments({}),
        ]);
        if (seq !== refreshSeq) return;
        set({
          documentsList: Array.isArray(hits) ? hits : [],
          documentsCount: typeof count === "number" ? count : 0,
          documentsTotalCount: typeof total === "number" ? total : 0,
          documentsLoading: false,
          documentsError: null,
        });
      } catch (err) {
        if (seq !== refreshSeq) return;
        set({
          documentsLoading: false,
          documentsError: err instanceof Error ? err.message : String(err),
        });
      }
    },

    refreshDocumentsFacets: async () => {
      if (get().documentsAvailability?.available === false) return;
      const seq = ++facetsSeq;
      try {
        const facets = await getDocumentFacets(get().documentsFilters.archived);
        if (seq === facetsSeq && facets && typeof facets === "object") {
          set({ documentsFacets: facets });
        }
      } catch (err) {
        console.debug("Document facets unavailable", err);
      }
    },

    scheduleDocumentsRefresh: () => {
      if (refreshTimer !== null) return;
      refreshTimer = setTimeout(() => {
        refreshTimer = null;
        void get().refreshDocuments();
      }, DOCUMENTS_REFRESH_DELAY_MS);
    },

    setDocumentsFilters: (patch) => {
      set((state) => ({ documentsFilters: { ...state.documentsFilters, ...patch } }));
      get().scheduleDocumentsRefresh();
    },

    resetDocumentsFilters: () => {
      set({ documentsFilters: DEFAULT_DOCUMENTS_FILTERS });
      get().scheduleDocumentsRefresh();
    },

    setDocumentsViewMode: (mode) => set({ documentsViewMode: mode }),
    setDocumentsLibraryTab: (tab) => set({ documentsLibraryTab: tab }),
    setDocumentsDecisionFilters: (patch) =>
      set((state) => ({ documentsDecisionFilters: { ...state.documentsDecisionFilters, ...patch } })),

    openDocumentInLibrary: (documentId, version = null, compareTo = null) =>
      set({ openDocument: { documentId, version, compareTo } }),

    closeDocumentInLibrary: () => set({ openDocument: null }),

    openDocumentReviewPanel: (tab) =>
      set((state) => ({
        documentReviewPanel: { open: true, tab: tab ?? state.documentReviewPanel.tab },
      })),

    closeDocumentReviewPanel: () =>
      set((state) => ({ documentReviewPanel: { ...state.documentReviewPanel, open: false } })),
  };
};
