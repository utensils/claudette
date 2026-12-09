import type { ReactNode } from "react";
import { cx } from "./cx";
import styles from "./TextInputRow.module.css";

export interface TextInputRowProps {
  /** The field's accessible name ("Message"). Required; a placeholder is not a name. */
  label: string;
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  /** Called on the keyboard's send key. */
  onSubmit?: () => void;
  /** Buttons inside the pill's right end (voice, send); each a 44pt target. */
  trailing?: ReactNode;
  disabled?: boolean;
  className?: string;
}

/** A one-line pill input with room for trailing buttons. The field's text is
 *  at least 16pt-equivalent (1rem), so iOS does not zoom the page on focus. */
export function TextInputRow({
  label,
  value,
  onChange,
  placeholder,
  onSubmit,
  trailing,
  disabled = false,
  className,
}: TextInputRowProps) {
  return (
    <div className={cx(styles.row, className)}>
      <input
        type="text"
        className={styles.input}
        aria-label={label}
        value={value}
        placeholder={placeholder}
        disabled={disabled}
        enterKeyHint={onSubmit ? "send" : undefined}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && onSubmit) {
            e.preventDefault();
            onSubmit();
          }
        }}
      />
      {trailing}
    </div>
  );
}
