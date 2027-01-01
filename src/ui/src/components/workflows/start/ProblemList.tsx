import { useTranslation } from "react-i18next";
import type { WorkflowStartProblem } from "../../../types/workflowRuns";
import { Button } from "../../ui";
import { fixesFor, problemText, type ProblemFix } from "./problems";
import styles from "./Start.module.css";

/** Why the workflow cannot start now, each with what can be done about it. */
export function ProblemList({
  problems,
  stepName,
  onFix,
  onRecheck,
}: {
  problems: WorkflowStartProblem[];
  stepName: (id: string) => string;
  onFix: (fix: ProblemFix, problem: WorkflowStartProblem) => void;
  onRecheck: () => void;
}) {
  const { t } = useTranslation("workflows");
  return (
    <div className={styles.field} role="alert">
      <span className={styles.label}>{t("start.cannot_yet")}</span>
      <ul className={styles.problems}>
        {problems.map((problem, i) => (
          <li key={`${problem.code}:${i}`} className={styles.problem} data-problem={problem.code}>
            <span>{problemText(t, problem, stepName)}</span>
            {fixesFor(problem).length > 0 && (
              <span className={styles.fixes}>
                {fixesFor(problem).map((fix) => (
                  <Button key={fix} size="sm" data-fix={fix} onClick={() => onFix(fix, problem)}>
                    {t(`fix.${fix}`)}
                  </Button>
                ))}
              </span>
            )}
          </li>
        ))}
      </ul>
      <span>
        <Button size="sm" variant="ghost" data-field="start.recheck" onClick={onRecheck}>
          {t("start.check_again")}
        </Button>
      </span>
    </div>
  );
}
