import { useTranslation } from "react-i18next";
import { Icon } from "../ui";
import type { TerminalTab } from "../../types";
import {
  agentTaskStoppable,
  stopAgentTaskWithConfirm,
} from "../terminal/terminalTabActions";
import { TabShell, type TabShellBaseProps } from "./TabShell";
import styles from "./SessionTabs.module.css";

interface TerminalStripTabProps extends TabShellBaseProps {
  tab: TerminalTab;
}

/**
 * A terminal in the workspace tab strip: a shell the user opened, or the
 * read-only Claudette terminal (setup, environment and agent shell output).
 * A running background task in the Claudette terminal shows its status and
 * a stop button, as the old bottom panel's tab did.
 */
export function TerminalStripTab({ tab, ...shell }: TerminalStripTabProps) {
  const { t } = useTranslation("chat");
  const { t: tCommon } = useTranslation("common");
  const stoppable = agentTaskStoppable(tab);
  return (
    <TabShell {...shell} closeLabel={t("session_close_terminal")}>
      <span className={styles.icon}>
        <Icon name="terminal" size={14} />
      </span>
      <span className={styles.name} title={tab.title}>
        {tab.title}
      </span>
      {tab.kind === "agent_task" && tab.task_status && (
        <span className={styles.terminalStatus}>{tab.task_status}</span>
      )}
      {stoppable && (
        <button
          type="button"
          className={styles.closeBtn}
          onClick={(e) => {
            e.stopPropagation();
            void stopAgentTaskWithConfirm(tab);
          }}
          data-tooltip={tCommon("terminal_stop_background_task")}
          data-tooltip-placement="bottom"
          aria-label={tCommon("terminal_stop_background_task")}
        >
          <Icon name="stop" size={14} />
        </button>
      )}
    </TabShell>
  );
}
