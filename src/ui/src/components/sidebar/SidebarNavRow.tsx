import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Icon, type IconName } from "../ui";
import styles from "./SidebarNavRow.module.css";

export type SidebarNavRowTone = "count" | "needs-you" | "running";

export interface SidebarNavRowProps {
  icon: IconName;
  label: string;
  /** Whether this row's page is open. */
  current: boolean;
  onClick: () => void;
  /** What the right edge shows; nothing when absent. */
  status?: ReactNode;
  /** The status in words, for the accessible name ("4 documents"). */
  statusLabel?: string;
  statusTone?: SidebarNavRowTone;
  title?: string;
}

const TONE_CLASS: Record<SidebarNavRowTone, string> = {
  count: styles.count,
  "needs-you": styles.needsYou,
  running: styles.running,
};

/** One labelled row at the top of the sidebar: icon, name, and optional
 *  status text that gives way first when the sidebar is narrow. */
export function SidebarNavRow({
  icon,
  label,
  current,
  onClick,
  status,
  statusLabel,
  statusTone = "count",
  title,
}: SidebarNavRowProps) {
  const { t } = useTranslation("sidebar");
  const name = statusLabel ? t("nav_row_name", { label, status: statusLabel }) : label;
  return (
    <button
      type="button"
      className={current ? `${styles.row} ${styles.current}` : styles.row}
      onClick={onClick}
      aria-current={current ? "page" : undefined}
      aria-label={name}
      // The status can drop out on a narrow sidebar; hovering still says it.
      title={title ?? name}
    >
      <Icon name={icon} size={14} className={styles.icon} />
      <span className={styles.label}>{label}</span>
      {status != null && (
        <span className={`${styles.status} ${TONE_CLASS[statusTone]}`} aria-hidden="true">
          {status}
        </span>
      )}
    </button>
  );
}
