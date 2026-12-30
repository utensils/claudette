import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { MenuSurface } from "../../ui";
import styles from "./DocumentPane.module.css";

export interface PaneMenuButtonProps {
  /** Accessible name and tooltip of the trigger. */
  label: string;
  /** Trigger contents (an icon or a chip). */
  trigger: ReactNode;
  triggerClassName: string;
  /** Which edge of the trigger the menu lines up with. Default `end`. */
  align?: "start" | "end";
  /** Called when the menu opens, e.g. to load its items. */
  onOpen?: () => void;
  /** The items; `close` dismisses the menu and returns focus to the trigger. */
  children: (close: () => void) => ReactNode;
}

/** A header button with a dropdown menu: arrow keys between items, Escape
 *  or an outside click closes it, and focus returns to the trigger. */
export function PaneMenuButton({
  label,
  trigger,
  triggerClassName,
  align = "end",
  onOpen,
  children,
}: PaneMenuButtonProps) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const menuId = useId();

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => document.removeEventListener("mousedown", onPointerDown);
  }, [open]);

  const close = () => setOpen(false);

  return (
    <div className={styles.menuAnchor} ref={rootRef}>
      <button
        type="button"
        className={triggerClassName}
        aria-label={label}
        title={label}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        onClick={(e) => {
          // WebKit does not focus a clicked button; the menu returns focus
          // to whatever had it when it opened, so make that the trigger.
          e.currentTarget.focus();
          if (!open) onOpen?.();
          setOpen(!open);
        }}
      >
        {trigger}
      </button>
      {open && (
        <MenuSurface
          id={menuId}
          aria-label={label}
          className={align === "start" ? `${styles.menu} ${styles.menuStart}` : styles.menu}
          focusOnOpen
          onClose={close}
        >
          {children(close)}
        </MenuSurface>
      )}
    </div>
  );
}
