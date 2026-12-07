import { createContext, useContext, type ComponentPropsWithRef, type ReactNode } from "react";
import { cx } from "./cx";
import styles from "./Chip.module.css";

/** True inside a FilterChipGroup, which supplies the radio-group keyboard
 *  pattern (roving tabindex, arrow keys). */
export const FilterChipGroupContext = createContext(false);

export interface FilterChipProps extends Omit<ComponentPropsWithRef<"button">, "onSelect"> {
  selected: boolean;
  onSelect?: () => void;
  /** Optional count, rendered in mono with tabular figures. */
  count?: number;
  /**
   * `radio` for one-of-many filter bars, `toggle` (`aria-pressed`) for
   * independent filters. Defaults to `radio` inside a `FilterChipGroup`
   * (which provides the radio keyboard pattern) and `toggle` elsewhere.
   * Only pass `radio` outside a FilterChipGroup if your container already
   * implements `role="radiogroup"`, roving tabindex and arrow keys.
   */
  mode?: "radio" | "toggle";
  icon?: ReactNode;
}

export function FilterChip({
  selected,
  onSelect,
  count,
  mode,
  icon,
  className,
  children,
  onClick,
  type = "button",
  ...rest
}: FilterChipProps) {
  const inGroup = useContext(FilterChipGroupContext);
  const effectiveMode = mode ?? (inGroup ? "radio" : "toggle");
  const a11y =
    effectiveMode === "radio"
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
