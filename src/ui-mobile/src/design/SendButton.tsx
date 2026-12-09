import { cx } from "./cx";
import { Icon } from "./Icon";
import styles from "./SendButton.module.css";

export interface SendButtonProps {
  /** `send` is the coral arrow; `stop` is the pale square that halts a run. */
  mode: "send" | "stop";
  /** The accessible name ("Send message", "Stop"). Required. */
  label: string;
  onPress: () => void;
  disabled?: boolean;
  className?: string;
}

/** The composer's send/stop control: a 44pt target around a 32pt circle. */
export function SendButton({ mode, label, onPress, disabled = false, className }: SendButtonProps) {
  return (
    <button
      type="button"
      className={cx(styles.button, className)}
      aria-label={label}
      disabled={disabled}
      onClick={onPress}
    >
      <span className={cx(styles.visual, mode === "send" ? styles.send : styles.stop)}>
        {mode === "send" ? <Icon name="send" size={16} /> : <i className={styles.square} />}
      </span>
    </button>
  );
}
