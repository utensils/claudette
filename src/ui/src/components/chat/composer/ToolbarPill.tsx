import type { ReactNode } from "react";
import { ChevronDown } from "lucide-react";
import { ToggleChip } from "../../ui";
import styles from "./ToolbarPill.module.css";

interface ToolbarPillProps {
  icon?: ReactNode;
  label?: string;
  active?: boolean;
  disabled?: boolean;
  title?: string;
  "data-tooltip"?: string;
  "data-tooltip-placement"?: "top" | "bottom";
  chevron?: boolean;
  onClick?: () => void;
  ariaPressed?: boolean;
  ariaExpanded?: boolean;
  ariaHasPopup?: "menu" | "listbox" | "dialog";
  ariaLabel?: string;
  className?: string;
  children?: ReactNode;
}

/**
 * Composer toolbar pill, rendered as the shared ToggleChip so the toolbar
 * reads like every other chip. `active` drives the chip's on state;
 * `aria-pressed` is only set when the caller passes `ariaPressed`, so a
 * dropdown trigger (the model pill) isn't announced as a toggle.
 */
export function ToolbarPill({
  icon,
  label,
  active,
  disabled,
  title,
  "data-tooltip": dataTooltip,
  "data-tooltip-placement": dataTooltipPlacement,
  chevron,
  onClick,
  ariaPressed,
  ariaExpanded,
  ariaHasPopup,
  ariaLabel,
  className,
  children,
}: ToolbarPillProps) {
  return (
    <ToggleChip
      pressed={!!active}
      icon={icon}
      className={`${styles.pill} ${className ?? ""}`}
      onClick={onClick}
      disabled={disabled}
      data-tooltip={dataTooltip ?? title}
      data-tooltip-placement={dataTooltipPlacement}
      aria-pressed={ariaPressed}
      aria-expanded={ariaExpanded}
      aria-haspopup={ariaHasPopup}
      aria-label={ariaLabel}
    >
      {label && <span className={styles.label}>{label}</span>}
      {children}
      {chevron && (
        <span className={styles.chevron} aria-hidden="true">
          <ChevronDown size={12} />
        </span>
      )}
    </ToggleChip>
  );
}
