import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import {
  openDocumentInBrowser,
  setDocumentArchived,
  setDocumentPinned,
} from "../../../services/tauri/documents";
import { Button, LoadingLabel } from "../../ui";
import { DocumentCard } from "./DocumentCard";
import { LibraryFilters } from "./LibraryFilters";
import { gridColumns, hasActiveFilters, nextItemIndex } from "./libraryModel";
import styles from "./DocumentsLibrary.module.css";

/** Narrowest a grid card gets, and the gap between cards (see the CSS). */
const MIN_CARD_PX = 260;
const GRID_GAP_PX = 16;

/** The documents library: search, filters, and the grid or list of every
 *  document any harness published. Opens a document in the pane. */
export function DocumentsLibrary() {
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
  const openDocumentPane = useAppStore((s) => s.openDocumentPane);
  const closeDocuments = useAppStore((s) => s.closeDocuments);
  const addToast = useAppStore((s) => s.addToast);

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

  // Interim: the review view will open here. Until then a document opens in
  // the pane beside the chat, which only shows with a workspace selected and
  // the library closed. With no workspace the library stays and the document
  // opens in the browser instead, with a toast saying so.
  const open = (documentId: string) => {
    if (useAppStore.getState().selectedWorkspaceId === null) {
      void openDocumentInBrowser(documentId)
        .then(() => addToast(t("library.opened_in_browser")))
        .catch(fail);
      return;
    }
    openDocumentPane(documentId);
    closeDocuments();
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
    <div className={styles.page} data-testid="documents-library">
      <header className={styles.header}>
        <div className={styles.titleRow}>
          <h2 className={styles.title}>{t("library_title")}</h2>
          <span className={styles.counts}>
            {t("count", { count: total })}
            <span aria-hidden="true"> · </span>
            {t("library.pinned_count", { count: facets.pinned_count })}
          </span>
        </div>
        <LibraryFilters
          filters={filters}
          facets={facets}
          view={view}
          ranked={ranked}
          onChange={setFilters}
          onReset={resetFilters}
          onViewChange={setView}
        />
      </header>

      <div className={styles.body}>
        {error !== null && (
          <p className={styles.error} role="alert">
            {t("library.load_failed", { message: error })}
          </p>
        )}

        {empty && !settled && <LoadingLabel />}

        {empty && settled && error === null && (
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

        {!empty && (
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
