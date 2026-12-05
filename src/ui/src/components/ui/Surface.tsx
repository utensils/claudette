import type { ElementType, HTMLAttributes, Ref } from "react";
import { cx } from "./cx";
import styles from "./Surface.module.css";

export type SurfaceLevel = 2 | 3;

export interface SurfaceProps extends HTMLAttributes<HTMLElement> {
  /** 2 = raised (cards, tiles), 3 = overlay (menus, popovers, modals). */
  level?: SurfaceLevel;
  /** Level 3 only: `md` for menus and popovers, `lg` for modals. */
  shadow?: "md" | "lg";
  /** Element to render. Defaults to `div`. */
  as?: ElementType;
  ref?: Ref<HTMLElement>;
}

/**
 * A surface on the elevation ladder. Never nest a level 2 inside another
 * level 2; nested content uses hover washes or dividers instead.
 */
export function Surface({
  level = 2,
  shadow = "md",
  as: Component = "div",
  className,
  ...rest
}: SurfaceProps) {
  return (
    <Component
      className={cx(
        styles.surface,
        level === 3 ? styles.overlay : styles.raised,
        level === 3 && (shadow === "lg" ? styles.shadowLg : styles.shadowMd),
        className,
      )}
      data-level={level}
      {...rest}
    />
  );
}
