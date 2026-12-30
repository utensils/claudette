import { lazy, Suspense } from "react";
import { LoadingLabel } from "../../ui";
import styles from "./Workflows.module.css";

const WorkflowsPage = lazy(() => import("./WorkflowsPage").then((m) => ({ default: m.WorkflowsPage })));

/** The page's place in the center view. With an editor open it stays mounted
 *  while hidden, so looking elsewhere does not lose the edit. */
export function WorkflowsView({ open, keep }: { open: boolean; keep: boolean }) {
  if (!open && !keep) return null;
  return (
    <div className={open ? styles.view : styles.viewHidden} data-testid="workflows-view">
      <Suspense fallback={<LoadingLabel />}>
        <WorkflowsPage />
      </Suspense>
    </div>
  );
}
