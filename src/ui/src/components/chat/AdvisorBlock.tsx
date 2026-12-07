import { useState } from "react";
import { useTranslation } from "react-i18next";
import { AgentStatus, Icon } from "../ui";
import type { ToolActivity } from "../../stores/useAppStore";
import { parseAdvisorOutcome } from "../../hooks/advisorStream";
import { HighlightedPlainText } from "./HighlightedPlainText";
import styles from "./AdvisorBlock.module.css";

/**
 * Transcript entry for one advisor consultation: the agent paused to ask a
 * stronger reviewer model for guidance.
 *
 * Sits among thinking blocks and tool groups with the same box, like the
 * skill marker. Most advisor models return encrypted advice that no client
 * can read, so the entry usually only says that a consultation happened.
 * When the advisor returns plaintext, the entry expands to show it, the
 * way a thinking block does.
 */
export function AdvisorBlock({
  activity,
  searchQuery,
  inline = false,
  live = false,
}: {
  activity: ToolActivity;
  searchQuery: string;
  inline?: boolean;
  /** The activity belongs to the running turn. */
  live?: boolean;
}) {
  const { t } = useTranslation("chat");
  const [expanded, setExpanded] = useState(false);
  const outcome = parseAdvisorOutcome(activity.resultText, live);
  const advice = outcome.state === "consulted" ? outcome.advice : null;
  const queryMatches =
    !!advice &&
    !!searchQuery &&
    advice.toLowerCase().includes(searchQuery.toLowerCase());
  const isExpanded = !!advice && (inline || expanded || queryMatches);

  const label =
    outcome.state === "consulting"
      ? t("advisor_consulting")
      : outcome.state === "failed"
        ? t("advisor_failed")
        : outcome.state === "stopped"
          ? t("advisor_stopped")
          : t("advisor_consulted");

  const headerContent = (
    <>
      {advice && !inline && (
        <span
          className={`${styles.chevron} ${isExpanded ? styles.chevronExpanded : ""}`}
          aria-hidden="true"
        >
          ›
        </span>
      )}
      <Icon name="advisor" size={14} aria-hidden="true" className={styles.icon} />
      <span className={styles.label}>{label}</span>
      {outcome.state === "failed" && outcome.errorCode && (
        <span className={styles.errorCode}>{outcome.errorCode}</span>
      )}
      {outcome.state === "consulting" && (
        <AgentStatus state="running" className={styles.status} />
      )}
    </>
  );

  const headerClass = inline ? `${styles.header} ${styles.headerInline}` : styles.header;

  return (
    <div
      className={inline ? `${styles.container} ${styles.containerInline}` : styles.container}
      data-advisor-block
    >
      {advice && !inline ? (
        <button
          type="button"
          className={`${headerClass} ${styles.headerInteractive}`}
          onClick={() => setExpanded(!isExpanded)}
          aria-expanded={isExpanded}
        >
          {headerContent}
        </button>
      ) : (
        <div className={headerClass}>{headerContent}</div>
      )}
      {isExpanded && advice && (
        <div className={inline ? `${styles.content} ${styles.contentInline}` : styles.content}>
          <HighlightedPlainText text={advice} query={searchQuery} />
        </div>
      )}
    </div>
  );
}
