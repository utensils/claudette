import styles from "./Switch.module.css";

export interface SwitchProps {
  checked: boolean;
  onChange: (next: boolean) => void;
  /** Accessible name. Omit only when `aria-labelledby` or a <label htmlFor> names it. */
  label?: string;
  id?: string;
  disabled?: boolean;
  className?: string;
}

/**
 * Neutral on/off switch (`role="switch"`), placed at the right end of a
 * row. On is `--text-primary`, never coral: the accent isn't spent on
 * toggles.
 */
export function Switch({ checked, onChange, label, id, disabled, className }: SwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      id={id}
      className={className ? `${styles.switch} ${className}` : styles.switch}
      aria-checked={checked}
      aria-label={label}
      data-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
    >
      <span className={styles.knob} />
    </button>
  );
}
