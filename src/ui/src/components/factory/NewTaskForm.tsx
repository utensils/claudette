import { useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { createFactoryTask } from "../../services/tauri";
import { useUnsavedEditor } from "../../hooks/useUnsavedEditor";
import { factoryErrorMessage } from "../../utils/factoryError";
import { TASK_RISKS, type TaskRisk } from "../../types/factory";
import { parseLines } from "./factoryModel";
import styles from "./FactoryView.module.css";

/** Inline form that adds a card to the backlog. */
export function NewTaskForm({ factoryId, onClose }: { factoryId: string; onClose: () => void }) {
  const { t } = useTranslation("factory");
  const [title, setTitle] = useState("");
  const [spec, setSpec] = useState("");
  const [acceptance, setAcceptance] = useState("");
  const [risk, setRisk] = useState<TaskRisk>("routine");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useUnsavedEditor([title, spec, acceptance].some((text) => text.trim() !== ""));

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!title.trim() || busy) return;
    setBusy(true);
    setError(null);
    try {
      await createFactoryTask({
        factory_id: factoryId,
        title: title.trim(),
        spec,
        acceptance: parseLines(acceptance),
        out_of_scope: "",
        risk,
        depends_on: [],
        hot_files: [],
      });
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factoryId });
      onClose();
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form className={styles.form} onSubmit={(e) => void submit(e)} aria-label={t("new_task.aria")}>
      <label className={styles.fieldLabel}>
        {t("new_task.title")}
        <input
          className={styles.input}
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          autoFocus
          required
        />
      </label>
      <label className={styles.fieldLabel}>
        {t("new_task.spec")}
        <textarea
          className={styles.input}
          rows={3}
          value={spec}
          onChange={(e) => setSpec(e.target.value)}
        />
      </label>
      <label className={styles.fieldLabel}>
        {t("new_task.acceptance")}
        <textarea
          className={styles.input}
          rows={3}
          value={acceptance}
          onChange={(e) => setAcceptance(e.target.value)}
          placeholder={t("new_task.acceptance_hint")}
        />
      </label>
      <label className={styles.fieldLabel}>
        {t("new_task.risk")}
        <select
          className={styles.input}
          value={risk}
          onChange={(e) => setRisk(e.target.value as TaskRisk)}
        >
          {TASK_RISKS.map((r) => (
            <option key={r} value={r}>
              {t(`risk.${r}`)}
            </option>
          ))}
        </select>
      </label>
      {error && (
        <p className={styles.inlineError} role="alert">
          {error}
        </p>
      )}
      <div className={styles.formActions}>
        <button type="button" className={styles.btn} onClick={onClose}>
          {t("common.cancel")}
        </button>
        <button type="submit" className={`${styles.btn} ${styles.btnPrimary}`} disabled={busy || !title.trim()}>
          {t("new_task.add")}
        </button>
      </div>
    </form>
  );
}
