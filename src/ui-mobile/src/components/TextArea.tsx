import styles from "./TextArea.module.css";

export interface TextAreaProps {
  /** The field's accessible name. Required; a placeholder is not a name. */
  label: string;
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  rows?: number;
  disabled?: boolean;
}

/** A multi-line text field: the design system has only one-line inputs. Text is at least 1rem, so iOS does not zoom on focus. */
export function TextArea({ label, value, onChange, placeholder, rows = 4, disabled = false }: TextAreaProps) {
  return (
    <textarea
      className={styles.area}
      aria-label={label}
      value={value}
      placeholder={placeholder}
      rows={rows}
      disabled={disabled}
      onChange={(e) => onChange(e.target.value)}
    />
  );
}
