import { useId, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { cx } from "../../ui/cx";
import type { StepText } from "./describe";
import { StepContent, stepClassName } from "./StepContent";
import type { StepDecoration } from "./types";
import styles from "./WorkflowMap.module.css";

export interface StepButtonProps {
  step: StepText;
  decoration: StepDecoration | undefined;
  selected: boolean;
  onSelect: (stepId: string) => void;
  /** It is where the workflow begins. */
  starts: boolean;
  /** Spell out where each result leads, where no lines are drawn. */
  showLeads?: boolean;
  style?: CSSProperties;
}

export function StepButton({ step, decoration, selected, onSelect, starts, showLeads, style }: StepButtonProps) {
  const { t } = useTranslation("workflowMap");
  const about = useId();
  const sentences = [
    starts ? t("starts_here") : null,
    step.kind,
    ...step.leads.map((lead, i) =>
      [
        t(lead.missing ? "missing_target" : "leads_to", { result: lead.result, target: lead.target }),
        decoration?.takenLeads?.includes(i) ? t("taken") : null,
      ]
        .filter(Boolean)
        .join(", "),
    ),
    step.moreLeads > 0 ? t("and_more", { number: step.moreLeads }) : null,
    step.unhandled,
  ].filter(Boolean);
  const { id } = step;
  return (
    <>
      <button
        type="button"
        className={cx(stepClassName(step, decoration), selected && styles.selected)}
        style={style}
        data-step={id ?? undefined}
        data-key={step.key}
        // The built-in gate is no step, so there is nothing to select.
        aria-pressed={id === null ? undefined : selected}
        aria-disabled={id === null || undefined}
        aria-describedby={about}
        onClick={() => {
          if (id !== null) onSelect(id);
        }}
      >
        <StepContent step={step} decoration={decoration} />
      </button>
      <span id={about} className={styles.srOnly}>
        {sentences.map((s) => `${s}. `)}
      </span>
      {showLeads && step.leads.length > 0 && (
        <ul className={styles.leads} aria-hidden="true">
          {step.leads.map((lead, i) => (
            <li key={i}>
              <span className={styles.leadResult}>{lead.result}</span>
              <span aria-hidden="true">→</span>
              <span>{lead.target}</span>
              {decoration?.takenLeads?.includes(i) && <span className={styles.leadResult}>✓ {t("taken")}</span>}
            </li>
          ))}
          {step.moreLeads > 0 && <li>{t("and_more", { number: step.moreLeads })}</li>}
        </ul>
      )}
    </>
  );
}
