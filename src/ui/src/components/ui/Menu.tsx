import type { ComponentPropsWithRef, KeyboardEvent, ReactNode } from "react";
import { cx } from "./cx";
import { nextRovingIndex } from "./roving";
import { Surface } from "./Surface";
import styles from "./Menu.module.css";

const ITEM_SELECTOR = '[role="menuitem"]';

/** Move focus between the menu's items with the arrow, Home and End keys. */
export function handleMenuKeyDown(e: KeyboardEvent<HTMLElement>): void {
  const items = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(ITEM_SELECTOR));
  const current = items.findIndex((el) => el === document.activeElement);
  const next = nextRovingIndex(
    e.key,
    current,
    items.map((el) => el.getAttribute("aria-disabled") === "true"),
    "vertical",
  );
  if (next == null) return;
  e.preventDefault();
  items[next]?.focus();
}

export interface MenuSurfaceProps extends ComponentPropsWithRef<"div"> {
  children: ReactNode;
}

/** Level 3 overlay surface with `role="menu"` and arrow-key navigation.
 *  Positioning, open state and dismissal stay with the consumer. */
export function MenuSurface({ className, onKeyDown, children, ...rest }: MenuSurfaceProps) {
  return (
    <Surface
      level={3}
      shadow="md"
      role="menu"
      className={cx(styles.menu, className)}
      onKeyDown={(e) => {
        onKeyDown?.(e as KeyboardEvent<HTMLDivElement>);
        if (!e.defaultPrevented) handleMenuKeyDown(e);
      }}
      {...rest}
    >
      {children}
    </Surface>
  );
}

export interface MenuSectionProps {
  /** Sentence-case section heading; also the group's accessible name. */
  title?: string;
  children: ReactNode;
  className?: string;
}

export function MenuSection({ title, children, className }: MenuSectionProps) {
  return (
    <div role="group" aria-label={title} className={cx(styles.section, className)}>
      {title && (
        <div className={styles.sectionTitle} aria-hidden="true">
          {title}
        </div>
      )}
      {children}
    </div>
  );
}

export interface MenuItemProps extends Omit<ComponentPropsWithRef<"button">, "onSelect"> {
  icon?: ReactNode;
  /** Secondary line under the label. */
  description?: ReactNode;
  /** Keyboard shortcut hint, e.g. "⌘N". */
  shortcut?: ReactNode;
  tone?: "default" | "destructive";
  onSelect?: () => void;
}

export function MenuItem({
  icon,
  description,
  shortcut,
  tone = "default",
  onSelect,
  onClick,
  disabled,
  className,
  children,
  type = "button",
  ...rest
}: MenuItemProps) {
  return (
    <button
      type={type}
      role="menuitem"
      tabIndex={-1}
      aria-disabled={disabled || undefined}
      disabled={disabled}
      className={cx(styles.item, tone === "destructive" && styles.destructive, className)}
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
      <span className={styles.text}>
        <span className={styles.label}>{children}</span>
        {description != null && <span className={styles.description}>{description}</span>}
      </span>
      {shortcut != null && <kbd className={styles.shortcut}>{shortcut}</kbd>}
    </button>
  );
}
