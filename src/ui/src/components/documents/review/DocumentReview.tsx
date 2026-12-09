import { useCallback, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { save } from "@tauri-apps/plugin-dialog";
import { Button, Icon, LoadingLabel } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import type { OpenDocument } from "../../../stores/slices/documentsSlice";
import {
  exportDocumentHtml,
  getDocumentExportFileName,
  openDocumentInBrowser,
  restoreDocumentVersion,
  setDocumentArchived,
} from "../../../services/tauri/documents";
import { requestLibraryReturn } from "../library/libraryReturn";
import { HistoryRail } from "./HistoryRail";
import { ProvenancePanel } from "./ProvenancePanel";
import { RestoreDialog } from "./RestoreDialog";
import { ReviewCenter } from "./ReviewCenter";
import { useChatTarget } from "./useChatTarget";
import { useReviewData } from "./useReviewData";
import { resolveSelection, restoreTarget, toggleCompare, type CompareMode } from "./reviewModel";
import styles from "./Review.module.css";

const messageOf = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** The review view of one document: history rail, the version or a
 *  comparison, and provenance with the actions. What is shown comes from the
 *  `openDocument` state, so a card's Versions or Compare lands on the same
 *  path as a click in the rail. */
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
  const [actionError, setActionError] = useState<string | null>(null);

  // Everything shown comes from the last load. A write (tags, archive,
  // restore) changes it only by way of the `document-changed` event.
  const record = data.status === "ready" ? data.record : null;
  const versions = data.status === "ready" ? data.versions : null;
  const current = record?.current_version ?? null;
  const selection =
    current !== null && versions !== null ? resolveSelection(open, current, versions) : null;
  const shownVersion = selection && versions ? versions.find((v) => v.number === selection.to) : undefined;
  const chat = useChatTarget(shownVersion);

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
      // Follow the current version; the rail itself changes when the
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
    setActionError(null);
    try {
      await action();
    } catch (err) {
      setActionError(t("review.action_failed", { message: messageOf(err) }));
    }
  };

  const onExport = () =>
    guard(async () => {
      const name = await getDocumentExportFileName(documentId, selection.to);
      const path = await save({ defaultPath: name, filters: [{ name: "HTML", extensions: ["html"] }] });
      if (path === null) return;
      await exportDocumentHtml(documentId, selection.to, path);
    });

  const onOpenChat = () => {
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

  return (
    <div className={styles.page} data-testid="document-review">
      <header className={styles.header}>
        <Button variant="ghost" size="sm" icon={<Icon name="arrow-left" size={14} />} onClick={() => {
            requestLibraryReturn(documentId);
            closeDocumentInLibrary();
          }}>
          {t("review.back")}
        </Button>
        <h2 className={styles.title}>{record.title || t("review.untitled")}</h2>
        {record.archived && <span className={styles.badge}>{t("review.archived_badge")}</span>}
      </header>
      {restoreError !== null && (
        <div className={styles.banner} role="alert" data-testid="review-restore-error">
          <p>{restoreError}</p>
          <p>{t("review.restore_refreshed")}</p>
        </div>
      )}
      <div className={styles.columns}>
        <HistoryRail
          versions={versions ?? []}
          current={current}
          selection={selection}
          onShow={show}
          onToggleCompare={toggle}
        />
        <ReviewCenter
          documentId={documentId}
          title={record.title || t("review.untitled")}
          selection={selection}
          mode={mode}
          onModeChange={setMode}
        />
        <ProvenancePanel
          record={record}
          version={shownVersion}
          chat={chat}
          onOpenChat={onOpenChat}
          onTagsUpdated={reload}
          restoreFrom={target}
          restoreAs={current + 1}
          restoring={restoring}
          onRestore={startRestore}
          onExport={() => void onExport()}
          onOpenInBrowser={() => void guard(() => openDocumentInBrowser(documentId, selection.to))}
          onToggleArchived={() => void guard(() => setDocumentArchived(documentId, !record.archived))}
          actionError={actionError}
        />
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
