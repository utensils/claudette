import { useMemo } from "react";
import { AgentStatus, StatTile } from "../../ui";
import type { FactoryOverview, SpendPoint } from "../../../types/factory";
import { Meter } from "../shared/Meter";
import { Sparkline } from "../shared/Sparkline";
import { spendSeries, tilesFor, type TileLine } from "./overviewModel";
import { useOverviewFormat } from "./useOverviewFormat";
import styles from "./FactoryOverview.module.css";

interface OverviewTilesProps {
  overview: FactoryOverview;
  /** The insights' hourly spend; absent until read. */
  spendByHour: readonly SpendPoint[] | undefined;
}

/** Workers, Done, Spend and Waiting on you. Sparklines only where the data exists. */
export function OverviewTiles({ overview, spendByHour }: OverviewTilesProps) {
  const { t, msg, usd } = useOverviewFormat();
  const tiles = useMemo(() => tilesFor(overview), [overview]);
  const series = useMemo(() => (spendByHour ? spendSeries(spendByHour) : null), [spendByHour]);

  const line = (l: TileLine | null) => {
    if (!l) return undefined;
    const text = msg(l.msg, { durations: l.durations, money: l.money, clock: l.clock });
    return (
      <span className={l.tone === "warn" ? styles.warnText : undefined} title={text}>
        {text}
      </span>
    );
  };

  return (
    <div className={styles.tiles}>
      <StatTile
        caption={t("tiles.workers")}
        metric={t("tiles.workers_metric", { busy: tiles.workers.busy, max: tiles.workers.max })}
        context={line(tiles.workers.line)}
        as="div"
      />
      <StatTile
        caption={t("tiles.done")}
        metric={
          <span className={styles.metricRow}>
            {t("tiles.done_metric", { done: tiles.done.done, total: tiles.done.total })}
            {tiles.done.total > 0 && (
              <Meter
                value={tiles.done.done}
                max={tiles.done.total}
                label={t("tiles.done_aria", { done: tiles.done.done, total: tiles.done.total })}
                className={styles.tileMeter}
              />
            )}
          </span>
        }
        context={line(tiles.done.line)}
        as="div"
      >
        {tiles.done.perDay && (
          <Sparkline kind="bars" values={tiles.done.perDay} label={t("tiles.done_per_day_aria")} />
        )}
      </StatTile>
      <StatTile
        caption={t("tiles.spend")}
        metric={tiles.spend.priced ? usd(tiles.spend.spent) : t("tiles.spend_none")}
        context={line(tiles.spend.line)}
        as="div"
      >
        {series && <Sparkline kind="line" values={series} label={t("tiles.spend_aria")} width={120} height={28} />}
      </StatTile>
      <StatTile
        caption={t("tiles.waiting")}
        metric={
          <span className={styles.metricRow}>
            {tiles.waiting.count}
            {tiles.waiting.count > 0 && <AgentStatus state="needs-you" size="2x" />}
          </span>
        }
        context={line(tiles.waiting.line)}
        as="div"
      />
    </div>
  );
}
