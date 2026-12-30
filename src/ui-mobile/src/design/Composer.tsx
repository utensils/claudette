import type { ReactNode } from "react";
import { cx } from "./cx";
import styles from "./Composer.module.css";

export interface ComposerProps {
  children: ReactNode;
  className?: string;
}

/** The bar pinned under a chat or plan: option chips, then the input row.
 *  Its bottom padding clears the home indicator. */
export function Composer({ children, className }: ComposerProps) {
  return <div className={cx(styles.composer, className)}>{children}</div>;
}
