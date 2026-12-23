import { useState } from "react";
import { useTranslation } from "react-i18next";
import { answerWorkflowRun } from "../../../services/tauri/workflowRuns";
import type { WorkflowRunQuestion } from "../../../types/workflowRuns";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { Button } from "../../ui";
import { applyWorkflowRun } from "./workflowRunsLoader";
import styles from "./Bots.module.css";

/** Why a run cannot go on without the owner, and the way to go on. The card's
 *  Stop button is the other answer. */
export function RunQuestion({
  runId,
  question,
  nameOf,
}: {
  runId: string;
  question: WorkflowRunQuestion;
  nameOf: (handle: string) => string;
}) {
  const { t } = useTranslation("chat");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { problem } = question;

  let text = t("bot_question_other");
  if (problem?.why === "agents_failed") {
    const names = Object.keys(problem.agents ?? {}).map(nameOf);
    text = t("bot_question_agents_failed", { names: names.join(", ") });
  } else if (problem?.why === "commit_kept_moving") {
    text = t("bot_question_commit_moved");
  } else if (problem?.why === "choice_failed") {
    text = t("bot_question_choice_failed", { reason: problem.reason ?? "" });
  }

  const retry = async () => {
    setSending(true);
    setError(null);
    try {
      applyWorkflowRun(await answerWorkflowRun(runId, question.action_id, "retry"));
    } catch (err) {
      setError(t("bot_question_failed", { message: factoryErrorMessage(err) }));
    } finally {
      setSending(false);
    }
  };

  return (
    <div className={styles.question}>
      <p role="status">{text}</p>
      {question.answers.includes("retry") && (
        <Button size="sm" variant="primary" onClick={() => void retry()} disabled={sending}>
          {t("bot_question_retry")}
        </Button>
      )}
      {error && (
        <p className={styles.error} role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
