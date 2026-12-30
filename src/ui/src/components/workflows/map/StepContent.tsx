import { useTranslation } from "react-i18next";
import { Icon } from "../../ui/Icon";
import { cx } from "../../ui/cx";
import type { StepText } from "./describe";
import type { StepDecoration } from "./types";
import styles from "./WorkflowMap.module.css";

/** The inside of a step's box, and its outline classes. Shared by the map,
 *  the list and the hidden copy that is measured. */
export function stepClassName(step: StepText, decoration: StepDecoration | undefined): string {
  return cx(
    step.look === "end" ? styles.end : styles.step,
    styles[step.look],
    step.finishes && styles.finishes,
    decoration?.tone && styles[`tone_${decoration.tone}`],
  );
}

export function StepContent({ step, decoration }: { step: StepText; decoration: StepDecoration | undefined }) {
  const { t } = useTranslation("workflowMap");
  const end = step.look === "end";
  const detail = decoration?.detail ?? step.subtitle;
  const missing = step.leads.filter((lead) => lead.missing);
  return (
    <>
      <span className={styles.tile}>
        <Icon name={step.icon} size={end ? 14 : 16} />
      </span>
      <span className={styles.words}>
        <span className={styles.title}>{step.title}</span>
        {detail && <span className={cx(styles.detail, step.code && !decoration?.detail && styles.code)}>{detail}</span>}
        {step.note && <span className={styles.detail}>{step.note}</span>}
        {step.unhandled && <span className={styles.detail}>{step.unhandled}</span>}
        {missing.map((lead, i) => (
          <span key={i} className={styles.missing}>
            <Icon name="warning" size={14} />
            {t("missing_target", { result: lead.result, target: lead.target })}
          </span>
        ))}
      </span>
      {step.editsFiles && (
        <span className={styles.edits}>
          <Icon name="edit" size={14} />
          {t("edits_files")}
        </span>
      )}
      {decoration?.badge}
    </>
  );
}
