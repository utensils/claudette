import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  relayDeleteReceivedDoc,
  relayGetReceivedDoc,
} from "../../../services/tauri/relayDocuments";
import { useAppStore } from "../../../stores/useAppStore";
import type { RelayReceivedDocumentDetail } from "../../../types/relayDocuments";
import { DocumentFrame } from "../DocumentFrame";
import { Button, Icon, LoadingLabel } from "../../ui";
import { SenderLabel, SenderTrustNotice } from "./SenderLabel";
import { expiryLabel } from "./shareModel";
import styles from "./Sharing.module.css";

/**
 * One received document in the documents sandbox, under the received
 * namespace (D82). No selection, Ask or chat hook-up: a received document
 * never becomes agent context. Its id never reaches a `document_*` command.
 */
export function ReceivedDocumentView({ id }: { id: string }) {
  const { t, i18n } = useTranslation("documents");
  const close = useAppStore((s) => s.setOpenReceivedId);
  const refresh = useAppStore((s) => s.refreshReceivedDocuments);
  // Every completed read of the received list reloads this detail: the
  // trust shown is only ever the core's latest answer.
  const revision = useAppStore((s) => s.receivedDocumentsRevision);
  const [detail, setDetail] = useState<RelayReceivedDocumentDetail | null>(null);
  const [failed, setFailed] = useState(false);
  const [version, setVersion] = useState<number | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleteFailed, setDeleteFailed] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setFailed(false);
    relayGetReceivedDoc(id).then(
      (d) => {
        if (!cancelled) setDetail(d);
      },
      () => {
        if (!cancelled) setFailed(true);
      },
    );
    return () => {
      cancelled = true;
    };
  }, [id, revision]);

  const remove = async () => {
    setDeleteFailed(false);
    try {
      await relayDeleteReceivedDoc(id);
      close(null);
      void refresh();
    } catch {
      setDeleteFailed(true);
      setConfirmDelete(false);
    }
  };

  const back = (
    <Button variant="ghost" size="sm" icon={<Icon name="arrow-left" />} onClick={() => close(null)}>
      {t("received.back")}
    </Button>
  );

  if (detail === null) {
    return (
      <div className={styles.receivedView} data-testid="received-view">
        <div className={styles.receivedHeader}>{back}</div>
        <div className={styles.status}>
          {failed ? (
            <span className={styles.error} role="alert">
              {t("received.detail_failed")}
            </span>
          ) : (
            <LoadingLabel />
          )}
        </div>
      </div>
    );
  }

  const doc = detail.document;
  const shownNumber = version ?? detail.versions[0]?.version ?? doc.latest_version;
  const shown = detail.versions.find((v) => v.version === shownNumber) ?? detail.versions[0];
  const expiry = expiryLabel(shown?.expires_at ?? doc.expires_at, Date.now(), i18n.language);

  return (
    <div className={styles.receivedView} data-testid="received-view">
      <div className={styles.receivedHeader}>
        <div className={styles.receivedHeaderLine}>
          {back}
          <h2 className={styles.receivedHeaderTitle} title={shown?.title ?? doc.title}>
            {shown?.title ?? doc.title}
          </h2>
          {detail.versions.length > 1 ? (
            <select
              className={styles.select}
              value={shownNumber}
              aria-label={t("received.version_chip", { version: shownNumber })}
              onChange={(e) => setVersion(Number(e.target.value))}
            >
              {detail.versions.map((v) => (
                <option key={v.version} value={v.version}>
                  {t("received.version_chip", { version: v.version })}
                </option>
              ))}
            </select>
          ) : (
            <span className={styles.mono}>
              {t("received.version_chip", { version: shownNumber })}
            </span>
          )}
          <Button variant="ghost" size="sm" onClick={() => setConfirmDelete(true)}>
            {t("received.delete")}
          </Button>
        </div>
        <div className={styles.receivedMeta}>
          <SenderLabel doc={doc} />
          <span>
            {expiry.expired
              ? t("received.relay_expired", { date: expiry.date })
              : t("received.relay_expires", { date: expiry.date })}
          </span>
          <span>{t("received.kept_hint")}</span>
        </div>
        <SenderTrustNotice doc={doc} />
        {doc.conflicting && (
          <div className={styles.warning} role="alert">
            {t("received.conflicting")}
          </div>
        )}
        {shown && shown.warnings.length > 0 && (
          <span className={styles.hint}>{t("received.warnings")}</span>
        )}
        {confirmDelete && (
          <div className={styles.warning} role="alert">
            <span>{t("received.delete_confirm")}</span>
            <div className={styles.actions}>
              <Button size="sm" variant="ghost" onClick={() => setConfirmDelete(false)}>
                {t("share.cancel")}
              </Button>
              <Button
                size="sm"
                variant="destructive"
                onClick={() => void remove()}
                data-testid="received-delete-confirm"
              >
                {t("received.delete")}
              </Button>
            </div>
          </div>
        )}
        {deleteFailed && (
          <span className={styles.error} role="alert">
            {t("received.delete_failed")}
          </span>
        )}
      </div>
      <div className={styles.receivedBody}>
        {shown && (
          <DocumentFrame
            namespace="received"
            documentId={doc.id}
            version={shown.version}
            title={shown.title}
            className={styles.receivedFrame}
          />
        )}
      </div>
    </div>
  );
}
