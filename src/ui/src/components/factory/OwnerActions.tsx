import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { completeFactoryOwnerAction } from "../../services/tauri";
import { factoryErrorMessage } from "../../utils/factoryError";
import type { EventLine, FactoryTask } from "../../types/factory";
import { BudgetHeldNote } from "./BudgetHeldNote";
import styles from "./FactoryView.module.css";

interface OwnerActionsProps {
  factoryId: string;
  actions: EventLine[];
  total: number;
}

const NO_TASKS: FactoryTask[] = [];

/**
 * Things only the owner can do, pinned above the columns. Renders nothing
 * when there are none, unless spend reached the budget: that is said here
 * even after its owner action was marked done. An action on a task names the task; a task's open
 * approval ask says that completing it approves that task (D32).
 */
export function OwnerActions({ factoryId, actions, total }: OwnerActionsProps) {
  const { t } = useTranslation("factory");
  const [notes, setNotes] = useState<Record<number, string>>({});
  const [busy, setBusy] = useState<number | null>(null);
  const [errors, setErrors] = useState<Record<number, string>>({});
  const tasks = useAppStore((s) => s.tasksByFactory[factoryId]) ?? NO_TASKS;
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const titles = new Map(tasks.map((x) => [x.id, x.title]));
  const approvalFor = new Map<number, string>();
  for (const column of snapshot?.stages ?? []) {
    for (const task of column.tasks) {
      if (task.pending_approval_action_id != null) approvalFor.set(task.pending_approval_action_id, task.title);
    }
  }

  const budgetHeld = snapshot?.budget_wakes_held === true;
  if (actions.length === 0 && !budgetHeld) return null;

  const done = async (action: EventLine) => {
    setBusy(action.event_id);
    setErrors((e) => ({ ...e, [action.event_id]: "" }));
    try {
      const note = notes[action.event_id]?.trim();
      await completeFactoryOwnerAction(factoryId, action.event_id, note ? note : null);
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factoryId });
    } catch (err) {
      setErrors((e) => ({ ...e, [action.event_id]: factoryErrorMessage(err) }));
    } finally {
      setBusy(null);
    }
  };

  return (
    <section className={styles.ownerStrip} aria-label={t("owner.aria")}>
      {total > 0 && <h3 className={styles.ownerTitle}>{t("owner.title", { count: total })}</h3>}
      <BudgetHeldNote snapshot={snapshot} where="owner" />
      {actions.length > 0 && (
        <ul className={styles.ownerList}>
          {actions.map((action) => (
            <li key={action.event_id} className={styles.ownerItem}>
              <span className={styles.ownerText}>
                {action.summary}
                {approvalFor.has(action.event_id) ? (
                  <span className={styles.ownerTask} data-approves="">
                    {t("owner.approves", { title: approvalFor.get(action.event_id) })}
                  </span>
                ) : (
                  action.task_id && (
                    <span className={styles.ownerTask}>
                      {t("owner.task", { title: titles.get(action.task_id) ?? action.task_id })}
                    </span>
                  )
                )}
              </span>
              <input
                className={styles.noteInput}
                value={notes[action.event_id] ?? ""}
                onChange={(e) => setNotes((n) => ({ ...n, [action.event_id]: e.target.value }))}
                placeholder={t("owner.note_placeholder")}
                aria-label={t("owner.note_aria", { action: action.summary })}
              />
              <button
                type="button"
                className={styles.btn}
                disabled={busy === action.event_id}
                onClick={() => void done(action)}
              >
                {t("owner.done")}
              </button>
              {errors[action.event_id] && (
                <span className={styles.inlineError} role="alert">
                  {errors[action.event_id]}
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
      {total > actions.length && (
        <p className={styles.columnNote}>{t("owner.showing", { shown: actions.length, total })}</p>
      )}
    </section>
  );
}
