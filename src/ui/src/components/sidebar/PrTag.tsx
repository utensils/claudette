import type { ScmSummary } from "../../types/plugin";
import { Icon } from "../ui";
import { resolvePrTag } from "./prTagModel";
import styles from "./PrTag.module.css";

export interface PrTagProps {
  summary: ScmSummary | undefined;
  /** PR number from the SCM detail; the glyph shows alone without it. */
  number: number | undefined;
  className?: string;
}

/**
 * The neutral PR tag on a workspace row or dashboard card: a glyph whose
 * shape carries the PR state, then the PR number in mono. Muted, so the agent
 * glyph keeps the row's colour; only a failing check turns it red.
 * Not interactive: a click falls through to the row or card.
 */
export function PrTag({ summary, number, className }: PrTagProps) {
  const tag = resolvePrTag(summary);
  if (!tag) return null;
  return (
    <span
      className={`${styles.tag}${tag.failing ? ` ${styles.failing}` : ""}${className ? ` ${className}` : ""}`}
      title={tag.title}
      data-pr-state={summary?.prState ?? undefined}
      data-failing={tag.failing || undefined}
    >
      <Icon name={tag.glyph} size={14} label={tag.title} />
      {number !== undefined && <span className={styles.number}>#{number}</span>}
    </span>
  );
}
