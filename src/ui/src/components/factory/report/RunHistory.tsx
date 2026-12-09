import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import type { FactoryRun, ReviewVerdict } from "../../../types/factory";
import { agentLabel, formatAge, reportSummary } from "../factoryModel";
import viewStyles from "../FactoryView.module.css";
import { RunReportDetails } from "./RunReportDetails";
import type { HistoryEntry, ReviewRound, RoundMember, RoundState } from "./reviewRounds";
import styles from "./RunReport.module.css";

function reportOutcome(report: unknown): { verdict?: ReviewVerdict; status?: string } {
  if (!report || typeof report !== "object") return {};
  const r = report as { verdict?: unknown; status?: unknown };
  return {
    verdict: r.verdict === "approve" || r.verdict === "changes_requested" ? r.verdict : undefined,
    status: typeof r.status === "string" ? r.status : undefined,
  };
}

interface Shared {
  backends: readonly { id: string; label: string }[];
  now: number;
}

/** One run: who ran it, how it ended, its report summary and, collapsed, the report's evidence. */
function RunBody({
  run,
  backends,
  now,
  title,
  reviewers,
  sources,
  note,
}: Shared & {
  run: FactoryRun;
  title?: string;
  reviewers?: number | null;
  sources?: ReviewRound["sources"];
  note?: string | null;
}) {
  const { t, i18n } = useTranslation("factory");
  const summary = reportSummary(run.report);
  const outcome = reportOutcome(run.report);
  const when = formatAge(run.finished_at ?? run.started_at ?? run.created_at, now, i18n.language);
  return (
    <>
      <div className={viewStyles.historyHead}>
        <strong>{title ?? t(`role_kind.${run.role_kind}`)}</strong>
        <span>{agentLabel(run.backend_id, run.model, backends, t("card.default_agent"))}</span>
        <span className={viewStyles.historyOutcome}>{t(`run_status.${run.status}`)}</span>
        {outcome.verdict && <span className={viewStyles.historyOutcome}>{t(`verdict.${outcome.verdict}`)}</span>}
        {outcome.status && !outcome.verdict && (
          <span className={viewStyles.historyOutcome}>
            {t(`report_status.${outcome.status}`, { defaultValue: outcome.status })}
          </span>
        )}
        {when && <span className={viewStyles.muted}>{when}</span>}
      </div>
      {note && <p className={styles.meta}>{note}</p>}
      {run.error && <p className={viewStyles.inlineError}>{run.error}</p>}
      {summary && <p className={viewStyles.historySummary}>{summary}</p>}
      <RunReportDetails report={run.report} reviewers={reviewers} sources={sources} />
    </>
  );
}

function roundStateKey(round: ReviewRound): RoundState | "merged" | "merge_failed" {
  if (round.state !== "merging") return round.state;
  const status = round.mergeRun?.status;
  if (status === "completed") return "merged";
  if (status === "failed" || status === "stopped" || status === "timed_out") return "merge_failed";
  return "merging";
}

function memberNote(member: RoundMember, t: TFunction<"factory">): string | null {
  const parts = [
    member.label ? t("round.member_label", { label: member.label }) : null,
    member.fallbackFrom ? t("round.fallback_for", { label: member.fallbackFrom }) : null,
    member.isResult ? t("round.member_result") : null,
  ].filter((p): p is string => !!p);
  return parts.length > 0 ? parts.join(" · ") : null;
}

/**
 * One review round: the consolidated result first (when the round reached
 * one), then every member's own run beneath it. A member that never started
 * is still listed, with the reason.
 */
function Round({ round, backends, now }: Shared & { round: ReviewRound }) {
  const { t } = useTranslation("factory");
  const stateKey = roundStateKey(round);
  return (
    <li className={viewStyles.historyItem} data-round={round.groupId}>
      {/* The group is a wrapper, so the entry keeps its list-item role. */}
      <div className={styles.round} role="group" aria-label={t("round.title")}>
        <div className={viewStyles.historyHead}>
          <strong>{t("round.title")}</strong>
          <span>{t("round.reviewers", { count: round.members.length })}</span>
          <span className={viewStyles.historyOutcome} data-round-state={stateKey}>
            {t(`round.state_${stateKey}`, { reason: round.reason ?? "" })}
          </span>
        </div>
        {round.mergeRun && (
          <div className={styles.result} data-run={round.mergeRun.id}>
            <RunBody
              run={round.mergeRun}
              backends={backends}
              now={now}
              title={t("round.consolidated")}
              reviewers={round.members.length}
              sources={round.sources}
            />
          </div>
        )}
        <h5 className={styles.groupTitle}>{t("round.members")}</h5>
        <ol className={styles.members}>
          {round.members.map((member) => (
            <li key={member.runId} className={styles.member} data-run={member.runId}>
              {member.run ? (
                <RunBody run={member.run} backends={backends} now={now} note={memberNote(member, t)} />
              ) : (
                <div className={viewStyles.historyHead}>
                  <strong>{t("role_kind.review")}</strong>
                  {member.label && <code className={styles.code}>{member.label}</code>}
                  <span className={viewStyles.historyOutcome}>
                    {t("round.member_not_started", { reason: member.status ?? t("round.reason_unknown") })}
                  </span>
                </div>
              )}
            </li>
          ))}
        </ol>
      </div>
    </li>
  );
}

/**
 * A task's run history, oldest first. Each settled run shows its report
 * summary with the report's evidence collapsed under it; a review round with
 * several reviewers is one entry, its member runs under the consolidated
 * result.
 */
export function RunHistory({ entries, backends, now }: Shared & { entries: readonly HistoryEntry[] }) {
  return (
    <ol className={viewStyles.history}>
      {entries.map((entry) =>
        entry.kind === "round" ? (
          <Round key={entry.key} round={entry.round} backends={backends} now={now} />
        ) : (
          <li key={entry.key} className={viewStyles.historyItem} data-run={entry.run.id}>
            <RunBody run={entry.run} backends={backends} now={now} />
          </li>
        ),
      )}
    </ol>
  );
}
