import { revealHidden } from "../../../utils/revealInvisible";
import styles from "./Run.module.css";

/** Text somebody else wrote: never markup, and nothing in it is hidden. */
export function PlainText({ text, label }: { text: string; label?: string }) {
  return (
    <pre className={styles.text} tabIndex={0} aria-label={label}>
      {revealHidden(text)}
    </pre>
  );
}
