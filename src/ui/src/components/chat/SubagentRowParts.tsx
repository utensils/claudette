import { useTranslation } from "react-i18next";
import type { AgentRecency } from "../../utils/agentSilence";
import styles from "./SubagentRow.module.css";

/** Tool calls over time as small neutral bars; the newest bar is a step
 *  brighter. Never coral: coral is reserved for "running". */
export function ToolCallSparkline({ counts }: { counts: readonly number[] }) {
  const max = Math.max(1, ...counts);
  const width = counts.length * 6;
  return (
    <svg className={styles.sparkline} width={width} height={14} viewBox={`0 0 ${width} 14`} aria-hidden="true">
      {counts.map((count, index) => {
        const height = count === 0 ? 1 : Math.max(2, Math.round((count / max) * 14));
        return (
          <rect
            key={index}
            x={index * 6 + 0.5}
            y={14 - height}
            width={4.5}
            height={height}
            className={index === counts.length - 1 ? styles.sparkLatest : styles.sparkBar}
          />
        );
      })}
    </svg>
  );
}

/** "now", "4s ago", or "quiet 74s" in the warning colour. `bare` drops the
 *  "ago" (a column of call times reads "41s", "33s", "now"). */
export function AgentRecencyLabel({
  recency,
  bare = false,
  className,
  title,
}: {
  recency: AgentRecency;
  bare?: boolean;
  className?: string;
  title?: string;
}) {
  const { t } = useTranslation("chat");
  if (recency.kind === "none") return null;
  const text = recency.kind === "now"
    ? t("agent_time_now")
    : recency.kind === "quiet"
      ? t("agent_quiet", { age: recency.age })
      : bare
        ? recency.age
        : t("agent_time_ago", { age: recency.age });
  return (
    <span
      className={recency.kind === "quiet" ? `${className ?? ""} ${styles.quiet}` : className}
      data-recency={recency.kind}
      title={title}
    >
      {text}
    </span>
  );
}
