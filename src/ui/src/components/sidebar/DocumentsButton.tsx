import { Icon } from "../ui";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import sidebarStyles from "./Sidebar.module.css";
import styles from "./DocumentsButton.module.css";

/** Sidebar-header toggle for the documents library, badged with how many
 *  documents there are. Hidden where documents are unavailable. */
export function DocumentsButton() {
  const { t } = useTranslation("documents");
  const available = useAppStore((s) => s.documentsAvailability?.available === true);
  const documentsOpen = useAppStore((s) => s.documentsOpen);
  const openDocuments = useAppStore((s) => s.openDocuments);
  const closeDocuments = useAppStore((s) => s.closeDocuments);
  const closeDocumentInLibrary = useAppStore((s) => s.closeDocumentInLibrary);
  const total = useAppStore((s) => s.documentsTotalCount);
  if (!available) return null;

  const label = total > 0 ? t("sidebar_entry_with_count", { count: total }) : t("sidebar_entry");
  return (
    <button
      className={`${documentsOpen ? sidebarStyles.dashboardBtnActive : sidebarStyles.dashboardBtn} ${styles.button}`}
      onClick={() => {
        // The button always lands on the library, not on the last review.
        closeDocumentInLibrary();
        if (documentsOpen) closeDocuments();
        else openDocuments();
      }}
      title={label}
      aria-label={label}
      aria-pressed={documentsOpen}
    >
      <Icon name="docs" size={14} />
      {total > 0 && <span className={styles.badge}>{total > 99 ? "99+" : total}</span>}
    </button>
  );
}
