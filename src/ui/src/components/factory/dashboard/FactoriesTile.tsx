import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { getFactoriesOverview } from "../../../services/tauri";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { FactoryOverviewRow, UsageTotals } from "../../../types/factory";
import { openFactoryBoard } from "../openFactory";
import { useFormatters } from "./useFormatters";
import styles from "./Dashboard.module.css";

/** Same cadence as the rest of the app dashboard. */
const POLL_MS = 30_000;

/** The local day's start as RFC 3339, so "today" is the owner's day. */
export function localMidnightIso(now: Date = new Date()): string {
  const midnight = new Date(now);
  midnight.setHours(0, 0, 0, 0);
  return midnight.toISOString();
}

/** Totals for the tile header, summed over every row. */
export function sumOverview(rows: readonly FactoryOverviewRow[]) {
  const today: UsageTotals = { turns: 0, cost: 0, estimated_cost: 0, unpriced_turns: 0, tokens: 0 };
  let agents = 0;
  let approvals = 0;
  let active = 0;
  for (const r of rows) {
    if (r.status === "active") active += 1;
    agents += r.running_agents;
    approvals += r.awaiting_approval;
    today.turns += r.today.turns;
    today.cost += r.today.cost;
    today.estimated_cost += r.today.estimated_cost;
    today.unpriced_turns += r.today.unpriced_turns;
    today.tokens += r.today.tokens;
  }
  return { active, agents, approvals, today };
}

/**
 * The app dashboard's "Factories" tile: active factories, agents running,
 * tasks awaiting your approval and spend today, then one row per factory
 * that opens its board. Renders nothing, and asks the backend nothing,
 * while no factory is active or paused.
 */
export function FactoriesTile() {
  const { t } = useTranslation("factory");
  const fmt = useFormatters();
  const factories = useAppStore((s) => s.factories);
  const runsByFactory = useAppStore((s) => s.runsByFactory);
  const running = useMemo(
    () => factories.filter((f) => f.status === "active" || f.status === "paused"),
    [factories],
  );
  const [rows, setRows] = useState<FactoryOverviewRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const request = useRef<symbol | null>(null);
  const hasRunning = running.length > 0;
  // Reload when something the tile shows could have changed, not on every
  // store identity change: factory rows and run statuses, as one string.
  const signature = useMemo(
    () =>
      running
        .map((f) => {
          const runs = runsByFactory[f.id] ?? [];
          return `${f.id}:${f.status}:${f.updated_at}:${runs.map((r) => `${r.id}=${r.status}`).join(",")}`;
        })
        .join("|"),
    [running, runsByFactory],
  );

  useEffect(() => {
    if (!hasRunning) return;
    const load = async () => {
      const token = Symbol();
      request.current = token;
      try {
        const next = await getFactoriesOverview(localMidnightIso());
        if (request.current !== token) return;
        setRows(next);
        setError(null);
      } catch (err) {
        if (request.current === token) setError(factoryErrorMessage(err));
      }
    };
    void load();
    const timer = setInterval(() => void load(), POLL_MS);
    return () => {
      clearInterval(timer);
      request.current = null;
    };
    // A factory or run change (factory-updated) reloads; so does the poll.
  }, [hasRunning, signature]);

  if (!hasRunning) return null;

  const totals = rows ? sumOverview(rows) : null;
  const priced = totals && totals.today.turns > totals.today.unpriced_turns;

  const open = (row: FactoryOverviewRow) => {
    const factory = useAppStore.getState().factories.find((f) => f.id === row.factory_id);
    if (factory) void openFactoryBoard(factory);
  };

  return (
    <section className={styles.tileCard} aria-labelledby="factories-tile-title" data-factories-tile="">
      <div className={styles.tileHead}>
        <h3 id="factories-tile-title" className={styles.tileTitle}>
          {t("tile.title")}
        </h3>
        {totals && (
          <ul className={styles.tileStats}>
            <li>
              <strong>{totals.active}</strong> {t("tile.active", { count: totals.active })}
            </li>
            <li>
              <strong>{totals.agents}</strong> {t("tile.agents", { count: totals.agents })}
            </li>
            <li className={totals.approvals > 0 ? styles.attention : undefined}>
              <strong>{totals.approvals}</strong> {t("tile.approvals", { count: totals.approvals })}
            </li>
            <li>
              <strong>{priced ? fmt.usd(totals.today.cost, totals.today.estimated_cost > 0) : t("header.spend_none")}</strong>{" "}
              {t("tile.spend_today")}
            </li>
          </ul>
        )}
      </div>
      {error && (
        <p className={styles.error} role="alert">
          {t("tile.load_error", { message: error })}
        </p>
      )}
      {!rows && !error && (
        <p className={styles.muted} role="status">
          {t("loading")}
        </p>
      )}
      {rows && rows.length > 0 && (
        <ul className={styles.factoryRows}>
          {rows.map((row) => (
            <li key={row.factory_id}>
              <button
                type="button"
                className={styles.factoryRow}
                onClick={() => open(row)}
                title={t("tile.open_board", { name: row.name })}
              >
                <span className={styles.factoryName}>{row.name}</span>
                <span className={styles.factoryFacts}>
                  {row.status === "paused" && <span>{t("status.paused")}</span>}
                  <span>{t("tile.row_agents", { count: row.running_agents })}</span>
                  {row.awaiting_approval > 0 && (
                    <span className={styles.attention}>
                      {t("tile.row_approvals", { count: row.awaiting_approval })}
                    </span>
                  )}
                  <span>{t("tile.row_today", { amount: fmt.cost(row.today) })}</span>
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
