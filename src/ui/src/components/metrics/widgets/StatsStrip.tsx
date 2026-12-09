import type { CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { StatTile } from "../../ui";
import styles from "../metrics.module.css";
import { useAppStore } from "../../../stores/useAppStore";
import type { MetricsRange } from "../../../types/metrics";
import { Sparkline } from "../primitives/Sparkline";
import { formatTokens } from "../../chat/formatTokens";
import { rangeLabelKey } from "../../dashboard/format";
import { formatChurn, formatCost, formatCount } from "../../../utils/format";
import { METRIC_DETAIL_MODAL, metricDetailModalData, type MetricKey } from "../detail/types";

const PENDING_CAPTIONS = [
  "tile_sessions",
  "tile_success",
  "tile_commits",
  "tile_churn",
  "tile_cost",
  "tile_tokens",
] as const;

/**
 * The six dashboard tiles: sessions, success, commits, churn, cost and
 * tokens. With a range the backend answers the windowed fields for that
 * window (despite names like `sessionsToday`), so captions name the range,
 * never the field. The daily series keep fixed windows and say so.
 */
export function StatsStrip({ range, loading = false }: { range: MetricsRange; loading?: boolean }) {
  const { t } = useTranslation("dashboard");
  const { t: tc } = useTranslation();
  const m = useAppStore((s) => s.dashboardMetrics);
  const openModal = useAppStore((s) => s.openModal);
  const period = t(rangeLabelKey(range));

  // Until the first answer for a newly picked range lands, the store still
  // holds the previous range's numbers: never show them under the new
  // caption. Captions stay so the strip doesn't jump.
  if (loading) {
    return (
      <section className={styles.statsStrip} aria-label={tc("metrics_analytics")} aria-busy="true">
        {PENDING_CAPTIONS.map((key) => (
          <StatTile
            key={key}
            caption={t(key, { range: period })}
            metric={
              <span className={styles.metricPending} role="img" aria-label={tc("loading")}>
                {"—"}
              </span>
            }
          />
        ))}
      </section>
    );
  }

  const sessions = m?.sessionsToday ?? 0;
  const active = m?.activeSessions ?? 0;
  const success = m?.successRate30d ?? 0;
  const commits = m?.commitsToday ?? 0;
  const commitSeries = m?.commitsDaily14d ?? [];
  const additions = m?.additions7d ?? 0;
  const deletions = m?.deletions7d ?? 0;
  const cost = m?.cost30dUsd ?? 0;
  const costSeries = m?.costDaily30d ?? [];
  const input = m?.totalInputTokens30d ?? 0;
  const output = m?.totalOutputTokens30d ?? 0;
  const tokenSeries = m?.tokensDaily30d ?? [];
  const cacheRate = m?.cacheHitRate30d ?? 0;
  const successPct = Math.round(Math.max(0, Math.min(1, success)) * 100);
  // Each tile opens its detail modal at the dashboard's range.
  const open = (metric: MetricKey) => ({
    tileId: metric,
    onOpen: () => openModal(METRIC_DETAIL_MODAL, metricDetailModalData(metric, range)),
  });

  return (
    <section className={styles.statsStrip} aria-label={tc("metrics_analytics")}>
      <StatTile
        {...open("sessions")}
        caption={t("tile_sessions", { range: period })}
        metric={formatCount(sessions)}
        context={<span className={styles.tileContext}>{t("tile_sessions_context", { count: active })}</span>}
      />
      <StatTile
        {...open("success")}
        caption={t("tile_success", { range: period })}
        metric={`${successPct}%`}
        context={<span className={styles.tileContext}>{t("tile_success_context")}</span>}
      >
        <div
          className={styles.ratioTrack}
          role="img"
          aria-label={tc("metrics_ring_aria", { label: `${successPct}%` })}
        >
          <div className={styles.ratioFill} style={{ "--p": `${successPct}%` } as CSSProperties} />
        </div>
      </StatTile>
      <StatTile
        {...open("commits")}
        caption={t("tile_commits", { range: period })}
        metric={formatCount(commits)}
        context={
          <span className={styles.tileContext}>
            {t("tile_commits_context", { count: commitSeries[commitSeries.length - 1] ?? 0 })}
          </span>
        }
      >
        <Sparkline values={commitSeries} title={tc("metrics_commits_per_day")} />
      </StatTile>
      <StatTile
        {...open("churn")}
        caption={t("tile_churn", { range: period })}
        metric={<span className={additions > 0 ? styles.churnAdd : undefined}>
            {formatChurn(additions, "added")}
          </span>}
        context={
          <span className={deletions > 0 ? styles.churnDel : styles.tileContext}>
            {t("tile_churn_context", { deletions: formatChurn(deletions, "removed") })}
          </span>
        }
      />
      <StatTile
        {...open("cost")}
        caption={t("tile_cost", { range: period })}
        metric={formatCost(cost)}
        context={
          <span className={styles.tileContext}>
            {t("tile_cost_context", { today: formatCost(costSeries[costSeries.length - 1] ?? 0) })}
          </span>
        }
      >
        <Sparkline values={costSeries} title={tc("metrics_daily_cost")} />
      </StatTile>
      <StatTile
        {...open("tokens")}
        caption={t("tile_tokens", { range: period })}
        metric={formatTokens(input + output)}
        context={
          <span className={styles.tileContext}>
            {t("tile_tokens_context", { input: formatTokens(input), output: formatTokens(output) })}
            {input + output > 0
              ? t("tile_tokens_cached", { percent: Math.round(cacheRate * 100) })
              : null}
          </span>
        }
      >
        <Sparkline values={tokenSeries} title={tc("metrics_daily_tokens")} />
      </StatTile>
    </section>
  );
}
