import { useTranslation } from "react-i18next";
import { findingLocation, hasDetails, parseReport, type FindingView } from "./reportModel";
import type { SourceFinding } from "./reviewRounds";
import styles from "./RunReport.module.css";

interface RunReportDetailsProps {
  /** The run's stored report, as is. */
  report: unknown;
  /**
   * For a consolidated report: the size of the review panel (every member,
   * whether or not it reported), so a finding can say "raised by 2 of 3".
   * Omit when the round is not known; the labels are then shown without it.
   */
  reviewers?: number | null;
  /**
   * For a consolidated report: the member findings its source ids stand for,
   * so a dropped finding shows what it was, not only its id.
   */
  sources?: Readonly<Record<string, SourceFinding>>;
}

function Finding({ finding, reviewers }: { finding: FindingView; reviewers?: number | null }) {
  const { t } = useTranslation("factory");
  const location = findingLocation(finding);
  const raised = finding.raisedBy.length;
  return (
    <li className={styles.finding} data-finding={location || undefined}>
      <div className={styles.findingHead}>
        {finding.priority && (
          <span
            className={`${styles.badge} ${styles[`badge_${finding.priority}`] ?? ""}`}
            title={t("report.priority", { priority: finding.priority })}
          >
            <span aria-hidden="true">{finding.priority}</span>
            <span className={styles.srOnly}>{t("report.priority", { priority: finding.priority })}</span>
          </span>
        )}
        {finding.category && <span className={styles.category}>{finding.category}</span>}
        {location && <code className={styles.code}>{location}</code>}
      </div>
      {finding.scenario && (
        <p className={styles.text}>
          <span className={styles.label}>{t("report.scenario")}</span> {finding.scenario}
        </p>
      )}
      {finding.fix && (
        <p className={styles.text}>
          <span className={styles.label}>{t("report.fix")}</span> {finding.fix}
        </p>
      )}
      {raised > 0 && (
        <p className={styles.meta} data-raised-by={raised}>
          {reviewers != null && reviewers >= raised
            ? t("report.raised_by_of", { n: raised, total: reviewers, labels: finding.raisedBy.join(", ") })
            : t("report.raised_by", { n: raised, labels: finding.raisedBy.join(", ") })}
        </p>
      )}
      {finding.sources.length > 0 && (
        <p className={styles.meta}>
          {t("report.sources")} <code className={styles.code}>{finding.sources.join(", ")}</code>
        </p>
      )}
    </li>
  );
}

/**
 * What a settled run's report holds beyond its summary, collapsed until
 * asked for. A worker's report lists its checks and their results, what it
 * could not verify and the decisions it took; a reviewer's lists its blocking
 * findings, nits and the risks it checked; a consolidated report also says
 * who raised each finding and which findings it dropped, and why. Fields a
 * report does not carry are left out, so a report from an older build still
 * reads. Renders nothing when there is nothing beyond the summary.
 */
export function RunReportDetails({ report, reviewers, sources }: RunReportDetailsProps) {
  const { t } = useTranslation("factory");
  const view = parseReport(report);
  if (!hasDetails(view)) return null;

  return (
    <details className={styles.details} data-report={view.kind}>
      <summary>
        {view.kind === "worker"
          ? t("report.details_worker", { checks: view.checks.length })
          : t("report.details_review", { blocking: view.blocking.length, nits: view.nits.length })}
      </summary>
      <div className={styles.body}>
        {view.kind === "worker" ? (
          <>
            {view.checks.length > 0 && (
              <div className={styles.group}>
                <h5 className={styles.groupTitle}>{t("report.checks", { n: view.checks.length })}</h5>
                <ul className={styles.list}>
                  {view.checks.map((c, i) => (
                    <li key={i} className={styles.finding}>
                      <div className={styles.findingHead}>
                        {c.passed !== null && (
                          <span className={`${styles.badge} ${c.passed ? styles.badge_passed : styles.badge_failed}`}>
                            {t(c.passed ? "report.check_passed" : "report.check_failed")}
                          </span>
                        )}
                        {c.command && <code className={styles.code}>{c.command}</code>}
                      </div>
                      {c.summary && <p className={styles.text}>{c.summary}</p>}
                    </li>
                  ))}
                </ul>
              </div>
            )}
            <TextList title={t("report.unverified", { n: view.unverified.length })} items={view.unverified} />
            <TextList title={t("report.decisions", { n: view.decisions.length })} items={view.decisions} />
          </>
        ) : (
          <>
            {view.blocking.length > 0 && (
              <div className={styles.group}>
                <h5 className={styles.groupTitle}>{t("report.blocking", { n: view.blocking.length })}</h5>
                <ul className={styles.list}>
                  {view.blocking.map((f, i) => (
                    <Finding key={i} finding={f} reviewers={reviewers} />
                  ))}
                </ul>
              </div>
            )}
            <TextList title={t("report.nits", { n: view.nits.length })} items={view.nits} />
            {view.risksChecked.length > 0 && (
              <div className={styles.group}>
                <h5 className={styles.groupTitle}>{t("report.risks", { n: view.risksChecked.length })}</h5>
                <ul className={styles.plainList}>
                  {view.risksChecked.map((r, i) => (
                    <li key={i}>
                      {r.risk}
                      {r.status && <span className={styles.label}> · {r.status}</span>}
                    </li>
                  ))}
                </ul>
              </div>
            )}
            {view.dropped.length > 0 && (
              <details className={styles.details} data-report="dropped">
                <summary>{t("report.dropped", { n: view.dropped.length })}</summary>
                <div className={styles.body}>
                  <p className={styles.meta}>{t("report.dropped_hint")}</p>
                  <ul className={styles.list}>
                    {view.dropped.map((d, i) => {
                      const was = sources?.[d.source]?.finding;
                      const location = was ? findingLocation(was) : "";
                      return (
                        <li key={i} className={styles.finding} data-dropped={d.source || undefined}>
                          <div className={styles.findingHead}>
                            {d.source && <code className={styles.code}>{d.source}</code>}
                            {location && <code className={styles.code}>{location}</code>}
                          </div>
                          {was?.scenario && (
                            <p className={styles.text}>
                              <span className={styles.label}>{t("report.scenario")}</span> {was.scenario}
                            </p>
                          )}
                          {d.reason && (
                            <p className={styles.text}>
                              <span className={styles.label}>{t("report.dropped_reason")}</span> {d.reason}
                            </p>
                          )}
                        </li>
                      );
                    })}
                  </ul>
                </div>
              </details>
            )}
          </>
        )}
      </div>
    </details>
  );
}

function TextList({ title, items }: { title: string; items: readonly string[] }) {
  if (items.length === 0) return null;
  return (
    <div className={styles.group}>
      <h5 className={styles.groupTitle}>{title}</h5>
      <ul className={styles.plainList}>
        {items.map((item, i) => (
          <li key={i}>{item}</li>
        ))}
      </ul>
    </div>
  );
}
