import { cx } from "./cx";
import { ICON_PATHS, type IconName } from "./icons";
import styles from "./Icon.module.css";

export type { IconName } from "./icons";

export interface IconProps {
  name: IconName;
  /** Rendered size in pt. The boards use 10, 13, 16, 18 and 22. */
  size?: number;
  /** Accessible name. Without it the glyph is decorative (`aria-hidden`). */
  label?: string;
  className?: string;
}

/** A stroke glyph on the 16 grid. Colour is `currentColor`; never coral. */
export function Icon({ name, size = 16, label, className }: IconProps) {
  const a11y = label
    ? { role: "img" as const, "aria-label": label }
    : { "aria-hidden": true as const };
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      focusable="false"
      className={cx(styles.icon, className)}
      data-icon={name}
      {...a11y}
      // Static, trusted path data from icons.ts; never user input.
      dangerouslySetInnerHTML={{ __html: ICON_PATHS[name] }}
    />
  );
}
