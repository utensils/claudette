import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { revokeWorkflowCommandsApproval } from "../../../services/tauri";
import type { ListedWorkflow } from "../../../types/workflowDefinitions";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { revealHidden } from "../../../utils/revealInvisible";
import { Button } from "../../ui";
import styles from "./Workflows.module.css";

/** Whether the workflow's commands may run, and taking that back. */
export function CommandApprovalState({
  listed,
  repositoryId,
  onWithdrawn,
}: {
  listed: ListedWorkflow;
  repositoryId: string | null;
  onWithdrawn: () => void;
}) {
  const { t } = useTranslation("workflows");
  const { t: tCommon } = useTranslation("common");
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const keep = useRef<HTMLButtonElement>(null);
  // Where focus goes when the buttons that had it are gone.
  const line = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (confirming) keep.current?.focus();
  }, [confirming]);

  const status = listed.command_approval;
  if (!status || status === "not_needed") return null;

  const withdraw = async () => {
    line.current?.focus();
    setBusy(true);
    setError(null);
    try {
      await revokeWorkflowCommandsApproval(listed.source, listed.id, repositoryId);
      onWithdrawn();
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      setBusy(false);
      setConfirming(false);
    }
  };

  return (
    <div ref={line} tabIndex={-1} className={styles.meta} data-testid="command-approval">
      <span role="status">{t(`commands.${status}`)}</span>
      {status === "approved" &&
        (confirming ? (
          <>
            <span>{t("commands.withdraw_confirm")}</span>
            <Button
              size="sm"
              variant="destructive"
              data-field="withdraw-confirm"
              disabled={busy}
              onClick={() => void withdraw()}
            >
              {t("commands.withdraw")}
            </Button>
            <Button ref={keep} size="sm" variant="ghost" onClick={() => setConfirming(false)}>
              {tCommon("cancel")}
            </Button>
          </>
        ) : (
          <Button size="sm" variant="ghost" data-field="withdraw" onClick={() => setConfirming(true)}>
            {t("commands.withdraw")}
          </Button>
        ))}
      {error && <span role="alert">{revealHidden(error)}</span>}
    </div>
  );
}
