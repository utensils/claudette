import { useRef, type KeyboardEvent, type ReactNode } from "react";
import { cx } from "./cx";
import { nextRovingIndex } from "./roving";
import styles from "./SegmentedControl.module.css";

export interface SegmentedOption<T extends string> {
  value: T;
  label: ReactNode;
  disabled?: boolean;
  /** Accessible name when `label` is an icon. */
  ariaLabel?: string;
}

export interface SegmentedControlProps<T extends string> {
  options: readonly SegmentedOption<T>[];
  value: T;
  onChange: (value: T) => void;
  /** Accessible name for the group. */
  "aria-label"?: string;
  "aria-labelledby"?: string;
  size?: "sm" | "md";
  className?: string;
}

/**
 * One-of-many switch (`role="radiogroup"`). Arrow keys move selection and
 * focus together, skipping disabled options; only the selected option is
 * in the tab order.
 */
export function SegmentedControl<T extends string>({
  options,
  value,
  onChange,
  size = "md",
  className,
  ...aria
}: SegmentedControlProps<T>) {
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);
  const selectedIndex = options.findIndex((o) => o.value === value);
  // Keep the group reachable by Tab even when `value` matches no option
  // or the selected option is disabled (disabled buttons can't take focus).
  const tabStop =
    selectedIndex >= 0 && !options[selectedIndex].disabled
      ? selectedIndex
      : options.findIndex((o) => !o.disabled);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const next = nextRovingIndex(
      e.key,
      selectedIndex,
      options.map((o) => !!o.disabled),
    );
    if (next == null) return;
    e.preventDefault();
    if (next !== selectedIndex) onChange(options[next].value);
    buttons.current[next]?.focus();
  };

  return (
    <div
      role="radiogroup"
      className={cx(styles.group, size === "sm" && styles.sm, className)}
      onKeyDown={onKeyDown}
      {...aria}
    >
      {options.map((o, i) => {
        const checked = i === selectedIndex;
        return (
          <button
            key={o.value}
            ref={(el) => {
              buttons.current[i] = el;
            }}
            type="button"
            role="radio"
            aria-checked={checked}
            aria-label={o.ariaLabel}
            disabled={o.disabled}
            tabIndex={i === tabStop ? 0 : -1}
            className={cx(styles.option, checked && styles.selected)}
            onClick={() => {
              if (!checked) onChange(o.value);
            }}
          >
            {o.label}
          </button>
        );
      })}
    </div>
  );
}
