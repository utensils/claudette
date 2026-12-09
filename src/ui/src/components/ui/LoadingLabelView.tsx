import { useEffect, useState } from "react";
import { cx } from "./cx";
import styles from "./LoadingLabel.module.css";

export interface LoadingLabelViewProps {
  /** The word to show, e.g. "Fetching diff". */
  label: string;
  className?: string;
}

/** How long before the elapsed time appears, and how often it updates. */
export const LOADING_ELAPSED_STEP_MS = 1000;

/** `12s`, then `1m 05s` past a minute. */
export function formatElapsed(seconds: number): string {
  if (seconds < 60) return `${seconds}s`;
  const m = Math.floor(seconds / 60);
  const s = seconds % 60;
  return `${m}m ${String(s).padStart(2, "0")}s`;
}

/** `LoadingLabel` without the i18n default (the label is required), for code
 *  that must not depend on an i18n instance. */
export function LoadingLabelView({ label, className }: LoadingLabelViewProps) {
  const [seconds, setSeconds] = useState(0);

  useEffect(() => {
    const start = Date.now();
    const id = setInterval(() => {
      setSeconds(Math.floor((Date.now() - start) / LOADING_ELAPSED_STEP_MS));
    }, LOADING_ELAPSED_STEP_MS);
    return () => clearInterval(id);
  }, []);

  return (
    <span role="status" className={cx(styles.root, className)}>
      <span>{label}</span>
      {seconds >= 1 && (
        // Hidden from assistive tech so the live region doesn't announce
        // every tick; the word carries the state.
        <span className={styles.elapsed} aria-hidden="true">
          {formatElapsed(seconds)}
        </span>
      )}
    </span>
  );
}
