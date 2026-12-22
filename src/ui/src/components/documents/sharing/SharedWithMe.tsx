import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { LoadingLabel, SegmentedControl } from "../../ui";
import type { DocumentsLibrarySource } from "../../../stores/slices/receivedDocumentsSlice";
import { ReceivedDocumentView } from "./ReceivedDocumentView";
import { SenderLabel } from "./SenderLabel";
import { expiryLabel, sharingOffered } from "./shareModel";
import libraryStyles from "../library/DocumentsLibrary.module.css";
import styles from "./Sharing.module.css";

/** Whether the library offers "Shared with me": the relay offers sharing,
 *  or something was received before (readable with the relay off). */
export function useSharedWithMeVisible(): boolean {
  const offered = useAppStore((s) => sharingOffered(s.relayStatus));
  const any = useAppStore((s) => s.receivedDocuments.length > 0);
  return offered || any;
}

/** "My documents" / "Shared with me", above the library. */
export function LibrarySourceSwitch() {
  const { t } = useTranslation("documents");
  const source = useAppStore((s) => s.documentsLibrarySource);
  const setSource = useAppStore((s) => s.setDocumentsLibrarySource);
  const visible = useSharedWithMeVisible();
  if (!visible && source === "mine") return null;
  return (
    <SegmentedControl<DocumentsLibrarySource>
      aria-label={t("received.source_label")}
      size="sm"
      value={source}
      onChange={setSource}
      options={[
        { value: "mine", label: t("received.source_mine") },
        { value: "received", label: t("received.source_received") },
      ]}
    />
  );
}

/**
 * Documents received through the relay (D82), apart from the user's own:
 * their own list and view, never the document store, the document pane or
 * agent context.
 */
export function SharedWithMe() {
  const openId = useAppStore((s) => s.openReceivedId);
  return openId ? <ReceivedDocumentView id={openId} /> : <ReceivedList />;
}

function ReceivedList() {
  const { t, i18n } = useTranslation("documents");
  const docs = useAppStore((s) => s.receivedDocuments);
  const loaded = useAppStore((s) => s.receivedDocumentsLoaded);
  const error = useAppStore((s) => s.receivedDocumentsError);
  const refresh = useAppStore((s) => s.refreshReceivedDocuments);
  const openReceived = useAppStore((s) => s.setOpenReceivedId);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const now = Date.now();
  return (
    <div className={libraryStyles.page} data-testid="shared-with-me">
      <header className={libraryStyles.header}>
        <div className={libraryStyles.titleRow}>
          <h2 className={libraryStyles.title}>{t("received.source_received")}</h2>
          <span className={libraryStyles.counts}>{t("received.count", { count: docs.length })}</span>
        </div>
        <LibrarySourceSwitch />
        <span className={styles.hint}>{t("received.not_agent_context")}</span>
      </header>
      <div className={libraryStyles.body}>
        {error !== null && (
          <p className={libraryStyles.error} role="alert">
            {t("received.load_failed")}
          </p>
        )}
        {!loaded && docs.length === 0 && <LoadingLabel />}
        {loaded && docs.length === 0 && error === null && (
          <div className={libraryStyles.empty} data-testid="shared-with-me-empty">
            <p className={libraryStyles.emptyTitle}>{t("received.empty_title")}</p>
            <p className={libraryStyles.emptyBody}>{t("received.empty_body")}</p>
          </div>
        )}
        {docs.length > 0 && (
          <ul className={styles.receivedList} aria-label={t("received.source_received")}>
            {docs.map((d) => {
              const expiry = expiryLabel(d.expires_at, now, i18n.language);
              return (
                <li key={d.id}>
                  <button
                    type="button"
                    className={styles.receivedCard}
                    onClick={() => openReceived(d.id)}
                    data-testid="received-card"
                  >
                    <span className={styles.receivedTitle}>{d.title}</span>
                    {d.description && <span className={styles.hint}>{d.description}</span>}
                    <span className={styles.receivedMeta}>
                      <SenderLabel doc={d} />
                      <span className={styles.mono}>
                        {t("received.version_chip", { version: d.latest_version })}
                      </span>
                      <span>
                        {expiry.expired
                          ? t("received.relay_expired", { date: expiry.date })
                          : t("received.relay_expires", { date: expiry.date })}
                      </span>
                      {d.conflicting && <span className={styles.error}>{t("received.conflicting")}</span>}
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
}
