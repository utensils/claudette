import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import styles from "./DocumentsLibraryPlaceholder.module.css";

/** The library's center view until the real library lands. `AppLayout`
 *  renders it when `documentsOpen`; replace the body, keep the mount point. */
export function DocumentsLibraryPlaceholder() {
  const { t } = useTranslation("documents");
  const total = useAppStore((s) => s.documentsTotalCount);
  return (
    <div className={styles.placeholder} data-testid="documents-library">
      <span className={styles.title}>{t("library_title")}</span>
      <span>{t("library_placeholder")}</span>
      <span className={styles.count}>{t("count", { count: total })}</span>
    </div>
  );
}
