import { cx } from "./cx";
import styles from "./Switch.module.css";

export interface SwitchProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  /** The accessible name of the option it toggles. Required. */
  label: string;
  disabled?: boolean;
  className?: string;
}

/** An on/off option. On is coral (a primary choice); the whole 44pt box taps. */
export function Switch({ checked, onChange, label, disabled = false, className }: SwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      className={cx(styles.button, className)}
      onClick={() => onChange(!checked)}
    >
      <span className={cx(styles.track, checked && styles.on)}>
        <i className={styles.knob} />
      </span>
    </button>
  );
}
