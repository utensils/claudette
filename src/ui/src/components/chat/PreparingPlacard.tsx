import type { ReactNode } from "react";
import { LoadingLabel } from "../ui";
import styles from "./PreparingPlacard.module.css";

interface PreparingPlacardProps {
  /** The word, e.g. "Preparing fork from main…". */
  label: string;
  /** Optional secondary line under the label (mono). */
  detail?: ReactNode;
}

/**
 * Full-pane placard for non-agent preparation (creating or forking a
 * workspace). The label is a `LoadingLabel`, which owns the single live
 * region and adds the elapsed time after a second; the wrapper is not a
 * second live region.
 */
export function PreparingPlacard({ label, detail }: PreparingPlacardProps) {
  return (
    <div className={styles.placard}>
      <div className={styles.text}>
        <LoadingLabel label={label} />
        {detail != null && <div className={styles.detail}>{detail}</div>}
      </div>
    </div>
  );
}
