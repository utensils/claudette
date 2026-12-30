import { useId, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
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

export function StepList({ topology, renderItem }: { topology: Topology; renderItem: (key: string) => ReactNode }) {
  const { t } = useTranslation("workflowMap");
  return (
    <>
      <ol className={styles.list}>
        {[...topology.main, ...topology.side].map(({ key }) => (
          <li key={key}>{renderItem(key)}</li>
        ))}
      </ol>
      <StepGroup title={t("unreachable")} keys={topology.lost.map((n) => n.key)} renderItem={renderItem} />
    </>
  );
}
