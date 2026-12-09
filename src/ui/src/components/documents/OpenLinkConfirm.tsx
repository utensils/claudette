import { useTranslation } from "react-i18next";
import { Modal } from "../modals/Modal";
import shared from "../modals/shared.module.css";
import { splitUrlForDisplay } from "./documentFrameMessages";
import styles from "./DocumentFrame.module.css";

export interface OpenLinkConfirmProps {
  /** A URL already normalised by `toOpenableUrl`. */
  url: string;
  onOpen: () => void;
  onCancel: () => void;
}

/**
 * Asks before opening a link a document asked to open. The document is
 * agent-written, so the link text the user clicked may not match where it
 * goes: the full normalised URL is shown, with the host emphasised.
 */
export function OpenLinkConfirm({ url, onOpen, onCancel }: OpenLinkConfirmProps) {
  const { t } = useTranslation("modals");
  const { t: tCommon } = useTranslation("common");
  const parts = splitUrlForDisplay(url);

  return (
    <Modal title={t("document_open_link_title")} onClose={onCancel}>
      <p className={shared.hint}>{t("document_open_link_body")}</p>
      <p className={styles.linkUrl} data-testid="document-open-link-url">
        {parts ? (
          <>
            {parts.prefix}
            <strong className={styles.linkHost}>{parts.host}</strong>
            {parts.rest}
          </>
        ) : (
          url
        )}
      </p>
      <div className={shared.actions}>
        <button type="button" className={shared.btn} onClick={onCancel} autoFocus>
          {tCommon("cancel")}
        </button>
        <button type="button" className={shared.btnPrimary} onClick={onOpen}>
          {t("document_open_link_confirm")}
        </button>
      </div>
    </Modal>
  );
}
