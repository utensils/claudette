import type { ReactNode, Ref } from "react";
import styles from "./Screen.module.css";

export interface ScreenProps {
  /** The `NavBar`, or nothing for a screen that draws its own title. */
  header?: ReactNode;
  /** Pinned under the content: a composer, a tab bar, an action row. */
  footer?: ReactNode;
  /** The scrolling area, for a screen that keeps itself scrolled to the end. */
  contentRef?: Ref<HTMLElement>;
  children: ReactNode;
}

/**
 * One full-height screen: a fixed header (or, without one, a bar the height of the status bar, so scrolled content never slides under it), content that scrolls, a pinned
 * footer. Layout only; the parts are design-system primitives.
 */
export function Screen({ header, footer, contentRef, children }: ScreenProps) {
  return (
    <div className={styles.screen}>
      {header ?? <div className={styles.inset} aria-hidden="true" />}
      <main ref={contentRef} className={styles.content}>{children}</main>
      {footer}
    </div>
  );
}
