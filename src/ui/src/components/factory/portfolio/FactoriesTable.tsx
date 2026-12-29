import { useTranslation } from "react-i18next";
import { AgentStatus, Icon } from "../../ui";
import { Meter } from "../shared/Meter";
import { PerDayBars } from "./PerDayBars";
import { portfolioTotals, type PortfolioRow, type SortKey, type SortState } from "./portfolioModel";
import type { PortfolioFormat } from "./portfolioModel";
import { cx } from "../../ui/cx";
import styles from "./Portfolio.module.css";

interface FactoriesTableProps {
  rows: readonly PortfolioRow[];
  sort: SortState;
  onSort: (key: SortKey) => void;
  onOpen: (factoryId: string) => void;
  fmt: PortfolioFormat;
  /** Budget amounts: whole dollars drop the cents. */
  budgetUsd: (amount: number) => string;
  /** Today's spend: a dash when no turn of the day is priced, never $0.00. */
  today: (u: PortfolioRow["today"]) => string;
  /** Show each row's repository name (false when already scoped to one project). */
  showRepository?: boolean;
}

const SORTABLE: Partial<Record<string, SortKey>> = {
  factory: "name",
  health: "health",
  needs: "needs",
  spend: "spend",
};

export function FactoriesTable({
  rows,
  sort,
  onSort,
  onOpen,
  fmt,
  budgetUsd,
  today,
  showRepository = true,
}: FactoriesTableProps) {
  const { t } = useTranslation("factoryPortfolio");
  const totals = portfolioTotals(rows);
  // Health keys come from the model as data, so they are not in the typed key set.
  const sentence = t as unknown as (key: string, params: Record<string, string | number>) => string;

  const header = (id: string, label: string) => {
    const key = SORTABLE[id];
    if (!key) return <th scope="col">{label}</th>;
    const active = sort.key === key;
    // The natural order of each column is described by the sort state; the
    // arrow only says which way the list now runs.
    return (
      <th scope="col" aria-sort={active ? (sort.reversed ? "descending" : "ascending") : "none"}>
        <button type="button" className={styles.sortButton} onClick={() => onSort(key)}>
          {label}
          {active && <span aria-hidden="true">{sort.reversed ? " ↑" : " ↓"}</span>}
        </button>
      </th>
    );
  };

  const spendCell = (spent: number | null, budget: number | null, percent: number | null) => {
    if (spent == null) return <span className={styles.faint}>{t("none")}</span>;
    return (
      <>
        <span>{fmt.usd(spent)}</span>
        <span className={styles.faint}>
          {" / "}
          {budget != null ? budgetUsd(budget) : t("none")}
        </span>
        {percent != null && (
          <span className={cx(styles.percent, percent >= 100 && styles.over)}>{` ${percent}%`}</span>
        )}
      </>
    );
  };

  return (
    <div className={styles.scroll}>
      <table className={styles.table}>
        <thead>
          <tr>
            <th scope="col" className={styles.glyphCol}>
              <span className={styles.srOnly}>{t("col.status")}</span>
            </th>
            {header("factory", t("col.factory"))}
            {header("health", t("col.health"))}
            {header("workers", t("col.workers"))}
            {header("needs", t("col.needs_you"))}
            {header("done", t("col.done"))}
            {header("spend", t("col.spend"))}
            {header("perday", t("col.per_day"))}
          </tr>
        </thead>
        <tbody>
          {rows.map((r) => (
            <tr key={r.factoryId} className={styles.row} onClick={() => onOpen(r.factoryId)} data-factory-id={r.factoryId}>
              <td className={styles.glyphCol}>
                <AgentStatus state={r.glyph} size="2x" />
              </td>
              <td className={styles.nameCell}>
                <button
                  type="button"
                  className={styles.nameButton}
                  onClick={(e) => {
                    e.stopPropagation();
                    onOpen(r.factoryId);
                  }}
                  title={t("open_aria", { name: r.name })}
                >
                  {r.name}
                </button>
                {showRepository && r.repositoryName && <div className={styles.sub}>{r.repositoryName}</div>}
                {r.deliveryMode === "integration_branch" && (r.integrationBranch || r.prNumber != null) && (
                  <div className={`${styles.sub} ${styles.deliverySub}`}>
                    {r.integrationBranch && (
                      <span className={styles.deliveryBranch}>
                        <Icon name="branch" size={14} />
                        <span className={styles.mono}>{r.integrationBranch}</span>
                      </span>
                    )}
                    {r.prNumber != null && <span className={styles.mono}>{t("pr", { number: r.prNumber })}</span>}
                  </div>
                )}
                {r.workingOn.length > 0 && (
                  <div className={styles.sub}>
                    {r.workingOn.length > 2
                      ? t("working_on_more", { tasks: r.workingOn.slice(0, 2).join(", "), count: r.workingOn.length - 2 })
                      : t("working_on", { tasks: r.workingOn.join(", ") })}
                  </div>
                )}
              </td>
              <td className={cx(styles.health, r.healthKind && styles[`health_${r.healthKind}`])}>
                {sentence(r.health.key, r.health.params)}
              </td>
              <td className={styles.mono}>
                {r.workers ? (
                  <span className={styles.meterCell}>
                    <Meter
                      className={styles.meter}
                      value={r.workers.busy}
                      max={r.workers.max}
                      label={t("workers_aria", { busy: r.workers.busy, max: r.workers.max })}
                    />
                    {r.workers.busy}/{r.workers.max}
                  </span>
                ) : (
                  <span className={styles.faint}>{t("none")}</span>
                )}
              </td>
              <td className={cx(styles.mono, r.needsYou > 0 ? styles.attention : styles.faint)}>{r.needsYou}</td>
              <td className={styles.mono}>
                {r.done ? (
                  <span className={styles.meterCell}>
                    <Meter
                      className={styles.meter}
                      value={r.done.done}
                      max={r.done.total}
                      label={t("done_aria", { done: r.done.done, total: r.done.total })}
                    />
                    {r.done.done}/{r.done.total}
                  </span>
                ) : (
                  <span className={styles.faint}>{t("none")}</span>
                )}
              </td>
              <td className={styles.mono}>
                {spendCell(r.spend.spent, r.spend.budget, r.spend.percent)}
                <div className={styles.sub}>{t("today", { amount: today(r.today) })}</div>
              </td>
              <td>
                <PerDayBars values={r.perDay} label={t("per_day_aria", { values: r.perDay.join(", ") })} />
              </td>
            </tr>
          ))}
        </tbody>
        {rows.length > 0 && (
          <tfoot>
            <tr className={styles.totals} data-testid="portfolio-totals">
              <th scope="row" colSpan={3}>
                {t("totals")}
              </th>
              <td className={styles.mono}>
                {totals.workers ? `${totals.workers.busy}/${totals.workers.max}` : t("none")}
              </td>
              <td className={cx(styles.mono, totals.needsYou > 0 ? styles.attention : styles.faint)}>
                {totals.needsYou}
              </td>
              <td className={styles.mono}>{totals.done ? `${totals.done.done}/${totals.done.total}` : t("none")}</td>
              <td className={styles.mono}>
                {totals.spent == null ? (
                  t("none")
                ) : (
                  <>
                    {fmt.usd(totals.spent)}
                    <span className={styles.faint}>
                      {" / "}
                      {totals.budget != null ? budgetUsd(totals.budget) : t("none")}
                    </span>
                  </>
                )}
              </td>
              <td />
            </tr>
          </tfoot>
        )}
      </table>
    </div>
  );
}
