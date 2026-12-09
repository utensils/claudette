import type { ReactNode } from "react";
import { cx } from "./cx";
import { Icon, type IconName } from "./Icon";
import styles from "./Chip.module.css";

export type ChipVariant = "neutral" | "ok" | "warn" | "bad" | "ask";

export interface ChipProps {
  variant?: ChipVariant;
  icon?: IconName;
  children: ReactNode;
  className?: string;
}

/** A small read-only status pill. Colour confirms the text, never replaces it. */
export function Chip({ variant = "neutral", icon, children, className }: ChipProps) {
  return (
    <span className={cx(styles.chip, styles[variant], className)}>
      {icon ? <Icon name={icon} size={10} /> : null}
      {children}
    </span>
  );
}
