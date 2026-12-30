import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { AppChatToolCall } from "../../services/tauri/appChat";
import { AgentStatus, Icon } from "../ui";
import styles from "./ClaudetteChat.module.css";

function formatToolInput(input: unknown): string {
  if (typeof input === "string") return input;
  try {
    return JSON.stringify(input, null, 2);
  } catch {
    return String(input);
  }
}

export function AppChatToolCallChip({ tool }: { tool: AppChatToolCall }) {
  const { t } = useTranslation("appChat");
  const [expanded, setExpanded] = useState(false);

  const isError = tool.is_error || tool.status === "error";
  const isRunning = tool.status === "running";

  return (
    <div
      className={`${styles.toolChip} ${isError ? styles.toolChipError : ""}`}
      data-testid="app-chat-tool-chip"
    >
      <button
        type="button"
        className={styles.toolChipHeader}
        aria-expanded={expanded}
        onClick={() => setExpanded((v) => !v)}
      >
        {isRunning ? (
          <AgentStatus state="running" size="1x" decorative />
        ) : isError ? (
          <Icon name="warning" size={14} className={`${styles.toolStatusIcon} ${styles.toolStatusError}`} />
        ) : (
          <Icon name="check" size={14} className={`${styles.toolStatusIcon} ${styles.toolStatusDone}`} />
        )}
        <span className={styles.toolName}>{tool.name}</span>
        <Icon
          name={expanded ? "chevron-down" : "chevron-right"}
          size={14}
          className={styles.toolChevron}
        />
      </button>
      {expanded && (
        <div className={styles.toolDetails}>
          <div className={styles.toolDetailSection}>
            <span className={styles.toolDetailLabel}>{t("tool_input")}</span>
            <pre className={styles.codePre}>{formatToolInput(tool.input)}</pre>
          </div>
          {tool.output !== null && tool.output !== "" && (
            <div className={styles.toolDetailSection}>
              <span className={styles.toolDetailLabel}>{t("tool_output")}</span>
              <pre className={styles.codePre}>{tool.output}</pre>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
