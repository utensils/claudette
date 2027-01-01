import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { useAppStore } from "../../../stores/useAppStore";
import { readableName } from "../../../utils/readableName";
import { revealHidden } from "../../../utils/revealInvisible";

/** Says that workflows run where something is about to be removed. */
export function RunningNote(where: { workspaceId: string } | { repositoryId: string }) {
  const { t } = useTranslation("workflows");
  const names = useAppStore(
    useShallow((s) =>
      s.activeWorkflowRuns
        .filter((run) =>
          "workspaceId" in where
            ? run.workspace_id === where.workspaceId
            : run.repository_id === where.repositoryId,
        )
        .map((run) => revealHidden(run.title ?? readableName(run.workflow_id))),
    ),
  );
  if (names.length === 0) return null;
  return <p data-testid="workflow-running">{t("ends.running", { names: names.join(", ") })}</p>;
}
