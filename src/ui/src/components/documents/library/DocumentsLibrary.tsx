import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import {
  openDocumentInBrowser,
  setDocumentArchived,
  setDocumentPinned,
} from "../../../services/tauri/documents";
import { Button, LoadingLabel, SegmentedControl } from "../../ui";
import { DocumentReview } from "../review/DocumentReview";
import { LibrarySourceSwitch, SharedWithMe } from "../sharing/SharedWithMe";
import { DocumentCard } from "./DocumentCard";
import { rememberLibraryScroll, takeLibraryReturn } from "./libraryReturn";
import { DecisionsView } from "./DecisionsView";
import { currentRepositoryId } from "./decisionsModel";
import { LibraryFilters } from "./LibraryFilters";
import { gridColumns, hasActiveFilters, nextItemIndex } from "./libraryModel";
import type { DocumentsLibraryTab } from "../../../stores/slices/documentsSlice";
import styles from "./DocumentsLibrary.module.css";

/** Narrowest a grid card gets, and the gap between cards (see the CSS). */
const MIN_CARD_PX = 260;
const GRID_GAP_PX = 16;

/** The documents area: the review view while a document is open in it, the
 *  library otherwise, or "Shared with me" (documents received through the
 *  relay, kept apart from the library). */
export function DocumentsLibrary() {
  const open = useAppStore((s) => s.openDocument);
  const source = useAppStore((s) => s.documentsLibrarySource);
  if (open) return <DocumentReview open={open} />;
  return source === "received" ? <SharedWithMe /> : <LibraryBrowser />;
}

/** The documents library: search, filters, and the grid or list of every
 *  document any harness published. Opening one shows its review view. */
function LibraryBrowser() {
  const { t } = useTranslation("documents");
  const hits = useAppStore((s) => s.documentsList);
  const count = useAppStore((s) => s.documentsCount);
  const total = useAppStore((s) => s.documentsTotalCount);
  const facets = useAppStore((s) => s.documentsFacets);
  const filters = useAppStore((s) => s.documentsFilters);
  const view = useAppStore((s) => s.documentsViewMode);
  const loading = useAppStore((s) => s.documentsLoading);
  const error = useAppStore((s) => s.documentsError);
  const setFilters = useAppStore((s) => s.setDocumentsFilters);
  const resetFilters = useAppStore((s) => s.resetDocumentsFilters);
  const setView = useAppStore((s) => s.setDocumentsViewMode);
  const refresh = useAppStore((s) => s.refreshDocuments);
  const refreshFacets = useAppStore((s) => s.refreshDocumentsFacets);
  const openDocumentInLibrary = useAppStore((s) => s.openDocumentInLibrary);
  const closeDocumentReviewPanel = useAppStore((s) => s.closeDocumentReviewPanel);
  const addToast = useAppStore((s) => s.addToast);
  const tab = useAppStore((s) => s.documentsLibraryTab);
  const setTab = useAppStore((s) => s.setDocumentsLibraryTab);
  const decisionFilters = useAppStore((s) => s.documentsDecisionFilters);
  const setDecisionFilters = useAppStore((s) => s.setDocumentsDecisionFilters);
  const repoId = useAppStore((s) =>
    currentRepositoryId(s.selectedWorkspaceId, s.selectedRepositoryId, s.workspaces),
  );

  // Show what is there now, then refresh in case events were missed while
  // the library was closed.
  useEffect(() => {
    void refresh();
  }, [refresh]);

  // The filter choices load when the library opens and when the archived
  // filter flips (it changes which documents they come from); `document-changed`
  // reloads them elsewhere. Typing in the search box does not.
  const archivedFilter = filters.archived;
  useEffect(() => {
    void refreshFacets();
  }, [refreshFacets, archivedFilter]);

  const pageRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const itemRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const [activeIndex, setActiveIndex] = useState(0);
  const [columns, setColumns] = useState(1);

  useEffect(() => {
    const el = listRef.current;
    if (view !== "grid" || !el) {
      setColumns(1);
      return;
    }
    const measure = (width: number) => setColumns(gridColumns(width, MIN_CARD_PX, GRID_GAP_PX));
    measure(el.clientWidth);
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((entries) => {
      const width = entries[entries.length - 1]?.contentRect.width;
      if (width !== undefined) measure(width);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [view, hits.length]);

  // After Back from the review view: scroll to where the list was and focus
  // the card that was opened, or the search box when it is not on the list.
  useEffect(() => {
    const back = takeLibraryReturn();
    if (back === null) return;
    if (back.top !== null && bodyRef.current) bodyRef.current.scrollTop = back.top;
    const card = [...(pageRef.current?.querySelectorAll<HTMLElement>("[data-doc-id]") ?? [])].find(
      (el) => el.dataset.docId === back.documentId,
    );
    const target = card ?? pageRef.current?.querySelector<HTMLElement>('input[type="search"]');
    // preventScroll: the list was just put back where it was.
    target?.focus({ preventScroll: back.top !== null });
  }, []);

  const active = Math.min(activeIndex, Math.max(0, hits.length - 1));

  const onKeyDown = useCallback(
    (index: number) => (e: KeyboardEvent<HTMLButtonElement>) => {
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const next = nextItemIndex(e.key, index, hits.length, columns);
      if (next === null) return;
      e.preventDefault();
      setActiveIndex(next);
      itemRefs.current[next]?.focus();
    },
    [hits.length, columns],
  );

  const fail = (err: unknown) =>
    addToast(t("library.action_failed", { message: err instanceof Error ? err.message : String(err) }));

  // A card always opens the review view, on the current version and with
  // the side panel closed.
  const open = (documentId: string) => {
    rememberLibraryScroll(documentId, bodyRef.current?.scrollTop ?? 0);
    closeDocumentReviewPanel();
    openDocumentInLibrary(documentId);
  };
  const togglePinned = (id: string, pinned: boolean) =>
    void setDocumentPinned(id, pinned).catch(fail);
  const toggleArchived = (id: string, archived: boolean) =>
    void setDocumentArchived(id, archived).catch(fail);
  const openInBrowser = (id: string) => void openDocumentInBrowser(id).catch(fail);

  const filtered = hasActiveFilters(filters);
  const ranked = filters.query.trim() !== "";
  const empty = hits.length === 0;
  const settled = !loading || !empty;

  return (
    <div ref={pageRef} className={styles.page} data-testid="documents-library">
      <header className={styles.header}>
        <div className={styles.titleRow}>
          <h2 className={styles.title}>{t("library_title")}</h2>
          <span className={styles.counts}>
            {t("count", { count: total })}
            <span aria-hidden="true"> · </span>
            {t("library.pinned_count", { count: facets.pinned_count })}
          </span>
        </div>
        <LibrarySourceSwitch />
        <SegmentedControl<DocumentsLibraryTab>
          aria-label={t("decisions.tab_label")}
          size="sm"
          className={styles.tabs}
          value={tab}
          onChange={setTab}
          options={[
            { value: "documents", label: t("decisions.tab_documents") },
            { value: "decisions", label: t("decisions.tab_decisions") },
          ]}
        />
        {tab === "documents" && (
          <LibraryFilters
            filters={filters}
            facets={facets}
            view={view}
            ranked={ranked}
            onChange={setFilters}
            onReset={resetFilters}
            onViewChange={setView}
          />
        )}
      </header>

      <div ref={bodyRef} className={styles.body}>
        {tab === "decisions" && (
          <DecisionsView
            filters={decisionFilters}
            currentRepositoryId={repoId}
            onFiltersChange={setDecisionFilters}
            onOpen={open}
          />
        )}
        {tab === "documents" && error !== null && (
          <p className={styles.error} role="alert">
            {t("library.load_failed", { message: error })}
          </p>
        )}

        {tab === "documents" && empty && !settled && <LoadingLabel />}

        {tab === "documents" && empty && settled && error === null && (
          <div className={styles.empty} data-testid={filtered ? "documents-no-results" : "documents-empty"}>
            <p className={styles.emptyTitle}>
              {filtered ? t("library.no_results_title") : t("library.empty_title")}
            </p>
            <p className={styles.emptyBody}>
              {filtered ? t("library.no_results_body") : t("library.empty_body")}
            </p>
            {filtered && (
              <Button variant="secondary" size="sm" onClick={resetFilters}>
                {t("library.clear_filters")}
              </Button>
            )}
          </div>
        )}

        {tab === "documents" && !empty && (
          <>
            {(filtered || count > hits.length) && (
              <p className={styles.matches} aria-live="polite">
                {count > hits.length
                  ? t("library.showing_first", { shown: hits.length, count })
                  : t("library.matches", { count })}
              </p>
            )}
            <ul
              ref={listRef}
              className={view === "grid" ? styles.grid : styles.list}
              style={view === "grid" ? { gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` } : undefined}
              aria-label={t("library_title")}
            >
              {hits.map((hit, index) => (
                <DocumentCard
                  key={hit.document.id}
                  hit={hit}
                  view={view}
                  active={index === active}
                  openRef={(el) => {
                    itemRefs.current[index] = el;
                  }}
                  onOpen={open}
                  onFocusItem={() => setActiveIndex(index)}
                  onKeyDown={onKeyDown(index)}
                  onTogglePinned={togglePinned}
                  onToggleArchived={toggleArchived}
                  onOpenInBrowser={openInBrowser}
                />
              ))}
            </ul>
          </>
        )}
      </div>
    </div>
  );
}
