import { Moon } from "lucide-react";
import { useTranslation } from "react-i18next";
import styles from "./Sidebar.module.css";

/** Status-slot icon for a sleeping workspace row. */
export function WorkspaceSleepIcon() {
  const { t } = useTranslation("sidebar");
  const label = t("workspace_sleeping");
  return (
    <span className={styles.statusIcon} title={label} aria-label={label} role="img">
      <Moon size={14} style={{ color: "var(--text-dim)" }} />
    </span>
  );
}
