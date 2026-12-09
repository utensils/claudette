import type { ReactNode } from "react";
import { cx } from "./cx";
import styles from "./GroupedList.module.css";

export interface GroupedListProps {
  /** Names the list for assistive tech ("Running agents"). */
  label?: string;
  children: ReactNode;
  className?: string;
}

/** A rounded group of rows with hairline separators. Holds `ListRow`s. */
export function GroupedList({ label, children, className }: GroupedListProps) {
  return (
    <ul className={cx(styles.group, className)} aria-label={label}>
      {children}
    </ul>
  );
}

export interface ListRowProps {
  /** Usually a `StatusGlyph`, an icon, or a dot. Decorative. */
  leading?: ReactNode;
  /** The row's name; one line, ellipsized at normal sizes, wrapping at large ones. */
  title: string;
  subtitle?: string;
  /** Right-aligned mono text (a duration, a count). */
  meta?: string;
  trailing?: ReactNode;
  /** When set the whole row is a button. */
  onPress?: () => void;
  className?: string;
}

/** One row. A pressable row is at least 44pt tall and named by its text. */
export function ListRow({ leading, title, subtitle, meta, trailing, onPress, className }: ListRowProps) {
  const body = (
    <>
      {leading ? <span className={styles.leading}>{leading}</span> : null}
      <span className={styles.text}>
        <span className={styles.title}>{title}</span>
        {subtitle ? <span className={styles.subtitle}>{subtitle}</span> : null}
      </span>
      {meta ? <span className={styles.meta}>{meta}</span> : null}
      {trailing ? <span className={styles.trailing}>{trailing}</span> : null}
    </>
  );
  return (
    <li className={cx(styles.item, className)}>
      {onPress ? (
        <button type="button" className={cx(styles.row, styles.pressable)} onClick={onPress}>
          {body}
        </button>
      ) : (
        <div className={styles.row}>{body}</div>
      )}
    </li>
  );
}
