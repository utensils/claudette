import type { ComponentPropsWithRef, ReactNode } from "react";
import { cx } from "./cx";
import styles from "./Chip.module.css";

export interface FilterChipProps extends Omit<ComponentPropsWithRef<"button">, "onSelect"> {
  selected: boolean;
  onSelect?: () => void;
  /** Optional count, rendered in mono with tabular figures. */
  count?: number;
  /**
   * `radio` (default) for one-of-many filter bars: render the chips inside
   * an element with `role="radiogroup"`. `toggle` for independent filters
   * (uses `aria-pressed`).
   */
  mode?: "radio" | "toggle";
  icon?: ReactNode;
}

export function FilterChip({
  selected,
  onSelect,
  count,
  mode = "radio",
  icon,
  className,
  children,
  onClick,
  type = "button",
  ...rest
}: FilterChipProps) {
  const a11y =
    mode === "radio"
      ? ({ role: "radio", "aria-checked": selected } as const)
      : ({ "aria-pressed": selected } as const);
  return (
    <button
      type={type}
      {...a11y}
      className={cx(styles.chip, styles.tag, selected && styles.on, className)}
      onClick={(e) => {
        onClick?.(e);
        if (!e.defaultPrevented) onSelect?.();
      }}
      {...rest}
    >
      {icon && (
        <span className={styles.icon} aria-hidden="true">
          {icon}
        </span>
      )}
      {children}
      {count != null && <span className={styles.value}>{count}</span>}
    </button>
  );
}
