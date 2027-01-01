import { useTranslation } from "react-i18next";
import type { CommandProblem } from "./commandText";
import styles from "./CommandProblemDetail.module.css";

/** What goes under the sentence on why a command gave no result: the files,
 *  what the system said, and what the answers do. */
export function CommandProblemDetail({ problem, answers }: { problem: CommandProblem; answers?: boolean }) {
  const { t } = useTranslation("workflowRun");
  return (
    <div className={styles.detail} data-testid="command-problem">
      {problem.also.map((line) => (
        <p key={line}>{line}</p>
      ))}
      {problem.files.length > 0 && (
        <ul className={styles.files} aria-label={t("command.changed_files")}>
          {problem.files.map((file, i) => (
            <li key={i}>
              <code>{file}</code>
            </li>
          ))}
          {problem.more > 0 && <li className={styles.note}>{t("command.more_files", { count: problem.more })}</li>}
        </ul>
      )}
      {problem.error !== null && (
        <pre className={styles.error} tabIndex={0} aria-label={t("command.system_said")}>
          {problem.error}
        </pre>
      )}
      {answers && <p>{problem.next}</p>}
    </div>
  );
}
