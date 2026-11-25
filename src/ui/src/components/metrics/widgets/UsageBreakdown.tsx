import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useTranslation } from "react-i18next";
import metricsStyles from "../metrics.module.css";
import styles from "./usageBreakdown.module.css";
import { HBar } from "../primitives/HBar";
import { formatTokens } from "../../chat/formatTokens";
import { getUsageBreakdown } from "../../../services/tauri";
import type { UsageBreakdownRow, UsageRange } from "../../../types/metrics";

/** Emitted by the backend after a turn's usage row is written. */
export const METRICS_UPDATED_EVENT = "metrics-updated";
/** Live refetches run at most this often. */
export const REFETCH_MIN_INTERVAL_MS = 2_000;
const POLL_INTERVAL_MS = 30_000;
const RANGES: UsageRange[] = ["24h", "7d", "30d"];

function formatUsd(n: number): string {
  if (n >= 1000) return `$${(n / 1000).toFixed(1)}k`;
  return `$${n.toFixed(2)}`;
}

function rowTokens(r: UsageBreakdownRow): number {
  return (
    r.inputTokens + r.outputTokens + r.cacheReadTokens + r.cacheCreationTokens + r.subagentTokens
  );
}

export function UsageBreakdown() {
  const { t } = useTranslation();
  const harnessLabel = (id: string | null): string => {
    if (!id) return t("metrics_usage_unknown_harness");
    switch (id) {
      case "claude_code":
        return t("metrics_usage_harness_claude_code");
      case "codex_app_server":
        return t("metrics_usage_harness_codex");
      case "antigravity_acp":
        return t("metrics_usage_harness_antigravity");
      default:
        return id;
    }
  };
  const [range, setRange] = useState<UsageRange>("7d");
  const [rows, setRows] = useState<UsageBreakdownRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const requestId = useRef(0);
  const lastFetchAt = useRef(0);
  const trailing = useRef<ReturnType<typeof setTimeout> | null>(null);

  const load = useCallback(() => {
    const id = ++requestId.current;
    lastFetchAt.current = Date.now();
    getUsageBreakdown(range)
      .then((b) => {
        if (id !== requestId.current) return;
        setRows(b.rows);
        setError(null);
      })
      .catch((e: unknown) => {
        if (id !== requestId.current) return;
        setError(e instanceof Error ? e.message : String(e));
      });
  }, [range]);

  // Fetch on mount and whenever the range changes; keep the 30 s poll.
  useEffect(() => {
    load();
    const interval = setInterval(load, POLL_INTERVAL_MS);
    // A newer `load` (new range) supersedes any response still in flight.
    return () => clearInterval(interval);
  }, [load]);

  // Live updates: refetch when a turn finishes, at most once per interval.
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    const onEvent = () => {
      if (trailing.current) return;
      const wait = lastFetchAt.current + REFETCH_MIN_INTERVAL_MS - Date.now();
      if (wait <= 0) {
        load();
        return;
      }
      trailing.current = setTimeout(() => {
        trailing.current = null;
        load();
      }, wait);
    };
    listen(METRICS_UPDATED_EVENT, onEvent)
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
      if (trailing.current) {
        clearTimeout(trailing.current);
        trailing.current = null;
      }
    };
  }, [load]);

  const max = rows ? Math.max(0, ...rows.map(rowTokens)) : 0;

  return (
    <div className={`${metricsStyles.panel} ${metricsStyles.panelFull}`}>
      <div className={styles.header}>
        <span className={metricsStyles.panelTitle}>{t("metrics_usage_title")}</span>
        <div className={styles.rangeSwitch} role="group" aria-label={t("metrics_usage_range_label")}>
          {RANGES.map((r) => (
            <button
              key={r}
              type="button"
              className={`${styles.rangeButton} ${r === range ? styles.rangeActive : ""}`}
              aria-pressed={r === range}
              onClick={() => setRange(r)}
            >
              {t(`metrics_usage_range_${r}`)}
            </button>
          ))}
        </div>
      </div>
      {error ? (
        <div className={styles.error}>{t("metrics_usage_error", { error })}</div>
      ) : null}
      {rows && rows.length === 0 ? (
        <div className={metricsStyles.empty}>{t("metrics_usage_empty")}</div>
      ) : null}
      {rows && rows.length > 0 ? (
        <div className={metricsStyles.rowList}>
          {rows.map((row) => {
            const tokens = rowTokens(row);
            const tokenText = formatTokens(tokens);
            const estimated = row.estimatedTurns > 0;
            const allUnpriced = row.cost === null;
            const partlyUnpriced = !allUnpriced && row.unpricedTurns > 0;
            const pct = max > 0 ? (tokens / max) * 100 : 0;
            return (
              <div
                key={`${row.harness ?? ""}|${row.backendKind ?? ""}|${row.model}`}
                className={styles.row}
                data-testid="usage-row"
              >
                <div className={styles.rowTop}>
                  <span className={styles.name}>
                    {row.model === "unknown" ? t("metrics_usage_unknown_model") : row.model}
                    <span className={styles.harness}>
                      {harnessLabel(row.harness)}
                    </span>
                  </span>
                  <span
                    className={`${styles.cost} ${estimated || allUnpriced ? styles.estimated : ""}`}
                    title={
                      allUnpriced
                        ? t("metrics_usage_unpriced_tooltip")
                        : estimated
                          ? t("metrics_usage_est_tooltip")
                          : undefined
                    }
                  >
                    {allUnpriced ? "\u2014" : null}
                    {row.cost !== null ? (estimated ? `${t("metrics_usage_est")} ` : "") : null}
                    {row.cost !== null ? formatUsd(row.cost) : null}
                  </span>
                </div>
                <div style={{ width: `${pct}%`, minWidth: 4 }}>
                  <HBar
                    additions={Math.max(tokens, 1)}
                    deletions={0}
                    ariaLabel={t("metrics_usage_bar_aria", { tokens: tokenText })}
                  />
                </div>
                <div className={styles.sub}>
                  <span>{t("metrics_usage_tokens", { tokens: tokenText })}</span>
                  <span>{t("metrics_usage_turns", { count: row.turns })}</span>
                  {partlyUnpriced ? (
                    <span>{t("metrics_usage_partly_unpriced", { count: row.unpricedTurns })}</span>
                  ) : null}
                </div>
              </div>
            );
          })}
        </div>
      ) : null}
    </div>
  );
}
