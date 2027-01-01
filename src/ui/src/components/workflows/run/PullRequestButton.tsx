import { useState } from "react";
import { useTranslation } from "react-i18next";
import { openUrl } from "../../../services/tauri";
import type { WorkflowPullRequest } from "../../../types/workflowRuns";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { revealHidden } from "../../../utils/revealInvisible";
import { Button, Icon } from "../../ui";
import styles from "./Run.module.css";

/** Only what a browser shows: the address comes from a provider. */
export function isWebAddress(url: string): boolean {
  try {
    return ["http:", "https:"].includes(new URL(url).protocol);
  } catch {
    return false;
  }
}

/** Opens the run's pull request in the browser. */
export function PullRequestButton({ pullRequest }: { pullRequest: WorkflowPullRequest | null | undefined }) {
  const { t } = useTranslation("workflowRun");
  const [error, setError] = useState<string | null>(null);
  if (!pullRequest || !isWebAddress(pullRequest.url)) return null;
  const open = async () => {
    setError(null);
    try {
      await openUrl(pullRequest.url);
    } catch (err) {
      setError(t("pull_request.open_failed", { message: revealHidden(factoryErrorMessage(err)) }));
    }
  };
  return (
    <>
      <Button size="sm" data-field="pull-request" title={pullRequest.url} onClick={() => void open()}>
        <Icon name="pull-request" size={14} />
        <span>{t("pull_request.open", { number: pullRequest.number })}</span>
      </Button>
      {error && (
        <span role="alert" className={styles.error}>
          {error}
        </span>
      )}
    </>
  );
}
