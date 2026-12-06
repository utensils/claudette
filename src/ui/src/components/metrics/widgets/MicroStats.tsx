import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import styles from "../metrics.module.css";
import { useAppStore } from "../../../stores/useAppStore";
import { formatChurn, formatCount } from "../../../utils/format";

interface MicroStatsProps {
  workspaceId: string;
  /** Accessible label and tooltip for the whole chip, e.g. "All time" when
   *  the figures are not scoped to the surrounding view's range. */
  label?: string;
}

export function MicroStats({ workspaceId, label }: MicroStatsProps) {
  const { t } = useTranslation();
  const stats = useAppStore((s) => s.workspaceMetrics[workspaceId]);
  if (!stats) return null;
  const { commitsCount, additions, deletions, totalInputTokens, totalOutputTokens } = stats;
  const totalTokens = totalInputTokens + totalOutputTokens;
  if (
    commitsCount === 0 &&
    additions === 0 &&
    deletions === 0 &&
    totalTokens === 0
  ) {
    return null;
  }
  const parts: ReactNode[] = [];
  if (additions > 0 || deletions > 0) {
    parts.push(
      <span key="churn" title={t("metrics_lines_added_removed")}>
        <span className={additions > 0 ? styles.microAdd : undefined}>{formatChurn(additions, "added")}</span>
        <span className={styles.microSep}> </span>
        <span className={deletions > 0 ? styles.microDel : undefined}>{formatChurn(deletions, "removed")}</span>
      </span>
    );
  }
  if (commitsCount > 0) {
    parts.push(<span key="commits" title={t("metrics_commits")}>{commitsCount}c</span>);
  }
  if (totalTokens > 0) {
    parts.push(<span key="tokens" title={t("metrics_tokens_in_out")}>{formatCount(totalTokens)}t</span>);
  }
  return (
    <div className={styles.microChip} role={label ? "group" : undefined} aria-label={label} title={label}>
      {parts.map((p, i) => (
        <span key={i} className={styles.microPart}>
          {p}
          {i < parts.length - 1 ? (
            <span className={styles.microSep}>·</span>
          ) : null}
        </span>
      ))}
    </div>
  );
}
