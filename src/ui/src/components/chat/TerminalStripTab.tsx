import { useTranslation } from "react-i18next";
import { Icon } from "../ui";
import type { TerminalTab } from "../../types";
import { TabShell, type TabShellBaseProps } from "./TabShell";
import styles from "./SessionTabs.module.css";

interface TerminalStripTabProps extends TabShellBaseProps {
  tab: TerminalTab;
}

export function TerminalStripTab({ tab, ...shell }: TerminalStripTabProps) {
  const { t } = useTranslation("chat");
  return (
    <TabShell {...shell} closeLabel={t("session_close_terminal")}>
      <span className={styles.icon}>
        <Icon name="terminal" size={14} />
      </span>
      <span className={styles.name} title={tab.title}>
        {tab.title}
      </span>
    </TabShell>
  );
}
