import { Icon } from "../../ui";
import { cx } from "../../ui/cx";
import type { StripStep } from "./pageModel";
import styles from "./Workflows.module.css";

/** A workflow's usual path at a glance. Decoration: the row says it in words. */
export function IconStrip({ steps }: { steps: StripStep[] }) {
  return (
    <span className={styles.strip} aria-hidden="true">
      {steps.map((step) => (
        <span
          key={step.key}
          className={cx(
            styles.tile,
            step.look === "person" && styles.tilePerson,
            (step.look === "command" || step.look === "scm") && styles.tileSystem,
          )}
          data-look={step.look}
        >
          <Icon name={step.icon} size={14} />
        </span>
      ))}
    </span>
  );
}
