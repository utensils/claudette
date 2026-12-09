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
  /** Pass-through for code and URL fields: keep iOS from capitalising or "correcting" them. */
  autoCapitalize?: "off" | "none" | "sentences" | "words" | "characters";
  autoCorrect?: "on" | "off";
  spellCheck?: boolean;
  inputMode?: "text" | "url" | "email" | "numeric" | "search" | "none";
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
  autoCapitalize,
  autoCorrect,
  spellCheck,
  inputMode,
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
        autoCapitalize={autoCapitalize}
        autoCorrect={autoCorrect}
        spellCheck={spellCheck}
        inputMode={inputMode}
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
