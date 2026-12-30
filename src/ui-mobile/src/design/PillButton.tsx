import type { ReactNode } from "react";
import { cx } from "./cx";
import { Icon, type IconName } from "./Icon";
import styles from "./PillButton.module.css";

export type PillVariant = "default" | "primary" | "ghost";

export interface PillButtonProps {
  /** The visible text and the accessible name. Required. */
  label: string;
  variant?: PillVariant;
  icon?: IconName;
  onPress: () => void;
  disabled?: boolean;
  className?: string;
}

/**
 * The thumb-zone action. `primary` is coral and is the one primary action on
 * a screen; `default` and `ghost` never are. At least 44pt tall; the label
 * wraps instead of clipping at large text sizes.
 */
export function PillButton({
  label,
  variant = "default",
  icon,
  onPress,
  disabled = false,
  className,
}: PillButtonProps) {
  return (
    <button
      type="button"
      className={cx(styles.pill, styles[variant], className)}
      disabled={disabled}
      onClick={onPress}
    >
      {icon ? <Icon name={icon} size={16} /> : null}
      <span>{label}</span>
    </button>
  );
}

/** Lays pills out in one row, sharing the width (the boards' action row). */
export function PillRow({ children }: { children: ReactNode }) {
  return <div className={styles.row}>{children}</div>;
}
