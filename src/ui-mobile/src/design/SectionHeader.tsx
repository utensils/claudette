import type { ReactNode } from "react";
import { cx } from "./cx";
import styles from "./SectionHeader.module.css";

export interface SectionHeaderProps {
  title: string;
  /** Right-aligned context ("$12.40 today", a count). */
  trailing?: ReactNode;
  className?: string;
}

/** A small caps label above a group. The text is written in sentence case; the
 *  capitals are drawn by CSS, so assistive tech reads it normally. */
export function SectionHeader({ title, trailing, className }: SectionHeaderProps) {
  return (
    <div className={cx(styles.header, className)}>
      <h2 className={styles.title}>{title}</h2>
      {trailing ? <span className={styles.trailing}>{trailing}</span> : null}
    </div>
  );
}
