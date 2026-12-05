import type { ElementType, ReactNode } from "react";
import { cx } from "./cx";
import { Surface } from "./Surface";
import styles from "./StatTile.module.css";

export interface StatTileProps {
  /** Sentence case, with the period spelled out: "Cost · 30 days". */
  caption: ReactNode;
  /** The one number, already formatted (mono, tabular figures). */
  metric: ReactNode;
  /** One line of context under the chart. */
  context?: ReactNode;
  /** Optional chart slot (data-base marks, one data-highlight). */
  children?: ReactNode;
  as?: ElementType;
  className?: string;
}

/** Dashboard tile: caption, one mono metric, an optional chart and a line
 *  of context, on a level 2 surface. Never a coral border. */
export function StatTile({ caption, metric, context, children, as = "section", className }: StatTileProps) {
  return (
    <Surface as={as} level={2} className={cx(styles.tile, className)}>
      <div className={styles.caption}>{caption}</div>
      <div className={styles.metric}>{metric}</div>
      {children != null && <div className={styles.chart}>{children}</div>}
      {context != null && <div className={styles.context}>{context}</div>}
    </Surface>
  );
}
