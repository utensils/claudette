import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { getWorkflowCommandOutput } from "../../../services/tauri/workflowRuns";
import type { WorkflowCommandOutput, WorkflowVisitCommand } from "../../../types/workflowRuns";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { revealHidden } from "../../../utils/revealInvisible";
import { LoadingLabel } from "../../ui";
import { PlainText } from "./PlainText";
import styles from "./Run.module.css";

/** What a command printed: its end, and the rest that was kept on request.
 *  Mount per action. */
export function CommandOutput({ runId, command }: { runId: string; command: WorkflowVisitCommand }) {
  const { t } = useTranslation("workflowRun");
  const [full, setFull] = useState<WorkflowCommandOutput | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const output = full ?? command.output;

  // The button that had focus is gone.
  useEffect(() => {
    if (full) box.current?.querySelector("pre")?.focus();
  }, [full]);

  const more = async () => {
    setLoading(true);
    setError(null);
    try {
      setFull(await getWorkflowCommandOutput(runId, command.action_id));
    } catch (err) {
      setError(t("command.more_failed", { message: revealHidden(factoryErrorMessage(err)) }));
    } finally {
      setLoading(false);
    }
  };

  return (
    <div ref={box} className={styles.output}>
      {output.dropped_bytes > 0 && <p className={styles.note}>{t("output_dropped")}</p>}
      {command.more_output && !full && (
        <button type="button" className={styles.link} disabled={loading} onClick={() => void more()}>
          {t("command.show_more")}
        </button>
      )}
      {loading && <LoadingLabel />}
      {error && (
        <p role="alert" className={styles.warning}>
          {error}
        </p>
      )}
      {output.text ? (
        <PlainText text={output.text} label={t("output")} />
      ) : (
        <p className={styles.note}>{t("output_empty")}</p>
      )}
    </div>
  );
}
