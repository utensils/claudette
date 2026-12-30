import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { save } from "@tauri-apps/plugin-dialog";
import { Button, LoadingLabel } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import type { OpenDocument } from "../../../stores/slices/documentsSlice";
import {
  exportDocumentHtml,
  getDocumentExportFileName,
  openDocumentInBrowser,
  restoreDocumentVersion,
  setDocumentArchived,
} from "../../../services/tauri/documents";
import { focusChatPrompt } from "../../../utils/focusTargets";
import { requestLibraryReturn } from "../library/libraryReturn";
import { useAcceptDocument } from "../pane/useAcceptDocument";
import { DetailsTab } from "./DetailsTab";
import { HistoryRail } from "./HistoryRail";
import { RestoreDialog } from "./RestoreDialog";
import { ReviewCenter } from "./ReviewCenter";
import { ReviewHeader } from "./ReviewHeader";
import { ReviewPanel } from "./ReviewPanel";
import { useChatTarget } from "./useChatTarget";
import { useReviewData } from "./useReviewData";
import { useViewWidth } from "./useViewWidth";
import { panelOverlays } from "./reviewLayout";
import { resolveSelection, restoreTarget, toggleCompare, type CompareMode } from "./reviewModel";
import styles from "./Review.module.css";

const messageOf = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** After a refused accept: show the newer version, if the review view still
 *  has this document open. */
function showVersionInLibrary(documentId: string, version: number) {
  const state = useAppStore.getState();
  if (state.openDocument?.documentId !== documentId) return;
  state.openDocumentInLibrary(documentId, version, null);
}

/** The review view of one document: a header row, the version or a
 *  comparison at full width, and a side panel (History, Details) that is
 *  closed until asked for. What is shown comes from the
 *  `openDocument` state, so a card's Versions or Compare lands on the same
 *  path as a click in the history. */
export function DocumentReview({ open }: { open: OpenDocument }) {
  // A new document is a new view: nothing carries over from the last one.
  return <ReviewView key={open.documentId} open={open} />;
}

function ReviewView({ open }: { open: OpenDocument }) {
  const { t } = useTranslation("documents");
  const documentId = open.documentId;
  const { data, reload } = useReviewData(documentId);
  const openDocumentInLibrary = useAppStore((s) => s.openDocumentInLibrary);
  const closeDocumentInLibrary = useAppStore((s) => s.closeDocumentInLibrary);
  const [mode, setMode] = useState<CompareMode>("text");
  const [restoreOpen, setRestoreOpen] = useState<{ from: number; base: number } | null>(null);
  const [restoring, setRestoring] = useState(false);
  const restoringRef = useRef(false);
  const [restoreError, setRestoreError] = useState<string | null>(null);
  const addToast = useAppStore((s) => s.addToast);
  const panel = useAppStore((s) => s.documentReviewPanel);
  const openPanel = useAppStore((s) => s.openDocumentReviewPanel);
  const closeReviewPanel = useAppStore((s) => s.closeDocumentReviewPanel);
  const panelId = useId();
  const pageRef = useRef<HTMLDivElement>(null);
  const panelButtonRef = useRef<HTMLButtonElement>(null);
  const { ref: bodyRef, width } = useViewWidth();
  const overlay = panelOverlays(width);

  // Everything shown comes from the last load. A write (tags, archive,
  // restore) changes it only by way of the `document-changed` event.
  const record = data.status === "ready" ? data.record : null;
  const versions = data.status === "ready" ? data.versions : null;
  const current = record?.current_version ?? null;
  const selection =
    current !== null && versions !== null ? resolveSelection(open, current, versions) : null;
  const shownVersion = selection && versions ? versions.find((v) => v.number === selection.to) : undefined;
  const chat = useChatTarget(shownVersion);
  // A remote workspace's agent cannot read this machine's documents.
  const askSession = useAppStore((s) =>
    chat.kind === "ok" &&
    s.workspaces.some((w) => w.id === chat.workspaceId && !w.remote_connection_id)
      ? chat.session.id
      : null,
  );
  const { accept, accepting } = useAcceptDocument(
    documentId,
    selection?.to ?? null,
    reload,
    showVersionInLibrary,
  );

  // The restore dialog takes focus and does not give it back: return it to the
  // panel it was opened from, so Escape still means the panel.
  const restoreShown = useRef(false);
  useEffect(() => {
    if (restoreShown.current && restoreOpen === null) document.getElementById(panelId)?.focus();
    restoreShown.current = restoreOpen !== null;
  }, [restoreOpen, panelId]);

  // Entering with the panel closed puts focus on the view, so the keyboard
  // continues from here. An open panel takes focus itself.
  const ready = selection !== null;
  useEffect(() => {
    if (ready && !useAppStore.getState().documentReviewPanel.open) pageRef.current?.focus();
  }, [ready]);

  const closePanel = useCallback(() => {
    closeReviewPanel();
    panelButtonRef.current?.focus();
  }, [closeReviewPanel]);

  const show = useCallback(
    (n: number) => openDocumentInLibrary(documentId, n, null),
    [documentId, openDocumentInLibrary],
  );
  const toggle = useCallback(
    (n: number) => {
      if (!selection) return;
      const next = toggleCompare(selection, n);
      openDocumentInLibrary(documentId, next.version, next.compareTo);
    },
    [documentId, openDocumentInLibrary, selection],
  );

  if (data.status === "loading" || selection === null || current === null || record === null) {
    if (data.status === "missing") return <ReviewMessage text={t("review.not_found")} />;
    if (data.status === "error") return <ReviewMessage text={t("review.load_failed", { message: data.message })} />;
    return (
      <div className={styles.page}>
        <LoadingLabel label={t("review.loading")} />
      </div>
    );
  }

  const target = restoreTarget(selection, current);

  const startRestore = () => {
    if (target === null || restoringRef.current) return;
    setRestoreError(null);
    // The version the user is looking at as current, captured now: a publish
    // that lands while the dialog is open must conflict, not be restored over.
    setRestoreOpen({ from: target, base: current });
  };

  const confirmRestore = async () => {
    if (restoringRef.current || restoreOpen === null) return;
    restoringRef.current = true;
    setRestoring(true);
    const { from, base } = restoreOpen;
    try {
      await restoreDocumentVersion(documentId, from, base);
      setRestoreOpen(null);
      // Follow the current version; the history itself changes when the
      // `document-changed` event arrives.
      openDocumentInLibrary(documentId, null, null);
    } catch (err) {
      setRestoreOpen(null);
      setRestoreError(t("review.restore_failed", { message: messageOf(err) }));
      await reload();
    } finally {
      restoringRef.current = false;
      setRestoring(false);
    }
  };

  const guard = async (action: () => Promise<unknown>) => {
    try {
      await action();
    } catch (err) {
      addToast(t("review.action_failed", { message: messageOf(err) }));
    }
  };

  const onExport = () =>
    guard(async () => {
      const name = await getDocumentExportFileName(documentId, selection.to);
      const path = await save({ defaultPath: name, filters: [{ name: "HTML", extensions: ["html"] }] });
      if (path === null) return;
      await exportDocumentHtml(documentId, selection.to, path);
    });

  const goToChat = () => {
    if (chat.kind !== "ok") return;
    // The same steps as opening a session from the scheduler, then a chat
    // tab click: the store may not have loaded this workspace's sessions,
    // and an active file tab would keep the chat out of view.
    const state = useAppStore.getState();
    const { workspaceId, session } = chat;
    if (!state.sessionsByWorkspace[workspaceId]?.some((s) => s.id === session.id)) {
      state.addChatSession(session);
    }
    state.selectWorkspace(workspaceId);
    state.clearActiveFileTab(workspaceId);
    state.selectSession(workspaceId, session.id);
    state.closeDocuments();
  };

  /** Show one version from the slim bar. The bar goes away with the button
   *  that had focus, so focus goes to the view. */
  const leaveBar = (version: number | null) => {
    openDocumentInLibrary(documentId, version, null);
    pageRef.current?.focus();
  };

  /** To the chat the version was made in, with the document beside it. */
  const onAsked = () => {
    goToChat();
    // After selecting the workspace: the pane belongs to the selected one.
    useAppStore.getState().openDocumentPane(documentId, selection.to === current ? null : selection.to);
    // The pane takes focus as it opens; the quote is waiting in the composer.
    requestAnimationFrame(() => focusChatPrompt());
  };

  return (
    <div ref={pageRef} className={styles.page} tabIndex={-1} data-testid="document-review">
      <ReviewHeader
        record={record}
        versions={versions ?? []}
        shown={selection.to}
        narrow={overlay}
        panelOpen={panel.open}
        panelId={panelId}
        panelButtonRef={panelButtonRef}
        onTogglePanel={() => (panel.open ? closePanel() : openPanel())}
        onBack={() => {
          requestLibraryReturn(documentId);
          closeDocumentInLibrary();
        }}
        onSelectVersion={show}
        onAccept={accept}
        accepting={accepting}
        onExport={() => void onExport()}
        onOpenInBrowser={() => void guard(() => openDocumentInBrowser(documentId, selection.to))}
        onToggleArchived={() => void guard(() => setDocumentArchived(documentId, !record.archived))}
      />
      {restoreError !== null && (
        <div className={styles.banner} role="alert" data-testid="review-restore-error">
          <p>{restoreError}</p>
          <p>{t("review.restore_refreshed")}</p>
        </div>
      )}
      <div ref={bodyRef} className={styles.body} data-panel={!panel.open ? "closed" : overlay ? "overlay" : "side"}>
        {/* Always the first child: moving it would reload the document. */}
        <ReviewCenter
          documentId={documentId}
          title={record.title || t("review.untitled")}
          selection={selection}
          current={current}
          mode={mode}
          onModeChange={setMode}
          onShowCurrent={() => leaveBar(null)}
          onStopComparing={() => leaveBar(selection.to)}
          ask={{ sessionId: askSession, onAsked }}
        />
        {panel.open && (
          <ReviewPanel id={panelId} tab={panel.tab} onTabChange={openPanel} onClose={closePanel}>
            {panel.tab === "history" ? (
              <HistoryRail
                versions={versions ?? []}
                current={current}
                selection={selection}
                onShow={show}
                onToggleCompare={toggle}
                restoreFrom={target}
                restoring={restoring}
                onRestore={startRestore}
              />
            ) : (
              <DetailsTab
                record={record}
                version={shownVersion}
                chat={chat}
                onOpenChat={goToChat}
                onTagsUpdated={reload}
                onOpenDocument={(id) => openDocumentInLibrary(id)}
              />
            )}
          </ReviewPanel>
        )}
      </div>
      {restoreOpen !== null && (
        <RestoreDialog
          from={restoreOpen.from}
          as={restoreOpen.base + 1}
          current={restoreOpen.base}
          pending={restoring}
          onConfirm={() => void confirmRestore()}
          onCancel={() => setRestoreOpen(null)}
        />
      )}
    </div>
  );
}

function ReviewMessage({ text }: { text: string }) {
  const { t } = useTranslation("documents");
  const close = useAppStore((s) => s.closeDocumentInLibrary);
  return (
    <div className={styles.page}>
      <p className={styles.error} role="alert">
        {text}
      </p>
      <div>
        <Button size="sm" onClick={close}>
          {t("review.back")}
        </Button>
      </div>
    </div>
  );
}
