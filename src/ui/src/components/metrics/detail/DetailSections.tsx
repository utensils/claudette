import { useId, type CSSProperties, type ReactNode } from "react";
import styles from "./DetailSections.module.css";

export interface ShareItem {
  key: string;
  label: string;
  /** The figure at the end of the row, already formatted. */
  value: string;
  /** Bar length in [0, 1]. */
  share: number;
}

function clampShare(n: number): number {
  return Number.isFinite(n) ? Math.max(0, Math.min(1, n)) : 0;
}

/** A titled list of labelled bars in the neutral data swatch ("By
 *  repository", "Why sessions didn't finish"). */
export function ShareList({ title, items, testId }: { title: string; items: readonly ShareItem[]; testId?: string }) {
  const titleId = useId();
  return (
    <section className={styles.section} aria-labelledby={titleId} data-testid={testId}>
      <h4 id={titleId} className={styles.title}>
        {title}
      </h4>
      <ul className={styles.list}>
        {items.map((item) => (
          <li key={item.key} className={styles.item} data-key={item.key}>
            <span className={styles.label}>{item.label}</span>
            <span className={styles.track} aria-hidden="true">
              <span className={styles.bar} style={{ "--share": clampShare(item.share) } as CSSProperties} />
            </span>
            <span className={styles.value}>{item.value}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** A titled note of plain lines ("How these numbers are made"). */
export function DetailNote({ title, lines, testId }: { title: string; lines: readonly ReactNode[]; testId?: string }) {
  const titleId = useId();
  return (
    <section className={styles.section} aria-labelledby={titleId} data-testid={testId}>
      <h4 id={titleId} className={styles.title}>
        {title}
      </h4>
      {lines.map((line, i) => (
        <p key={i} className={styles.note}>
          {line}
        </p>
      ))}
    </section>
  );
}
