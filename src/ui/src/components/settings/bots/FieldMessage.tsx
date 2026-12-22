import styles from "./Bots.module.css";

/** A problem or warning under the field it concerns. Point the field's `aria-describedby` at `id`. */
export function FieldMessage({ id, text, warning }: { id: string; text: string | null; warning?: boolean }) {
  if (!text) return null;
  return (
    <p id={id} role={warning ? "status" : "alert"} className={warning ? styles.fieldWarning : styles.fieldError}>
      {text}
    </p>
  );
}
