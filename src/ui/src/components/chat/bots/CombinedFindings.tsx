import { useTranslation } from "react-i18next";
import type { CombinedReview } from "../../../types/workflowRuns";
import { MessageMarkdown } from "../MessageMarkdown";
import styles from "./Bots.module.css";

/** What several reviewers found together, each finding with who raised it. */
export function CombinedFindings({
  combined,
  nameOf,
  openFile,
  resolveFilePath,
}: {
  combined: CombinedReview;
  /** A bot's name, from its handle. */
  nameOf: (handle: string) => string;
  openFile?: (path: string) => boolean;
  resolveFilePath?: (path: string) => string | null;
}) {
  const { t } = useTranslation("chat");
  const { findings } = combined;
  const markdown = (content: string) => (
    <MessageMarkdown content={content} onOpenFile={openFile} resolveFilePath={resolveFilePath} />
  );
  const words = (raised: { scenario: string; fix: string }) =>
    [raised.scenario, raised.fix.trim() && t("bot_answer_fix", { fix: raised.fix })]
      .filter(Boolean)
      .join("\n\n");
  let outcome = t("bot_combined_blocking");
  if (combined.outcome === "clean") outcome = t("bot_combined_clean");
  else if (combined.outcome === "changes_without_findings") {
    outcome = t("bot_combined_unexplained", { names: combined.unexplained.map(nameOf).join(", ") });
  }
  return (
    <section className={styles.combined} aria-label={t("bot_combined_title")} data-outcome={combined.outcome}>
      <h4 className={styles.combinedTitle}>{t("bot_combined_title")}</h4>
      <p className={styles.note}>{outcome}</p>
      {findings.length > 0 && (
        <ol className={styles.findings}>
          {findings.map((finding) => (
            <li key={finding.id} data-finding={finding.id}>
              <div className={styles.findingHeader}>
                {finding.priority && <strong>{finding.priority}</strong>}
                {markdown(`\`${finding.path}${finding.line === null ? "" : `:${finding.line}`}\``)}
                <span className={styles.state}>
                  {t("bot_combined_raised_by", { names: finding.raised_by.map(nameOf).join(", ") })}
                </span>
              </div>
              {finding.raised.map((raised) => (
                <div key={raised.source} className={styles.raised}>
                  {finding.raised.length > 1 && (
                    <span className={styles.state}>
                      <bdi>{nameOf(raised.reviewer)}</bdi>
                      {raised.priority && ` · ${raised.priority}`}
                    </span>
                  )}
                  {markdown(words(raised))}
                </div>
              ))}
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}
