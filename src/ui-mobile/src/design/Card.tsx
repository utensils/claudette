import type { ReactNode } from "react";
import { cx } from "./cx";
import styles from "./Card.module.css";

export interface CardProps {
  /** `ask` is the soft pink-edged card for something waiting on the user. */
  variant?: "plain" | "ask";
  /** Drop the padding (a card that holds a full-bleed list or diff). */
  flush?: boolean;
  as?: "div" | "section" | "article";
  children: ReactNode;
  className?: string;
}

/** A level-1 surface. Never nest a card in a card. */
export function Card({ variant = "plain", flush = false, as: Tag = "div", children, className }: CardProps) {
  return (
    <Tag className={cx(styles.card, variant === "ask" && styles.ask, flush && styles.flush, className)}>
      {children}
    </Tag>
  );
}
