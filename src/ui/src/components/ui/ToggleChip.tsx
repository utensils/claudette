import type { ComponentPropsWithRef, ReactNode } from "react";
import { cx } from "./cx";
import styles from "./Chip.module.css";

export interface ToggleChipProps
  extends Omit<ComponentPropsWithRef<"button">, "onChange" | "value"> {
  pressed: boolean;
  /** Called with the next pressed state on click. */
  onPressedChange?: (next: boolean) => void;
  /** Optional mono value shown after the label (`auto`, `200k`). */
  value?: ReactNode;
  icon?: ReactNode;
}

/** A pill toggle for toolbars (model, Thinking, Plan). On = selected wash
 *  with coral text; never a coral outline. */
export function ToggleChip({
  pressed,
  onPressedChange,
  value,
  icon,
  className,
  children,
  onClick,
  type = "button",
  ...rest
}: ToggleChipProps) {
  return (
    <button
      type={type}
      aria-pressed={pressed}
      className={cx(styles.chip, styles.pill, pressed && styles.on, className)}
      onClick={(e) => {
        onClick?.(e);
        if (!e.defaultPrevented) onPressedChange?.(!pressed);
      }}
      {...rest}
    >
      {icon && (
        <span className={styles.icon} aria-hidden="true">
          {icon}
        </span>
      )}
      {children}
      {value != null && <span className={styles.value}>{value}</span>}
    </button>
  );
}
