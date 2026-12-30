import { useId, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { MAX_LISTED } from "./describe";
import type { Topology } from "./topology";
import styles from "./WorkflowMap.module.css";

/** A titled group of steps: the ones nothing leads to, or a list's parts. */
export function StepGroup({ title, keys, renderItem }: { title: string; keys: string[]; renderItem: (key: string) => ReactNode }) {
  const heading = useId();
  if (keys.length === 0) return null;
  return (
    <section className={styles.group} aria-labelledby={heading}>
      <h3 id={heading} className={styles.groupTitle}>
        {title}
      </h3>
      <ol className={styles.list}>
        {keys.map((key) => (
          <li key={key}>{renderItem(key)}</li>
        ))}
      </ol>
    </section>
  );
}

export interface StepListProps {
  topology: Topology;
  /** Steps left out, from the end. */
  more: number;
  renderItem: (key: string) => ReactNode;
}

export function StepList({ topology, more, renderItem }: StepListProps) {
  const { t } = useTranslation("workflowMap");
  const shown = [...topology.main, ...topology.side].slice(0, MAX_LISTED);
  return (
    <>
      <ol className={styles.list}>
        {shown.map(({ key }) => (
          <li key={key}>{renderItem(key)}</li>
        ))}
      </ol>
      {more > 0 && <p className={styles.note}>{t("and_more", { number: more })}</p>}
      <StepGroup title={t("unreachable")} keys={topology.lost.map((n) => n.key)} renderItem={renderItem} />
    </>
  );
}
