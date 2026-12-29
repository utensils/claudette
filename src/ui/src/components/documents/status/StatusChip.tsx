import { useTranslation } from "react-i18next";
import type { DocumentStatus } from "../../../types/documents";
import { statusKey } from "./statusModel";
import styles from "./StatusChip.module.css";

/** A status as a dot and its word. The word is always there: colour is
 *  never the only signal. */
export function StatusChip({ status, className }: { status: DocumentStatus; className?: string }) {
  const { t } = useTranslation("documents");
  return (
    <span
      className={[styles.chip, className].filter(Boolean).join(" ")}
      data-status={status}
      data-testid="document-status"
    >
      <span className={styles.dot} aria-hidden="true" />
      {t(statusKey(status))}
    </span>
  );
}
