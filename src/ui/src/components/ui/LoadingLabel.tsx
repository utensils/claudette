import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { cx } from "./cx";
import styles from "./LoadingLabel.module.css";

export interface LoadingLabelProps {
  /** The word to show, e.g. "Fetching diff". Defaults to `common:loading_label`. */
  label?: string;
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

/** Loading that isn't an agent (fetching a diff, saving): a word, then after
 *  a second the elapsed time in mono. No spinner and no animation; agent work
 *  uses `AgentStatus` instead. */
export function LoadingLabel({ label, className }: LoadingLabelProps) {
  const { t } = useTranslation("common");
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
      <span>{label ?? t("loading_label")}</span>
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
