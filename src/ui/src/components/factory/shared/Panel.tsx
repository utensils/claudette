import type { ReactNode } from "react";
import { cx } from "../../ui/cx";
import { Surface } from "../../ui/Surface";
import styles from "./Panel.module.css";

export interface PanelProps {
  title: ReactNode;
  /** A status glyph or Icon before the title. */
  glyph?: ReactNode;
  /** Formatted count after the title (mono). */
  count?: ReactNode;
  /** Right-aligned note in the header row. */
  note?: ReactNode;
  children?: ReactNode;
  className?: string;
  /** Id of the title element, for `aria-labelledby`. */
  titleId?: string;
}

/** A level 2 panel with a header row (glyph, title, count, note) and a body. */
export function Panel({ title, glyph, count, note, children, className, titleId }: PanelProps) {
  return (
    <Surface as="section" level={2} className={cx(styles.panel, className)} aria-labelledby={titleId}>
      <header className={styles.header}>
        {glyph != null && <span className={styles.glyph}>{glyph}</span>}
        <h3 className={styles.title} id={titleId}>
          {title}
        </h3>
        {count != null && <span className={styles.count}>{count}</span>}
        {note != null && <span className={styles.note}>{note}</span>}
      </header>
      {children != null && <div className={styles.body}>{children}</div>}
    </Surface>
  );
}
