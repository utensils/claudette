import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import { save } from "@tauri-apps/plugin-dialog";
import {
  exportDocumentHtml,
  getDocumentExportFileName,
  openDocumentInBrowser,
  setDocumentArchived,
  setDocumentPinned,
} from "../../../services/tauri/documents";
import { useAppStore } from "../../../stores/useAppStore";
import {
  selectVisibleDocumentPane,
  type DocumentPaneState,
} from "../../../stores/slices/uiSlice";
import { ResizeHandle } from "../../layout/ResizeHandle";
import { DocumentFrame, type DocumentChoice, type DocumentSelection } from "../DocumentFrame";
import { LoadingLabel } from "../../ui";
import { DocumentMetaRow } from "./DocumentMetaRow";
import { DocumentPaneHeader } from "./DocumentPaneHeader";
import { useAcceptDocument } from "./useAcceptDocument";
import { DocumentSourceView } from "./DocumentSourceView";
import { computePaneLayout, DOCUMENT_PANE_MIN_WIDTH } from "./paneLayout";
import { useDocumentPaneData } from "./useDocumentPaneData";
import { focusChatPrompt } from "../../../utils/focusTargets";
import styles from "./DocumentPane.module.css";

/** What a selection overlay (issue #1097, "Ask about this") gets. */
export interface DocumentSelectionSlotProps {
  /** The latest non-empty selection the frame reported. Untrusted text. */
  selection: DocumentSelection;
  /** The document and version on screen, to check the selection against. */
  shown: { documentId: string; version: number | null; title: string | null };
  /** Hide the overlay until the document reports a new selection. */
  dismiss: () => void;
}

export interface DocumentPaneProps {
  /** The pane state from `uiSlice` (`documentPane`). */
  pane: DocumentPaneState;
  /** Every selection the frame reports, `""` included (cleared). The quote
   *  is written by the document: treat it as untrusted. */
  onSelection?: (selection: DocumentSelection) => void;
  /** A bar pinned to the bottom of the document body while a selection is
   *  active. The frame reports no position for a selection, so this is not
   *  anchored to the selected text. */
  renderSelectionActions?: (props: DocumentSelectionSlotProps) => ReactNode;
  /** Choose clicked in one of the document's choice blocks (untrusted
   *  fields; see `DocumentChoice`). Without it Choose does nothing here. */
  onChoice?: (choice: DocumentChoice) => void;
}

/**
 * The document pane beside the chat (`AppLayout`'s slot). Shown only in the
 * workspace it was opened in (`selectVisibleDocumentPane`).
 */
export function DocumentPane(props: DocumentPaneProps) {
  const visible = useAppStore(selectVisibleDocumentPane);
  const workspaceId = useAppStore((s) => s.documentPaneWorkspaceId);
  if (visible === null) return null;
  // Keyed: another document is a new view, so a record never pairs with the wrong id.
  return (
    <DocumentPaneView
      key={visible.documentId}
      {...props}
      pane={visible}
      workspaceId={workspaceId}
    />
  );
}

interface Measured {
  /** Width the center view and the pane share. */
  combined: number;
  /** The center view's box inside the layout row, for the full-width mode. */
  center: { left: number; top: number; width: number; height: number };
}

/** Measures the center view (the element before the pane) and the pane. */
function useMeasuredLayout(wrapperRef: RefObject<HTMLDivElement | null>) {
  const [measured, setMeasured] = useState<Measured | null>(null);

  useLayoutEffect(() => {
    const wrapper = wrapperRef.current;
    const center = wrapper?.previousElementSibling;
    if (!wrapper || !(center instanceof HTMLElement) || typeof ResizeObserver === "undefined") {
      return;
    }
    const measure = () => {
      // Out of flow in full mode, so it takes no width from the center.
      const own = wrapper.dataset.layout === "full" ? 0 : wrapper.offsetWidth;
      setMeasured({
        combined: center.offsetWidth + own,
        center: {
          left: center.offsetLeft,
          top: center.offsetTop,
          width: center.offsetWidth,
          height: center.offsetHeight,
        },
      });
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(center);
    observer.observe(wrapper);
    return () => observer.disconnect();
  }, [wrapperRef]);

  return measured;
}

/** The pane last hidden by a workspace switch (not closed). Showing it again
 *  on return does not move focus. */
let hiddenPane: DocumentPaneState | null = null;

function DocumentPaneView({
  pane,
  workspaceId,
  onSelection,
  renderSelectionActions,
  onChoice,
}: DocumentPaneProps & { workspaceId: string | null }) {
  const { t } = useTranslation("documents");
  const { documentId, compareTo } = pane;
  const openDocumentPane = useAppStore((s) => s.openDocumentPane);
  const closeDocumentPane = useAppStore((s) => s.closeDocumentPane);
  const openDocumentInLibrary = useAppStore((s) => s.openDocumentInLibrary);
  const openDocuments = useAppStore((s) => s.openDocuments);
  const openDocumentReviewPanel = useAppStore((s) => s.openDocumentReviewPanel);
  const addToast = useAppStore((s) => s.addToast);
  const desiredWidth = useAppStore((s) => s.documentPaneWidth);
  const setDocumentPaneWidth = useAppStore((s) => s.setDocumentPaneWidth);
  const sidebarVisible = useAppStore((s) => s.sidebarVisible);

  const { record, latest, shown, error, reload } = useDocumentPaneData(pane, workspaceId);
  const { accept, accepting } = useAcceptDocument(documentId, shown, reload);
  const [sourceOpen, setSourceOpen] = useState(false);
  const [selection, setSelection] = useState<DocumentSelection | null>(null);
  const titleId = useId();

  const wrapperRef = useRef<HTMLDivElement>(null);
  const sectionRef = useRef<HTMLElement>(null);
  const openerRef = useRef<HTMLElement | null>(null);

  const measured = useMeasuredLayout(wrapperRef);
  const layout = computePaneLayout(measured?.combined ?? null, desiredWidth);
  const full = layout.mode === "full";

  // Focus moves into the pane when it opens or shows another document; the
  // element that had focus before is where closing returns it.
  // Coming back to the workspace shows the pane again without taking focus.
  const paneRef = useRef(pane);
  const shownRef = useRef(shown);
  useEffect(() => {
    paneRef.current = pane;
    shownRef.current = shown;
  });
  useEffect(() => {
    const restored = hiddenPane !== null && hiddenPane === paneRef.current;
    hiddenPane = null;
    if (restored) return;
    const active = document.activeElement;
    if (active instanceof HTMLElement && !wrapperRef.current?.contains(active)) {
      openerRef.current = active;
    }
    sectionRef.current?.focus();
  }, [documentId]);
  useEffect(
    () => () => {
      // Unmounted while the store still holds this pane: hidden, not closed.
      // A following pane is pinned to what it showed, so events missed while
      // hidden come back as the "newer version" control, not a silent jump.
      const current = useAppStore.getState().documentPane;
      if (current === null || current !== paneRef.current) return;
      if (current.version === null && shownRef.current !== null) {
        const pinned = { ...current, version: shownRef.current };
        useAppStore.setState({ documentPane: pinned });
        hiddenPane = pinned;
      } else {
        hiddenPane = current;
      }
    },
    [],
  );

  // Another document opens in the rendered view.
  useEffect(() => {
    setSourceOpen(false);
  }, [documentId]);

  // A selection belongs to one frame; the frame does not report a cleared
  // selection when it is replaced.
  useEffect(() => {
    setSelection(null);
  }, [documentId, shown, sourceOpen]);

  // In full-width mode the pane covers the center view; keep keyboard focus
  // out of what is underneath.
  useLayoutEffect(() => {
    const center = wrapperRef.current?.previousElementSibling;
    if (!full || !(center instanceof HTMLElement)) return;
    center.setAttribute("inert", "");
    return () => center.removeAttribute("inert");
  }, [full]);

  const close = useCallback(() => {
    wrapperRef.current?.previousElementSibling?.removeAttribute("inert");
    closeDocumentPane();
    // Back to the trigger; if it is gone (opened from the library, or shown
    // again after a workspace switch), to the chat composer.
    const opener = openerRef.current;
    if (opener?.isConnected && opener !== document.body) {
      opener.focus();
      if (document.activeElement === opener) return;
    }
    focusChatPrompt();
  }, [closeDocumentPane]);

  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.key !== "Escape" || e.defaultPrevented) return;
    e.preventDefault();
    e.stopPropagation();
    close();
  };

  const handleSelection = useCallback(
    (next: DocumentSelection) => {
      setSelection(next.quote === "" ? null : next);
      onSelection?.(next);
    },
    [onSelection],
  );

  type FailureKey =
    | "pane.export_failed"
    | "pane.open_in_browser_failed"
    | "pane.update_failed";
  const fail = (key: FailureKey) => (err: unknown) => {
    console.warn(key, err);
    addToast(t(key));
  };

  const exportHtml = async () => {
    if (shown === null) return;
    try {
      const fileName = await getDocumentExportFileName(documentId, shown);
      const path = await save({
        defaultPath: fileName,
        filters: [{ name: "HTML", extensions: ["html"] }],
      });
      if (!path) return;
      await exportDocumentHtml(documentId, shown, path);
    } catch (err) {
      fail("pane.export_failed")(err);
    }
  };

  const style: CSSProperties =
    layout.mode === "full"
      ? measured
        ? {
            left: measured.center.left,
            top: measured.center.top,
            width: measured.center.width,
            height: measured.center.height,
          }
        : {}
      : ({ "--document-pane-w": `${layout.width}px` } as CSSProperties);

  let body: ReactNode;
  if (shown === null) {
    body = error ? (
      <div className={styles.status} role="alert">
        {t("pane.load_error")}
      </div>
    ) : (
      <div className={styles.status}>
        <LoadingLabel />
      </div>
    );
  } else if (sourceOpen) {
    body = <DocumentSourceView documentId={documentId} version={shown} />;
  } else {
    body = (
      // Fill mode: the frame fills the pane body and the document scrolls
      // inside it. Height messages are not used here: a document's reported
      // height is never below the frame's own, so sizing from it only grows.
      <DocumentFrame
        documentId={documentId}
        version={shown}
        title={record?.title ?? t("pane_title")}
        className={styles.frame}
        onSelection={handleSelection}
        onChoice={onChoice}
      />
    );
  }

  return (
    <div
      ref={wrapperRef}
      className={`${styles.wrapper} ${layout.mode === "full" ? styles.full : ""}`}
      style={style}
      data-layout={layout.mode}
    >
      {layout.mode === "side" && (
        <ResizeHandle
          direction="horizontal"
          targetRef={wrapperRef}
          cssVar="--document-pane-w"
          min={DOCUMENT_PANE_MIN_WIDTH}
          max={layout.max}
          invert
          onResizeEnd={setDocumentPaneWidth}
        />
      )}
      <section
        ref={sectionRef}
        className={styles.pane}
        data-testid="document-pane"
        aria-labelledby={titleId}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <DocumentPaneHeader
          documentId={documentId}
          record={record}
          shown={shown}
          latest={latest}
          full={layout.mode === "full"}
          clearTitleBar={layout.mode === "full" && !sidebarVisible}
          sourceOpen={sourceOpen}
          titleId={titleId}
          onSelectVersion={(n) => openDocumentPane(documentId, n === latest ? null : n, compareTo)}
          onShowLatest={() => openDocumentPane(documentId, null, compareTo)}
          onHistory={() => {
            openDocumentInLibrary(documentId, shown);
            openDocumentReviewPanel("history");
            openDocuments();
          }}
          onToggleSource={() => setSourceOpen((open) => !open)}
          onOpenInBrowser={() => {
            if (shown === null) return;
            openDocumentInBrowser(documentId, shown).catch(fail("pane.open_in_browser_failed"));
          }}
          onExport={() => void exportHtml()}
          onTogglePinned={() => {
            if (!record) return;
            setDocumentPinned(documentId, !record.pinned).then(reload, fail("pane.update_failed"));
          }}
          onToggleArchived={() => {
            if (!record) return;
            setDocumentArchived(documentId, !record.archived).then(
              reload,
              fail("pane.update_failed"),
            );
          }}
          onClose={close}
          onAccept={accept}
          accepting={accepting}
        />
        {record && <DocumentMetaRow record={record} />}
        <div className={styles.body}>
          {body}
          {selection !== null && renderSelectionActions && (
            <div className={styles.selectionSlot} data-testid="document-pane-selection-slot">
              {renderSelectionActions({
                selection,
                shown: { documentId, version: shown, title: record?.title ?? null },
                dismiss: () => setSelection(null),
              })}
            </div>
          )}
        </div>
      </section>
    </div>
  );
}
