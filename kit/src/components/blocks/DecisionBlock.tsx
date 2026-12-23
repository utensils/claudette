import type { ReactNode } from "react";
import { RichBlockFrame } from "./RichBlockFrame";
import { decisionMarkdown } from "./copyText";
import { useBlockT } from "./host";
import type { DecisionSpec } from "./types";
import styles from "./DecisionBlock.module.css";

export function DecisionBlock({ spec, fallback }: { spec: DecisionSpec; fallback: ReactNode }) {
  const t = useBlockT();
  const rows: Array<[string, ReactNode]> = [
    [t("rich_block_decision_decided"), spec.decided],
    [t("rich_block_decision_because"), spec.because],
  ];
  if (spec.rejected.length > 0) {
    rows.push([
      t("rich_block_decision_rejected"),
      <ul key="rejected" className={styles.rejected}>
        {spec.rejected.map((r, i) => (
          <li key={i}>{r}</li>
        ))}
      </ul>,
    ]);
  }
  if (spec.revisitIf) rows.push([t("rich_block_decision_revisit_if"), spec.revisitIf]);
  if (spec.supersedes) rows.push([t("rich_block_decision_supersedes"), spec.supersedes]);
  return (
    <RichBlockFrame
      kind="decision"
      caption={t("rich_block_caption_decision")}
      fallback={fallback}
      copyText={() => decisionMarkdown(spec, t)}
    >
      <dl className={styles.list}>
        {rows.map(([term, value]) => (
          <div key={term} className={styles.row}>
            <dt className={styles.term}>{term}</dt>
            <dd className={styles.value}>{value}</dd>
          </div>
        ))}
      </dl>
    </RichBlockFrame>
  );
}
