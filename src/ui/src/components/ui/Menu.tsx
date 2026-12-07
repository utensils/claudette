import {
  useCallback,
  useEffect,
  useRef,
  type ComponentPropsWithRef,
  type KeyboardEvent,
  type ReactNode,
  type Ref,
  type RefObject,
} from "react";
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

function firstEnabledItem(menu: HTMLElement): HTMLElement | null {
  return (
    Array.from(menu.querySelectorAll<HTMLElement>(ITEM_SELECTOR)).find(
      (el) => el.getAttribute("aria-disabled") !== "true",
    ) ?? null
  );
}

export interface UseMenuKeyboardOptions {
  /** Whether the menu is open. Defaults to true (mounted = open). */
  open?: boolean;
  /** Called on Escape. */
  onClose?: () => void;
  /** Focus the first enabled item when the menu opens. Default true. */
  focusOnOpen?: boolean;
  /** Return focus to whatever had it before the menu opened. Default true. */
  restoreFocus?: boolean;
}

/**
 * Keyboard behaviour for a menu: focus the first enabled item on open,
 * arrow / Home / End between items, Escape to close, and focus restored
 * to the opener on close. Spread `onKeyDown` and `ref` onto the element
 * with `role="menu"` (MenuSurface does this for you via its props).
 */
export function useMenuKeyboard<T extends HTMLElement = HTMLDivElement>({
  open = true,
  onClose,
  focusOnOpen = true,
  restoreFocus = true,
}: UseMenuKeyboardOptions = {}): {
  ref: RefObject<T | null>;
  onKeyDown: (e: KeyboardEvent<T>) => void;
} {
  const ref = useRef<T | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (focusOnOpen && ref.current) firstEnabledItem(ref.current)?.focus();
    return () => {
      if (restoreFocus && opener && opener.isConnected) opener.focus();
    };
  }, [open, focusOnOpen, restoreFocus]);

  const onKeyDown = useCallback((e: KeyboardEvent<T>) => {
    if (e.key === "Escape") {
      if (onCloseRef.current) {
        e.preventDefault();
        e.stopPropagation();
        onCloseRef.current();
      }
      return;
    }
    handleMenuKeyDown(e);
  }, []);

  return { ref, onKeyDown };
}

function setRef<T>(ref: Ref<T> | undefined, value: T | null): void {
  if (typeof ref === "function") ref(value);
  else if (ref) (ref as { current: T | null }).current = value;
}

export interface MenuSurfaceProps extends ComponentPropsWithRef<"div"> {
  children: ReactNode;
  /** Escape closes the menu through this callback. */
  onClose?: () => void;
  /** Focus the first enabled item on mount. Default false, for
   *  compatibility; set it for menus opened from a button. */
  focusOnOpen?: boolean;
  /** With focusOnOpen, return focus to the opener on unmount. Default true. */
  restoreFocus?: boolean;
}

/** Level 3 overlay surface with `role="menu"`, arrow-key navigation and
 *  (optionally) focus-on-open, Escape and focus restore through
 *  useMenuKeyboard. Positioning and open state stay with the consumer. */
export function MenuSurface({
  className,
  onKeyDown,
  onClose,
  focusOnOpen = false,
  restoreFocus = true,
  ref,
  children,
  ...rest
}: MenuSurfaceProps) {
  const menu = useMenuKeyboard<HTMLDivElement>({
    onClose,
    focusOnOpen,
    restoreFocus: focusOnOpen && restoreFocus,
  });
  return (
    <Surface
      level={3}
      shadow="md"
      role="menu"
      ref={(el: HTMLElement | null) => {
        menu.ref.current = el as HTMLDivElement | null;
        setRef(ref, el as HTMLDivElement | null);
      }}
      className={cx(styles.menu, className)}
      onKeyDown={(e) => {
        onKeyDown?.(e as KeyboardEvent<HTMLDivElement>);
        if (!e.defaultPrevented) menu.onKeyDown(e as KeyboardEvent<HTMLDivElement>);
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
