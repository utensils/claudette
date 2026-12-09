import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import type { DocumentPaneState } from "../../stores/slices/uiSlice";
import { Icon } from "../ui";
import styles from "./DocumentPanePlaceholder.module.css";

/** The pane beside the chat until the real one lands. `AppLayout`
 *  renders it when `documentPane` is set; replace the body, keep the props. */
export function DocumentPanePlaceholder({ pane }: { pane: DocumentPaneState }) {
  const { t } = useTranslation("documents");
  const closeDocumentPane = useAppStore((s) => s.closeDocumentPane);
  return (
    <aside className={styles.pane} data-testid="document-pane" aria-label={t("pane_title")}>
      <div className={styles.header}>
        <span>{t("pane_title")}</span>
        <button
          type="button"
          className={styles.close}
          onClick={closeDocumentPane}
          title={t("pane_close")}
          aria-label={t("pane_close")}
        >
          <Icon name="close" size={14} />
        </button>
      </div>
      <span>{t("pane_placeholder")}</span>
      <span className={styles.id}>
        {pane.documentId}
        {pane.version !== null ? ` v${pane.version}` : ""}
      </span>
    </aside>
  );
}
