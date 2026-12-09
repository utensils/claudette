import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { DeliveryMode, Estimate } from "../../../types/factory";
import { Button, Icon } from "../../ui";
import shared from "../../modals/shared.module.css";
import styles from "../../modals/SetupFactorySheet.module.css";
import {
  type AskBefore,
  type DraftTask,
  askBeforeKey,
  wholeUsd,
  blankTask,
  isRisky,
  moveTask,
  removeTask,
} from "./setupModel";

const MULTI = "__multi__";

interface PlanStepProps {
  tasks: DraftTask[];
  onChange: (next: DraftTask[]) => void;
  disabled: boolean;
  estimate: Estimate | null;
  /** The estimate request settled; `null` then means "not enough past runs". */
  estimateSettled: boolean;
  workers: number;
  ask: readonly AskBefore[];
  deliveryMode?: DeliveryMode;
  onOpenGuardrails: () => void;
  /** Ids of the issue lines that belong to a row's title, by row key. */
  issueIds?: Record<string, string>;
}

/** Step 2: the draft plan, editable, with the estimate and what the lead will ask about. */
export function PlanStep({
  tasks,
  onChange,
  disabled,
  estimate,
  estimateSettled,
  workers,
  ask,
  deliveryMode = "per_task_pr",
  onOpenGuardrails,
  issueIds = {},
}: PlanStepProps) {
  const { t, i18n } = useTranslation("factoryStart");
  const [draft, setDraft] = useState("");

  const patch = (key: string, p: Partial<DraftTask>) =>
    onChange(tasks.map((x) => (x.key === key ? { ...x, ...p } : x)));

  const add = () => {
    const title = draft.trim();
    if (!title) return;
    onChange([...tasks, blankTask(title)]);
    setDraft("");
  };

  return (
    <div className={styles.planLayout}>
      <p className={styles.planIntro}>{t("plan.helper")}</p>
      <div>
        {tasks.length > 0 && (
          <ol className={styles.planList} aria-label={t("plan.list_aria")}>
            {tasks.map((task, i) => {
              const others = tasks.filter((o) => o.key !== task.key);
              const after = task.after.length > 1 ? MULTI : (task.after[0] ?? "");
              return (
                <li key={task.key} className={styles.planRow}>
                  <span className={styles.planNum}>{i + 1}</span>
                  <input
                    className={`${shared.input} ${styles.planTitle}`}
                    aria-label={t("plan.task_title", { n: i + 1 })}
                    value={task.title}
                    aria-describedby={issueIds[task.key]}
                    aria-invalid={issueIds[task.key] ? true : undefined}
                    onChange={(e) => patch(task.key, { title: e.target.value })}
                    onKeyDown={(e) => {
                      // Enter in a row is not "Next".
                      if (e.key === "Enter") e.preventDefault();
                    }}
                    disabled={disabled}
                  />
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-pressed={isRisky(task)}
                    aria-label={t("plan.risky_label", { n: i + 1 })}
                    onClick={() => patch(task.key, { risk: isRisky(task) ? "routine" : "risky" })}
                    disabled={disabled}
                  >
                    {t("plan.risky")}
                  </Button>
                  <select
                    className={`${shared.input} ${styles.planAfter}`}
                    aria-label={t("plan.after_label", { n: i + 1 })}
                    value={after}
                    onChange={(e) =>
                      patch(task.key, { after: e.target.value ? [e.target.value] : [] })
                    }
                    disabled={disabled}
                  >
                    <option value="">{t("plan.after_none")}</option>
                    {task.after.length > 1 && (
                      <option value={MULTI} disabled>
                        {t("plan.after_many", {
                          list: task.after
                            .map((k) => tasks.findIndex((o) => o.key === k) + 1)
                            .join(", "),
                        })}
                      </option>
                    )}
                    {others.map((o) => (
                      <option key={o.key} value={o.key}>
                        {t("plan.after_task", { n: tasks.indexOf(o) + 1 })}
                      </option>
                    ))}
                  </select>
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-label={t("plan.move_up", { n: i + 1 })}
                    onClick={() => onChange(moveTask(tasks, i, -1))}
                    disabled={disabled || i === 0}
                  >
                    <Icon name="chevron-up" size={14} />
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-label={t("plan.move_down", { n: i + 1 })}
                    onClick={() => onChange(moveTask(tasks, i, 1))}
                    disabled={disabled || i === tasks.length - 1}
                  >
                    <Icon name="chevron-down" size={14} />
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-label={t("plan.remove", { n: i + 1 })}
                    onClick={() => onChange(removeTask(tasks, task.key))}
                    disabled={disabled}
                  >
                    <Icon name="remove" size={14} />
                  </Button>
                </li>
              );
            })}
          </ol>
        )}
        <div className={styles.addRow}>
          <input
            className={shared.input}
            aria-label={t("plan.add_label")}
            placeholder={t("plan.add_placeholder")}
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                add();
              }
            }}
            disabled={disabled}
          />
          <Button size="sm" onClick={add} disabled={disabled || !draft.trim()}>
            {t("plan.add")}
          </Button>
        </div>
      </div>
      <div className={styles.side}>
        <div className={styles.sideBox} aria-label={t("plan.estimate")} role="group">
          <span className={shared.label}>{t("plan.estimate")}</span>
          {estimate ? (
            <>
              <span className={styles.estimateFigure}>
                {t("plan.estimate_cost", {
                  low: wholeUsd(estimate.low_usd, i18n.language),
                  high: wholeUsd(estimate.high_usd, i18n.language),
                })}
              </span>
              <span>
                {t("plan.estimate_detail", {
                  hours: `${Math.round(estimate.low_hours)}–${Math.round(estimate.high_hours)}`,
                  workers,
                  count: estimate.sample_runs,
                })}
              </span>
            </>
          ) : (
            <span>{estimateSettled ? t("plan.estimate_none") : t("plan.estimate_loading")}</span>
          )}
        </div>
        <div className={styles.sideBox} aria-label={t("plan.ask_before")} role="group">
          <span className={shared.label}>{t("plan.ask_before")}</span>
          <ul>
            {ask.map((a) => (
              <li key={a}>{t(askBeforeKey(a, deliveryMode))}</li>
            ))}
          </ul>
          <button type="button" className={styles.linkButton} onClick={onOpenGuardrails}>
            {t("plan.change_in_guardrails")}
          </button>
        </div>
      </div>
    </div>
  );
}
