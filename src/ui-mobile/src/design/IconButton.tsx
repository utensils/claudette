import { cx } from "./cx";
import { Icon, type IconName } from "./Icon";
import styles from "./IconButton.module.css";

export interface IconButtonProps {
  icon: IconName;
  /** The accessible name; the icon alone says nothing to VoiceOver. Required. */
  label: string;
  onPress: () => void;
  /** `circle` is the boards' round nav button; `plain` has no chrome. */
  variant?: "circle" | "plain";
  disabled?: boolean;
  className?: string;
}

/**
 * An icon-only control. The button itself is the 44 by 44pt target; the
 * 36pt circle the boards draw is the visual inside it.
 */
export function IconButton({
  icon,
  label,
  onPress,
  variant = "circle",
  disabled = false,
  className,
}: IconButtonProps) {
  return (
    <button
      type="button"
      className={cx(styles.button, className)}
      aria-label={label}
      disabled={disabled}
      onClick={onPress}
    >
      <span className={cx(styles.visual, variant === "circle" && styles.circle)}>
        <Icon name={icon} size={variant === "circle" ? 16 : 22} />
      </span>
    </button>
  );
}
