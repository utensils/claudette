import type { ReactNode } from "react";
import styles from "./OverflowMenu.module.css";

/** One row of the composer's overflow menu: icon, name and current state. */
export function MenuItem({
  icon,
  label,
  active,
  meta,
  title,
  onClick,
  disabled = false,
}: {
  icon: ReactNode;
  label: string;
  active: boolean;
  meta: string;
  title?: string;
  onClick: () => void;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      className={`${styles.item} ${active ? styles.itemActive : ""}`}
      onClick={onClick}
      disabled={disabled}
      title={title}
    >
      <span className={styles.itemIcon}>{icon}</span>
      <span className={styles.itemLabel}>{label}</span>
      <span className={styles.itemMeta}>{meta}</span>
    </button>
  );
}
