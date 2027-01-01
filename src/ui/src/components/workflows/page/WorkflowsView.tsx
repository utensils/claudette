import { lazy, Suspense } from "react";
import { useAppStore } from "../../../stores/useAppStore";
import { LoadingLabel } from "../../ui";
import styles from "./Workflows.module.css";

const WorkflowRunPage = lazy(() => import("../run/WorkflowRunPage").then((m) => ({ default: m.WorkflowRunPage })));

const WorkflowsPage = lazy(() => import("./WorkflowsPage").then((m) => ({ default: m.WorkflowsPage })));

/** The page's place in the center view, or one run's page over it. With an
 *  editor open the page stays mounted while hidden, so looking elsewhere does
 *  not lose the edit. */
export function WorkflowsView({ open, keep }: { open: boolean; keep: boolean }) {
  const runId = useAppStore((s) => s.workflowsRunId);
  if (!open && !keep) return null;
  const run = open ? runId : null;
  return (
    <>
      {(keep || run === null) && (
        <div className={open && run === null ? styles.view : styles.viewHidden} data-testid="workflows-view">
          <Suspense fallback={<LoadingLabel />}>
            <WorkflowsPage />
          </Suspense>
        </div>
      )}
      {run !== null && (
        <div className={styles.view}>
          <Suspense fallback={<LoadingLabel />}>
            <WorkflowRunPage key={run} runId={run} />
          </Suspense>
        </div>
      )}
    </>
  );
}
