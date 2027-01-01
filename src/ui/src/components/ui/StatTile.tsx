import type { ElementType, KeyboardEvent, ReactNode } from "react";
import { cx } from "./cx";
import { Icon } from "./Icon";
import { Surface } from "./Surface";
import styles from "./StatTile.module.css";
import surfaceStyles from "./Surface.module.css";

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
  /**
   * Makes the whole tile one button that opens a detail view, with an
   * up-right arrow at the end of the caption row. Without it the tile
   * renders exactly as a static `as` element.
   */
  onOpen?: () => void;
  /** Stable id on the button, so focus can return to it after a modal. */
  tileId?: string;
  /** Set false when the tile filters the current page in place. */
  opensDialog?: boolean;
}

/** Dashboard tile: caption, one mono metric, an optional chart and a line
 *  of context, on a level 2 surface. Never a coral border. */
export function StatTile({
  caption,
  metric,
  context,
  children,
  as = "section",
  className,
  onOpen,
  tileId,
  opensDialog = true,
}: StatTileProps) {
  if (!onOpen) {
    return (
      <Surface as={as} level={2} className={cx(styles.tile, className)}>
        <div className={styles.caption}>{caption}</div>
        <div className={styles.metric}>{metric}</div>
        {children != null && <div className={styles.chart}>{children}</div>}
        {context != null && <div className={styles.context}>{context}</div>}
      </Surface>
    );
  }

  // Keys open the tile on the native schedule (Enter on keydown, Space on
  // keyup) and cancel the browser's own activation so it opens once. A
  // Space keyup must not reach the modal's first focused control.
  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      if (!e.repeat) onOpen();
    } else if (e.key === " ") {
      e.preventDefault();
    }
  };
  const onKeyUp = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key !== " ") return;
    e.preventDefault();
    onOpen();
  };

  // The same level 2 surface as a native button. A button holds phrasing
  // content only, so the parts are spans; the flex column blockifies them.
  return (
    <button
      type="button"
      className={cx(surfaceStyles.surface, surfaceStyles.raised, styles.tile, styles.interactive, className)}
      data-level={2}
      onClick={onOpen}
      onKeyDown={onKeyDown}
      onKeyUp={onKeyUp}
      aria-haspopup={opensDialog ? "dialog" : undefined}
      data-metric-tile={tileId}
    >
      <span className={cx(styles.caption, styles.captionRow)}>
        <span className={styles.captionText}>{caption}</span>
        <Icon name="arrow-up-right" size={14} className={styles.openIcon} />
      </span>
      <span className={styles.metric}>{metric}</span>
      {children != null && <span className={styles.chart}>{children}</span>}
      {context != null && <span className={styles.context}>{context}</span>}
    </button>
  );
}
