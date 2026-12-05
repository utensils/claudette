import { useLayoutEffect, useRef, type KeyboardEvent, type ReactNode } from "react";
import { cx } from "./cx";
import { FilterChipGroupContext } from "./FilterChip";
import { nextRovingIndex } from "./roving";
import styles from "./Chip.module.css";

const RADIO_SELECTOR = '[role="radio"]';

export interface FilterChipGroupProps {
  children: ReactNode;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  className?: string;
}

function radios(group: HTMLElement): HTMLButtonElement[] {
  return Array.from(group.querySelectorAll<HTMLButtonElement>(RADIO_SELECTOR));
}

/**
 * One-of-many filter bar: `role="radiogroup"` around FilterChips, with the
 * radio keyboard pattern. Only the checked chip (or the first enabled one)
 * is in the tab order; arrow keys, Home and End move focus and select.
 */
export function FilterChipGroup({ children, className, ...aria }: FilterChipGroupProps) {
  const ref = useRef<HTMLDivElement>(null);

  // Roving tabindex. Chips don't know their position or whether a sibling
  // is checked, so the group assigns tab stops after every render.
  useLayoutEffect(() => {
    const group = ref.current;
    if (!group) return;
    const items = radios(group);
    const checked = items.findIndex((el) => el.getAttribute("aria-checked") === "true" && !el.disabled);
    const stop = checked >= 0 ? checked : items.findIndex((el) => !el.disabled);
    items.forEach((el, i) => {
      el.tabIndex = i === stop ? 0 : -1;
    });
  });

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const items = radios(e.currentTarget);
    const current = items.findIndex((el) => el === document.activeElement);
    const next = nextRovingIndex(e.key, current, items.map((el) => el.disabled));
    if (next == null) return;
    e.preventDefault();
    items[next].focus();
    if (items[next].getAttribute("aria-checked") !== "true") items[next].click();
  };

  return (
    <FilterChipGroupContext.Provider value={true}>
      <div ref={ref} role="radiogroup" className={cx(styles.group, className)} onKeyDown={onKeyDown} {...aria}>
        {children}
      </div>
    </FilterChipGroupContext.Provider>
  );
}
