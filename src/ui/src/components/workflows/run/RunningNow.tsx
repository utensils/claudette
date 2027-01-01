import { useId } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { readableName } from "../../../utils/readableName";
import { revealHidden } from "../../../utils/revealInvisible";
import { AgentStatus, Surface } from "../../ui";
import { openWorkflowRun } from "./openWorkflowRun";
import { RUN_PHASE_GLYPH, runPhase, runPhaseName } from "./runStateText";
import styles from "../page/Workflows.module.css";

/** The workflows at work, in any repository. Nothing when there are none. */
export function RunningNow() {
  const { t } = useTranslation("workflows");
  const { t: tRun } = useTranslation("workflowRun");
  const runs = useAppStore((s) => s.activeWorkflowRuns);
  const heading = useId();
  // The list is read when a run changes; sleep and wake change the workspace.
  const workspaces = useAppStore((s) => s.workspaces);
  if (runs.length === 0) return null;
  return (
    <section className={styles.group} aria-labelledby={heading} data-testid="running-now">
      <div className={styles.groupHead}>
        <h2 id={heading} className={styles.groupTitle}>
          {t("running.title")}
        </h2>
      </div>
      <Surface as="ul" className={styles.list}>
        {runs.map((run) => {
          const phase = runPhase(run);
          const step = run.current_step_title ?? readableName(run.current_step ?? "");
          return (
            <li key={run.id} className={styles.row} data-run={run.id}>
              <div className={styles.rowMain}>
                <button
                  type="button"
                  className={styles.rowTitle}
                  onClick={() => openWorkflowRun(run.id)}
                >
                  {revealHidden(run.title ?? readableName(run.workflow_id))}
                </button>
                <p className={styles.meta}>
                  {[run.workspace_name, step, (workspaces.find((w) => w.id === run.workspace_id)?.sleeping ?? run.sleeping)
                      ? t("running.sleeping") : null]
                    .filter(Boolean)
                    .map((part) => revealHidden(part as string))
                    .join(" · ")}
                </p>
              </div>
              <span className={styles.meta}>
                <AgentStatus state={RUN_PHASE_GLYPH[phase]} decorative />
                {runPhaseName(tRun, phase)}
              </span>
            </li>
          );
        })}
      </Surface>
    </section>
  );
}
